//! Podman's own named volumes: a dependency cache, or a tree a node kept
//! there before its trees were its own. Copies in and out go through a
//! short-lived transfer container (`<prefix>-transfer-…`) of the stock base,
//! and a copy between two volumes runs inside Podman, so the node reads
//! neither.

use std::path::Path;

use async_trait::async_trait;

use super::cli::{guarded_podman, podman, podman_at, resolve_podman_env};
use super::PodmanDriver;
use crate::boundary::{BoundaryError, TransferInfo, VolumeInfo};
use crate::config::Config;

async fn volume_copy_in(
    podman_bin: &str,
    (image, user): (&str, Option<&str>),
    volume: &str,
    source: &Path,
) -> Result<(), BoundaryError> {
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
    let name = crate::config::resource_name(&format!("transfer-{}", uuid::Uuid::now_v7().simple()));
    let created = podman_at(podman_bin)
        .args(["create", "--name", &name])
        .args(user_args(user))
        .args([
            "--mount",
            &format!("type=volume,src={volume},dst=/data"),
            image,
            "true",
        ])
        .output()
        .await
        .map_err(BoundaryError::Io)?;
    if !created.status.success() {
        return Err(BoundaryError::Other(format!(
            "create runtime transfer: {}",
            String::from_utf8_lossy(&created.stderr).trim()
        )));
    }
    let copied = podman_at(podman_bin)
        .args([
            "cp",
            &format!("{}/.", source.display()),
            &format!("{name}:/data"),
        ])
        .output()
        .await
        .map_err(BoundaryError::Io);
    let _ = podman_at(podman_bin)
        .args(["rm", "-f", &name])
        .output()
        .await;
    let copied = copied?;
    if copied.status.success() {
        Ok(())
    } else {
        Err(BoundaryError::Other(format!(
            "copy into runtime volume: {}",
            String::from_utf8_lossy(&copied.stderr).trim()
        )))
    }
}

/// Stages a workspace as Git sees it under `/tmp/tracon-export`, in the
/// transfer container's own filesystem: the harness image may be any image,
/// its `/` may be read-only even to root once capabilities are dropped
/// (Fedora ships it 0555), and `/tmp` is writable in all of them. The index
/// names the tracked files and the ignore rules decide the untracked ones, so
/// a deleted file stays deleted and build output stays behind. The list and the archive are files rather than a
/// pipe: a failure on either side of a pipe would stage a partial tree as if
/// it were the whole one. A volume with no repository is copied as it is.
const STAGE_WORKSPACE: &str = r#"set -eu
mkdir -p /tmp/tracon-export
cd /data
if [ -d .git ]; then
  export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
  git -c safe.directory=/data -c core.fsmonitor=false -c core.hooksPath=/dev/null \
    ls-files -z -co --exclude-standard > /tmp/tracon-export.list
  tar --null --ignore-failed-read -T /tmp/tracon-export.list -cf /tmp/tracon-export.tar
  tar -xf /tmp/tracon-export.tar -C /tmp/tracon-export
  rm -f /tmp/tracon-export.tar /tmp/tracon-export.list
  cp -a .git /tmp/tracon-export/.git
else
  cp -a /data/. /tmp/tracon-export/
fi
"#;

/// Copies one volume's tree into another, in a container of the harness
/// image, which may be any image an operator names, so the flags are ones GNU
/// coreutils and busybox both take. `-dRp` is `-a` without its `context` and
/// `xattr`: GNU `cp -a` copies `security.selinux` as an extended attribute
/// even under `--no-preserve=context`, and setting the source's label on the
/// copy is a `relabelto` a confined container is denied, logged once per file.
/// The destination volume already carries the label it should have.
const CLONE_TREE: &str = "cp -dRp --reflink=auto /from/. /to/";

