//! Where a starting session runs: one of the node's own runtimes, tried in
//! the order `[placement] order` gives (a channel's or a repository's own
//! order first), held to what the session's channel and repository require
//! of it (`[placement]`, `crate::provider::placement`).
//!
//! Placement is in play only where it can change something: the node runs
//! more than one runtime, the runtime has a `max_sessions` of its own, or the
//! session's channel or repository requires more of a provider than any
//! verified one gives. Otherwise a session starts where every session
//! started before, and nothing is recorded.
//!
//! What the decision means:
//! - **Place**: run there: the first runtime in the order that is verified,
//!   has room and meets what the session requires. The ones after it are its
//!   overflow.
//! - **Refuse**: nowhere can take it; the session ends with why. Where every
//!   runtime that could run it is full, it waits for the first of them
//!   ([`waits_for`]), not for whichever frees first.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::provider::described::{self, Described};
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

/// The node's own runtime as placement sees it: what it promises of every
/// sandbox as `cfg` configures it (`Described::capabilities_in`), healthy
/// while the node's checks pass, full at the runtime's `max_sessions`
/// (`Config::local_max_sessions`).
pub fn local_candidate(
    runtime: &Described,
    cfg: &crate::config::Config,
    health: Result<(), String>,
    running: u32,
    limit: Option<u32>,
) -> Candidate {
    Candidate {
        kind: runtime.kind,
        capabilities: runtime.capabilities_in(cfg),
        capacity: Capacity { running, limit },
        health,
        room: None,
        spend: Ok(()),
    }
}

/// The runtimes this node offers a session, as its hello advertises them
/// and a start's `execute_on` may name: its own (`runtimes`, those of its
/// backends that are sandbox runtimes), in the node's order, the first
/// marked `default` as what placement tries first for a session that names
/// none.
pub fn offered(
    cfg: &crate::config::Config,
    runtimes: &[&Described],
) -> Vec<crate::store::OfferedRuntime> {
    runtimes
        .iter()
        .enumerate()
        .map(|(at, runtime)| {
            let figures = runtime.figures(&cfg.live());
            crate::store::OfferedRuntime {
                runtime: runtime.kind.as_str().to_string(),
                tier: runtime.capabilities.tier.as_str().to_string(),
                default: at == 0,
                title: Some(runtime.title.to_string()),
                about: Some(runtime.about.to_string()),
                memory_bytes: crate::provider::memory::limit(cfg, runtime.kind, None, None, false)
                    .bytes,
                cpu: figures.cpu,
                disk_bytes: figures.disk_bytes,
                max_sessions: figures.max_sessions,
                ready: None,
                not_ready: None,
                limits: true,
            }
        })
        .collect()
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
    let keys = described::of(kind).keys;
    let place = crate::provider::memory::place(kind, node);
    let size = crate::provider::memory::size;
    if let (Some(need), Some(has)) = (needs.memory_bytes, offered.memory_bytes) {
        if has < need {
            return Some(format!(
                "the repository's entry needs {} (`needs_memory`); a session on {place} gets {} \
                 (`{}`)",
                size(need),
                size(has),
                keys.memory
            ));
        }
    }
    if let (Some(need), Some(has)) = (needs.cpu, offered.cpu) {
        if has + f64::EPSILON < need {
            return Some(format!(
                "the repository's entry needs {need} CPU (`needs_cpu`); a session on {place} gets \
                 {has} (`{}`)",
                keys.cpu
            ));
        }
    }
    None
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
    described::of(kind).capabilities.tier.as_str()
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

/// Whether the runtime `kind` is verified, as the node's last checks found:
/// on a node with several, by its own checks (the node's row records each
/// runtime's, `OfferedRuntime::ready`), so one that fails is passed over
/// while the others run; on a node with one, the node's verdict.
pub fn runtime_health(
    node: Option<&NodeRow>,
    kind: ProviderKind,
    several: bool,
) -> Result<(), String> {
    if !several {
        return node_health(node);
    }
    let recorded = node
        .and_then(|node| node.runtimes_json.as_deref())
        .and_then(|json| serde_json::from_str::<Vec<crate::store::OfferedRuntime>>(json).ok())
        .and_then(|runtimes| runtimes.into_iter().find(|r| r.runtime == kind.as_str()));
    match recorded {
        Some(runtime) if runtime.ready == Some(true) => Ok(()),
        Some(runtime) if runtime.ready == Some(false) => Err(runtime
            .not_ready
            .unwrap_or_else(|| "a boundary check failed".into())),
        _ => node_health(node),
    }
}

/// Which of `providers` (in the order they are tried) a session refused
/// for want of room waits for: the first that meets `requirements`, or the
/// one `chosen` when that one does. `None` where none meets them, or one
/// that does is not full (refused for its health, which room does not mend).
pub fn waits_for(
    providers: &[Candidate],
    requirements: &crate::provider::Requirements,
    chosen: Option<ProviderKind>,
) -> Option<usize> {
    let at = providers.iter().position(|c| {
        chosen.is_none_or(|chosen| c.kind == chosen)
            && requirements.check(&c.capabilities).is_ok()
            && c.spend.is_ok()
    })?;
    providers[at].is_full().then_some(at)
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
            let mut provider = json!({
                "provider": c.kind,
                "capacity": capacity,
                "healthy": c.health.is_ok(),
                "why": c.health.as_ref().err(),
            });
            if let Err(spent) = &c.spend {
                provider["over_budget"] = json!(spent);
            }
            provider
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
    /// Sessions in `start`: the runtime each is placed on, once it is.
    starting: HashMap<String, Option<String>>,
    /// Live sessions whose sandbox is put away (`session::put_away`): not
    /// counted against `max_sessions`, so that putting one away lets
    /// waiting work start. When, and the memory it keeps.
    put_away: HashMap<String, PutAwaySandbox>,
}

/// A live session's sandbox put away, as the full-node rule weighs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutAwaySandbox {
    pub session_id: String,
    pub since_ms: i64,
    /// What it still holds of its machine's memory while it is away, where
    /// that is known; `None` frees nothing anyone measures.
    pub memory_bytes: Option<u64>,
}

