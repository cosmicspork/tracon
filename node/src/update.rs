//! `tracon update`: a standalone node moved onto the latest release in place
//! (#1624), the steps an operator otherwise does by hand (`install.sh` again,
//! `tracon setup`, `tracon service restart`) done together.
//!
//! What it holds to:
//!
//! - **Only the latest stable release, for this host.** GitHub's "latest"
//!   release is never a draft or a pre-release; one that is not newer than
//!   this binary leaves everything as it is.
//! - **Verified before anything is replaced.** The binary is held to its line
//!   in the release's `checksums.txt`, then to its GitHub build provenance
//!   from the release workflow on `main`, on GitHub's own runners: the checks
//!   `install.sh` makes and the desktop app's updater makes. A download that
//!   fails either is removed, and the install that is running stays as it is.
//! - **Only an install it owns.** A node the desktop app keeps current, or one
//!   in a container its deployment replaces, is pointed at that path instead:
//!   replacing either's binary here would be undone, or would fight it.
//! - **The new release's boundary fetched before the restart.** The harness
//!   bundle and, where the base follows the release, the sandbox base are
//!   fetched for the new version beside the old ones, so the new node finds
//!   them when it starts rather than fetching them while sessions wait. The
//!   node still checks both when it starts, as after any upgrade.
//!
//! The restart itself is the CLI's, in `main.rs`: it goes through the node's
//! own restart (`crate::restart`), which waits for running turns, so no
//! session is cut off.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tracon_attest::{Outcome, Policy, Verifier};

use crate::config::{Config, RuntimeKind};

/// The repository releases are published from.
pub const REPO: &str = "cosmicspork/tracon";
/// Where the latest release is asked for.
pub const API: &str = tracon_attest::GITHUB_API;
/// What a release binary's provenance must prove: the desktop updater's
/// policy, for the same release workflow.
pub const POLICY: Policy<'static> = Policy {
    repo: REPO,
    signer_workflow: Some("cosmicspork/tracon/.github/workflows/release.yml"),
    source_ref: Some("refs/heads/main"),
    deny_self_hosted_runners: true,
};
/// How long the verifier and each small request may take.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(60);
/// The marker the desktop app leaves beside `node.toml` once it manages the
/// node on this machine (`wrapper/src/node.rs`).
pub const DESKTOP_MARKER: &str = "desktop-managed";

/// The release asset built for this host, as `install.sh` picks it.
pub fn host_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

/// `MAJOR.MINOR.PATCH`, with or without a leading `v`. A pre-release or
/// anything else is `None`: it is never what this command installs.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let version = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(version)
}

/// Whether `candidate` is a later release than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// The version a `tracon --version` line names (`tracon 0.80.0`).
pub fn version_in(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .last()
        .filter(|v| parse_version(v).is_some())
        .map(str::to_string)
}

/// The latest stable release's tag (`v0.81.0`), from the releases API.
pub async fn latest(client: &reqwest::Client, api: &str) -> Result<String> {
    let url = format!("{}/repos/{REPO}/releases/latest", api.trim_end_matches('/'));
    let release: serde_json::Value = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            reqwest::header::USER_AGENT,
            concat!("tracon/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(VERIFY_TIMEOUT)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .with_context(|| format!("asking GitHub for the latest release ({url})"))?
        .json()
        .await
        .context("reading the latest release")?;
    if release["draft"].as_bool() == Some(true) || release["prerelease"].as_bool() == Some(true) {
        bail!("GitHub's latest release is a draft or a pre-release");
    }
    let tag = release["tag_name"]
        .as_str()
        .context("the latest release has no tag")?;
    if parse_version(tag).is_none() {
        bail!("the latest release's tag {tag} is not a version");
    }
    Ok(tag.to_string())
}

/// Who updates this install, when it is not `tracon update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elsewhere {
    /// The desktop app carries the node and keeps it current.
    Desktop(String),
    /// A container, replaced by its deployment.
    Container(String),
}