/// Export a workspace volume without what its repository ignores. The
/// repository's own configuration is the agent's to write, so Git reads it
/// only here: in a container with no network, no capabilities and the volume
/// read-only, whose output is validated like any other export.
async fn workspace_copy_out(
    podman_bin: &str,
    (image, user): (&str, Option<&str>),
    volume: &str,
    destination: &Path,
) -> Result<(), BoundaryError> {
    let podman_bin = &guarded_podman(podman_bin)?;
    let name = crate::config::resource_name(&format!("transfer-{}", uuid::Uuid::now_v7().simple()));
    let staged = podman_at(podman_bin)
        .args(["run", "--name", &name])
        .args(user_args(user))
        .args([
            "--network",
            "none",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--entrypoint",
            "sh",
            "--mount",
            &format!("type=volume,src={volume},dst=/data,ro"),
            image,
            "-c",
            STAGE_WORKSPACE,
        ])
        .output()
        .await
        .map_err(BoundaryError::Io);
    let result = match staged {
        Ok(staged) if staged.status.success() => {
            copy_out(
                podman_bin,
                &format!("{name}:/tmp/tracon-export/."),
                destination,
            )
            .await
        }
        Ok(staged) => Err(BoundaryError::Other(format!(
            "stage workspace export: {}",
            String::from_utf8_lossy(&staged.stderr).trim()
        ))),
        Err(error) => Err(error),
    };
    let _ = podman_at(podman_bin)
        .args(["rm", "-f", &name])
        .output()
        .await;
    result?;
    crate::workspace::validate_tree(destination).map_err(|e| BoundaryError::Other(e.to_string()))
}

async fn copy_out(podman_bin: &str, source: &str, destination: &Path) -> Result<(), BoundaryError> {
    let podman_bin = &guarded_podman(podman_bin)?;
    if destination.exists() {
        std::fs::remove_dir_all(destination)?;
    }
    // `podman cp <container>:<dir>/. <dest>` copies into `<dest>`'s parent when
    // `<dest>` does not exist yet; it must exist first to receive the tree.
    std::fs::create_dir_all(destination)?;
    let copied = podman_at(podman_bin)
        .args(["cp", source, &destination.to_string_lossy()])
        .output()
        .await
        .map_err(BoundaryError::Io)?;
    if copied.status.success() {
        Ok(())
    } else {
        Err(BoundaryError::Other(format!(
            "copy out of runtime volume: {}",
            String::from_utf8_lossy(&copied.stderr).trim()
        )))
    }
}

async fn volume_copy_out(
    podman_bin: &str,
    (image, user): (&str, Option<&str>),
    volume: &str,
    destination: &Path,
) -> Result<(), BoundaryError> {
    let podman_bin = &guarded_podman(podman_bin)?;
    let name = crate::config::resource_name(&format!("transfer-{}", uuid::Uuid::now_v7().simple()));
    let created = podman_at(podman_bin)
        .args(["create", "--name", &name])
        .args(user_args(user))
        .args([
            "--mount",
            &format!("type=volume,src={volume},dst=/data"),
            image,
            "true",
        ])
        .output()
        .await
        .map_err(BoundaryError::Io)?;
    if !created.status.success() {
        return Err(BoundaryError::Other(format!(
            "create runtime transfer: {}",
            String::from_utf8_lossy(&created.stderr).trim()
        )));
    }
    let copied = copy_out(podman_bin, &format!("{name}:/data/."), destination).await;
    let _ = podman_at(podman_bin)
        .args(["rm", "-f", &name])
        .output()
        .await;
    copied?;
    crate::workspace::validate_tree(destination).map_err(|e| BoundaryError::Other(e.to_string()))
}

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
            Some(VolumeInfo { name, created_ms })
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

/// The image the node's own short-lived containers (volume transfers and
/// copies) run, and the user they run as: the stock base, as root (the
/// base's own user would be a subordinate one here), which is the node's own
/// user.
fn utility_image(cfg: &Config) -> (String, Option<&'static str>) {
    (
        crate::sandbox_images::base_image(cfg),
        Some(crate::sandbox_images::UTILITY_USER),
    )
}

