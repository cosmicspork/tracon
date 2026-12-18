//! Podman's own named volumes: a dependency cache, which a sandbox mounts so
//! that what its builds leave there outlives it, or a tree a node kept there
//! before it kept its trees itself, read from here until the node holds its
//! own copy. A tree goes in and out as a tar, through `podman volume import`
//! and `podman volume export`, which read and write the volume in Podman's
//! own user namespace and start no container. A copy from one cache into
//! another runs in a short-lived container of the stock base, inside Podman,
//! so it can share extents and the node reads neither.

use std::path::Path;
use std::process::Stdio;

use async_trait::async_trait;
use tokio::io::AsyncReadExt as _;
use tracon_sandbox::files::{self as tree, Limits};
use tracon_sandbox::protocol::Exclusions;

use super::cli::{guarded_podman, podman, podman_at, resolve_podman_env};
use super::PodmanDriver;
use crate::boundary::{BoundaryError, TransferInfo, VolumeInfo};
use crate::config::Config;

/// Copies one volume's tree into another, in a container of the harness
/// image, which may be any image an operator names, so the flags are ones GNU
/// coreutils and busybox both take. `-dRp` is `-a` without its `context` and
/// `xattr`: GNU `cp -a` copies `security.selinux` as an extended attribute
/// even under `--no-preserve=context`, and setting the source's label on the
/// copy is a `relabelto` a confined container is denied, logged once per file.
/// The destination volume already carries the label it should have.
const CLONE_TREE: &str = "cp -dRp --reflink=auto /from/. /to/";

/// `podman volume import`: `source` written as a tar into the volume, made
/// first where it is not there yet, over what it holds. What crosses is
/// what the node's archives carry of a file (its bytes, whether it is
/// executable, a link as a link), owned in the volume by the node's user,
/// which is the user every sandbox runs as.
async fn volume_import(podman_bin: &str, volume: &str, source: &Path) -> Result<(), BoundaryError> {
    let podman_bin = &guarded_podman(podman_bin)?;
    crate::workspace::validate_tree(source).map_err(|e| BoundaryError::Other(e.to_string()))?;
    let created = podman_at(podman_bin)
        .args(["volume", "create", "--ignore", volume])
        .output()
        .await
        .map_err(BoundaryError::Io)?;
    if !created.status.success() {
        return Err(BoundaryError::Other(format!(
            "create runtime volume {volume}: {}",
            String::from_utf8_lossy(&created.stderr).trim()
        )));
    }
    let mut child = podman_at(podman_bin)
        .args(["volume", "import", volume, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(BoundaryError::Io)?;
    let stdin = child.stdin.take().expect("piped");
    let stderr = drain(child.stderr.take().expect("piped"));
    let (packed, stdin) = tree::pack_async(source.to_path_buf(), Exclusions::None, stdin).await;
    // The end of the archive: `podman volume import` reads to it.
    drop(stdin);
    let status = child.wait().await.map_err(BoundaryError::Io)?;
    let stderr = stderr.await.unwrap_or_default();
    packed.map_err(|e| BoundaryError::Other(format!("copy into runtime volume {volume}: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(BoundaryError::Other(format!(
            "copy into runtime volume {volume}: {}",
            stderr.trim()
        )))
    }
}

/// `podman volume export`, unpacked into `destination` (made afresh) and
/// held to the rules any tree a runtime hands the node is: `limits`, links
/// that stay inside, nothing but files, directories and links. A volume
/// that does not exist is an empty tree, as a mount of it would have been.
async fn volume_export(
    podman_bin: &str,
    volume: &str,
    destination: &Path,
    limits: Limits,
) -> Result<(), BoundaryError> {
    let podman_bin = &guarded_podman(podman_bin)?;
    if std::fs::symlink_metadata(destination).is_ok() {
        std::fs::remove_dir_all(destination)?;
    }
    std::fs::create_dir_all(destination)?;
    let exists = podman_at(podman_bin)
        .args(["volume", "exists", volume])
        .output()
        .await
        .map_err(BoundaryError::Io)?;
    if !exists.status.success() {
        return Ok(());
    }
    let mut child = podman_at(podman_bin)
        .args(["volume", "export", volume])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(BoundaryError::Io)?;
    let stdout = child.stdout.take().expect("piped");
    let stderr = drain(child.stderr.take().expect("piped"));
    let unpacked = tree::unpack_async(stdout, destination.to_path_buf(), None, limits).await;
    let status = child.wait().await.map_err(BoundaryError::Io)?;
    let stderr = stderr.await.unwrap_or_default();
    // An archive refused part way stops the export early: the refusal is
    // what to say, not the broken pipe it left Podman with.
    unpacked
        .map_err(|e| BoundaryError::Other(format!("copy out of runtime volume {volume}: {e}")))?;
    if !status.success() {
        return Err(BoundaryError::Other(format!(
            "copy out of runtime volume {volume}: {}",
            stderr.trim()
        )));
    }
    Ok(())
}

/// Read a child's stderr to its end beside whatever else reads or writes
/// it, so a chatty child never blocks on a full pipe.
fn drain(mut stderr: tokio::process::ChildStderr) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    })
}

