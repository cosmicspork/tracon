//! What a sandbox was allowed in memory, and how an out-of-memory end is said
//! (#1291): the figure, the runtime and node it ran on, and the key that sets
//! it, in one wording for a session's harness and for a check run.
//!
//! The figure is the one the node gives that runtime's sandboxes now
//! (`[runtime.podman] memory`, `[runtime.apple] memory`, the Kubernetes
//! session pod's memory limit, `[digitalocean] memory`), raised to a
//! repository's `[placement] require.memory` where that runtime makes its
//! sandbox at least that big. A kill the runtime did not report as one for
//! memory is not called one: its cause is said to be unknown.

use serde::Serialize;

use super::ProviderKind;
use crate::config::limits::parse_size;
use crate::config::Config;

/// The memory a runtime's sandbox is held to, and what sets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryLimit {
    pub runtime: ProviderKind,
    /// None: the runtime gives the sandbox no limit of the node's own.
    pub bytes: Option<u64>,
    /// The key that sets it: `runtime.kubernetes.memory`, or
    /// `placement.require.memory` when a repository's requirement raised it.
    pub key: &'static str,
}

/// The key that sizes a sandbox's memory on `runtime`.
pub fn key(runtime: ProviderKind) -> &'static str {
    match runtime {
        ProviderKind::Podman => "runtime.podman.memory",
        ProviderKind::Apple => "runtime.apple.memory",
        ProviderKind::Kubernetes => "runtime.kubernetes.memory",
        ProviderKind::DigitalOcean => "digitalocean.memory",
    }
}

/// What a sandbox on `runtime` is allowed now, given what the repository
/// requires (`require.memory`, in bytes), if anything. `check` asks for a
/// check's or a preparation's sandbox, which Kubernetes sizes apart.
pub fn limit(
    cfg: &Config,
    runtime: ProviderKind,
    required: Option<u64>,
    check: bool,
) -> MemoryLimit {
    let live = cfg.live();
    let configured = |value: &str| parse_size(value).ok();
    let own = match runtime {
        ProviderKind::Podman => configured(&live.runtime.podman.memory),
        ProviderKind::Apple => configured(&live.runtime.apple.memory),
        // `limits::apply` writes `memory` into the session pod's limit; both
        // kinds of pod have a default of their own.
        ProviderKind::Kubernetes => {
            let resources = &live.runtime.kubernetes.resources;
            let sizing = match check {
                true => resources.command(),
                false => resources.session(),
            };
            configured(&sizing.memory_limit)
        }
        ProviderKind::DigitalOcean => configured(&live.digitalocean.memory),
    };
    drop(live);
    // A pod's limit is the pod spec's; a requirement above it is refused by
    // placement rather than met. The others make the sandbox at least as big.
    let raised = match runtime {
        ProviderKind::Kubernetes => None,
        _ => required.filter(|req| own.is_none_or(|own| *req > own)),
    };
    match raised {
        Some(bytes) => MemoryLimit {
            runtime,
            bytes: Some(bytes),
            key: "placement.require.memory",
        },
        None => MemoryLimit {
            runtime,
            bytes: own,
            key: match (runtime, check) {
                (ProviderKind::Kubernetes, true) => {
                    "runtime.kubernetes.resources.command.memory_limit"
                }
                _ => key(runtime),
            },
        },
    }
}

/// A size as a person reads it: `2 GB`, `1.5 GB`, `512 MB`.
pub fn size(bytes: u64) -> String {
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    if bytes >= GB {
        let tenths = (bytes * 10 + GB / 2) / GB;
        if tenths.is_multiple_of(10) {
            format!("{} GB", tenths / 10)
        } else {
            format!("{}.{} GB", tenths / 10, tenths % 10)
        }
    } else {
        format!("{} MB", (bytes + MB / 2) / MB)
    }
}

/// Where it ran: "home's Kubernetes runtime", "home's DigitalOcean sandbox".
pub fn place(runtime: ProviderKind, node: &str) -> String {
    match runtime {
        ProviderKind::Podman => format!("{node}'s Podman runtime"),
        ProviderKind::Apple => format!("{node}'s Apple container runtime"),
        ProviderKind::Kubernetes => format!("{node}'s Kubernetes runtime"),
        ProviderKind::DigitalOcean => format!("{node}'s DigitalOcean sandbox"),
    }
}

/// An out-of-memory end the runtime reported: "killed: out of memory at
/// 2 GB on home's Kubernetes runtime (`runtime.kubernetes.memory`)".
pub fn out_of_memory(limit: &MemoryLimit, node: &str) -> String {
    let place = place(limit.runtime, node);
    match limit.bytes {
        Some(bytes) => format!(
            "killed: out of memory at {} on {place} (`{}`)",
            size(bytes),
            limit.key
        ),
        None => format!(
            "killed: out of memory on {place}, which holds a sandbox to no limit of the node's \
             own (`{}` sets one)",
            limit.key
        ),
    }
}

/// A kill the runtime did not report as one for memory: it is not guessed at.
pub const CAUSE_UNKNOWN: &str =
    "the runtime did not report it as out of memory, so the cause is unknown";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_a_person_says_them() {
        assert_eq!(size(2 << 30), "2 GB");
        assert_eq!(size(3 << 29), "1.5 GB");
        assert_eq!(size(512 << 20), "512 MB");
    }

    #[test]
    fn the_message_names_the_figure_the_place_and_the_key() {
        let limit = MemoryLimit {
            runtime: ProviderKind::Kubernetes,
            bytes: Some(2 << 30),
            key: key(ProviderKind::Kubernetes),
        };
        assert_eq!(
            out_of_memory(&limit, "home"),
            "killed: out of memory at 2 GB on home's Kubernetes runtime (`runtime.kubernetes.memory`)"
        );
        let open = MemoryLimit {
            runtime: ProviderKind::Podman,
            bytes: None,
            key: key(ProviderKind::Podman),
        };
        assert_eq!(
            out_of_memory(&open, "laptop"),
            "killed: out of memory on laptop's Podman runtime, which holds a sandbox to no limit \
             of the node's own (`runtime.podman.memory` sets one)"
        );
    }

    #[test]
    fn the_figure_is_the_runtimes_unless_a_requirement_raises_it() {
        let mut cfg = Config::default();
        cfg.runtime.podman.memory = "2G".into();
        let own = limit(&cfg, ProviderKind::Podman, None, false);
        assert_eq!(
            (own.bytes, own.key),
            (Some(2 << 30), "runtime.podman.memory")
        );
        let raised = limit(&cfg, ProviderKind::Podman, Some(6 << 30), false);
        assert_eq!(
            (raised.bytes, raised.key),
            (Some(6 << 30), "placement.require.memory")
        );
        let unset = limit(&cfg, ProviderKind::Apple, None, false);
        assert_eq!((unset.bytes, unset.key), (None, "runtime.apple.memory"));
        // A pod's limit is the pod spec's, whatever a repository asks.
        let pod = limit(&cfg, ProviderKind::Kubernetes, Some(64 << 30), false);
        assert_eq!(pod.key, "runtime.kubernetes.memory");
        assert_eq!(pod.bytes, Some(4 << 30));
        let check = limit(&cfg, ProviderKind::Kubernetes, None, true);
        assert_eq!(
            check.key,
            "runtime.kubernetes.resources.command.memory_limit"
        );
    }
}
