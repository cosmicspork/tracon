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
    /// The key that sets it: `runtime.kubernetes.memory`, `repo.memory`
    /// for a repository's own figure, a runtime's `min_memory` that raised
    /// it, or `placement.require.memory` when a repository's requirement
    /// raised it.
    pub key: &'static str,
    /// The part of `bytes` that is the harness's (`[runtime]
    /// harness_memory`), for a session given its repository's figure plus
    /// the harness's; 0 otherwise.
    #[serde(skip_serializing_if = "is_zero")]
    pub harness: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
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

/// What `[runtime] harness_memory` gives a session's harness beside its
/// repository's figure: 1G when unset.
pub const HARNESS_MEMORY: u64 = 1 << 30;

/// A repository's own figure (`[[repo]] memory`), for the repository at
/// `path`. None where its entry states none, or it has no entry.
pub fn repo_figure(cfg: &Config, path: &std::path::Path) -> Option<u64> {
    cfg.repos()
        .iter()
        .find(|entry| entry.matches(path))
        .and_then(|entry| parse_size(&entry.memory).ok())
}

/// [`repo_figure`] for the repository a run's labels name by its directory
/// (`runner::RunLabels::repo`). None when no entry, or more than one, has
/// that name.
pub fn repo_figure_named(cfg: &Config, name: &str) -> Option<u64> {
    let repos = cfg.repos();
    let mut named = repos.iter().filter(|entry| {
        entry
            .path
            .file_name()
            .is_some_and(|file| file.to_string_lossy() == name)
    });
    let entry = named.next()?;
    if named.next().is_some() {
        return None;
    }
    parse_size(&entry.memory).ok()
}