/// The full-node rule: the sandbox put away to release so that work the
/// node could not start, for want of `short_bytes` of memory, can. Oldest
/// put away first; only one away for at least `floor`, so a session is not
/// put away and released at once because something is waiting; and only
/// one whose release frees enough for the work to start. `None` when no
/// release would let it start.
pub fn to_release(
    put_away: &[PutAwaySandbox],
    now_ms: i64,
    floor: std::time::Duration,
    short_bytes: u64,
) -> Option<String> {
    let mut eligible: Vec<&PutAwaySandbox> = put_away
        .iter()
        .filter(|p| now_ms.saturating_sub(p.since_ms) >= floor.as_millis() as i64)
        .filter(|p| p.memory_bytes.is_some_and(|held| held >= short_bytes))
        .collect();
    eligible.sort_by_key(|p| (p.since_ms, p.session_id.clone()));
    eligible.first().map(|p| p.session_id.clone())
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
        self.held.lock().starting.insert(id.to_string(), None);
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
        self.placed(id, "");
    }

    /// `id` runs on the runtime `runtime`: it holds a slot there from now
    /// on.
    pub fn placed(&self, id: &str, runtime: &str) {
        if let Some(placed) = self.held.lock().starting.get_mut(id) {
            *placed = Some(runtime.to_string());
        }
    }

    /// Sessions on the node's own runtimes now, besides `id`: the `live`
    /// ones whose sandbox is not put away, and the ones placed still
    /// starting.
    pub fn running_locally(&self, live: &[String], id: &str) -> u32 {
        self.running_where(live, id, |_| true)
    }

    /// [`Self::running_locally`] on the runtime `runtime` alone: `live` are
    /// the live sessions there.
    pub fn running_on(&self, runtime: &str, live: &[String], id: &str) -> u32 {
        self.running_where(live, id, |placed| placed == runtime)
    }

    fn running_where(&self, live: &[String], id: &str, on: impl Fn(&str) -> bool) -> u32 {
        let held = self.held.lock();
        let starting = &held.starting;
        let mut here: HashSet<&String> = live
            .iter()
            .filter(|other| !held.put_away.contains_key(*other))
            .collect();
        here.extend(
            starting
                .iter()
                .filter(|(_, placed)| placed.as_deref().is_some_and(&on))
                .map(|(other, _)| other),
        );
        here.into_iter().filter(|other| *other != id).count() as u32
    }

    /// `id`'s sandbox is put away since `since_ms`, keeping `memory_bytes`
    /// of its machine's memory where that is known.
    pub fn put_away(&self, id: &str, since_ms: i64, memory_bytes: Option<u64>) {
        self.held.lock().put_away.insert(
            id.to_string(),
            PutAwaySandbox {
                session_id: id.to_string(),
                since_ms,
                memory_bytes,
            },
        );
    }

    /// `id`'s sandbox is back, or gone.
    pub fn brought_back(&self, id: &str) {
        self.held.lock().put_away.remove(id);
    }

    pub fn is_put_away(&self, id: &str) -> bool {
        self.held.lock().put_away.contains_key(id)
    }

    /// Every live session's sandbox put away now.
    pub fn put_away_now(&self) -> Vec<PutAwaySandbox> {
        self.held.lock().put_away.values().cloned().collect()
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
            title: None,
            about: None,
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
        // Named as its driver names itself, for an interface that does not
        // know it.
        assert_eq!(offered[0].title.as_deref(), Some("podman"));
        assert!(offered[0].about.is_some());
        assert!(offered_of(&cfg, "test").is_empty());
    }

    fn offered_of(cfg: &crate::config::Config, kind: &str) -> Vec<crate::store::OfferedRuntime> {
        let runtimes: Vec<&Described> = ProviderKind::parse(kind)
            .map(described::of)
            .into_iter()
            .collect();
        super::offered(cfg, &runtimes)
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
        let here = local_candidate(
            described::of(ProviderKind::Kubernetes),
            &crate::config::Config::default(),
            node("ready"),
            0,
            None,
        );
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
        let full = local_candidate(
            described::of(ProviderKind::Podman),
            &crate::config::Config::default(),
            node("ready"),
            2,
            Some(2),
        );
        let p = crate::provider::place(&[full], &any);
        assert!(matches!(p, Placement::Refuse { .. }), "{p:?}");
        let free = local_candidate(
            described::of(ProviderKind::Podman),
            &crate::config::Config::default(),
            node("ready"),
            1,
            Some(2),
        );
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
        let sick = local_candidate(
            described::of(ProviderKind::Podman),
            &crate::config::Config::default(),
            node("refused"),
            0,
            None,
        );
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
        let mac = local_candidate(
            described::of(ProviderKind::Apple),
            &crate::config::Config::default(),
            node("ready"),
            0,
            None,
        );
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
        let linux = local_candidate(
            described::of(ProviderKind::Podman),
            &crate::config::Config::default(),
            node("ready"),
            0,
            None,
        );
        let p = crate::provider::place(&[linux], &vm);
        assert!(matches!(p, Placement::Refuse { .. }), "{p:?}");
    }

    #[test]
    fn the_event_says_what_was_decided_and_why() {
        let resolved = placement("").resolve("personal", None);
        let providers = [local_candidate(
            described::of(ProviderKind::Podman),
            &crate::config::Config::default(),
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
        use crate::provider::room::Fit;
        use crate::provider::Room;
        let resolved = placement("").resolve("personal", None);
        let mut kube = local_candidate(
            described::of(ProviderKind::Kubernetes),
            &crate::config::Config::default(),
            node("ready"),
            4,
            None,
        );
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

    /// A live session whose sandbox is put away holds no slot of
    /// `max_sessions`; brought back, it holds one again.
    #[test]
    fn a_session_put_away_does_not_count_against_max_sessions() {
        let slots = Arc::new(Slots::default());
        let live = vec!["a".to_string(), "b".to_string()];
        assert_eq!(slots.running_locally(&live, "c"), 2);
        slots.put_away("a", 1_000, None);
        assert!(slots.is_put_away("a"));
        assert_eq!(slots.running_locally(&live, "c"), 1);
        slots.brought_back("a");
        assert_eq!(slots.running_locally(&live, "c"), 2);
    }

    /// The full-node rule: oldest put away first, only past the floor, and
    /// only one whose release lets the waiting work start.
    #[test]
    fn the_node_releases_the_oldest_put_away_sandbox_that_lets_work_start() {
        const GI: u64 = 1 << 30;
        let floor = std::time::Duration::from_secs(900);
        let now = 10_000_000;
        let away = |id: &str, ago_secs: i64, memory: Option<u64>| PutAwaySandbox {
            session_id: id.into(),
            since_ms: now - ago_secs * 1000,
            memory_bytes: memory,
        };
        let put = vec![
            away("recent", 60, Some(8 * GI)),
            away("small", 3000, Some(GI)),
            away("old", 2000, Some(4 * GI)),
            away("older", 2500, Some(4 * GI)),
            away("unknown", 3500, None),
        ];
        assert_eq!(
            to_release(&put, now, floor, 2 * GI).as_deref(),
            Some("older"),
            "the oldest that frees enough, past the floor"
        );
        assert_eq!(
            to_release(&put, now, floor, 6 * GI),
            None,
            "only the one under the floor would free enough"
        );
        assert_eq!(
            to_release(&put, now, std::time::Duration::ZERO, 6 * GI).as_deref(),
            Some("recent")
        );
        assert_eq!(to_release(&[], now, floor, 1), None);
    }

    fn candidate(
        kind: ProviderKind,
        running: u32,
        limit: Option<u32>,
        health: Result<(), String>,
    ) -> Candidate {
        local_candidate(
            described::of(kind),
            &crate::config::Config::default(),
            health,
            running,
            limit,
        )
    }

    /// Every runtime that could run it full: it waits for the first of them
    /// in the order, not whichever frees first; one that could never run it
    /// is passed over, and one only unhealthy is no wait for room.
    #[test]
    fn a_session_every_runtime_is_full_for_waits_for_the_first_that_could_run_it() {
        use crate::provider::capabilities::Tier;
        let any = Requirements::any();
        let full = |kind| candidate(kind, 3, Some(3), Ok(()));
        let both = [full(ProviderKind::Podman), full(ProviderKind::Kubernetes)];
        assert!(matches!(
            crate::provider::place(&both, &any),
            Placement::Refuse { .. }
        ));
        assert_eq!(waits_for(&both, &any, None), Some(0));
        let backwards = [full(ProviderKind::Kubernetes), full(ProviderKind::Podman)];
        assert_eq!(waits_for(&backwards, &any, None), Some(0));
        // A VM is required: only Apple's could run it.
        let mut vm = Requirements::any();
        vm.tier = Some(vec![Tier::Microvm]);
        let mixed = [full(ProviderKind::Podman), full(ProviderKind::Apple)];
        assert_eq!(waits_for(&mixed, &vm, None), Some(1));
        // Chosen: that one or nothing.
        assert_eq!(
            waits_for(&both, &any, Some(ProviderKind::Kubernetes)),
            Some(1)
        );
        // The first that could run it is unhealthy, not full.
        let sick = [
            candidate(ProviderKind::Podman, 0, Some(3), Err("down".into())),
            full(ProviderKind::Kubernetes),
        ];
        assert_eq!(waits_for(&sick, &any, None), None);
        assert_eq!(waits_for(&[], &any, None), None);
    }

    /// With several runtimes, each is as healthy as its own checks found,
    /// recorded on the node's row; with one, the node's verdict stands.
    #[test]
    fn each_runtime_is_as_healthy_as_its_own_checks() {
        let mut row: NodeRow = serde_json::from_value(json!({
            "id": "n1", "name": "n", "state": "ready", "failed_check": null,
            "failed_detail": null, "harness_id": "claude", "harness_pinned": "1",
            "harness_found": null, "models_json": null, "checked_at_ms": null,
            "transfer_version": null,
        }))
        .unwrap();
        let mut podman = offered("podman", true, 2, 1.0);
        podman.ready = Some(true);
        let mut kube = offered("kubernetes", false, 2, 1.0);
        kube.ready = Some(false);
        kube.not_ready = Some("runtime: the cluster does not answer".into());
        row.runtimes_json = Some(serde_json::to_string(&[podman, kube]).unwrap());
        assert_eq!(
            runtime_health(Some(&row), ProviderKind::Podman, true),
            Ok(())
        );
        assert_eq!(
            runtime_health(Some(&row), ProviderKind::Kubernetes, true),
            Err("runtime: the cluster does not answer".into())
        );
        // Not recorded: the node's own verdict.
        assert_eq!(
            runtime_health(Some(&row), ProviderKind::Apple, true),
            Ok(())
        );
        assert_eq!(
            runtime_health(Some(&row), ProviderKind::Kubernetes, false),
            Ok(())
        );
        assert_eq!(runtime_health(None, ProviderKind::Kubernetes, true), Ok(()));
    }

    /// The order the node tries its runtimes in is the walk's: the first
    /// that can take it does, and the next takes what it cannot.
    #[test]
    fn the_walk_follows_the_order_and_overflows_past_full_unhealthy_and_unsuitable() {
        use crate::provider::capabilities::Tier;
        let any = Requirements::any();
        let declared: Vec<String> = vec!["podman".into(), "kubernetes".into()];
        let walk = |order: &[String], states: &[(ProviderKind, Candidate)], req: &Requirements| {
            let list: Vec<Candidate> = order
                .iter()
                .filter_map(|name| states.iter().find(|(k, _)| k.as_str() == name))
                .map(|(_, c)| c.clone())
                .collect();
            match crate::provider::place(&list, req) {
                Placement::Place { provider } => Some(provider),
                Placement::Refuse { .. } => None,
            }
        };
        let free = |kind| (kind, candidate(kind, 0, Some(3), Ok(())));
        let states = [free(ProviderKind::Podman), free(ProviderKind::Kubernetes)];
        // Order unset: declared order.
        let unset = crate::provider::requirements::Placement::default();
        let order = unset.order_for("personal", None, &declared);
        assert_eq!(walk(&order, &states, &any), Some(ProviderKind::Podman));
        // Explicit.
        let explicit = placement("order = [\"kubernetes\", \"podman\"]\n");
        let order = explicit.order_for("personal", None, &declared);
        assert_eq!(walk(&order, &states, &any), Some(ProviderKind::Kubernetes));
        // A channel's own.
        let channel = placement("[channel.work]\norder = [\"kubernetes\", \"podman\"]\n");
        assert_eq!(
            walk(&channel.order_for("work", None, &declared), &states, &any),
            Some(ProviderKind::Kubernetes)
        );
        assert_eq!(
            walk(
                &channel.order_for("personal", None, &declared),
                &states,
                &any
            ),
            Some(ProviderKind::Podman)
        );
        // Overflow: full, unhealthy, or short of what is required.
        let order = unset.order_for("personal", None, &declared);
        for first in [
            candidate(ProviderKind::Podman, 3, Some(3), Ok(())),
            candidate(ProviderKind::Podman, 0, None, Err("down".into())),
        ] {
            let states = [
                (ProviderKind::Podman, first),
                free(ProviderKind::Kubernetes),
            ];
            assert_eq!(walk(&order, &states, &any), Some(ProviderKind::Kubernetes));
        }
        let mut container = Requirements::any();
        container.tier = Some(vec![Tier::Container]);
        let apple_first = [
            (
                ProviderKind::Apple,
                candidate(ProviderKind::Apple, 0, None, Ok(())),
            ),
            free(ProviderKind::Podman),
        ];
        let order: Vec<String> = vec!["apple".into(), "podman".into()];
        assert_eq!(
            walk(&order, &apple_first, &container),
            Some(ProviderKind::Podman)
        );
    }

    /// Each runtime counts only the sessions placed on it.
    #[test]
    fn a_runtime_counts_only_its_own_sessions() {
        let slots = Arc::new(Slots::default());
        let _a = slots.starting("a");
        let _b = slots.starting("b");
        slots.placed("a", "podman");
        slots.placed("b", "kubernetes");
        assert_eq!(slots.running_on("podman", &[], "c"), 1);
        assert_eq!(slots.running_on("kubernetes", &["k".to_string()], "c"), 2);
        assert_eq!(slots.running_locally(&[], "c"), 2);
    }

    #[test]
    fn a_node_offers_each_runtime_in_its_order_the_first_the_default() {
        let cfg = crate::config::Config::default();
        let runtimes = [
            described::of(ProviderKind::Kubernetes),
            described::of(ProviderKind::Podman),
        ];
        let offered = super::offered(&cfg, &runtimes);
        let names: Vec<(&str, bool)> = offered
            .iter()
            .map(|r| (r.runtime.as_str(), r.default))
            .collect();
        assert_eq!(names, [("kubernetes", true), ("podman", false)]);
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