impl Elsewhere {
    /// What the operator does instead.
    pub fn advice(&self) -> String {
        match self {
            Elsewhere::Desktop(why) => format!(
                "{why}: the desktop app keeps this node current. Update the app from its Settings or its tray menu; on its next start it moves the CLI and the service onto the node it carries, restarting only once no session is running"
            ),
            Elsewhere::Container(kind) => format!(
                "this node runs in a {kind}: update the image its deployment runs (the tracon-node image's tag, for the Kubernetes manifests) and let the deployment replace it"
            ),
        }
    }
}

/// What this process can see of where it runs, gathered once so
/// [`managed_elsewhere`] can be tested.
#[derive(Debug, Clone, Default)]
pub struct Host {
    /// This binary, resolved.
    pub exe: PathBuf,
    /// The directory `node.toml` lives in.
    pub config_dir: PathBuf,
    pub home: Option<PathBuf>,
    /// `Some` in a container (`service::container_kind`).
    pub container: Option<&'static str>,
    /// `TRACON_RESTART_BY_EXIT=1`: a deployment restarts this process.
    pub restart_by_exit: bool,
    /// Kubernetes put its service variables in the environment.
    pub in_kubernetes: bool,
    pub macos: bool,
}

impl Host {
    pub fn current() -> Result<Self> {
        let exe = std::env::current_exe().context("finding this binary")?;
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        Ok(Host {
            exe,
            config_dir: Config::config_path()
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            container: crate::service::container_kind(),
            restart_by_exit: std::env::var(crate::restart::EXIT_ENV).is_ok_and(|v| v.trim() == "1"),
            in_kubernetes: std::env::var_os("KUBERNETES_SERVICE_HOST").is_some(),
            macos: cfg!(target_os = "macos"),
        })
    }
}

/// The install's updater when it is not this command, or `None` for a
/// standalone install.
pub fn managed_elsewhere(host: &Host) -> Option<Elsewhere> {
    if host.in_kubernetes {
        return Some(Elsewhere::Container("Kubernetes pod".into()));
    }
    if let Some(kind) = host.container {
        return Some(Elsewhere::Container(kind.into()));
    }
    if host.restart_by_exit {
        return Some(Elsewhere::Container(format!(
            "container its deployment restarts ({}=1)",
            crate::restart::EXIT_ENV
        )));
    }
    let exe = host.exe.to_string_lossy();
    if exe.contains("/.mount_")
        || exe.contains("/appimage_extracted_")
        || exe.contains(".app/Contents/MacOS/")
    {
        return Some(Elsewhere::Desktop(format!(
            "{} is the node the desktop app carries",
            host.exe.display()
        )));
    }
    let marker = host.config_dir.join(DESKTOP_MARKER);
    if marker.exists() {
        return Some(Elsewhere::Desktop(format!(
            "the desktop app manages the node here ({})",
            marker.display()
        )));
    }
    // An app from before the marker: its preferences, or the app itself.
    let prefs = host.config_dir.join("desktop.json");
    if prefs.exists() {
        return Some(Elsewhere::Desktop(format!(
            "the desktop app runs here ({})",
            prefs.display()
        )));
    }
    if host.macos {
        let apps = [
            Some(PathBuf::from("/Applications")),
            host.home.as_ref().map(|h| h.join("Applications")),
        ];
        for app in apps.into_iter().flatten().map(|dir| dir.join("tracon.app")) {
            if app.exists() {
                return Some(Elsewhere::Desktop(format!(
                    "the desktop app is installed ({})",
                    app.display()
                )));
            }
        }
    }
    None
}

