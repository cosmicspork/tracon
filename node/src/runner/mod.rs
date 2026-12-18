//! How the node gets a harness process. `ProtocolRunner` puts it inside a
//! sandbox provider's sandbox over the sandbox protocol: Podman's, Apple's,
//! or a Kubernetes pod's;
//! `LocalRunner` (tests only) runs the argv on the host so the adapter can be
//! exercised without containers.

pub mod protocol;
pub mod reattach;
pub mod sandbox_files;
pub mod send_clock;
pub mod services;
pub mod tunnels;

use async_trait::async_trait;
use futures_core::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Child;

/// What a run reaches without the proxy: the gateway, which is how it reaches
/// the node, and itself. A test suite that starts a server on its own
/// loopback and calls it would otherwise send that call to the proxy, which
/// refuses it — and the test fails for a reason that has nothing to do with
/// the change under review. Nothing here widens what leaves the runner.
pub fn no_proxy(gateway_host: &str) -> String {
    format!("{gateway_host},localhost,127.0.0.1,::1")
}

/// A runtime-owned directory mounted into a runner. `volume` is a named Podman
/// volume or a PVC-relative directory; it is never a host path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub volume: String,
    /// A relative path inside `volume`; empty means its root.
    pub sub_path: String,
    pub target: String,
    pub read_only: bool,
}

impl Mount {
    pub fn volume(volume: impl Into<String>, target: impl Into<String>, read_only: bool) -> Self {
        Self {
            volume: volume.into(),
            sub_path: String::new(),
            target: target.into(),
            read_only,
        }
    }

    /// Storage of the sandbox's own at `target`, removed with it: where a
    /// tree sent over the files channel lands (`sandbox_files`). Only a
    /// sandbox provider is given one.
    pub fn local(target: impl Into<String>) -> Self {
        Self {
            volume: String::new(),
            sub_path: String::new(),
            target: target.into(),
            read_only: false,
        }
    }

    pub fn is_local(&self) -> bool {
        self.volume.is_empty()
    }

    pub fn at(
        volume: impl Into<String>,
        sub_path: impl Into<String>,
        target: impl Into<String>,
        read_only: bool,
    ) -> Self {
        Self {
            volume: volume.into(),
            sub_path: sub_path.into(),
            target: target.into(),
            read_only,
        }
    }
}

/// Environment whose values must reach the process and nothing else: not a
/// pod spec anyone with `get pods` can read, not an argv any local user can
/// list, not a log line. Lent registry credentials and an egress grant's
/// proxy URL travel here. Its `Debug` names the variables and never their
/// values, so a `RunnerCommand` can still be logged whole.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretEnv(Vec<(String, String)>);

impl std::fmt::Debug for SecretEnv {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_list()
            .entries(self.0.iter().map(|(name, _)| name))
            .finish()
    }
}

impl SecretEnv {
    pub fn new(env: Vec<(String, String)>) -> Self {
        Self(env)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &(String, String)> {
        self.0.iter()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(name, _)| name.as_str())
    }

    pub fn contains_name(&self, name: &str) -> bool {
        self.names().any(|n| n == name)
    }

    /// Refuse a name that is not a plain environment variable name
    /// (`[A-Za-z_][A-Za-z0-9_]*`). Podman would read `NAME=x` on its argv as
    /// a name and a value, and a Secret key allows less than a variable
    /// name can hold; a name that fits both is safe in both.
    pub fn validate(&self) -> Result<(), RunnerError> {
        for name in self.names() {
            let mut bytes = name.bytes();
            let plain = bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !plain {
                return Err(RunnerError::Other(format!(
                    "secret environment variable {name:?} is not a plain variable name"
                )));
            }
        }
        Ok(())
    }

    /// Whether `name` is set to `value` here. For tests that assert where a
    /// value went.
    pub fn contains(&self, name: &str, value: &str) -> bool {
        self.0.iter().any(|(n, v)| n == name && v == value)
    }
}

impl From<Vec<(String, String)>> for SecretEnv {
    fn from(env: Vec<(String, String)>) -> Self {
        Self(env)
    }
}

