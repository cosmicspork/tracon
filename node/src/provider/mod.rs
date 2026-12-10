//! Sandbox providers: what makes, runs and tears down the sandbox a session
//! runs in (Podman, Apple Containerization, Kubernetes, DigitalOcean's
//! Harness Runtime). Not to be confused with the model providers in
//! `crate::providers`.
//!
//! Every provider answers the same [`SandboxProvider`] interface and reports
//! the same [`Capabilities`]; [`placement::place`] decides which one a
//! session runs on from those reports and what the session's channel and
//! repository require (`[placement]`, [`requirements`]).
//!
//! The boundary backends (`crate::boundary`) still run sessions; Podman's
//! runs them through [`podman::PodmanProvider`] and
//! `crate::runner::protocol`. Podman's and
//! Kubernetes's checks also read as capabilities
//! ([`capabilities::from_checks`]), shown in the checks interface and acted
//! on by nothing yet.
//!
//! # How the node reaches a sandbox
//!
//! Every provider ends in one [`SandboxConn`]: the node is the TLS server,
//! the sandbox proves its run's token, and HTTP/2 runs over that. Which side
//! opens the carrier underneath is the provider's, so it is behind
//! [`SandboxProvider::connect`]:
//!
//! - Podman: the node binds a socket in a directory mounted read-only into
//!   the container, and the sandbox dials it.
//! - Apple: `container` relays a socket only out of the VM, so the sandbox
//!   listens and the node connects in.
//! - A provider whose sandboxes dial the node's address over a network (a
//!   pod, a DigitalOcean session) holds one listener for all of them and
//!   hands each connection to the handle whose [`Bootstrap::run`] the token
//!   was issued for.

pub mod apple;
pub mod capabilities;
pub mod digitalocean;
pub mod kubernetes;
pub mod memory;
pub mod oci_layout;
pub mod placement;
pub mod podman;
pub mod probe;
pub mod requirements;
pub mod room;

use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracon_sandbox::node::{SandboxConn, SandboxServer};

pub use capabilities::{Capabilities, CapabilityReport};
pub use placement::{place, place_on, Candidate, Placement, Room};
pub use requirements::{DoMode, Requirements};

use crate::boundary::BoundaryReport;
use crate::runner::{Mount, RunLabels};

/// Which provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Podman,
    Apple,
    Kubernetes,
    #[serde(rename = "digitalocean")]
    DigitalOcean,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Podman => "podman",
            Self::Apple => "apple",
            Self::Kubernetes => "kubernetes",
            Self::DigitalOcean => "digitalocean",
        }
    }

    /// Elastic: off the node's own machine, used per `[placement]
    /// digitalocean` rather than whenever it is free.
    pub fn is_elastic(self) -> bool {
        self == Self::DigitalOcean
    }

    /// The provider named `name`, as `as_str` spells it.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "podman" => Some(Self::Podman),
            "apple" => Some(Self::Apple),
            "kubernetes" => Some(Self::Kubernetes),
            "digitalocean" => Some(Self::DigitalOcean),
            _ => None,
        }
    }

    /// How its sandboxes are separated from the host: a VM of their own on a
    /// Mac and on DigitalOcean, a container elsewhere.
    pub fn tier(self) -> capabilities::Tier {
        match self {
            Self::Apple | Self::DigitalOcean => capabilities::Tier::Microvm,
            Self::Podman | Self::Kubernetes => capabilities::Tier::Container,
        }
    }

    /// The provider a boundary backend is, by `Backend::kind`.
    pub fn of_backend(kind: &str) -> Option<Self> {
        match kind {
            "podman" => Some(Self::Podman),
            "kubernetes" => Some(Self::Kubernetes),
            "apple" => Some(Self::Apple),
            _ => None,
        }
    }
}

/// Read an optional runtime choice (`execute_on`): absent, null or empty is
/// no choice, so the node's placement rules decide; anything else must name
/// a runtime.
pub fn de_execute_on<'de, D>(deserializer: D) -> Result<Option<ProviderKind>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let named: Option<String> = Option::deserialize(deserializer)?;
    match named.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(name) => ProviderKind::parse(name).map(Some).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "execute_on: no runtime is called {name:?}; name one of podman, apple, \
                 kubernetes or digitalocean, or leave it empty to let the node decide"
            ))
        }),
    }
}

