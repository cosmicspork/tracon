//! Running `podman`: which binary, through the path guard, and outside the
//! node's service cgroup.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use async_trait::async_trait;

use crate::boundary::BoundaryError;
use crate::config::Config;

/// How the node runs `podman`. A trait so tests can stand in for it.
#[async_trait]
pub trait PodmanCli: Send + Sync {
    /// Run `podman` with `args`, and `env` added to its own environment;
    /// stdout, or stderr as the error.
    async fn run(&self, args: &[String], env: &[(String, String)]) -> Result<String, CliError>;
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Failed(String),
    #[error("run podman: {0}")]
    Spawn(std::io::Error),
}

impl CliError {
    pub(super) fn not_found(&self) -> bool {
        matches!(self, CliError::Failed(text)
            if text.contains("no such container") || text.contains("no such object"))
    }
}

impl From<CliError> for crate::provider::ProviderError {
    fn from(error: CliError) -> Self {
        crate::provider::ProviderError::Failed(error.to_string())
    }
}

/// The real `podman`, through the path guard.
pub struct SystemCli {
    pub bin: String,
}

#[async_trait]
impl PodmanCli for SystemCli {
    async fn run(&self, args: &[String], env: &[(String, String)]) -> Result<String, CliError> {
        let bin = crate::config::path_guard::program("runtime.podman.podman", &self.bin)
            .map_err(CliError::Spawn)?;
        let mut command = tokio::process::Command::new(bin);
        outside_the_service(&mut command);
        let out = command
            .args(args)
            .envs(env.iter().cloned())
            .env("PATH", crate::config::path_guard::child_path())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(CliError::Spawn)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(CliError::Failed(crate::provider::failure_text(&out)))
        }
    }
}

/// Run `podman` so a sandbox's conmon gets a cgroup of its own rather than
/// staying in the node's. Podman moves conmon into a `libpod-conmon-<id>.scope`
/// unless `INVOCATION_ID` is set, which systemd sets for a service and Podman
/// takes to mean the unit is meant to own the container. Under
/// `tracon.service` that left conmon in the unit's cgroup, where stopping or
/// restarting the unit killed it, and with it every sandbox `detach_all` had
/// left for the next node process. Without it, the unit's stop still reaches
/// the node and everything it spawned, and a left sandbox that is never taken
/// back still ends itself once its redials run out (`--rm` removes it).
pub fn outside_the_service(command: &mut tokio::process::Command) {
    command.env_remove("INVOCATION_ID");
}

static PODMAN_BIN: OnceLock<String> = OnceLock::new();

/// Settle which podman this process runs, before the first spawn:
/// everything after this goes through [`podman`].
pub fn detect(cfg: &Config) {
    let _ = PODMAN_BIN.set(resolve_podman_env(cfg));
}

/// The resolved podman binary. Before any backend was detected (unit tests,
/// mostly) this is the bare name, which resolves through PATH as it always
/// did.
pub(crate) fn podman_bin() -> &'static str {
    PODMAN_BIN.get().map(String::as_str).unwrap_or("podman")
}

/// Resolve which podman to run. The node often lives under a launcher whose
/// PATH is not a login shell's — Finder hands out launchd's minimal PATH,
/// which has no Homebrew — so a bare `Command::new("podman")` fails with
/// ENOENT while the terminal works fine. Order: the operator's explicit
/// config, verbatim; a PATH hit; well-known install locations; the bare name,
/// so the spawn error still says what was tried.
pub fn resolve_podman(
    explicit: &str,
    path_var: Option<&std::ffi::OsStr>,
    candidates: &[&Path],
) -> String {
    if !explicit.is_empty() {
        return explicit.to_string();
    }
    if let Some(path) = path_var {
        for dir in std::env::split_paths(path) {
            let p = dir.join("podman");
            if p.is_file() {
                return p.to_string_lossy().into_owned();
            }
        }
    }
    for c in candidates {
        if c.is_file() {
            return c.to_string_lossy().into_owned();
        }
    }
    "podman".into()
}

/// Where podman is usually installed, for a node whose PATH lacks it.
pub(crate) fn podman_candidates() -> [PathBuf; 3] {
    [
        PathBuf::from("/opt/homebrew/bin/podman"),
        PathBuf::from("/usr/local/bin/podman"),
        PathBuf::from("/usr/bin/podman"),
    ]
}