impl Extend<(String, String)> for SecretEnv {
    fn extend<I: IntoIterator<Item = (String, String)>>(&mut self, items: I) {
        self.0.extend(items);
    }
}

/// What a run is for, as a label on the pod it runs in. Set by each caller,
/// because a runner is made fresh per call and cannot know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// A session's harness.
    Session,
    /// A check command: a review's required checks, a repository setup
    /// trial's, an environment verification.
    Check,
    /// A preparation step: a candidate's, a session workspace's, the base
    /// cache warm-up, a trial's.
    Prepare,
    /// A short probe that runs nothing a repository brings: `--version`, a
    /// conversation lookup, an image's self-check, the boundary's probe pod.
    Probe,
    /// `fetch_branch`'s Git in a session's workspace, in a sandbox of its
    /// own while no sandbox of the session's holds the workspace.
    Fetch,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Check => "check",
            Self::Prepare => "prepare",
            Self::Probe => "probe",
            Self::Fetch => "fetch",
        }
    }
}

/// What a run means to someone reading the cluster: its kind, and the
/// repository, channel, harness and phase it was run for. Rendered as pod
/// labels on Kubernetes (`driver::kubernetes::pod`), where a metrics stack joins them to
/// a pod's CPU and memory. Values are the raw names; the runtime sanitizes
/// them. Nothing here may be a secret, a branch, a path or a prompt: labels
/// are readable by anyone with `get pods`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunLabels {
    /// Unset, the runtime falls back to how the run is sized; every call site
    /// sets it.
    pub kind: Option<RunKind>,
    /// The repository's short name (`corpus::project::identify`'s `name`).
    pub repo: Option<String>,
    pub channel: Option<String>,
    /// The adapter id: session harnesses and harness probes only.
    pub harness: Option<String>,
    /// `session::Phase::as_str`: session harnesses only.
    pub phase: Option<&'static str>,
    /// A memory figure, in bytes, standing in for the repository's own
    /// (`[[repo]] memory`) when the sandbox is sized: a setup trial's
    /// `memory`, which the committed entry may not state yet. Never rendered
    /// as a label.
    pub memory: Option<u64>,
}

impl RunLabels {
    pub fn of(kind: RunKind) -> Self {
        Self {
            kind: Some(kind),
            ..Default::default()
        }
    }

    /// `self` with `repo` named by its directory, the short name a project's
    /// identity uses. A `workspace://<session>` path names a session, not a
    /// repository, and is left unnamed: callers pass the origin repository
    /// (`environment::origin_repo`) a continued session leads back to.
    pub fn repo_dir(mut self, repo: Option<&std::path::Path>) -> Self {
        self.repo = repo_name(repo);
        self
    }
}

/// `value` as a Kubernetes label value, or `None` when nothing of it is left:
/// at most 63 characters, alphanumeric at both ends, `[-_.A-Za-z0-9]` between.
/// Lowercased, with any other character (`/`, `@`, a space, anything not
/// ASCII) made a `-` and runs of `-` collapsed. Two long names that differ only
/// past the 63rd character share a value, which a label can live with. A
/// metric's label values are sanitized the same way, so the two join.
pub fn label_value(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let c = c.to_ascii_lowercase();
        let c = if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            c
        } else {
            '-'
        };
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    out.truncate(63);
    let trimmed = out.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// A repository's short name, its directory's, for a label or a metric