/// The binary a service unit runs: a systemd unit's `ExecStart=`, or a
/// LaunchAgent's first `ProgramArguments` string.
pub fn unit_binary(text: &str) -> Option<PathBuf> {
    if let Some(at) = text.find("<key>ProgramArguments</key>") {
        let rest = &text[at..];
        let start = rest.find("<string>")? + "<string>".len();
        let end = rest[start..].find("</string>")?;
        let bin = rest[start..start + end]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        return Some(PathBuf::from(bin));
    }
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("ExecStart=") && line.len() > "ExecStart=".len())?;
    let command = line["ExecStart=".len()..].trim_start_matches(['-', '@', '+', '!', ':']);
    let bin = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => command.split_whitespace().next()?,
    };
    Some(PathBuf::from(bin))
}

/// A release binary downloaded and verified, not yet in place.
#[derive(Debug)]
pub struct Staged {
    pub path: PathBuf,
    pub version: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Where a release's assets are fetched from, and how they are checked:
/// GitHub in production, a local server in tests.
pub struct Source<'a> {
    pub client: &'a reqwest::Client,
    /// `[sandbox] release_url`: `<release_url>/<tag>/<asset>`.
    pub release_url: &'a str,
    /// Where attestations are looked up.
    pub api: &'a str,
    pub verifier: &'a Verifier,
    pub policy: &'a Policy<'a>,
}

/// Fetch `tag`'s binary for `target` into `dir` (beside the binary it will
/// replace, so the rename cannot cross a volume), and check it: its line in
/// `checksums.txt`, then its build provenance, then that it runs and says it
/// is that version. Nothing is left in `dir` when any of it fails.
pub async fn fetch_verified(
    source: &Source<'_>,
    tag: &str,
    target: &str,
    dir: &Path,
) -> Result<Staged> {
    let asset = format!("tracon-{target}");
    let base = format!("{}/{tag}", source.release_url.trim_end_matches('/'));
    let staged = Staged {
        path: dir.join(format!(".tracon.update-{}", std::process::id())),
        version: tag.trim_start_matches('v').to_string(),
    };
    let sums = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("writing beside {}", dir.display()))?;
    crate::bundle::download(source.client, &format!("{base}/checksums.txt"), sums.path())
        .await
        .context("fetching the release's checksums.txt")?;
    let expected = crate::bundle::digest_in_checksums(
        &std::fs::read_to_string(sums.path()).context("reading checksums.txt")?,
        &asset,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::bundle::download(source.client, &format!("{base}/{asset}"), &staged.path)
        .await
        .with_context(|| format!("fetching {asset}"))?;
    let got = crate::bundle::sha256_file(&staged.path).context("hashing the download")?;
    if got != expected {
        bail!("{asset} does not match checksums.txt (got {got}, expected {expected})");
    }
    let mut digest = [0u8; 32];
    hex::decode_to_slice(&expected, &mut digest).context("checksums.txt gives a bad digest")?;
    match source
        .verifier
        .verify_release_artifact(
            source.client,
            source.api,
            &staged.path,
            &digest,
            source.policy,
        )
        .await
    {
        Outcome::Verified => {}
        Outcome::Absent => bail!("{asset} {tag} has no build provenance attestation"),
        Outcome::Failed(why) => bail!("{asset} {tag}: provenance did not verify: {why}"),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged.path, std::fs::Permissions::from_mode(0o755))
            .context("marking the download executable")?;
    }
    let output = tokio::process::Command::new(&staged.path)
        .arg("--version")
        .output()
        .await
        .context("running the downloaded binary")?;
    let says = version_in(&String::from_utf8_lossy(&output.stdout));
    if !output.status.success() || says.as_deref() != Some(staged.version.as_str()) {
        bail!(
            "the downloaded binary does not run as {} (it said {:?})",
            staged.version,
            says
        );
    }
    Ok(staged)
}

/// Put `staged` where `dest` is, in one rename: a service starting at that
/// moment runs either the old binary or the new one, never half of one.
pub fn replace(staged: Staged, dest: &Path) -> Result<()> {
    std::fs::rename(&staged.path, dest).with_context(|| format!("replacing {}", dest.display()))?;
    std::mem::forget(staged);
    Ok(())
}

