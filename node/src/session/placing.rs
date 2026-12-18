//! Where a starting session runs: the node's own runtime, held to what the
//! session's channel and repository require of it (`[placement]`,
//! `crate::provider::placement`).
//!
//! Placement is in play only where it can change something: the runtime has
//! a `max_sessions` of its own, or the session's channel or repository
//! requires more of a provider than any verified one gives. Otherwise a
//! session starts where every session started before, and nothing is
//! recorded.
//!
//! What the decision means:
//! - **Place**: run there.
//! - **Refuse**: nowhere can take it; the session ends with why.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::provider::requirements::Resolved;
use crate::provider::{Candidate, Capacity, Placement, ProviderKind};
use crate::store::NodeRow;

/// Whether placement decides anything for this session: the node's own
/// runtime has a `max_sessions` of its own, or the session's channel or
/// repository asks something of a provider. A memory floor alone does not:
/// it never refuses a provider. This node's own machine is not measured
/// (`provider::room`).
pub fn in_play(local_limit: Option<u32>, resolved: &Resolved) -> bool {
    local_limit.is_some() || resolved.requirements.constrains_capabilities()
}

/// The node's own runtime as placement sees it: what its verified boundary
/// gives (a VM of its own per sandbox on a Mac, a container elsewhere),
/// healthy while the node's checks pass, full at the runtime's `max_sessions` (`Config::local_max_sessions`).
pub fn local_candidate(
    kind: ProviderKind,
    health: Result<(), String>,
    running: u32,
    limit: Option<u32>,
) -> Candidate {
    use crate::provider::capabilities::{
        Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
    };
    let tier = kind.tier();
    let privilege = match tier {
        Tier::Microvm => Privilege::RootInVm,
        Tier::Container => Privilege::Unprivileged,
    };
    Candidate {
        kind,
        capabilities: Capabilities {
            tier,
            route: Route::NodeOnly,
            dns: Dns::None,
            privilege,
            runtime_socket: RuntimeSocket::Absent,
            image_identity: ImageIdentityKind::Exact,
        },
        capacity: Capacity { running, limit },
        health,
        room: None,
    }
}

/// The runtimes this node offers a session, as its hello advertises them
/// and a start's `execute_on` may name: its own (`backend_kind`, when that
/// is a sandbox provider), marked `default` as what placement picks for a
/// session that names none.
pub fn offered(
    cfg: &crate::config::Config,
    backend_kind: &str,
) -> Vec<crate::store::OfferedRuntime> {
    let Some(kind) = ProviderKind::of_backend(backend_kind) else {
        return Vec::new();
    };
    let sizing = sizing(cfg, kind);
    vec![crate::store::OfferedRuntime {
        runtime: kind.as_str().to_string(),
        tier: tier_name(kind).to_string(),
        default: true,
        memory_bytes: crate::provider::memory::limit(cfg, kind, None, None, false).bytes,
        cpu: sizing.cpu,
        disk_bytes: sizing.disk_bytes,
        max_sessions: sizing.max_sessions,
        ready: None,
        not_ready: None,
        limits: true,
    }]
}

/// What a session gets on `kind` besides its memory: its CPUs, disk and
/// how many run at once, as the node holds them.
pub struct Sizing {
    pub cpu: Option<f64>,
    pub disk_bytes: Option<u64>,
    pub max_sessions: Option<u32>,
}

pub fn sizing(cfg: &crate::config::Config, kind: ProviderKind) -> Sizing {
    let live = cfg.live();
    match kind {
        ProviderKind::Podman => Sizing {
            cpu: live.runtime.podman.cpu,
            disk_bytes: None,
            max_sessions: live.local_max_sessions(),
        },
        ProviderKind::Apple => Sizing {
            cpu: live.runtime.apple.cpu,
            disk_bytes: None,
            max_sessions: live.local_max_sessions(),
        },
        ProviderKind::Kubernetes => {
            let session = live.runtime.kubernetes.resources.session();
            let millis = crate::provider::kubernetes::room::millis(&session.cpu_request);
            Sizing {
                cpu: (millis > 0).then_some(millis as f64 / 1000.0),
                disk_bytes: session
                    .disk_limit
                    .as_deref()
                    .map(crate::provider::kubernetes::room::bytes)
                    .filter(|bytes| *bytes > 0),
                max_sessions: live.local_max_sessions(),
            }
        }
    }
}

