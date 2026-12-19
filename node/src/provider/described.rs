//! What a runtime says of itself: what it promises of every sandbox, the
//! keys that size its sandboxes and the figures `node.toml` gives them, and
//! the words the node uses for it. Shared code asks this rather than
//! deciding by the runtime's kind; each runtime's own module holds its
//! answer, as `driver::registry` lists it.

use super::capabilities::Capabilities;
use super::ProviderKind;
use crate::config::Config;

/// One runtime, as it describes itself whatever its configuration.
#[derive(Debug)]
pub struct Described {
    pub kind: ProviderKind,
    /// What it promises of every sandbox it makes. Its boundary checks
    /// decide whether each promise is established
    /// (`capabilities::from_checks`).
    pub capabilities: Capabilities,
    /// What a person calls it in the interface: "Apple container".
    pub title: &'static str,
    /// One line on what it is, beside its title.
    pub about: &'static str,
    /// What it is called after its node's name: "home's Kubernetes
    /// runtime".
    pub noun: &'static str,
    /// The `node.toml` keys that size a sandbox on it.
    pub keys: Keys,
    /// What fixes a failed `runtime` check here, where the general remedy
    /// would not do.
    pub runtime_remedy: Option<&'static str>,
    pub facts: Facts,
    figures: fn(&Config) -> Figures,
    /// What `node.toml` makes of `capabilities`, where its configuration
    /// decides some of them (`Self::capabilities_in`).
    configured: Option<fn(&Config, Capabilities) -> Capabilities>,
}

/// What the node does differently for a runtime's sandboxes, and where it
/// runs beside them, as facts shared code reads rather than the runtime's
/// kind.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// Its sandboxes have no network of their own, not even to the node:
    /// the tunnel they reach the allowlist proxy through ends at a socket
    /// the node serves (`Config::allow_proxy_socket`) rather than a port.
    pub no_network: bool,
    /// The node runs on a machine whose browser can reach its loopback, so
    /// a sign-in's callback there can be offered to a caller on it.
    pub local_browser: bool,
    /// The node runs as a pod its deployment keeps up: always on to renew
    /// the shared sign-ins it holds.
    pub always_on: bool,
    /// A session from before the node kept each session's harness state
    /// had it in the runtime's own volumes, which its reopening takes it
    /// out of.
    pub state_in_runtime_volumes: bool,
    /// Service units of its own that an older node installed beside the
    /// node's, which uninstalling the node takes too.
    pub units: &'static [&'static str],
    /// Its sandboxes are billed to the operator while they run: placement
    /// passes it over once the day's infrastructure spend reaches `[spend]
    /// infra_usd_per_day`, and each sandbox's life is metered
    /// (`metrics::meter`).
    pub billed: bool,
}

/// The words a runtime is named by.
#[derive(Debug, Clone, Copy)]
pub struct Words {
    pub title: &'static str,
    pub about: &'static str,
    pub noun: &'static str,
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
    /// The most sessions at once: the runtime's `max_sessions`. `None` for
    /// no limit of the node's own.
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
        words: Words,
        keys: Keys,
        runtime_remedy: Option<&'static str>,
        facts: Facts,
        figures: fn(&Config) -> Figures,
    ) -> Self {
        Self {
            kind,
            capabilities,
            title: words.title,
            about: words.about,
            noun: words.noun,
            keys,
            runtime_remedy,
            facts,
            figures,
            configured: None,
        }
    }

    /// As [`Self::new`], with what `configured` makes of its capabilities
    /// under a `node.toml`.
    pub(crate) const fn configured_by(
        mut self,
        configured: fn(&Config, Capabilities) -> Capabilities,
    ) -> Self {
        self.configured = Some(configured);
        self
    }

    /// What it promises of every sandbox it makes as `cfg` configures it:
    /// `capabilities`, as `cfg` changes them where that is its
    /// configuration's to say (Sprites' own image, a route through a hub's
    /// shared addresses).
    pub fn capabilities_in(&self, cfg: &Config) -> Capabilities {
        match self.configured {
            Some(configured) => configured(cfg, self.capabilities),
            None => self.capabilities,
        }
    }

    /// What `cfg` gives this runtime's sandboxes. `cfg` is read as given:
    /// a caller that wants the live keys passes `&cfg.live()`.
    pub fn figures(&self, cfg: &Config) -> Figures {
        (self.figures)(cfg)
    }
}

/// The runtime `kind` is, as its driver describes it.
pub fn of(kind: ProviderKind) -> &'static Described {
    crate::driver::registry::of(kind)
        .expect("every runtime is a driver")
        .described
}

/// The runtime `cfg` runs its sessions on (its `[runtime.<name>]` table;
/// the first it tries, on a node with several), for code that has a
/// configuration and no backend; `None` on a node that runs no sandboxes.
pub fn for_config(cfg: &Config) -> Option<&'static Described> {
    cfg.primary_runtime().map(|runtime| runtime.def.described)
}

/// Every runtime `cfg` declares, as its driver describes it, in the order
/// the file declares them.
pub fn all_for_config(cfg: &Config) -> Vec<&'static Described> {
    cfg.runtime
        .all()
        .iter()
        .map(|runtime| runtime.def.described)
        .collect()
}

/// What is true of the node's runtime, or, on a node that declares none, of
/// its machine: a pod's deployment keeps it up and has no browser, and any
/// other machine is the reverse.
pub fn facts(cfg: &Config) -> Facts {
    match for_config(cfg) {
        Some(described) => described.facts,
        None => {
            let pod = crate::config::Host::here().pod;
            Facts {
                no_network: false,
                local_browser: !pod,
                always_on: pod,
                state_in_runtime_volumes: false,
                units: &[],
                billed: false,
            }
        }
    }
}

/// What `cfg` gives the sandboxes of the runtime it declares.
pub fn figures(cfg: &Config) -> Option<Figures> {
    for_config(cfg).map(|described| described.figures(cfg))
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
            assert_eq!(for_config(&Config::on(kind.as_str())).unwrap().kind, kind);
        }
        assert!(for_config(&Config::default()).is_none());
        assert!(figures(&Config::default()).is_none());
    }
}