/// A provider's own name for one sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Handle(pub String);

/// A provider's own name for one snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SnapshotId(pub String);

/// Where a sandbox is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Starting,
    Running,
    /// Stopped by the provider or the node and resumable, with its state
    /// kept: not [`Status::Lost`].
    Paused,
    Exited {
        code: i32,
        /// The runtime says the kernel's out-of-memory killer ended it
        /// (Kubernetes' `OOMKilled`, Podman's `OOMKilled`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        oom_killed: bool,
    },
    /// The provider no longer knows it, or cannot say.
    Lost,
}

/// The image a sandbox actually runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImageIdentity {
    /// The digest the node named.
    Exact { digest: String },
    /// A digest the provider made from the one the node named.
    Derived { from: String, actual: String },
}

impl ImageIdentity {
    pub fn kind(&self) -> capabilities::ImageIdentityKind {
        match self {
            Self::Exact { .. } => capabilities::ImageIdentityKind::Exact,
            Self::Derived { .. } => capabilities::ImageIdentityKind::Derived,
        }
    }
}

/// How many sandboxes a provider runs, and how many it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    pub running: u32,
    /// `None` for no limit of the provider's own.
    pub limit: Option<u32>,
}

impl Capacity {
    pub fn is_full(&self) -> bool {
        self.limit.is_some_and(|limit| self.running >= limit)
    }
}

impl std::fmt::Display for Capacity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.limit {
            Some(limit) => write!(f, "{} of {limit}", self.running),
            None => write!(f, "{} running", self.running),
        }
    }
}

/// What one sandbox is given to run with. `None` leaves it to the provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resources {
    pub cpu_millis: Option<u32>,
    pub memory_bytes: Option<u64>,
    pub disk_bytes: Option<u64>,
}

/// What the in-sandbox supervisor proves itself with: it trusts only the
/// certificate `cert_pin` names and presents `token`, which grants that one
/// run's channels. Where it meets the node is the provider's (see
/// [`SandboxProvider::connect`]).
#[derive(Clone, PartialEq, Eq)]
pub struct Bootstrap {
    /// The run `token` was issued for, as the node's `SandboxConn::run`
    /// will name it.
    pub run: String,
    /// SHA-256 of the node's certificate, `sha256:<hex>`.
    pub cert_pin: String,
    pub token: String,
}

impl std::fmt::Debug for Bootstrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bootstrap")
            .field("run", &self.run)
            .field("cert_pin", &self.cert_pin)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Which of the runner's ways a sandbox was made for: a session's harness
/// (`spawn`), a command run to its end (`run_capture`), or a probe
/// (`run_probe`). A provider that sizes what it makes (Kubernetes) sizes by
/// it; the others ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Session,
    Command,
    Probe,
}

impl Shape {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Command => "command",
            Self::Probe => "probe",
        }
    }
}

/// One sandbox to make.
#[derive(Debug, Clone, Copy)]
pub struct CreateSpec<'a> {
    /// The name the node knows the sandbox by, for a provider that can give
    /// it one (Podman's container name, which a later `kill` and the
    /// session's services address it by). `None`, or a provider that names
    /// its own, leaves it to the provider; the handle says what it got.
    pub name: Option<&'a str>,
    /// By digest.
    pub image: &'a str,
    pub resources: &'a Resources,
    /// The session's directories; the harness bundle is the provider's own.
    pub mounts: &'a [Mount],
    pub bootstrap: &'a Bootstrap,
    /// What the run is for, for a provider that labels what it makes
    /// (Kubernetes). Never a secret: see `RunLabels`.
    pub labels: &'a RunLabels,
    pub shape: Shape,
}

