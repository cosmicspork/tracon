//! What a runtime says of itself: what it promises of every sandbox, the
//! keys that size its sandboxes and the figures `node.toml` gives them, and
//! the words the node uses for it. Shared code asks this rather than
//! deciding by the runtime's kind; each runtime's own module holds its
//! answer (a driver's, as `driver::registry` lists it; `apple::DESCRIBED`,
//! `kubernetes::DESCRIBED`).

use super::capabilities::Capabilities;
use super::ProviderKind;
use crate::config::{Config, RuntimeKind};

/// One runtime, as it describes itself whatever its configuration.
#[derive(Debug)]
pub struct Described {
    pub kind: ProviderKind,
    /// What it promises of every sandbox it makes. Its boundary checks
    /// decide whether each promise is established
    /// (`capabilities::from_checks`).
    pub capabilities: Capabilities,
    /// What it is called after its node's name: "home's Kubernetes
    /// runtime".
    pub noun: &'static str,
    /// The `node.toml` keys that size a sandbox on it.
    pub keys: Keys,
    /// What fixes a failed `runtime` check here, where the general remedy
    /// would not do.
    pub runtime_remedy: Option<&'static str>,
    figures: fn(&Config) -> Figures,
}

/// The `node.toml` keys that size a sandbox on a runtime, as a message
/// names them.
#[derive(Debug, Clone, Copy)]
pub struct Keys {
    /// A session's memory.
    pub memory: &'static str,
    /// A check's or a preparation's memory.
    pub check_memory: &'static str,
    /// A session's CPUs.
    pub cpu: &'static str,
}

/// What `node.toml` gives a runtime's sandboxes.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    /// The most sessions at once: the runtime's `max_sessions`, else
    /// `[placement] local_limit`. `None` for no limit of the node's own.
    pub max_sessions: Option<u32>,
    /// The most check and preparation sandboxes at once on the node's own
    /// machine; `None` where the runtime says itself when it has no room
    /// (a cluster).
    pub max_checks: Option<u32>,
    /// A session's sandbox memory; `None` for no limit of the node's own.
    pub memory: Option<u64>,
    /// A check's or a preparation's sandbox memory.
    pub check_memory: Option<u64>,
    /// How a repository's own figure (`[[repo]] memory`) and its
    /// `require.memory` size a sandbox here.
    pub fitting: Fitting,
    pub cpu: Option<f64>,
    pub disk_bytes: Option<u64>,
    /// What a check's sandbox asks of its machine, for an agent told the
    /// machine had no room for its checks; `None` where nothing more is
    /// said.
    pub check_sizing: Option<String>,
}

/// How a runtime sizes a sandbox for a repository's own figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fitting {
    /// The sandbox is made to the figure, held between a floor and a
    /// ceiling (each with the key that sets it), and made at least as big
    /// as a requirement asks.
    Made {
        min: Option<(u64, &'static str)>,
        max: Option<(u64, &'static str)>,
    },
    /// The sandbox's limit is a spec's (a pod's): a check is held to the
    /// figure, a session to the figure and the harness's within its own
    /// limit, and a requirement above it is refused by placement rather
    /// than met.
    Capped,
}

impl Described {
    pub(crate) const fn new(
        kind: ProviderKind,
        capabilities: Capabilities,
        noun: &'static str,
        keys: Keys,
        runtime_remedy: Option<&'static str>,
        figures: fn(&Config) -> Figures,
    ) -> Self {
        Self {
            kind,
            capabilities,
            noun,
            keys,
            runtime_remedy,
            figures,
        }
    }

    /// What `cfg` gives this runtime's sandboxes. `cfg` is read as given:
    /// a caller that wants the live keys passes `&cfg.live()`.
    pub fn figures(&self, cfg: &Config) -> Figures {
        (self.figures)(cfg)
    }
}

/// The runtime `kind` is.
pub fn of(kind: ProviderKind) -> &'static Described {
    if let Some(def) = crate::driver::registry::of(kind) {
        return def.described;
    }
    match kind {
        ProviderKind::Apple => &super::apple::DESCRIBED,
        _ => &super::kubernetes::DESCRIBED,
    }
}

/// The runtime `cfg` runs its sessions on (`[runtime] kind`), for code that
/// has a configuration and no backend.
pub fn for_config(cfg: &Config) -> &'static Described {
    if let Some(def) = crate::driver::registry::find(cfg.runtime.kind.as_str()) {
        return def.described;
    }
    match cfg.runtime.kind {
        RuntimeKind::Apple => &super::apple::DESCRIBED,
        _ => &super::kubernetes::DESCRIBED,
    }
}

/// What `cfg` gives the sandboxes of the runtime it names.
pub fn figures(cfg: &Config) -> Figures {
    for_config(cfg).figures(cfg)
}

/// A size key's value in bytes: `None` where it is unset, or not a size
/// (which load refuses).
pub(crate) fn size(value: &str) -> Option<u64> {
    crate::config::limits::parse_size(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_describes_itself() {
        for kind in [
            ProviderKind::Podman,
            ProviderKind::Apple,
            ProviderKind::Kubernetes,
        ] {
            assert_eq!(of(kind).kind, kind);
        }
        let mut cfg = Config::default();
        for (runtime, kind) in [
            (RuntimeKind::Podman, ProviderKind::Podman),
            (RuntimeKind::Apple, ProviderKind::Apple),
            (RuntimeKind::Kubernetes, ProviderKind::Kubernetes),
        ] {
            cfg.runtime.kind = runtime;
            assert_eq!(for_config(&cfg).kind, kind);
        }
    }
}