/// `--user` for a utility container, where its image's own user is not the
/// one.
fn user_args(user: Option<&str>) -> Vec<String> {
    user.map(|user| vec!["--user".to_string(), user.to_string()])
        .unwrap_or_default()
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
        let _images = crate::boundary::reconcile::images_in_use().await;
        let (image, user) = utility_image(&self.cfg);
        volume_copy_in(
            &resolve_podman_env(&self.cfg),
            (&image, user),
            volume,
            source,
        )
        .await
    }

    async fn import_writable(&self, volume: &str, source: &Path) -> Result<(), BoundaryError> {
        let _images = crate::boundary::reconcile::images_in_use().await;
        let (image, user) = utility_image(&self.cfg);
        volume_copy_in(
            &resolve_podman_env(&self.cfg),
            (&image, user),
            volume,
            source,
        )
        .await?;
        // The owner may always change its own modes, so this needs no
        // capability, and nothing leaves the volume.
        let mount = format!("type=volume,src={volume},dst=/data");
        let mut args = vec!["run", "--rm", "--network", "none", "--cap-drop=ALL"];
        args.extend(["--security-opt=no-new-privileges"]);
        if let Some(user) = user {
            args.extend(["--user", user]);
        }
        args.extend([
            "--entrypoint",
            "chmod",
            "--mount",
            &mount,
            &image,
            "-R",
            "u+w",
            "/data",
        ]);
        podman(&args).await.map(|_| ())
    }

    async fn export(&self, volume: &str, destination: &Path) -> Result<(), BoundaryError> {
        let _images = crate::boundary::reconcile::images_in_use().await;
        let (image, user) = utility_image(&self.cfg);
        volume_copy_out(
            &resolve_podman_env(&self.cfg),
            (&image, user),
            volume,
            destination,
        )
        .await
    }

    async fn export_workspace(
        &self,
        volume: &str,
        destination: &Path,
    ) -> Result<(), BoundaryError> {
        let _images = crate::boundary::reconcile::images_in_use().await;
        let (image, user) = utility_image(&self.cfg);
        workspace_copy_out(
            &resolve_podman_env(&self.cfg),
            (&image, user),
            volume,
            destination,
        )
        .await
    }

    /// A reflink where the storage has them, so a prepared tree or a warmed
    /// cache costs a clone almost nothing; an ordinary copy where it does not.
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
                },
                VolumeInfo {
                    name: "tracon-workspace-abc".into(),
                    created_ms: None,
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

    /// Against a real Podman and the image named by
    /// `TRACON_E2E_HARNESS_IMAGE`, which should be one whose `/` root may not
    /// write once capabilities are dropped (a Fedora base): a workspace goes
    /// into a volume and comes back out as Git sees it.
    #[tokio::test]
    #[ignore = "needs Podman and a harness image"]
    async fn a_workspace_exports_from_an_image_with_a_read_only_root() {
        let Ok(image) = std::env::var("TRACON_E2E_HARNESS_IMAGE") else {
            eprintln!("skipped: no image named");
            return;
        };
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

        let podman = "podman";
        let volume = format!("tracon-e2e-export-{}", uuid::Uuid::now_v7().simple());
        let exported = tempfile::tempdir().unwrap();
        let destination = exported.path().join("workspace");
        let result = async {
            super::volume_copy_in(podman, (&image, None), &volume, source.path()).await?;
            super::workspace_copy_out(podman, (&image, None), &volume, &destination).await
        }
        .await;
        let _ = super::podman_at(&super::guarded_podman(podman).unwrap())
            .args(["volume", "rm", "-f", &volume])
            .output()
            .await;
        result.unwrap();

        assert_eq!(
            std::fs::read_to_string(destination.join("tracked")).unwrap(),
            "kept"
        );
        assert!(destination.join(".git").is_dir());
        assert!(!destination.join("target").exists());
    }
}