/// A sandbox's network, as the provider reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// Every destination the provider lets the sandbox reach. The node's
    /// endpoint should be the only one.
    pub destinations: Vec<String>,
    pub dns: capabilities::Dns,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// This provider cannot do it at all (`pause` on one with no pause).
    #[error("{provider} does not support {operation}")]
    Unsupported {
        provider: &'static str,
        operation: &'static str,
    },
    #[error("no such sandbox: {0}")]
    NotFound(String),
    /// Refused before anything of it started (for lack of capacity, or a
    /// DigitalOcean template found gone), as `RunnerError::Refused`
    /// classifies it.
    #[error("{message}")]
    Refused {
        reason: &'static str,
        message: String,
    },
    #[error("{0}")]
    Failed(String),
}

/// One way of making sandboxes. Implemented by each provider; the protocol
/// runner (`crate::runner::protocol`) drives one, and placement does not
/// choose between them yet.
///
/// What a provider reports about a sandbox is read back from the provider,
/// never from inside the sandbox: the harness may have changed anything in
/// there, so nothing it says is evidence of isolation.
#[async_trait]
pub trait SandboxProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// Make and start a sandbox, with the harness bundle mounted and its
    /// supervisor told how to meet the node.
    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError>;

    /// The sandbox's connection, handshake done, within `within` of being
    /// asked: accepted from it or made to it, whichever way this provider's
    /// carrier runs. Called once per sandbox, after `create`.
    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError>;

    /// For a sandbox an earlier node process left running: set up again the
    /// carrier [`Self::connect`] set up, so its supervisor can redial this
    /// process with its run's resume secret. `conn` is the run restored
    /// (`SandboxServer::restore`), waiting for that redial.
    async fn reattach(
        &self,
        _handle: &Handle,
        _server: &SandboxServer,
        _conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        Err(self.unsupported("reattach"))
    }

    /// Stop it and remove everything the provider made for it. Idempotent.
    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError>;

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError>;

    /// Why its machine put the sandbox out for lack of room (a kubelet's
    /// eviction under memory pressure), in the provider's words, when it
    /// did. `None` when it was not, or the provider cannot say: only a
    /// provider whose machines evict has anything to answer.
    async fn evicted(&self, _handle: &Handle) -> Option<String> {
        None
    }

    async fn pause(&self, _handle: &Handle) -> Result<(), ProviderError> {
        Err(self.unsupported("pause"))
    }

    async fn resume(&self, _handle: &Handle) -> Result<(), ProviderError> {
        Err(self.unsupported("resume"))
    }

    async fn snapshot(&self, _handle: &Handle) -> Result<SnapshotId, ProviderError> {
        Err(self.unsupported("snapshot"))
    }

    /// The sandbox's filesystem as the image `reference`, labelled with
    /// `labels` and configured as the image it was made from: what a
    /// repository's prepared snapshot is.
    async fn snapshot_as(
        &self,
        _handle: &Handle,
        _reference: &str,
        _labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        Err(self.unsupported("snapshot_as"))
    }

    /// [`Self::snapshot_as`] for a sandbox made from `image` and still
    /// connected as `conn`. A provider that can commit a sandbox does that;
    /// one that cannot (a pod) reads what a preparation left back over the
    /// connection instead, and builds the image from `image` and that.
    async fn snapshot_from(
        &self,
        handle: &Handle,
        conn: &SandboxConn,
        image: &str,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        let _ = (conn, image);
        self.snapshot_as(handle, reference, labels).await
    }

    /// A new sandbox from a snapshot, with its own bootstrap: a fork is a
    /// different run and never holds its parent's token.
    async fn fork(
        &self,
        _snapshot: &SnapshotId,
        _resources: &Resources,
        _bootstrap: &Bootstrap,
    ) -> Result<Handle, ProviderError> {
        Err(self.unsupported("fork"))
    }

    /// Several sandboxes from one snapshot, each with the bootstrap at its
    /// place in `bootstraps`: what each child came to, in that order. One
    /// [`Self::fork`] each, unless the provider forks several in one call
    /// (DigitalOcean's runtime, at most [`Self::fork_batch`] at a time).
    /// `Err` when none was made.
    async fn fork_many(
        &self,
        snapshot: &SnapshotId,
        resources: &Resources,
        bootstraps: &[Bootstrap],
    ) -> Result<Vec<Result<Handle, ProviderError>>, ProviderError> {
        let mut children = Vec::with_capacity(bootstraps.len());
        for bootstrap in bootstraps {
            children.push(self.fork(snapshot, resources, bootstrap).await);
        }
        Ok(children)
    }

    /// The most children [`Self::fork_many`] makes in one call.
    fn fork_batch(&self) -> usize {
        1
    }

    /// Remove a snapshot nothing forks from any more. Best effort: one a
    /// provider keeps of its own accord, or sweeps later, is left.
    async fn forget_snapshot(&self, _snapshot: &SnapshotId) -> Result<(), ProviderError> {
        Ok(())
    }

    async fn image_identity(&self, handle: &Handle) -> Result<ImageIdentity, ProviderError>;

    async fn network(&self, handle: &Handle) -> Result<Network, ProviderError>;

    /// The capabilities one sandbox actually has, as the provider reports
    /// them: what placement promised is checked against this.
    async fn verify_isolation(&self, handle: &Handle) -> Result<Capabilities, ProviderError>;

    /// What this provider promises of every sandbox it makes.
    fn capabilities(&self) -> Capabilities;

    async fn capacity(&self) -> Result<Capacity, ProviderError>;

    fn unsupported(&self, operation: &'static str) -> ProviderError {
        ProviderError::Unsupported {
            provider: self.kind().as_str(),
            operation,
        }
    }
}