/// What a repository's `[[repo]]` entry says its sessions need: memory in
/// bytes and CPUs. Nothing is assumed where it says nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Needs {
    pub memory_bytes: Option<u64>,
    pub cpu: Option<f64>,
}

impl Needs {
    pub fn any(&self) -> bool {
        self.memory_bytes.is_some() || self.cpu.is_some()
    }
}

/// The needs of the repository a start names (a path or a forge identity).
pub fn needs_of(cfg: &crate::config::Config, repo: &str) -> Needs {
    let repo = repo.trim();
    if repo.is_empty() {
        return Needs::default();
    }
    let path = crate::forge::session_repo(&crate::config::Config::state_dir(), repo)
        .unwrap_or_else(|_| std::path::PathBuf::from(repo));
    cfg.repos()
        .iter()
        .find(|entry| entry.matches(&path))
        .map(|entry| Needs {
            memory_bytes: crate::config::limits::parse_size(&entry.needs_memory).ok(),
            cpu: entry.needs_cpu,
        })
        .unwrap_or_default()
}

/// Why a session on `offered` would not get what `needs` asks, naming the
/// figure, the need and the key that sets the limit; `None` when it would,
/// or when the node said no figures (an older build).
pub fn short_of(
    offered: &crate::store::OfferedRuntime,
    needs: &Needs,
    node: &str,
) -> Option<String> {
    if !offered.limits {
        return None;
    }
    let kind = ProviderKind::parse(&offered.runtime)?;
    let place = crate::provider::memory::place(kind, node);
    let size = crate::provider::memory::size;
    if let (Some(need), Some(has)) = (needs.memory_bytes, offered.memory_bytes) {
        if has < need {
            return Some(format!(
                "the repository's entry needs {} (`needs_memory`); a session on {place} gets {} \
                 (`{}`)",
                size(need),
                size(has),
                crate::provider::memory::key(kind)
            ));
        }
    }
    if let (Some(need), Some(has)) = (needs.cpu, offered.cpu) {
        if has + f64::EPSILON < need {
            return Some(format!(
                "the repository's entry needs {need} CPU (`needs_cpu`); a session on {place} gets \
                 {has} (`{}`)",
                cpu_key(kind)
            ));
        }
    }
    None
}

/// The key that sets a session's CPUs on `kind`.
pub fn cpu_key(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Podman => "runtime.podman.cpu",
        ProviderKind::Apple => "runtime.apple.cpu",
        ProviderKind::Kubernetes => "runtime.kubernetes.cpu",
    }
}

/// Where a start with `needs` goes among `offered`: the runtime it chose,
/// held to its figures; else the default when it fits, else the first that
/// fits (`Ok(Some)`, a redirect); else refused with the default's reason.
/// `Ok(None)` leaves the choice as it was.
pub fn fit(
    chosen: Option<ProviderKind>,
    offered: &[crate::store::OfferedRuntime],
    needs: &Needs,
    node: &str,
) -> Result<Option<ProviderKind>, String> {
    if !needs.any() {
        return Ok(None);
    }
    if let Some(chosen) = chosen {
        return match offered.iter().find(|r| r.runtime == chosen.as_str()) {
            Some(r) => match short_of(r, needs, node) {
                Some(why) => Err(why),
                None => Ok(None),
            },
            None => Ok(None),
        };
    }
    let Some(default) = offered.iter().find(|r| r.default).or(offered.first()) else {
        return Ok(None);
    };
    let Some(why) = short_of(default, needs, node) else {
        return Ok(None);
    };
    match offered.iter().find(|r| short_of(r, needs, node).is_none()) {
        Some(other) => Ok(ProviderKind::parse(&other.runtime)),
        None => Err(why),
    }
}