/// series. `None` for a `workspace://` path, whose last segment is a session
/// id: a value that identifies one session and never recurs.
pub fn repo_name(repo: Option<&std::path::Path>) -> Option<String> {
    let repo = repo?;
    if repo.to_string_lossy().starts_with("workspace://") {
        return None;
    }
    repo.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

#[derive(Debug, Clone, Default)]
pub struct RunnerCommand {
    pub argv: Vec<String>,
    /// Environment that may be seen: rendered into a pod spec, passed on an
    /// argv. Anything that must not be goes in `secret_env`.
    pub env: Vec<(String, String)>,
    /// Environment the runner delivers without writing the values anywhere
    /// another reader could find them. Podman takes each as `--env NAME` with
    /// the value in its own process environment; Kubernetes puts them in a
    /// Secret of the run's own and refers to it, and refuses the run when it
    /// may not. A name here wins over the same name in `env` and over the
    /// runner's own defaults.
    pub secret_env: SecretEnv,
    pub mounts: Vec<Mount>,
    pub workdir: Option<String>,
    /// An approved preparation image may replace the harness image for a
    /// bounded command. Long-lived harnesses leave this unset.
    pub image: Option<String>,
    pub name: String,
    /// What the run is for, for whoever reads the runtime: see `RunLabels`.
    pub labels: RunLabels,
    /// When the run's own time runs out, for a run that has a budget of its
    /// own (a preparation's `timeout_secs`): its last take-back of the trees
    /// it was sent may run until then, rather than only `SYNC_WITHIN`.
    pub deadline: Option<tokio::time::Instant>,
}

impl RunnerCommand {
    /// `env` without the names `secret_env` sets: one name, one value, and
    /// the hidden one is the one that was meant.
    pub fn plain_env(&self) -> impl Iterator<Item = &(String, String)> {
        self.env
            .iter()
            .filter(|(name, _)| !self.secret_env.contains_name(name))
    }

    /// Whether the command sets `name` itself, in either list.
    pub fn sets(&self, name: &str) -> bool {
        self.env.iter().any(|(n, _)| n == name) || self.secret_env.contains_name(name)
    }
}

/// What a refusal for a sandbox its runtime's scheduler found no room for
/// is classified as (`RunnerError::Refused::reason`): a session's start is
/// placed again on it, and a check reports it as its result.
pub const UNSCHEDULABLE: &str = "unschedulable";

/// What a run whose sandbox its machine put out is classified as
/// (`RunnerError::Refused::reason`): the machine ran short (of memory,
/// usually), which says nothing about its command.
pub const EVICTED: &str = "evicted";

/// What a refusal for a sandbox its machine turned away when it was made,
/// for a resource it had run out of, is classified as
/// (`RunnerError::Refused::reason`), by the resource: as with
/// [`UNSCHEDULABLE`], the machine had no room just then.
pub const OUT_OF_CPU: &str = "out_of_cpu";
pub const OUT_OF_MEMORY: &str = "out_of_memory";
pub const OUT_OF_PODS: &str = "out_of_pods";
pub const OUT_OF_EPHEMERAL_STORAGE: &str = "out_of_ephemeral_storage";
/// Another resource: an extended one, a device.
pub const OUT_OF_OTHER: &str = "out_of_other";

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("spawn: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
    /// The runtime refused to run the command before anything of it
    /// started: the cluster for lack of capacity. `reason` classifies it
    /// ([`UNSCHEDULABLE`], [`EVICTED`], an `OUT_OF_*`, or a quota's
    /// refusal); `message` says why, and
    /// for capacity names the resource and the setting that sizes it.
    #[error("{message}")]
    Refused {
        reason: &'static str,
        message: String,
    },
    /// A service in a session's sandbox that its supervisor gave up on: it
    /// will not become ready however long it is waited for.
    #[error("{0}")]
    ServiceFailed(String),
}

/// How a process ended, as far as its runtime could tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exit {
    /// Its exit code as a container's would read: 128 and the signal when a
    /// signal killed it, -1 when the runtime kept none.
    pub code: i32,
    /// The signal that killed it, when one did and the runtime said so.
    pub signal: Option<i32>,
    /// The runtime saw the kernel's out-of-memory killer end it (a cgroup's
    /// `oom_kill` count rising as it was killed, a pod's `OOMKilled`).
    pub oom_killed: bool,
}

impl Exit {
    pub fn code(code: i32) -> Self {
        Self {
            code,
            ..Default::default()
        }
    }

    #[cfg(unix)]
    pub fn of(status: std::process::ExitStatus) -> Self {
        use std::os::unix::process::ExitStatusExt as _;
        match (status.code(), status.signal()) {
            (Some(code), _) => Self::code(code),
            (None, Some(signal)) => Self {
                code: 128 + signal,
                signal: Some(signal),
                oom_killed: false,
            },
            (None, None) => Self::code(-1),
        }
    }

