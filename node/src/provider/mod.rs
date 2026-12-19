//! What is shared about the sandboxes a session runs in, whatever runtime
//! makes them (Podman, Apple Containerization, Kubernetes, Fly Sprites; each a driver,
//! `crate::driver`). Not to be confused with the model providers in
//! `crate::providers`.
//!
//! Every runtime reports the same [`Capabilities`]; [`placement::place`]
//! decides which one a session runs on from those reports and what the
//! session's channel and repository require (`[placement]`,
//! [`requirements`]). A runtime's checks also read as capabilities
//! ([`capabilities::from_checks`]), shown in the checks interface.
//!
//! # How the node reaches a sandbox
//!
//! Every runtime ends in one `SandboxConn`: the node is the TLS server, the
//! sandbox proves its run's token, and HTTP/2 runs over that. Which side
//! opens the carrier underneath is the driver's, so it is behind
//! `Driver::connect`:
//!
//! - Podman: the node binds a socket in a directory mounted read-only into
//!   the container, and the sandbox dials it.
//! - Apple: `container` relays a socket only out of the VM, so the sandbox
//!   listens and the node connects in.
//! - A provider whose sandboxes dial the node's address over a network (a
//!   pod) holds one listener for all of them and
//!   hands each connection to the handle whose [`Bootstrap::run`] the token
//!   was issued for.

pub mod capabilities;
pub mod described;
pub mod memory;
pub mod placement;
pub mod probe;
pub mod requirements;
pub mod room;

use serde::{Deserialize, Serialize};

pub use capabilities::{Capabilities, CapabilityReport};
pub use placement::{place, place_on, Candidate, Placement, Room};
pub use requirements::Requirements;

use crate::boundary::BoundaryReport;

/// Which provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Podman,
    Apple,
    Kubernetes,
    Sprites,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Podman => "podman",
            Self::Apple => "apple",
            Self::Kubernetes => "kubernetes",
            Self::Sprites => "sprites",
        }
    }

    /// The provider named `name`, as `as_str` spells it.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "podman" => Some(Self::Podman),
            "apple" => Some(Self::Apple),
            "kubernetes" => Some(Self::Kubernetes),
            "sprites" => Some(Self::Sprites),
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
        Some(name) => crate::driver::registry::find(name)
            .map(|def| Some(def.described.kind))
            .ok_or_else(|| {
                use crate::driver::registry::{listed, names};
                serde::de::Error::custom(format!(
                    "execute_on: no runtime is called {name:?}; name one of {}, or leave it \
                     empty to let the node decide",
                    listed(&names(), "or")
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
    /// The provider's own image, named as its configuration names it.
    Provider { image: String },
}

impl ImageIdentity {
    pub fn kind(&self) -> capabilities::ImageIdentityKind {
        match self {
            Self::Exact { .. } => capabilities::ImageIdentityKind::Exact,
            Self::Derived { .. } => capabilities::ImageIdentityKind::Derived,
            Self::Provider { .. } => capabilities::ImageIdentityKind::Provider,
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
/// `Driver::connect`).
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
    /// This provider cannot do it at all (`snapshot_as` on one that cannot
    /// commit a sandbox).
    #[error("{provider} does not support {operation}")]
    Unsupported {
        provider: &'static str,
        operation: &'static str,
    },
    #[error("no such sandbox: {0}")]
    NotFound(String),
    /// Refused before anything of it started (for lack of capacity), as
    /// `RunnerError::Refused` classifies it.
    #[error("{message}")]
    Refused {
        reason: &'static str,
        message: String,
    },
    #[error("{0}")]
    Failed(String),
}

/// The capabilities a boundary backend's report shows, for a backend that
/// is a runtime (`Backend::describe`).
pub fn backend_report(
    runtime: Option<&described::Described>,
    cfg: &crate::config::Config,
    report: &BoundaryReport,
) -> Option<CapabilityReport> {
    runtime.map(|runtime| capabilities::from_checks(runtime, cfg, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bootstrap() -> Bootstrap {
        Bootstrap {
            run: "run-1".into(),
            cert_pin: "ab".repeat(32),
            token: "run-secret".into(),
        }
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
        let of = |kind| Some(described::of(kind));
        assert_eq!(
            backend_report(
                of(ProviderKind::Podman),
                &crate::config::Config::default(),
                &report
            )
            .unwrap()
            .provider,
            ProviderKind::Podman
        );
        assert_eq!(
            backend_report(
                of(ProviderKind::Kubernetes),
                &crate::config::Config::default(),
                &report
            )
            .unwrap()
            .provider,
            ProviderKind::Kubernetes
        );
        assert!(backend_report(None, &crate::config::Config::default(), &report).is_none());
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