/// The capabilities a boundary backend's report shows, for a backend that
/// is a provider.
pub fn backend_report(backend_kind: &str, report: &BoundaryReport) -> Option<CapabilityReport> {
    ProviderKind::of_backend(backend_kind).map(|kind| capabilities::from_checks(kind, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider that implements only what it must, to show the rest
    /// refuses rather than pretends.
    struct Minimal;

    #[async_trait]
    impl SandboxProvider for Minimal {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Podman
        }
        async fn create(&self, _: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
            Ok(Handle("one".into()))
        }
        async fn connect(
            &self,
            h: &Handle,
            _: &SandboxServer,
            _: Duration,
        ) -> Result<SandboxConn, ProviderError> {
            Err(ProviderError::NotFound(h.0.clone()))
        }
        async fn destroy(&self, _: &Handle) -> Result<(), ProviderError> {
            Ok(())
        }
        async fn status(&self, h: &Handle) -> Result<Status, ProviderError> {
            match h.0.as_str() {
                "one" => Ok(Status::Paused),
                other => Err(ProviderError::NotFound(other.into())),
            }
        }
        async fn image_identity(&self, _: &Handle) -> Result<ImageIdentity, ProviderError> {
            Ok(ImageIdentity::Exact {
                digest: "sha256:aa".into(),
            })
        }
        async fn network(&self, _: &Handle) -> Result<Network, ProviderError> {
            Ok(Network {
                destinations: vec!["node".into()],
                dns: capabilities::Dns::None,
            })
        }
        async fn verify_isolation(&self, _: &Handle) -> Result<Capabilities, ProviderError> {
            Ok(self.capabilities())
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                tier: capabilities::Tier::Container,
                route: capabilities::Route::NodeOnly,
                dns: capabilities::Dns::None,
                privilege: capabilities::Privilege::Unprivileged,
                runtime_socket: capabilities::RuntimeSocket::Absent,
                image_identity: capabilities::ImageIdentityKind::Exact,
            }
        }
        async fn capacity(&self) -> Result<Capacity, ProviderError> {
            Ok(Capacity {
                running: 0,
                limit: None,
            })
        }
    }

    fn bootstrap() -> Bootstrap {
        Bootstrap {
            run: "run-1".into(),
            cert_pin: "ab".repeat(32),
            token: "run-secret".into(),
        }
    }

    #[tokio::test]
    async fn what_a_provider_does_not_implement_is_refused_by_name() {
        let p = Minimal;
        let h = p
            .create(&CreateSpec {
                name: None,
                image: "img@sha256:aa",
                resources: &Resources::default(),
                mounts: &[],
                bootstrap: &bootstrap(),
                labels: &RunLabels::default(),
                shape: Shape::Command,
            })
            .await
            .unwrap();
        assert_eq!(p.status(&h).await.unwrap(), Status::Paused);
        let refused = p.pause(&h).await.unwrap_err();
        assert_eq!(refused.to_string(), "podman does not support pause");
        assert!(matches!(
            p.resume(&h).await,
            Err(ProviderError::Unsupported {
                operation: "resume",
                ..
            })
        ));
        assert!(p.snapshot(&h).await.is_err());
        assert!(p
            .fork(&SnapshotId("s".into()), &Resources::default(), &bootstrap())
            .await
            .is_err());
        assert!(matches!(
            p.status(&Handle("gone".into())).await,
            Err(ProviderError::NotFound(_))
        ));
        assert_eq!(p.verify_isolation(&h).await.unwrap(), p.capabilities());
        assert_eq!(
            p.image_identity(&h).await.unwrap().kind(),
            capabilities::ImageIdentityKind::Exact
        );
        p.destroy(&h).await.unwrap();
    }

    #[test]
    fn paused_is_not_lost() {
        assert_ne!(Status::Paused, Status::Lost);
        assert_eq!(
            serde_json::to_value(Status::Paused).unwrap(),
            serde_json::json!({"state": "paused"})
        );
        assert_eq!(
            serde_json::to_value(Status::Exited {
                code: 3,
                oom_killed: false
            })
            .unwrap(),
            serde_json::json!({"state": "exited", "code": 3})
        );
        assert_eq!(
            serde_json::to_value(Status::Exited {
                code: 137,
                oom_killed: true
            })
            .unwrap(),
            serde_json::json!({"state": "exited", "code": 137, "oom_killed": true})
        );
    }

    #[test]
    fn a_derived_image_names_both_digests() {
        let id = ImageIdentity::Derived {
            from: "sha256:aa".into(),
            actual: "sha256:bb".into(),
        };
        assert_eq!(id.kind(), capabilities::ImageIdentityKind::Derived);
        assert_eq!(
            serde_json::to_value(&id).unwrap(),
            serde_json::json!({"kind": "derived", "from": "sha256:aa", "actual": "sha256:bb"})
        );
    }

    #[test]
    fn the_token_never_reaches_a_log() {
        let shown = format!("{:?}", bootstrap());
        assert!(!shown.contains("run-secret"), "{shown}");
        assert!(shown.contains("run-1"));
    }

    #[test]
    fn only_the_boundary_backends_report_today() {
        let report = BoundaryReport { checks: vec![] };
        assert_eq!(
            backend_report("podman", &report).unwrap().provider,
            ProviderKind::Podman
        );
        assert_eq!(
            backend_report("kubernetes", &report).unwrap().provider,
            ProviderKind::Kubernetes
        );
        assert!(backend_report("test", &report).is_none());
        assert_eq!(
            serde_json::to_value(ProviderKind::DigitalOcean).unwrap(),
            serde_json::json!("digitalocean")
        );
    }
}

/// Why a runtime's command failed, from what it printed: its stderr, else
/// its stdout, else how it exited, so a command that fails silently is not
/// reported as nothing at all.
pub(crate) fn failure_text(out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !stdout.is_empty() {
        return stdout;
    }
    match out.status.code() {
        Some(code) => format!("exited with status {code} and printed nothing"),
        None => format!("{} and printed nothing", out.status),
    }
}

#[cfg(test)]
mod failure_text_tests {
    use std::os::unix::process::ExitStatusExt as _;

    fn output(code: i32, stdout: &str, stderr: &str) -> std::process::Output {
        std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    /// `container system status` failing with nothing printed once read as
    /// "services are not running ()".
    #[test]
    fn a_silent_failure_says_how_it_exited() {
        assert_eq!(super::failure_text(&output(1, "", " boom\n")), "boom");
        assert_eq!(
            super::failure_text(&output(1, "not running\n", "")),
            "not running"
        );
        assert_eq!(
            super::failure_text(&output(1, "", "")),
            "exited with status 1 and printed nothing"
        );
    }
}