/// The podman this node runs, as `resolve_podman` finds it but through the
/// path guard: a PATH entry or a configured path an agent could have written
/// is passed over or refused. A refused one is returned as configured, so
/// every spawn's own check refuses it again with the reason.
pub(crate) fn resolve_podman_env(cfg: &Config) -> String {
    let candidates = podman_candidates();
    let refs: Vec<&Path> = candidates.iter().map(PathBuf::as_path).collect();
    match crate::config::path_guard::resolve(
        "runtime.podman.podman",
        &crate::driver::podman::table::settings(cfg).podman,
        &refs,
    ) {
        Some(Ok(path)) => path.to_string_lossy().into_owned(),
        Some(Err(refusal)) => {
            tracing::warn!(%refusal, "podman");
            match crate::driver::podman::table::settings(cfg)
                .podman
                .is_empty()
            {
                true => "podman".into(),
                false => crate::driver::podman::table::settings(cfg).podman.clone(),
            }
        }
        None => resolve_podman(
            &crate::driver::podman::table::settings(cfg).podman,
            std::env::var_os("PATH").as_deref(),
            &refs,
        ),
    }
}

/// A podman command for a path `guarded_podman` returned, given the PATH
/// the guard leaves a child.
pub(super) fn podman_at(bin: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(bin);
    command.env("PATH", crate::config::path_guard::child_path());
    command
}

/// `bin` as the path guard finds it now, for the spawns of one operation.
pub(super) fn guarded_podman(bin: &str) -> std::io::Result<String> {
    crate::config::path_guard::program("runtime.podman.podman", bin)
        .map(|path| path.to_string_lossy().into_owned())
}

/// `image` as `name@sha256:…`, the reference a later tag cannot move, if
/// the store has it.
pub(crate) async fn image_identity(image: &str) -> Option<String> {
    let digest = podman(&["image", "inspect", "--format", "{{.Digest}}", image])
        .await
        .ok()?;
    // A name already pinned keeps its name; a tag is the last `:` after the
    // last `/`; a registry's port is not.
    let name = match image.split_once('@') {
        Some((name, _)) => name,
        None => match image.rsplit_once(':') {
            Some((name, tag)) if !tag.contains('/') => name,
            _ => image,
        },
    };
    let identity = format!("{name}@{}", digest.trim());
    crate::config::immutable_image(&identity)
        .is_ok()
        .then_some(identity)
}

/// Run `podman` with args and return stdout, or the stderr as an error.
pub(crate) async fn podman(args: &[&str]) -> Result<String, BoundaryError> {
    let bin = podman_bin();
    let unusable = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            BoundaryError::Other(format!(
                "podman not found (tried `{bin}`); install podman or set `podman = \"/path/to/podman\"` under [boundary] in node.toml"
            ))
        } else {
            BoundaryError::Io(e)
        }
    };
    let out = podman_at(&guarded_podman(bin).map_err(unusable)?)
        .args(args)
        .output()
        .await
        .map_err(unusable)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(BoundaryError::Podman(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

pub(crate) async fn podman_json(args: &[&str]) -> Result<serde_json::Value, BoundaryError> {
    let text = podman(args).await?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
    use super::{outside_the_service, resolve_podman};
    use std::path::Path;

    #[test]
    fn podman_runs_without_the_services_invocation_id_so_conmon_leaves_its_cgroup() {
        let mut command = tokio::process::Command::new("podman");
        command.env("INVOCATION_ID", "0123abcd");
        outside_the_service(&mut command);
        let envs: Vec<_> = command.as_std().get_envs().collect();
        // `None` is a removal: the child does not inherit it either.
        assert_eq!(envs, [(std::ffi::OsStr::new("INVOCATION_ID"), None)]);
    }

    fn touch(dir: &Path, name: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "").unwrap();
        p
    }

    #[test]
    fn an_explicit_config_value_wins_even_when_it_does_not_exist() {
        // The operator said so; a wrong path should fail loudly at spawn, not
        // be silently second-guessed.
        let got = resolve_podman("/nonexistent/podman", None, &[]);
        assert_eq!(got, "/nonexistent/podman");
    }

    #[test]
    fn a_path_hit_beats_the_candidates() {
        let dir = std::env::temp_dir().join(format!("tracon-podman-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("on-path")).unwrap();
        std::fs::create_dir_all(dir.join("candidate")).unwrap();
        let on_path = touch(&dir.join("on-path"), "podman");
        let candidate = touch(&dir.join("candidate"), "podman");
        let path_var = std::env::join_paths([dir.join("on-path")]).unwrap();
        let got = resolve_podman("", Some(&path_var), &[&candidate]);
        assert_eq!(got, on_path.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidates_rescue_a_minimal_path_and_the_bare_name_is_last() {
        let dir = std::env::temp_dir().join(format!("tracon-podman-cand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let candidate = touch(&dir, "podman");
        let empty = std::ffi::OsString::new();
        let got = resolve_podman("", Some(&empty), &[&candidate]);
        assert_eq!(got, candidate.to_string_lossy());
        // Nothing anywhere: the bare name, so the spawn error names it.
        assert_eq!(resolve_podman("", Some(&empty), &[]), "podman");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