/// A runtime's tier as the session row and the hello spell it.
pub fn tier_name(kind: ProviderKind) -> &'static str {
    match kind.tier() {
        crate::provider::capabilities::Tier::Container => "container",
        crate::provider::capabilities::Tier::Microvm => "microvm",
    }
}

/// Why `chosen` cannot be asked of a node offering `offered`, if it cannot.
pub fn unoffered(
    chosen: ProviderKind,
    offered: &[crate::store::OfferedRuntime],
    node: &str,
) -> Option<String> {
    if offered.iter().any(|r| r.runtime == chosen.as_str()) {
        return None;
    }
    let names: Vec<&str> = offered.iter().map(|r| r.runtime.as_str()).collect();
    Some(match names.is_empty() {
        true => format!("{node} offers no runtime to choose"),
        false => format!(
            "{node} does not offer {}; it offers {}",
            chosen.as_str(),
            names.join(", ")
        ),
    })
}

/// Whether the node's own boundary is verified, as its last checks found.
pub fn node_health(node: Option<&NodeRow>) -> Result<(), String> {
    match node {
        Some(node) if node.state != "ready" => Err(node
            .failed_detail
            .clone()
            .or_else(|| node.failed_check.clone())
            .unwrap_or_else(|| "a boundary check failed".into())),
        _ => Ok(()),
    }
}

/// What a `placement` event says: the decision, and what it was held to.
pub fn event(decision: &Placement, resolved: &Resolved, providers: &[Candidate]) -> Value {
    let mut payload = serde_json::to_value(decision).unwrap_or_else(|_| json!({}));
    payload["client"] = json!(resolved.client);
    payload["requirements"] = serde_json::to_value(&resolved.requirements).unwrap_or_default();
    payload["providers"] = providers
        .iter()
        .map(|c| {
            // A cluster's room beside its count: free and needed figures,
            // or why they were not read.
            let mut capacity = json!(c.capacity);
            if let (Some(room), Some(fields)) = (
                c.room.as_ref().and_then(|r| serde_json::to_value(r).ok()),
                capacity.as_object_mut(),
            ) {
                fields.extend(room.as_object().cloned().unwrap_or_default());
            }
            json!({
                "provider": c.kind,
                "capacity": capacity,
                "healthy": c.health.is_ok(),
                "why": c.health.as_ref().err(),
            })
        })
        .collect();
    payload
}

/// Why a review's checks may not run on the node's own runtime, `here`:
/// it does not give what their channel and repository require of a sandbox
/// provider, which holds for checks as it does for the session they are
/// for. `None` where it does, or nothing is required. Such checks wait in
/// the node's line; they do not run where a session would be refused.
pub fn checks_unsuitable(here: &Candidate, resolved: &Resolved) -> Option<String> {
    let why = resolved.requirements.check(&here.capabilities).err()?;
    Some(format!(
        "{} sandboxes on this node do not meet what the channel or repository requires \
         ({why})",
        here.kind.as_str()
    ))
}

/// What placement resolves a session to, from its channel and the
/// repository its work came from.
pub fn resolve(cfg: &crate::config::Config, channel: &str, origin: Option<&Path>) -> Resolved {
    cfg.live().placement.resolve(channel, origin)
}

/// What counts against the runtime's `max_sessions` (`Config::local_max_sessions`): the live sessions on the
/// node's own runtime, and the ones placed there and still starting. A start
/// takes minutes between its placement and its harness being up (the
/// workspace, an image pull), and a burst of starts that only counted live
/// sessions would each see the same free slots.
#[derive(Default)]
pub struct Slots {
    /// Held while one start decides where it runs and takes its slot, so two
    /// starts cannot both see the same one free.
    deciding: tokio::sync::Mutex<()>,
    held: parking_lot::Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// Sessions in `start`: `true` once placed on the node's own runtime.
    starting: HashMap<String, bool>,
}

