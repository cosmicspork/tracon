//! How much room there is for one more sandbox on a cluster
//! (`driver::kubernetes::room`), and how a sandbox on this node's own
//! machine is sized, for Apple's VMs and Podman's containers.
//!
//! This node's own machine is not measured. A Mac compresses and swaps
//! rather than putting a VM out, and the memory it reports available is a
//! floor, not the point at which a sandbox fails; a Linux host with room
//! never refuses. So Apple and Podman start a sandbox without a memory
//! check, and the machine is bounded by how many run at once:
//! `max_sessions` for sessions and `max_checks` for checks and their
//! preparations (`mcp::checking`). Each sandbox keeps its own memory
//! ceiling ([`HostRoom::sandbox_memory`]).

use std::sync::Arc;

use serde::Serialize;

use super::described::Described;
use crate::config::Config;

/// What a workload needs, against what the cluster's roomiest schedulable
/// node has free. CPU in millicores,
/// memory in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Fit {
    pub free_cpu: u64,
    pub free_memory: u64,
    pub needs_cpu: u64,
    pub needs_memory: u64,
    pub fits: bool,
    /// The pool has no node now: one is added when a pod asks, so it fits
    /// without anything free yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub awaits_node: bool,
}

/// Memory as an operator reads it: `630 Mi`, `1.5 Gi`.
pub fn memory_words(bytes: u64) -> String {
    const MI: f64 = 1024.0 * 1024.0;
    const GI: f64 = MI * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GI {
        let gi = format!("{:.1}", bytes / GI);
        format!("{} Gi", gi.strip_suffix(".0").unwrap_or(&gi))
    } else {
        format!("{} Mi", (bytes / MI).floor())
    }
}

/// CPU in cores: `2`, `0.75`.
pub fn cpu_words(millis: u64) -> String {
    let cores = format!("{:.2}", millis as f64 / 1000.0);
    cores
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.awaits_node {
            write!(
                f,
                "the sandbox pool has no node now, and the cluster's autoscaler adds one when a \
                 pod asks; a session and its checks need {} and {} CPU",
                memory_words(self.needs_memory),
                cpu_words(self.needs_cpu)
            )
        } else if self.fits {
            write!(
                f,
                "the cluster has {} and {} CPU free; a session and its checks need {} and {} CPU",
                memory_words(self.free_memory),
                cpu_words(self.free_cpu),
                memory_words(self.needs_memory),
                cpu_words(self.needs_cpu)
            )
        } else if self.free_memory < self.needs_memory {
            write!(
                f,
                "the cluster has {} free, a session and its checks need {}",
                memory_words(self.free_memory),
                memory_words(self.needs_memory)
            )
        } else {
            write!(
                f,
                "the cluster has {} CPU free, a session and its checks need {} CPU",
                cpu_words(self.free_cpu),
                cpu_words(self.needs_cpu)
            )
        }
    }
}

/// This node's machine, as Apple's and Podman's sandboxes are sized on it.
#[derive(Clone)]
pub struct HostRoom {
    runtime: &'static Described,
    cfg: Arc<Config>,
}

impl HostRoom {
    pub fn new(runtime: &'static Described, cfg: &Arc<Config>) -> Self {
        Self {
            runtime,
            cfg: cfg.clone(),
        }
    }

    /// What one more sandbox needs, for a repository with `figure` as its
    /// own (`[[repo]] memory`).
    fn needs(&self, session: bool, figure: Option<u64>) -> super::memory::MemoryLimit {
        super::memory::limit(&self.cfg, self.runtime.kind, figure, None, !session)
    }

    /// The memory a sandbox here is made with, for a repository with
    /// `figure` as its own: None to leave it to the runtime's `memory`, as
    /// for a repository that states none.
    pub fn sandbox_memory(&self, session: bool, figure: Option<u64>) -> Option<u64> {
        figure?;
        self.needs(session, figure).bytes
    }

    /// The figure of the repository a run's labels name, if it states one.
    pub fn figure_named(&self, repo: Option<&str>) -> Option<u64> {
        crate::provider::memory::repo_figure_named(&self.cfg, repo?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const GI: u64 = 1 << 30;

    #[test]
    fn a_clusters_fit_says_nothing_of_a_machine() {
        let cluster = serde_json::to_value(Fit::default()).unwrap();
        for gone in ["place", "reserve_memory", "recent_memory"] {
            assert!(cluster.get(gone).is_none(), "{cluster}");
        }
    }

    #[test]
    fn a_repositorys_figure_sizes_what_a_session_needs_here() {
        let mut cfg = Config::default();
        cfg.runtime.common_mut("apple").memory = "6G".into();
        let room = HostRoom::new(
            crate::provider::described::of(crate::provider::ProviderKind::Apple),
            &Arc::new(cfg),
        );
        assert_eq!(room.needs(true, None).bytes, Some(6 * GI));
        assert_eq!(room.needs(false, None).bytes, Some(6 * GI));
        assert_eq!(room.sandbox_memory(true, None), None);
        // mavride at 2G: a 3G session and a 2G check.
        let needs = room.needs(true, Some(2 * GI));
        assert_eq!((needs.bytes, needs.harness), (Some(3 * GI), GI));
        assert_eq!(room.needs(false, Some(2 * GI)).bytes, Some(2 * GI));
        assert_eq!(room.sandbox_memory(true, Some(2 * GI)), Some(3 * GI));
        assert_eq!(room.sandbox_memory(false, Some(2 * GI)), Some(2 * GI));
    }
}