/// What a sandbox on `runtime` is allowed now, given the repository's own
/// figure (`[[repo]] memory`, in bytes) and what it requires
/// (`require.memory`, in bytes), if anything. `check` asks for a check's or
/// a preparation's sandbox, which Kubernetes sizes apart.
///
/// On Apple and Podman a repository's figure stands in for the runtime's
/// `memory`, raised to its `min_memory` (load refuses one above
/// `max_memory`); a check gets the figure, a session the figure plus
/// `[runtime] harness_memory`. A repository with no figure gets the
/// runtime's `memory` for both, as before. `require.memory` raises either.
/// On Kubernetes a check's pod is held to the figure and a session's to the
/// figure plus the harness's, capped by the session pod's limit; on
/// DigitalOcean the droplet is at least that big. Without a figure both size
/// as before.
pub fn limit(
    cfg: &Config,
    runtime: ProviderKind,
    figure: Option<u64>,
    required: Option<u64>,
    check: bool,
) -> MemoryLimit {
    let live = cfg.live();
    let configured = |value: &str| parse_size(value).ok();
    let (bounds, harness) = match runtime {
        ProviderKind::Podman => (
            Some((
                configured(&live.runtime.podman.min_memory),
                configured(&live.runtime.podman.max_memory),
                "runtime.podman.min_memory",
                "runtime.podman.max_memory",
            )),
            &live.runtime.harness_memory,
        ),
        ProviderKind::Apple => (
            Some((
                configured(&live.runtime.apple.min_memory),
                configured(&live.runtime.apple.max_memory),
                "runtime.apple.min_memory",
                "runtime.apple.max_memory",
            )),
            &live.runtime.harness_memory,
        ),
        _ => (None, &live.runtime.harness_memory),
    };
    let harness = match harness.trim() {
        "" => HARNESS_MEMORY,
        set => configured(set).unwrap_or(HARNESS_MEMORY),
    };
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
    let mut sized = MemoryLimit {
        runtime,
        bytes: own,
        key: match (runtime, check) {
            (ProviderKind::Kubernetes, true) => "runtime.kubernetes.resources.command.memory_limit",
            _ => key(runtime),
        },
        harness: 0,
    };
    if let (Some((min, max, min_key, max_key)), Some(figure)) = (bounds, figure) {
        sized.bytes = Some(figure);
        sized.key = "repo.memory";
        if let Some(min) = min.filter(|min| figure < *min) {
            sized.bytes = Some(min);
            sized.key = min_key;
        }
        // Load refuses a figure above it; one that got past is held to it.
        if let Some(max) = max.filter(|max| figure > *max) {
            sized.bytes = Some(max);
            sized.key = max_key;
        }
        if !check {
            sized.bytes = sized.bytes.map(|bytes| bytes + harness);
            sized.harness = harness;
        }
    }
    // Kubernetes: a check's pod is held to the repository's figure; a
    // session's pod gets the figure and the harness's, capped by the session
    // pod's own limit (`resources.session`), which placement holds a
    // requirement to as well.
    if let (ProviderKind::Kubernetes, Some(figure)) = (runtime, figure) {
        match check {
            true => {
                sized.bytes = Some(figure);
                sized.key = "repo.memory";
            }
            false => {
                let wanted = figure + harness;
                if sized.bytes.is_none_or(|cap| wanted <= cap) {
                    sized.bytes = Some(wanted);
                    sized.key = "repo.memory";
                    sized.harness = harness;
                }
            }
        }
    }
    // DigitalOcean: a droplet at least as big as the figure (a session's
    // plus the harness's); `[digitalocean] memory` still raises it.
    if let (ProviderKind::DigitalOcean, Some(figure)) = (runtime, figure) {
        let wanted = match check {
            true => figure,
            false => figure + harness,
        };
        if sized.bytes.is_none_or(|own| wanted > own) {
            sized.bytes = Some(wanted);
            sized.key = "repo.memory";
            sized.harness = if check { 0 } else { harness };
        }
    }
    // A pod's limit is the pod spec's; a requirement above it is refused by
    // placement rather than met. The others make the sandbox at least as big.
    let raised = match runtime {
        ProviderKind::Kubernetes => None,
        _ => required.filter(|req| sized.bytes.is_none_or(|own| *req > own)),
    };
    match raised {
        Some(bytes) => MemoryLimit {
            runtime,
            bytes: Some(bytes),
            key: "placement.require.memory",
            harness: 0,
        },
        None => sized,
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
            harness: 0,
        };
        assert_eq!(
            out_of_memory(&limit, "home"),
            "killed: out of memory at 2 GB on home's Kubernetes runtime (`runtime.kubernetes.memory`)"
        );
        let open = MemoryLimit {
            runtime: ProviderKind::Podman,
            bytes: None,
            key: key(ProviderKind::Podman),
            harness: 0,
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
        let own = limit(&cfg, ProviderKind::Podman, None, None, false);
        assert_eq!(
            (own.bytes, own.key),
            (Some(2 << 30), "runtime.podman.memory")
        );
        let raised = limit(&cfg, ProviderKind::Podman, None, Some(6 << 30), false);
        assert_eq!(
            (raised.bytes, raised.key),
            (Some(6 << 30), "placement.require.memory")
        );
        let unset = limit(&cfg, ProviderKind::Apple, None, None, false);
        assert_eq!((unset.bytes, unset.key), (None, "runtime.apple.memory"));
        // A pod's limit is the pod spec's, whatever a repository asks.
        let pod = limit(&cfg, ProviderKind::Kubernetes, None, Some(64 << 30), false);
        assert_eq!(pod.key, "runtime.kubernetes.memory");
        assert_eq!(pod.bytes, Some(4 << 30));
        let check = limit(&cfg, ProviderKind::Kubernetes, None, None, true);
        assert_eq!(
            check.key,
            "runtime.kubernetes.resources.command.memory_limit"
        );
    }

    #[test]
    fn a_repositorys_figure_sizes_its_checks_and_with_the_harness_its_sessions() {
        const GI: u64 = 1 << 30;
        let mut cfg = Config::default();
        cfg.runtime.apple.memory = "6G".into();
        fn at(
            cfg: &Config,
            figure: Option<u64>,
            required: Option<u64>,
            check: bool,
        ) -> (Option<u64>, &'static str, u64) {
            let l = limit(cfg, ProviderKind::Apple, figure, required, check);
            (l.bytes.map(|b| b / GI), l.key, l.harness / GI)
        }
        // No figure: the runtime's, for both, as before.
        assert_eq!(
            at(&cfg, None, None, true),
            (Some(6), "runtime.apple.memory", 0)
        );
        assert_eq!(
            at(&cfg, None, None, false),
            (Some(6), "runtime.apple.memory", 0)
        );
        // A figure: the check gets it, the session it and 1G of harness.
        assert_eq!(
            at(&cfg, Some(2 * GI), None, true),
            (Some(2), "repo.memory", 0)
        );
        assert_eq!(
            at(&cfg, Some(2 * GI), None, false),
            (Some(3), "repo.memory", 1)
        );
        // A requirement above it raises it.
        assert_eq!(
            at(&cfg, Some(2 * GI), Some(4 * GI), false),
            (Some(4), "placement.require.memory", 0)
        );
        assert_eq!(
            at(&cfg, Some(2 * GI), Some(GI), true),
            (Some(2), "repo.memory", 0)
        );
        // Raised to the floor; held to the ceiling.
        cfg.runtime.apple.min_memory = "3G".into();
        cfg.runtime.apple.max_memory = "8G".into();
        cfg.runtime.harness_memory = "2G".into();
        assert_eq!(
            at(&cfg, Some(2 * GI), None, true),
            (Some(3), "runtime.apple.min_memory", 0)
        );
        assert_eq!(
            at(&cfg, Some(2 * GI), None, false),
            (Some(5), "runtime.apple.min_memory", 2)
        );
        assert_eq!(
            at(&cfg, Some(16 * GI), None, true),
            (Some(8), "runtime.apple.max_memory", 0)
        );
    }

    #[test]
    fn on_kubernetes_a_figure_sizes_the_check_pod_and_the_session_pod_within_its_spec() {
        const GI: u64 = 1 << 30;
        let cfg = Config::default();
        let at = |figure: Option<u64>, check: bool| {
            let l = limit(&cfg, ProviderKind::Kubernetes, figure, None, check);
            (l.bytes.map(|b| b / GI), l.key, l.harness / GI)
        };
        // No figure: the pod spec's, as before (a 4Gi session pod).
        assert_eq!(at(None, false), (Some(4), "runtime.kubernetes.memory", 0));
        // A check's pod is held to the figure, whatever the command pod's limit.
        assert_eq!(at(Some(2 * GI), true), (Some(2), "repo.memory", 0));
        assert_eq!(at(Some(8 * GI), true), (Some(8), "repo.memory", 0));
        // A session's pod: the figure and the harness's, within its own limit.
        assert_eq!(at(Some(2 * GI), false), (Some(3), "repo.memory", 1));
        assert_eq!(
            at(Some(8 * GI), false),
            (Some(4), "runtime.kubernetes.memory", 0)
        );
        // A requirement does not raise a pod past its spec.
        let pod = limit(
            &cfg,
            ProviderKind::Kubernetes,
            Some(2 * GI),
            Some(64 * GI),
            false,
        );
        assert_eq!((pod.bytes, pod.key), (Some(3 * GI), "repo.memory"));
    }

    #[test]
    fn on_digitalocean_the_droplet_is_at_least_the_figure() {
        const GI: u64 = 1 << 30;
        let mut cfg = Config::default();
        let at = |cfg: &Config, figure: Option<u64>, required: Option<u64>, check: bool| {
            let l = limit(cfg, ProviderKind::DigitalOcean, figure, required, check);
            (l.bytes.map(|b| b / GI), l.key, l.harness / GI)
        };
        assert_eq!(
            at(&cfg, None, None, false),
            (None, "digitalocean.memory", 0)
        );
        assert_eq!(
            at(&cfg, Some(2 * GI), None, false),
            (Some(3), "repo.memory", 1)
        );
        assert_eq!(
            at(&cfg, Some(2 * GI), None, true),
            (Some(2), "repo.memory", 0)
        );
        // `[digitalocean] memory` above it still sizes the droplet.
        cfg.digitalocean.memory = "8G".into();
        assert_eq!(
            at(&cfg, Some(2 * GI), None, false),
            (Some(8), "digitalocean.memory", 0)
        );
        // So does a requirement.
        cfg.digitalocean.memory = String::new();
        assert_eq!(
            at(&cfg, Some(2 * GI), Some(16 * GI), false),
            (Some(16), "placement.require.memory", 0)
        );
    }
}