/// A session in `start`, held until it returns: by then the session is live,
/// or it never will be and its slot is free again.
pub struct Starting {
    slots: Arc<Slots>,
    id: String,
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.slots.held.lock().starting.remove(&self.id);
    }
}

impl Slots {
    /// `id` is starting, until the guard is dropped.
    pub fn starting(self: &Arc<Self>, id: &str) -> Starting {
        self.held.lock().starting.insert(id.to_string(), false);
        Starting {
            slots: self.clone(),
            id: id.to_string(),
        }
    }

    /// Held from counting the sessions here to taking a slot.
    pub async fn deciding(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.deciding.lock().await
    }

    /// `id` runs on the node's own runtime: it holds a slot from now on.
    pub fn local(&self, id: &str) {
        if let Some(local) = self.held.lock().starting.get_mut(id) {
            *local = true;
        }
    }

    /// Sessions on the node's own runtime now, besides `id`: the `live`
    /// ones, and the ones placed here still starting.
    pub fn running_locally(&self, live: &[String], id: &str) -> u32 {
        let held = self.held.lock();
        let starting = &held.starting;
        let mut here: HashSet<&String> = live.iter().collect();
        here.extend(
            starting
                .iter()
                .filter(|(_, local)| **local)
                .map(|(other, _)| other),
        );
        here.into_iter().filter(|other| *other != id).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Requirements;

    fn node(state: &str) -> Result<(), String> {
        match state {
            "ready" => Ok(()),
            _ => Err("the gateway is not running".into()),
        }
    }

    fn offered(
        runtime: &str,
        default: bool,
        memory_gb: u64,
        cpu: f64,
    ) -> crate::store::OfferedRuntime {
        crate::store::OfferedRuntime {
            runtime: runtime.into(),
            tier: "container".into(),
            default,
            memory_bytes: Some(memory_gb << 30),
            cpu: Some(cpu),
            disk_bytes: None,
            max_sessions: None,
            ready: Some(true),
            not_ready: None,
            limits: true,
        }
    }

    #[test]
    fn a_runtime_short_of_the_need_is_refused_or_passed_over() {
        let needs = Needs {
            memory_bytes: Some(6 << 30),
            cpu: None,
        };
        let pod = offered("kubernetes", true, 2, 1.0);
        let why = short_of(&pod, &needs, "home").unwrap();
        assert_eq!(
            why,
            "the repository's entry needs 6 GB (`needs_memory`); a session on home's Kubernetes \
             runtime gets 2 GB (`runtime.kubernetes.memory`)"
        );
        let big = offered("podman", false, 8, 1.0);
        assert_eq!(short_of(&big, &needs, "home"), None);
        let both = [pod.clone(), big];
        assert_eq!(
            fit(None, &both, &needs, "home"),
            Ok(Some(ProviderKind::Podman))
        );
        assert_eq!(
            fit(Some(ProviderKind::Kubernetes), &both, &needs, "home"),
            Err(why.clone())
        );
        assert_eq!(
            fit(None, std::slice::from_ref(&pod), &needs, "home"),
            Err(why)
        );
        assert_eq!(fit(None, &both, &Needs::default(), "home"), Ok(None));
        let cpu = Needs {
            memory_bytes: None,
            cpu: Some(4.0),
        };
        assert!(short_of(&pod, &cpu, "home")
            .unwrap()
            .contains("(`runtime.kubernetes.cpu`)"));
        let older = crate::store::OfferedRuntime {
            limits: false,
            ..pod
        };
        assert_eq!(short_of(&older, &needs, "home"), None, "figures unknown");
    }

    #[test]
    fn a_node_offers_its_own_runtime_and_nothing_else() {
        let cfg = crate::config::Config::default();
        let offered = offered_of(&cfg, "podman");
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].runtime, "podman");
        assert!(offered[0].default);
        assert!(offered_of(&cfg, "test").is_empty());
    }

    fn offered_of(cfg: &crate::config::Config, kind: &str) -> Vec<crate::store::OfferedRuntime> {
        super::offered(cfg, kind)
    }

    fn placement(text: &str) -> crate::provider::requirements::Placement {
        toml::from_str(text).unwrap()
    }

    /// A Mac or a Podman host is not held to its free memory (#1581): with
    /// no `max_sessions` and nothing required, placement is out of play.
    #[test]
    fn only_a_count_or_a_requirement_puts_placement_in_play() {
        let resolved = placement("").resolve("personal", Some(Path::new("/src/blog")));
        assert!(!in_play(None, &resolved));
        assert!(in_play(Some(4), &resolved));
        let client = placement("[[repo]]\npath = \"/src/hounddogreading\"\nclient = true\n")
            .resolve("personal", Some(Path::new("/src/hounddogreading")));
        assert!(in_play(None, &client));
        // A memory floor alone changes nothing here.
        let floor = placement("[[repo]]\npath = \"/src/big\"\n[repo.require]\nmemory = \"4Gi\"\n")
            .resolve("personal", Some(Path::new("/src/big")));
        assert_eq!(floor.requirements.memory.as_deref(), Some("4Gi"));
        assert!(!in_play(None, &floor));
    }

    /// A channel that requires a microVM rules a Kubernetes node's own
    /// sandboxes out for its checks as for its sessions, however much room
    /// the node has; with nothing required they run there as ever.
    #[test]
    fn checks_do_not_run_on_a_runtime_their_channel_rules_out() {
        let here = local_candidate(ProviderKind::Kubernetes, node("ready"), 0, None);
        let microvm = placement("[channel.personal.require]\ntier = [\"microvm\"]\n")
            .resolve("personal", Some(Path::new("/src/blog")));
        let why = checks_unsuitable(&here, &microvm).expect("ruled out");
        assert!(
            why.starts_with("kubernetes sandboxes on this node do not meet"),
            "{why}"
        );
        assert!(why.contains("tier"), "{why}");

        let any = placement("").resolve("personal", Some(Path::new("/src/blog")));
        assert_eq!(checks_unsuitable(&here, &any), None);
        // Another channel's requirement is not this one's.
        let other = placement("[channel.work.require]\ntier = [\"microvm\"]\n")
            .resolve("personal", Some(Path::new("/src/blog")));
        assert_eq!(checks_unsuitable(&here, &other), None);
    }

    #[test]
    fn a_full_node_refuses_and_a_free_one_takes_it() {
        let any = Requirements::any();
        let full = local_candidate(ProviderKind::Podman, node("ready"), 2, Some(2));
        let p = crate::provider::place(&[full], &any);
        assert!(matches!(p, Placement::Refuse { .. }), "{p:?}");
        let free = local_candidate(ProviderKind::Podman, node("ready"), 1, Some(2));
        let p = crate::provider::place(&[free], &any);
        assert_eq!(
            p,
            Placement::Place {
                provider: ProviderKind::Podman
            }
        );
    }

    #[test]
    fn an_unverified_node_is_refused_with_why() {
        let sick = local_candidate(ProviderKind::Podman, node("refused"), 0, None);
        let p = crate::provider::place(&[sick], &Requirements::any());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(reason.contains("the gateway is not running"), "{reason}");
    }

    /// A Mac's own sandboxes are VMs: work that requires one stays on the
    /// node, where a container node would have nowhere to put it.
    #[test]
    fn a_mac_takes_work_that_requires_a_vm() {
        let mut vm = Requirements::any();
        vm.tier = Some(vec![crate::provider::capabilities::Tier::Microvm]);
        let mac = local_candidate(ProviderKind::Apple, node("ready"), 0, None);
        assert_eq!(
            mac.capabilities.tier,
            crate::provider::capabilities::Tier::Microvm
        );
        let p = crate::provider::place(&[mac], &vm);
        assert_eq!(
            p,
            Placement::Place {
                provider: ProviderKind::Apple
            }
        );
        let linux = local_candidate(ProviderKind::Podman, node("ready"), 0, None);
        let p = crate::provider::place(&[linux], &vm);
        assert!(matches!(p, Placement::Refuse { .. }), "{p:?}");
    }

    #[test]
    fn the_event_says_what_was_decided_and_why() {
        let resolved = placement("").resolve("personal", None);
        let providers = [local_candidate(
            ProviderKind::Podman,
            node("ready"),
            1,
            Some(4),
        )];
        let decision = Placement::Place {
            provider: ProviderKind::Podman,
        };
        let e = event(&decision, &resolved, &providers);
        assert_eq!(e["decision"], "place");
        assert_eq!(e["provider"], "podman");
        assert_eq!(e["providers"][0]["healthy"], true);
        assert_eq!(e["providers"][0]["capacity"]["running"], 1);
    }

    /// A Kubernetes runtime's capacity carries its cluster's room: the free
    /// and needed figures, or why they were not read.
    #[test]
    fn the_event_carries_the_clusters_room() {
        use crate::provider::kubernetes::room::Fit;
        use crate::provider::Room;
        let resolved = placement("").resolve("personal", None);
        let mut kube = local_candidate(ProviderKind::Kubernetes, node("ready"), 4, None);
        kube.room = Some(Room::Read(Fit {
            free_cpu: 763,
            free_memory: 660_602_880,
            needs_cpu: 1250,
            needs_memory: 1_610_612_736,
            fits: false,
            ..Fit::default()
        }));
        let decision = Placement::Refuse {
            reason: "kubernetes is full".into(),
        };
        let e = event(&decision, &resolved, std::slice::from_ref(&kube));
        assert_eq!(
            e["providers"][0]["capacity"],
            json!({
                "running": 4,
                "limit": null,
                "free_cpu": 763,
                "free_memory": 660_602_880u64,
                "needs_cpu": 1250,
                "needs_memory": 1_610_612_736u64,
                "fits": false,
            })
        );
        kube.room = Some(Room::Unread {
            unread: "the node may not read node general-1".into(),
        });
        let e = event(&decision, &resolved, &[kube]);
        assert_eq!(
            e["providers"][0]["capacity"]["unread"],
            "the node may not read node general-1"
        );
        assert!(e["providers"][0]["capacity"].get("fits").is_none());
    }

    #[test]
    fn a_session_placed_here_holds_its_slot_until_its_start_returns() {
        let slots = Arc::new(Slots::default());
        let live: Vec<String> = Vec::new();
        let a = slots.starting("a");
        let b = slots.starting("b");
        // Not placed yet: holds nothing.
        assert_eq!(slots.running_locally(&live, "c"), 0);
        slots.local("a");
        assert_eq!(slots.running_locally(&live, "c"), 1);
        assert_eq!(slots.running_locally(&live, "a"), 0);
        // Live now and still in `start`: counted once.
        let live = vec!["a".to_string()];
        assert_eq!(slots.running_locally(&live, "c"), 1);
        drop(a);
        drop(b);
        assert_eq!(slots.running_locally(&live, "c"), 1);
        // Ended: nothing left.
        assert_eq!(slots.running_locally(&[], "c"), 0);
    }

    #[test]
    fn a_start_that_fails_frees_its_slot() {
        let slots = Arc::new(Slots::default());
        let failed = slots.starting("a");
        slots.local("a");
        assert_eq!(slots.running_locally(&[], "b"), 1);
        drop(failed);
        assert_eq!(slots.running_locally(&[], "b"), 0);
    }
}