    #[cfg(not(unix))]
    pub fn of(status: std::process::ExitStatus) -> Self {
        Self::code(status.code().unwrap_or(-1))
    }
}

/// A running harness, reduced to what a stdio transport needs: its pipes and
/// a future that resolves when it is gone. A process and a pod attach look
/// the same from here.
pub struct Spawned {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    /// Resolves with the exit status once the harness has ended: as soon as
    /// the process is gone, not once whatever held it has been taken down.
    /// Awaiting it is also what reaps a child process. An error is a status
    /// nobody could report, and says why.
    pub done: BoxFuture<'static, Result<Exit, RunnerError>>,
}

impl Spawned {
    /// Wrap a child spawned with piped stdin and stdout.
    pub fn from_child(mut child: Child) -> Result<Self, RunnerError> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RunnerError::Other("stdin not piped".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RunnerError::Other("stdout not piped".into()))?;
        Ok(Self {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            done: Box::pin(async move {
                let status = child.wait().await?;
                Ok(Exit::of(status))
            }),
        })
    }
}

/// The line a captured command's stderr ends with when its sandbox reported
/// that the kernel's out-of-memory killer ended it. A capture's output is a
/// process's, which has no place for that; a check reads it back
/// (`review::checks`) to say what limit was hit.
pub const OOM_NOTE: &str = "tracon: the out-of-memory killer ended this command";

/// Whether a capture's output carries [`OOM_NOTE`].
pub fn reported_oom(output: &std::process::Output) -> bool {
    String::from_utf8_lossy(&output.stderr)
        .trim_end()
        .ends_with(OOM_NOTE)
}

/// What `Runner::run_capture_watched` hands each piece of stdout to.
pub type OutputWatch<'a> = dyn Fn(&[u8]) + Send + Sync + 'a;

#[async_trait]
pub trait Runner: Send + Sync {
    /// Spawn a long-lived process with stdin/stdout piped.
    async fn spawn(&self, cmd: RunnerCommand) -> Result<Spawned, RunnerError>;
    /// Run to completion and capture output: a check, a preparation.
    async fn run_capture(&self, cmd: RunnerCommand) -> Result<std::process::Output, RunnerError>;
    /// `run_capture` for a probe (e.g. `claude --version`): it runs nothing
    /// a repository brings, so a runtime that sizes what it starts may size
    /// it small. The rest run it as any other capture.
    async fn run_probe(&self, cmd: RunnerCommand) -> Result<std::process::Output, RunnerError> {
        self.run_capture(cmd).await
    }
    /// `run_capture`, handing what the command writes to stdout to `watch`
    /// as it arrives, so a caller that stops it half way still knows how far
    /// it got. A runner that cannot stream hands nothing and only captures.
    async fn run_capture_watched(
        &self,
        cmd: RunnerCommand,
        watch: &OutputWatch<'_>,
    ) -> Result<std::process::Output, RunnerError> {
        let _ = watch;
        self.run_capture(cmd).await
    }
    /// Force-remove a named process/container.
    async fn kill(&self, name: &str) -> Result<(), RunnerError>;
    /// The name `run_capture` gives a command, which is not always the name
    /// it was asked for: the container runners disambiguate concurrent node
    /// processes with a suffix. A caller that has to stop a capture — a
    /// timeout, a cancellation — must kill what the runtime named, so this is
    /// where that translation lives rather than being reconstructed (and
    /// getting it wrong) at the call site.
    fn capture_name(&self, name: &str) -> String {
        name.to_string()
    }
    /// The image identity this runner actually used (or will use) for a
    /// command, confirmed against the runtime rather than merely read from
    /// configuration. `image` is the command's own image override, when it has
    /// one, so a caller that is about to run something in a project toolchain
    /// image is told about *that* image and not the runner's default.
    /// `None` means no confirmed identity exists — evidence keyed on it must
    /// never be treated as reusable. A runner that does not run inside an
    /// image (`LocalRunner`) may report a stable non-digest identity here;
    /// it exists for the audit trail, never for pinning.
    async fn resolved_image(&self, image: Option<&str>) -> Option<String> {
        let _ = image;
        None
    }
    /// Start a catalogue service inside a running session's sandbox, under
    /// its supervisor, which times each start and restarts it by its policy.
    /// A runner that runs no services says so.
    async fn start_sidecar(&self, sidecar: &Sidecar) -> Result<(), RunnerError> {
        let _ = sidecar;
        Err(RunnerError::Other(NO_SERVICES.into()))
    }
    /// Whether the service answers yet, asked by the sandbox's supervisor.
    /// `Ok(false)` is "not yet"; `ServiceFailed` is the supervisor giving up
    /// on it; any other error is a probe that could not be asked at all.
    async fn probe_sidecar(&self, sidecar: &Sidecar) -> Result<bool, RunnerError> {
        let _ = sidecar;
        Err(RunnerError::Other(NO_SERVICES.into()))
    }
    /// What the sandbox of a session's harness under `name` would keep if it
    /// were put away (`driver::PutAway`); `None` where it cannot be.
    fn keeps_put_away(&self) -> Option<crate::driver::Kept> {
        None
    }
    /// Set the sandbox of a session's harness under `name` aside, everything
    /// in it kept, its run held while it is away. `paused_ms` is when, kept
    /// with the sandbox for a node process that starts while it is away.
    async fn put_away(&self, name: &str, paused_ms: i64) -> Result<(), RunnerError> {
        let _ = (name, paused_ms);
        Err(RunnerError::Other(CANNOT_PUT_AWAY.into()))
    }
    /// Bring it back as it was and wait for its connection to carry its run
    /// again.
    async fn bring_back(&self, name: &str) -> Result<(), RunnerError> {
        let _ = name;
        Err(RunnerError::Other(CANNOT_PUT_AWAY.into()))
    }
}