/// The verifier: `[publish] gh` as the node runs it, found on `PATH`.
pub fn verifier(cfg: &Config) -> Result<Verifier> {
    let gh = which(&cfg.publish.gh).with_context(|| {
        format!(
            "the GitHub CLI ({}) is needed to verify a release's build provenance; install it, or set [publish] gh to its path",
            cfg.publish.gh
        )
    })?;
    Ok(Verifier::new(gh, VERIFY_TIMEOUT))
}

fn which(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file().then(|| path.to_path_buf());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// One step of fetching the new release's boundary, as said to the operator.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Prepared {
    pub what: String,
    pub ok: bool,
    pub detail: String,
}

/// Fetch what `version`'s node mounts and starts sandboxes from, so it is
/// there when that node starts: the harness bundle the node fetches for
/// itself, and the stock base when `[sandbox] base_image` follows the
/// release. A failure is said and is not fatal: the new node fetches both
/// when it starts in any case.
pub async fn prepare_boundary(cfg: &Config, version: &str) -> Vec<Prepared> {
    let mut done = Vec::new();
    if crate::bundle::managed(cfg) {
        if let Some(arch) = crate::bundle::host_arch() {
            let fetched = async {
                let client = reqwest::Client::builder()
                    .timeout(crate::bundle::FETCH_TIMEOUT)
                    .build()
                    .map_err(|e| e.to_string())?;
                crate::bundle::ensure_at(
                    &client,
                    &cfg.sandbox.release_url(),
                    &Config::state_dir(),
                    version,
                    arch,
                )
                .await
                .map_err(|e| e.to_string())
            }
            .await;
            done.push(match fetched {
                Ok(ensured) => Prepared {
                    what: format!("harness bundle {version}"),
                    ok: true,
                    detail: ensured.path().display().to_string(),
                },
                Err(why) => Prepared {
                    what: format!("harness bundle {version}"),
                    ok: false,
                    detail: why,
                },
            });
        }
    }
    let follows_release = cfg
        .sandbox
        .base_image
        .as_deref()
        .is_none_or(|image| image.trim().is_empty());
    if !follows_release {
        return done;
    }
    let image = crate::config::release_base_image(version);
    let pulled = match cfg.runtime.kind {
        RuntimeKind::Podman => {
            crate::boundary::podman::PodmanBackend::detect(&Arc::new(cfg.clone())).await;
            Some(crate::sandbox_images::pin_base_podman(&image).await)
        }
        RuntimeKind::Apple => Some(
            crate::boundary::apple::AppleBackend::new(&Arc::new(cfg.clone()))
                .pull_base(&image)
                .await,
        ),
        // Each sandbox pod pulls its own image.
        RuntimeKind::Kubernetes => None,
    };
    if let Some(pulled) = pulled {
        done.push(match pulled {
            Ok((pinned, _)) => Prepared {
                what: format!("sandbox base {image}"),
                ok: true,
                detail: pinned,
            },
            Err(why) => Prepared {
                what: format!("sandbox base {image}"),
                ok: false,
                detail: why,
            },
        });
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers_and_refuse_pre_releases() {
        assert_eq!(parse_version("v0.81.0"), Some((0, 81, 0)));
        assert_eq!(parse_version("0.9.10"), Some((0, 9, 10)));
        assert_eq!(parse_version("v1.0.0-rc.1"), None);
        assert_eq!(parse_version("1.0"), None);
        assert_eq!(parse_version("1.0.0.0"), None);
        assert!(is_newer("v0.81.0", "0.80.0"));
        assert!(is_newer("v0.80.10", "0.80.9"));
        assert!(!is_newer("v0.80.0", "0.80.0"));
        assert!(!is_newer("v0.79.0", "0.80.0"));
        assert!(!is_newer("nonsense", "0.80.0"));
        assert_eq!(version_in("tracon 0.81.0\n").as_deref(), Some("0.81.0"));
        assert_eq!(version_in("tracon\n"), None);
    }

    #[test]
    fn a_unit_names_the_binary_it_runs() {
        let systemd =
            "[Service]\nExecStart=\"/home/op/.local/bin/tracon\" serve\nRestart=on-failure\n";
        assert_eq!(
            unit_binary(systemd),
            Some(PathBuf::from("/home/op/.local/bin/tracon"))
        );
        // A drop-in clears ExecStart first, then sets its own: the last wins.
        let dropin = "[Service]\nExecStart=\nExecStart=/home/op/.local/bin/tracon-dev serve\n";
        assert_eq!(
            unit_binary(dropin),
            Some(PathBuf::from("/home/op/.local/bin/tracon-dev"))
        );
        let plist = "<dict>\n  <key>ProgramArguments</key>\n  <array>\n    <string>/Users/op/.local/bin/tracon</string>\n    <string>serve</string>\n  </array>\n</dict>";
        assert_eq!(
            unit_binary(plist),
            Some(PathBuf::from("/Users/op/.local/bin/tracon"))
        );
        assert_eq!(unit_binary("[Service]\nRestart=no\n"), None);
    }

    #[test]
    fn the_desktop_app_and_containers_keep_their_own_installs() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host {
            exe: dir.path().join("bin/tracon"),
            config_dir: dir.path().join("config"),
            home: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        std::fs::create_dir_all(&host.config_dir).unwrap();
        assert_eq!(managed_elsewhere(&host), None);

        let pod = Host {
            in_kubernetes: true,
            ..host.clone()
        };
        assert!(matches!(
            managed_elsewhere(&pod),
            Some(Elsewhere::Container(_))
        ));
        let podman = Host {
            container: Some("podman container"),
            ..host.clone()
        };
        assert_eq!(
            managed_elsewhere(&podman),
            Some(Elsewhere::Container("podman container".into()))
        );
        let by_exit = Host {
            restart_by_exit: true,
            ..host.clone()
        };
        assert!(matches!(
            managed_elsewhere(&by_exit),
            Some(Elsewhere::Container(_))
        ));

        let appimage = Host {
            exe: "/tmp/.mount_traconXYZ/usr/bin/tracon".into(),
            ..host.clone()
        };
        assert!(matches!(
            managed_elsewhere(&appimage),
            Some(Elsewhere::Desktop(_))
        ));
        let bundle = Host {
            exe: "/Applications/tracon.app/Contents/MacOS/tracon".into(),
            ..host.clone()
        };
        assert!(matches!(
            managed_elsewhere(&bundle),
            Some(Elsewhere::Desktop(_))
        ));

        let mac = Host {
            macos: true,
            ..host.clone()
        };
        assert_eq!(managed_elsewhere(&mac), None);
        std::fs::create_dir_all(dir.path().join("Applications/tracon.app")).unwrap();
        assert!(matches!(
            managed_elsewhere(&mac),
            Some(Elsewhere::Desktop(_))
        ));

        std::fs::write(host.config_dir.join("desktop.json"), "{}").unwrap();
        assert!(matches!(
            managed_elsewhere(&host),
            Some(Elsewhere::Desktop(_))
        ));
        std::fs::remove_file(host.config_dir.join("desktop.json")).unwrap();
        std::fs::write(host.config_dir.join(DESKTOP_MARKER), "").unwrap();
        let Some(Elsewhere::Desktop(why)) = managed_elsewhere(&host) else {
            panic!("the marker names the desktop app");
        };
        assert!(why.contains(DESKTOP_MARKER), "{why}");
        assert!(Elsewhere::Desktop(why).advice().contains("desktop app"));
    }

    /// A release served from a directory, an attestation API that always has
    /// one, and a verifier that says yes or no.
    async fn release(
        binary: &str,
        listed: Option<&str>,
        verifies: bool,
    ) -> (tempfile::TempDir, String, String, Verifier) {
        let root = tempfile::tempdir().unwrap();
        let tag_dir = root.path().join("v0.99.0");
        std::fs::create_dir_all(&tag_dir).unwrap();
        let asset = "tracon-x86_64-unknown-linux-musl";
        std::fs::write(tag_dir.join(asset), binary).unwrap();
        let digest = listed
            .map(str::to_string)
            .unwrap_or_else(|| crate::bundle::sha256_file(&tag_dir.join(asset)).unwrap());
        std::fs::write(
            tag_dir.join("checksums.txt"),
            format!(
                "{digest}  {asset}\n{}  tracon-aarch64-apple-darwin\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        let (release_url, _) = crate::bundle::tests::serve(root.path().to_path_buf()).await;
        let app = axum::Router::new().route(
            "/repos/cosmicspork/tracon/attestations/{digest}",
            axum::routing::get(|| async {
                axum::Json(
                    serde_json::json!({ "attestations": [{ "bundle": { "mediaType": "test" } }] }),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let gh = root.path().join("gh");
        std::fs::write(
            &gh,
            format!("#!/bin/sh\nexit {}\n", if verifies { 0 } else { 1 }),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let verifier = Verifier::new(gh, Duration::from_secs(10));
        (root, release_url, api, verifier)
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "tracon")
            .collect()
    }

    #[tokio::test]
    async fn a_release_is_installed_only_once_it_checks_out() {
        let client = reqwest::Client::new();
        let target = "x86_64-unknown-linux-musl";
        let good = "#!/bin/sh\necho 'tracon 0.99.0'\n";

        let install = tempfile::tempdir().unwrap();
        let dest = install.path().join("tracon");
        std::fs::write(&dest, "old").unwrap();

        // Checks out: in place in one rename, and nothing else left beside it.
        let (_root, release_url, api, verifier) = release(good, None, true).await;
        let source = Source {
            client: &client,
            release_url: &release_url,
            api: &api,
            verifier: &verifier,
            policy: &POLICY,
        };
        let staged = fetch_verified(&source, "v0.99.0", target, install.path())
            .await
            .unwrap();
        assert_eq!(staged.version, "0.99.0");
        replace(staged, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), good);
        assert!(leftovers(install.path()).is_empty());

        std::fs::write(&dest, "old").unwrap();
        // The checksum does not match.
        let (_root, release_url, api, verifier) = release(good, Some(&"a".repeat(64)), true).await;
        let source = Source {
            client: &client,
            release_url: &release_url,
            api: &api,
            verifier: &verifier,
            policy: &POLICY,
        };
        let error = fetch_verified(&source, "v0.99.0", target, install.path())
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("does not match checksums.txt"),
            "{error:#}"
        );

        // The provenance does not verify.
        let (_root, release_url, api, verifier) = release(good, None, false).await;
        let source = Source {
            client: &client,
            release_url: &release_url,
            api: &api,
            verifier: &verifier,
            policy: &POLICY,
        };
        let error = fetch_verified(&source, "v0.99.0", target, install.path())
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("provenance did not verify"),
            "{error:#}"
        );

        // It verifies, but is not the version the release is.
        let (_root, release_url, api, verifier) =
            release("#!/bin/sh\necho 'tracon 0.98.0'\n", None, true).await;
        let source = Source {
            client: &client,
            release_url: &release_url,
            api: &api,
            verifier: &verifier,
            policy: &POLICY,
        };
        let error = fetch_verified(&source, "v0.99.0", target, install.path())
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("does not run as 0.99.0"),
            "{error:#}"
        );

        // None of the failures touched the install or left a download.
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "old");
        assert!(
            leftovers(install.path()).is_empty(),
            "{:?}",
            leftovers(install.path())
        );
    }
}