/// Bounds for a workspace an older node kept in a volume, copied out whole
/// before its checkout is taken: what its ignore rules leave out (a
/// `target/`, a `node_modules/`) may be far past a checkout's bounds, and
/// its links may leave it, kept as links and never followed.
const WHOLE_WORKSPACE: Limits = crate::runner::sandbox_files::PREPARED_LIMITS;

/// `podman volume ls --format '{{.Name}} {{.CreatedAt.Unix}}'`, one volume a line.
fn parse_volume_list(out: &str) -> Vec<VolumeInfo> {
    out.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?.to_string();
            if !crate::gc::is_own(&name) {
                return None;
            }
            let created_ms = fields
                .next()
                .and_then(|secs| secs.parse::<i64>().ok())
                .map(|secs| secs * 1000);
            Some(VolumeInfo {
                name,
                created_ms,
                superseded: false,
            })
        })
        .collect()
}

/// `podman ps -a --format json`, the transfers' containers only: a name
/// that only starts like one (a filter is a pattern) is not one.
fn parse_transfer_list(out: &str) -> Result<Vec<TransferInfo>, BoundaryError> {
    let rows: Vec<serde_json::Value> = match out.trim() {
        "" => Vec::new(),
        out => serde_json::from_str(out)
            .map_err(|e| BoundaryError::Other(format!("podman ps: {e}")))?,
    };
    let stem = crate::config::resource_name("transfer-");
    Ok(rows
        .iter()
        .filter_map(|row| {
            let name = row["Names"]
                .as_array()?
                .iter()
                .filter_map(|n| n.as_str())
                .find(|n| n.starts_with(&stem))?
                .to_string();
            Some(TransferInfo {
                name,
                running: row["State"].as_str() == Some("running"),
                created_ms: row["Created"].as_i64().map(|secs| secs * 1000),
                image: row["ImageID"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

/// The image the node's own short-lived copies between caches run, and the
/// user they run as: the stock base, as root (the base's own user would be
/// a subordinate one here), which is the node's own user.
fn utility_image(cfg: &Config) -> (String, Option<&'static str>) {
    (
        crate::sandbox_images::base_image(cfg),
        Some(crate::sandbox_images::UTILITY_USER),
    )
}

#[async_trait]
impl crate::driver::Volumes for PodmanDriver {
    async fn list(&self) -> Result<Vec<VolumeInfo>, BoundaryError> {
        let filter = format!("name=^{}-", crate::config::resource_prefix());
        let out = podman(&[
            "volume",
            "ls",
            "--filter",
            &filter,
            "--format",
            "{{.Name}} {{.CreatedAt.Unix}}",
        ])
        .await?;
        Ok(parse_volume_list(&out))
    }

    async fn exists(&self, volume: &str) -> bool {
        podman(&["volume", "exists", volume]).await.is_ok()
    }

    async fn import(&self, volume: &str, source: &Path) -> Result<(), BoundaryError> {
        volume_import(&resolve_podman_env(&self.cfg), volume, source).await
    }

    /// The archive carries no write bits to take away: what it makes is
    /// writable to its owner already.
    async fn import_writable(&self, volume: &str, source: &Path) -> Result<(), BoundaryError> {
        self.import(volume, source).await
    }

    async fn export(&self, volume: &str, destination: &Path) -> Result<(), BoundaryError> {
        volume_export(
            &resolve_podman_env(&self.cfg),
            volume,
            destination,
            crate::runner::sandbox_files::checkout_limits(),
        )
        .await?;
        crate::workspace::validate_tree(destination)
            .map_err(|e| BoundaryError::Other(e.to_string()))
    }

    /// The whole volume first, beside `destination`, and then its checkout
    /// as the node takes one of a tree it keeps (`workspace::copy_checkout`):
    /// the repository's ignore rules and index read as files, no Git run in
    /// a tree its agent wrote.
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &Path,
    ) -> Result<(), BoundaryError> {
        let parent = destination.parent().ok_or_else(|| {
            BoundaryError::Other(format!("{} has no parent", destination.display()))
        })?;
        std::fs::create_dir_all(parent)?;
        let whole = tempfile::Builder::new()
            .prefix(".tracon-export-")
            .tempdir_in(parent)?;
        let tree = whole.path().join("volume");
        volume_export(
            &resolve_podman_env(&self.cfg),
            volume,
            &tree,
            WHOLE_WORKSPACE,
        )
        .await?;
        let (tree, destination) = (tree.clone(), destination.to_path_buf());
        tokio::task::spawn_blocking(move || crate::workspace::copy_checkout(&tree, &destination))
            .await
            .map_err(|e| BoundaryError::Other(e.to_string()))?
            .map_err(|e| BoundaryError::Other(e.to_string()))
    }

    /// Only between dependency caches: every other tree is the node's own.
    /// A reflink where the storage has them, so a warmed cache costs a clone
    /// almost nothing; an ordinary copy where it does not.
    /// The copying container has no network and no capabilities, and reads
    /// its source read-only. A source that does not exist is created empty by
    /// the mount, which is what an empty destination is a copy of.
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        let _images = crate::boundary::reconcile::images_in_use().await;
        let (image, user) = utility_image(&self.cfg);
        // A copy of a base cache whose repository has a prepared snapshot is
        // filled from the snapshot's cache instead: Podman copies what the
        // image has at a mount point into a new, empty volume mounted there.
        // In the sandboxes' own user namespace, so what it copies is the
        // node's, as the sandboxes see it.
        if let Some(snapshot) = crate::sandbox_images::seed_for(source) {
            podman(&["volume", "create", "--ignore", destination]).await?;
            let mount = format!("type=volume,src={destination},dst=/cache");
            let userns = format!("--userns={}", crate::sandbox_images::USERNS);
            return podman(&[
                "run",
                "--rm",
                "--network",
                "none",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                &userns,
                "--user",
                crate::sandbox_images::USER,
                "--entrypoint",
                "true",
                "--mount",
                &mount,
                &snapshot,
            ])
            .await
            .map(|_| ());
        }
        let from = format!("type=volume,src={source},dst=/from,ro");
        let to = format!("type=volume,src={destination},dst=/to");
        let mut args = vec!["run", "--rm", "--network", "none", "--cap-drop=ALL"];
        args.extend(["--security-opt=no-new-privileges"]);
        if let Some(user) = user {
            args.extend(["--user", user]);
        }
        args.extend([
            "--entrypoint",
            "sh",
            "--mount",
            &from,
            "--mount",
            &to,
            &image,
            "-c",
            CLONE_TREE,
        ]);
        podman(&args).await.map(|_| ())
    }

    async fn remove(&self, volume: &str) -> Result<(), BoundaryError> {
        // Never `--force`: a volume a harness still mounts is refused.
        match podman(&["volume", "rm", volume]).await {
            Ok(_) => Ok(()),
            Err(BoundaryError::Podman(stderr)) if stderr.contains("no such volume") => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// What an older node's copies in and out of volumes left: this one
    /// makes none.
    async fn transfers(&self) -> Result<Vec<TransferInfo>, BoundaryError> {
        let filter = format!("name=^{}", crate::config::resource_name("transfer-"));
        let out = podman(&["ps", "-a", "--filter", &filter, "--format", "json"]).await?;
        parse_transfer_list(&out)
    }

    /// Never `--force`: a copy still running is refused.
    async fn remove_transfer(&self, name: &str) -> Result<(), BoundaryError> {
        match podman(&["rm", name]).await {
            Ok(_) => Ok(()),
            Err(BoundaryError::Podman(stderr)) if stderr.contains("no such container") => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::boundary::{TransferInfo, VolumeInfo};
    use std::path::Path;

    /// The clone's flags still copy everything a cache is: modes, mtimes,
    /// symlinks as symlinks, and hard links as links. Run with the host's GNU
    /// `cp`, which is what the shipped harness images carry; macOS's BSD `cp`
    /// has neither `-d` nor `--reflink` and never runs this command.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_clone_copies_modes_times_and_links() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::time::{Duration, SystemTime};

        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let file = from.join("sub/file");
        std::fs::write(&file, "cached").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_934_245);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        std::fs::hard_link(&file, from.join("hard")).unwrap();
        std::os::unix::fs::symlink("sub/file", from.join("link")).unwrap();

        let script = super::CLONE_TREE
            .replace("/from/", &format!("{}/", from.display()))
            .replace("/to/", &format!("{}/", to.display()));
        let out = std::process::Command::new("sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let copied = std::fs::metadata(to.join("sub/file")).unwrap();
        assert_eq!(
            std::fs::read_to_string(to.join("sub/file")).unwrap(),
            "cached"
        );
        assert_eq!(copied.permissions().mode() & 0o777, 0o640);
        assert_eq!(copied.modified().unwrap(), mtime);
        assert_eq!(copied.nlink(), 2);
        assert_eq!(
            std::fs::metadata(to.join("hard")).unwrap().ino(),
            copied.ino()
        );
        assert_eq!(
            std::fs::read_link(to.join("link")).unwrap(),
            Path::new("sub/file")
        );
    }

    #[test]
    fn the_volume_list_keeps_only_tracon_volumes_with_their_age() {
        let out =
            "tracon-probe-scratch 1789178113\nminikube-config 1789000000\ntracon-workspace-abc\n\n";
        assert_eq!(
            super::parse_volume_list(out),
            vec![
                VolumeInfo {
                    name: "tracon-probe-scratch".into(),
                    created_ms: Some(1_789_178_113_000),
                    superseded: false,
                },
                VolumeInfo {
                    name: "tracon-workspace-abc".into(),
                    created_ms: None,
                    superseded: false,
                },
            ]
        );
    }

    #[test]
    fn the_transfer_list_keeps_only_transfers_with_their_state_and_image() {
        let out = r#"[
          {"Names": ["tracon-transfer-01a1"], "State": "exited", "Created": 1789178113, "ImageID": "abc"},
          {"Names": ["tracon-transfer-01a2"], "State": "running", "Created": 1789178114, "ImageID": "def"},
          {"Names": ["tracon-transferish"], "State": "exited", "Created": 1789178115, "ImageID": "ghi"}
        ]"#;
        assert_eq!(
            super::parse_transfer_list(out).unwrap(),
            vec![
                TransferInfo {
                    name: "tracon-transfer-01a1".into(),
                    running: false,
                    created_ms: Some(1_789_178_113_000),
                    image: "abc".into(),
                },
                TransferInfo {
                    name: "tracon-transfer-01a2".into(),
                    running: true,
                    created_ms: Some(1_789_178_114_000),
                    image: "def".into(),
                },
            ]
        );
        assert!(super::parse_transfer_list("").unwrap().is_empty());
    }

    /// Against a real Podman: a workspace goes into a volume and comes back
    /// out as Git sees it, through `podman volume import` and `export` alone.
    /// With `TRACON_E2E_HARNESS_IMAGE` named, a sandbox of that image, as
    /// sessions run, finds what went in its own user's and writable.
    #[tokio::test]
    #[ignore = "needs Podman"]
    async fn a_workspace_goes_through_a_volume_with_no_container() {
        use crate::driver::Volumes as _;
        let source = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(source.path())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(source.path().join(".gitignore"), "target/\n").unwrap();
        std::fs::write(source.path().join("tracked"), "kept").unwrap();
        std::fs::create_dir(source.path().join("target")).unwrap();
        std::fs::write(source.path().join("target/built"), "left behind").unwrap();
        git(&["add", ".gitignore", "tracked"]);

        let cfg = crate::config::Config::default();
        let driver =
            crate::driver::podman::driver(&cfg, crate::driver::podman::RunSpec::from_config(&cfg));
        let volume = format!("e2e-export-{}", uuid::Uuid::now_v7().simple());
        let exported = tempfile::tempdir().unwrap();
        let destination = exported.path().join("workspace");
        let result = async {
            driver.import(&volume, source.path()).await?;
            if let Ok(image) = std::env::var("TRACON_E2E_HARNESS_IMAGE") {
                let mount = format!("type=volume,src={volume},dst=/work");
                let userns = format!("--userns={}", crate::sandbox_images::USERNS);
                let seen = super::podman(&[
                    "run",
                    "--rm",
                    "--network",
                    "none",
                    &userns,
                    "--user",
                    crate::sandbox_images::USER,
                    "--entrypoint",
                    "sh",
                    "--mount",
                    &mount,
                    &image,
                    "-c",
                    "stat -c %u:%g /work/tracked && echo more >> /work/tracked && mkdir /work/new",
                ])
                .await?;
                assert_eq!(seen.trim(), crate::sandbox_images::USER);
            }
            driver.export_workspace(&volume, &destination).await
        }
        .await;
        let _ = super::podman(&["volume", "rm", "-f", &volume]).await;
        result.unwrap();

        assert!(std::fs::read_to_string(destination.join("tracked"))
            .unwrap()
            .starts_with("kept"));
        assert!(destination.join(".git").is_dir());
        assert!(!destination.join("target").exists());
        // Nothing beside it is left of the whole copy it was taken from.
        let left: Vec<_> = std::fs::read_dir(exported.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["workspace"]);
    }
}