const CANNOT_PUT_AWAY: &str = "this runner cannot put a sandbox away";

const NO_SERVICES: &str = "this runner runs no catalogue services";

/// A catalogue service in one session's sandbox: the operator's entry, run
/// by the sandbox's supervisor on its loopback, so it reaches what the
/// session reaches and is reached on the session's loopback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    /// What the node stops it by, from `sidecar_name`.
    pub name: String,
    /// The session's sandbox, which runs it.
    pub session_container: String,
    pub port: u16,
    /// An HTTP path answering 2xx when ready; `None` is a TCP connect.
    pub ready: Option<String>,
    /// How the sandbox's supervisor runs it.
    pub in_sandbox: InSandbox,
}

/// A catalogue service as a sandbox's supervisor runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InSandbox {
    /// The catalogue name, which the supervisor knows it by.
    pub service: String,
    pub argv: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub restart: crate::config::ServiceRestart,
    /// How long it may take to answer, each time it starts.
    pub ready_within: std::time::Duration,
}

/// The name of a session's service: derived, so everything that removes a
/// session's sandbox can stop its services without a lookup.
pub fn sidecar_name(session_container: &str, service: &str) -> String {
    format!("{session_container}-svc-{service}")
}

/// Runs a command directly on the host, with no boundary. Used by the adapter
/// tests and by nothing on any operator path: sessions always go through a
/// boundary backend's runner.
pub mod local {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex, OnceLock};
    use tokio::process::Command;

    use crate::boundary::{Backend, BoundaryError, BoundaryReport};
    use crate::config::Config;

    /// The process group each named command is running in. A container runner
    /// asks the runtime to remove a container by name; there is no runtime
    /// here, so the name has to be resolved to something killable, and the
    /// group rather than the process so a `sh -c` that spawned children takes
    /// them with it. Process-wide because `LocalRunner` is a unit struct that
    /// every call constructs afresh.
    fn running() -> &'static Mutex<HashMap<String, u32>> {
        static RUNNING: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
        RUNNING.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn remember(name: &str, pid: Option<u32>) {
        if let (false, Some(pid)) = (name.is_empty(), pid) {
            if let Ok(mut map) = running().lock() {
                map.insert(name.to_string(), pid);
            }
        }
    }

    fn forget(name: &str) {
        if let Ok(mut map) = running().lock() {
            map.remove(name);
        }
    }

    /// Where `LocalBackend` keeps a named volume's bytes on disk. Shared by
    /// the backend's import/export and by `LocalRunner`, which has no
    /// container to mount a volume into and so must resolve one straight to
    /// this path.
    pub fn local_runtime_path(volume: &str) -> PathBuf {
        Config::state_dir().join("local-runtime").join(volume)
    }

    /// Runs the argv directly on the host. Mounts and container name are ignored;
    /// env is applied. For adapter tests against the fake agent only.
    pub struct LocalRunner;

    /// Resolve a command's `/work`-style workdir to a real host directory: the
    /// volume backing the mount whose target matches it, else the workdir
    /// itself if it already names a real directory.
    fn resolve_workdir(cmd: &RunnerCommand) -> Option<String> {
        let target = cmd.workdir.as_deref()?;
        cmd.mounts
            .iter()
            .find(|m| m.target == target)
            .map(|m| {
                let base = local_runtime_path(&m.volume);
                if m.sub_path.is_empty() {
                    base
                } else {
                    base.join(&m.sub_path)
                }
                .to_string_lossy()
                .into_owned()
            })
            .or_else(|| {
                std::path::Path::new(target)
                    .is_dir()
                    .then(|| target.to_owned())
            })
    }

    #[async_trait]
    impl Runner for LocalRunner {
        async fn spawn(&self, cmd: RunnerCommand) -> Result<Spawned, RunnerError> {
            let (bin, args) = cmd
                .argv
                .split_first()
                .ok_or_else(|| RunnerError::Other("empty argv".into()))?;
            let name = cmd.name.clone();
            let mut c = Command::new(bin);
            c.args(args)
                .envs(cmd.env)
                .envs(cmd.secret_env.iter().cloned())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            // Its own group, so `kill` reaches whatever it started too.
            #[cfg(unix)]
            c.process_group(0);
            if let Some(w) = cmd.workdir {
                c.current_dir(w);
            }
            let child = c.spawn()?;
            remember(&name, child.id());
            Spawned::from_child(child)
        }

        async fn run_capture(
            &self,
            cmd: RunnerCommand,
        ) -> Result<std::process::Output, RunnerError> {
            let (bin, args) = cmd
                .argv
                .split_first()
                .ok_or_else(|| RunnerError::Other("empty argv".into()))?;
            // Local runners exist only for adapter tests and check runs
            // against `LocalBackend`. A workdir naming a mount target
            // resolves to that volume's on-disk bytes; nothing else runs
            // relative to a container path that does not exist on the host.
            let dir = resolve_workdir(&cmd);
            let name = cmd.name.clone();
            let mut c = Command::new(bin);
            c.args(args)
                .envs(cmd.env)
                .envs(cmd.secret_env.iter().cloned())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                // A capture whose future is dropped — a cancellation, a
                // timeout — must not leave the command running on the host.
                .kill_on_drop(true);
            #[cfg(unix)]
            c.process_group(0);
            if let Some(d) = dir {
                c.current_dir(d);
            }
            let child = c.spawn()?;
            remember(&name, child.id());
            let output = child.wait_with_output().await;
            forget(&name);
            Ok(output?)
        }

        /// Kill the whole process group this name was started in. A container
        /// runner removes a container; the honest local equivalent is the
        /// group, not just the direct child, or a `sh -c` that backgrounded
        /// work would survive its own cancellation.
        async fn kill(&self, name: &str) -> Result<(), RunnerError> {
            let pid = running().lock().ok().and_then(|map| map.get(name).copied());
            let Some(pid) = pid else { return Ok(()) };
            #[cfg(unix)]
            {
                let group = i32::try_from(pid).unwrap_or(0);
                if group > 0 {
                    // SAFETY: a kill(2) with a signal and a pid; it reads and
                    // writes nothing of ours and cannot fail unsafely. A
                    // negative pid addresses the group.
                    unsafe {
                        libc::kill(-group, libc::SIGKILL);
                    }
                }
            }
            forget(name);
            Ok(())
        }

        // Direct host execution has no image at all, whatever a command asked
        // for. The identity is deliberately not digest-shaped, so
        // `immutable_image_identity` (review::checks) never mistakes it for a
        // pinned one.
        async fn resolved_image(&self, _image: Option<&str>) -> Option<String> {
            Some("local:direct-execution".to_string())
        }
    }

    /// A backend with no boundary at all, for tests that never spawn (the
    /// fake adapter) or spawn the fake agent on the host. It is not a
    /// `RuntimeKind`, so no configuration can select it.
    #[doc(hidden)]
    pub struct LocalBackend;

    #[async_trait]
    impl Backend for LocalBackend {
        fn kind(&self) -> &'static str {
            "local"
        }
        fn describe(&self) -> Option<&'static crate::provider::described::Described> {
            None
        }
        async fn setup(&self, _cfg: &Config, _rebuild: bool) -> Result<(), BoundaryError> {
            Ok(())
        }
        async fn check_all(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
            BoundaryReport { checks: Vec::new() }
        }
        fn runner(&self, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
            Arc::new(LocalRunner)
        }
        fn runner_for(&self, _harness_id: &str, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
            Arc::new(LocalRunner)
        }
        async fn import_volume(
            &self,
            volume: &str,
            source: &std::path::Path,
        ) -> Result<(), BoundaryError> {
            let destination = Config::state_dir().join("local-runtime").join(volume);
            if destination.exists() {
                std::fs::remove_dir_all(&destination)?;
            }
            crate::workspace::copy_tree(source, &destination, false)
                .map_err(|e| BoundaryError::Other(e.to_string()))
        }
        async fn export_volume(
            &self,
            volume: &str,
            destination: &std::path::Path,
        ) -> Result<(), BoundaryError> {
            crate::workspace::copy_tree(
                &Config::state_dir().join("local-runtime").join(volume),
                destination,
                false,
            )
            .map_err(|e| BoundaryError::Other(e.to_string()))
        }
        async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
            crate::boundary::clone_directory_volume(
                &Config::state_dir().join("local-runtime"),
                source,
                destination,
            )
        }
        async fn export_workspace(
            &self,
            volume: &str,
            destination: &std::path::Path,
        ) -> Result<(), BoundaryError> {
            crate::workspace::copy_checkout(
                &Config::state_dir().join("local-runtime").join(volume),
                destination,
            )
            .map_err(|e| BoundaryError::Other(e.to_string()))
        }
        fn harness_host(&self) -> String {
            "localhost".into()
        }
        async fn reconcile(&self, _names: &[String]) {}
        async fn list_volumes(&self) -> Result<Vec<crate::boundary::VolumeInfo>, BoundaryError> {
            crate::boundary::directory_volumes(&Config::state_dir().join("local-runtime"))
        }
        async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
            crate::boundary::remove_directory_volume(
                &Config::state_dir().join("local-runtime"),
                volume,
            )
        }
    }

    #[cfg(all(test, unix))]
    mod tests {
        use super::*;
        use std::time::Duration;

        /// A container runner removes a container and everything in it. The
        /// local equivalent has to be the process *group*, or a command that
        /// backgrounded work would go on running after the node killed it —
        /// which is exactly what a cancelled check does.
        #[tokio::test]
        async fn kill_reaches_the_whole_process_group() {
            let dir = std::env::temp_dir().join(format!(
                "tracon-kill-{}-{}",
                std::process::id(),
                uuid::Uuid::now_v7()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let pid_file = dir.join("child.pid");
            let name = format!("tracon-test-kill-{}", uuid::Uuid::now_v7());
            let capture = tokio::spawn({
                let name = name.clone();
                let pid_file = pid_file.clone();
                async move {
                    LocalRunner
                        .run_capture(RunnerCommand {
                            argv: vec![
                                "sh".into(),
                                "-c".into(),
                                format!(
                                    "sleep 30 & echo $! > {}; wait",
                                    pid_file.to_string_lossy()
                                ),
                            ],
                            name,
                            ..Default::default()
                        })
                        .await
                }
            });

            let alive = |pid: &str| {
                std::process::Command::new("kill")
                    .args(["-0", pid])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|status| status.success())
                    .unwrap_or(false)
            };
            let mut backgrounded = None;
            for _ in 0..500 {
                if let Some(pid) = std::fs::read_to_string(&pid_file)
                    .ok()
                    .map(|pid| pid.trim().to_string())
                    .filter(|pid| !pid.is_empty())
                {
                    backgrounded = Some(pid);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let backgrounded = backgrounded.expect("the command never backgrounded anything");
            assert!(alive(&backgrounded));

            LocalRunner.kill(&name).await.unwrap();
            let _ = capture.await;
            let mut gone = false;
            for _ in 0..500 {
                if !alive(&backgrounded) {
                    gone = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(
                gone,
                "work the killed command backgrounded is still running (pid {backgrounded})"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value fits a Kubernetes label: at most 63 characters,
    /// alphanumeric at both ends, `[-_.A-Za-z0-9]` between.
    #[test]
    fn label_values_are_sanitized_to_what_kubernetes_accepts() {
        let valid = |value: &str| {
            value.len() <= 63
                && value.starts_with(|c: char| c.is_ascii_alphanumeric())
                && value.ends_with(|c: char| c.is_ascii_alphanumeric())
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        assert_eq!(label_value("personal").as_deref(), Some("personal"));
        assert_eq!(label_value("@ops").as_deref(), Some("ops"));
        assert_eq!(
            label_value("Cosmic Spork/Repo").as_deref(),
            Some("cosmic-spork-repo")
        );
        assert_eq!(label_value("café au lait").as_deref(), Some("caf-au-lait"));
        let long = label_value(&format!("{}-{}", "a".repeat(62), "b".repeat(37))).unwrap();
        assert!(long.len() <= 63, "{long}");
        assert!(
            long.ends_with(|c: char| c.is_ascii_alphanumeric()),
            "{long}"
        );
        assert_eq!(label_value("---"), None);
        assert_eq!(label_value(""), None);
        for input in [
            "personal",
            "@ops",
            "Cosmic Spork/Repo",
            "café",
            "a.b_c-d",
            "_x_",
            &"z/".repeat(80),
        ] {
            if let Some(value) = label_value(input) {
                assert!(valid(&value), "{input:?} -> {value:?}");
            }
        }
    }

    /// A command is logged whole in places; its secret values never are.
    #[test]
    fn a_logged_command_names_its_secrets_and_shows_none() {
        let cmd = RunnerCommand {
            env: vec![("PLAIN".into(), "visible".into())],
            secret_env: SecretEnv::new(vec![("NPM_TOKEN".into(), "npm_0123456789".into())]),
            ..Default::default()
        };
        let logged = format!("{cmd:?}");
        assert!(logged.contains("NPM_TOKEN"), "{logged}");
        assert!(!logged.contains("npm_0123456789"), "{logged}");
        assert!(logged.contains("visible"), "{logged}");
    }

    #[test]
    fn a_secret_name_wins_over_the_same_plain_one() {
        let cmd = RunnerCommand {
            env: vec![
                ("HTTPS_PROXY".into(), "http://gw:8888".into()),
                ("KEEP".into(), "1".into()),
            ],
            secret_env: SecretEnv::new(vec![("HTTPS_PROXY".into(), "http://u:p@gw:1".into())]),
            ..Default::default()
        };
        let plain: Vec<_> = cmd.plain_env().map(|(k, _)| k.as_str()).collect();
        assert_eq!(plain, vec!["KEEP"]);
        assert!(cmd.sets("HTTPS_PROXY") && cmd.sets("KEEP") && !cmd.sets("OTHER"));
    }

    /// A continued session's `workspace://<uuid>` path never names the
    /// repository: its last segment is a session id.
    #[test]
    fn a_workspace_path_never_reaches_the_repo_label() {
        let labels = |repo: &str| RunLabels::of(RunKind::Session).repo_dir(Some(repo.as_ref()));
        assert_eq!(labels("/src/app").repo.as_deref(), Some("app"));
        assert_eq!(
            labels("workspace://0b7c2d4e-9f1a-4c3b-8e2d-5a6f7b8c9d0e").repo,
            None
        );
        assert_eq!(RunLabels::of(RunKind::Session).repo_dir(None).repo, None);
    }
}
