//! Where a session runs: one pure decision over the providers this node has
//! enabled, what each reports, and what the session is held to.
//!
//! Providers are tried in the order given: the first that meets the
//! requirements, is verified and has room takes the session. When none
//! does, the session is refused with why.

use serde::Serialize;

use super::capabilities::Capabilities;
use super::requirements::Requirements;
use super::room::Fit;
use super::{Capacity, ProviderKind};

/// One enabled provider, as placement sees it.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub kind: ProviderKind,
    pub capabilities: Capabilities,
    pub capacity: Capacity,
    /// `Err` with the reason when its isolation is not verified (a boundary
    /// check failed): it is not run on, whatever it reports.
    pub health: Result<(), String>,
    /// What a cluster has room for, beside `capacity`'s count: a Kubernetes
    /// runtime is full when a session and one check would not fit, or when
    /// the scheduler has just refused this session's pod. `None` where the
    /// runtime has no such measure.
    pub room: Option<Room>,
    /// `Err` with the reason when it bills the operator for its sandboxes
    /// (`Facts::billed`) and the day's infrastructure spend has reached
    /// `[spend] infra_usd_per_day`: it is passed over, and the order goes
    /// on to the next.
    pub spend: Result<(), String>,
}

/// A cluster's room for one more session, as placement holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Room {
    /// Read from the API (`driver::kubernetes::room`).
    Read(Fit),
    /// Not read: the session count alone decides, as before.
    Unread { unread: String },
    /// The scheduler kept this session's pod unschedulable past its grace:
    /// full, whatever was read, in the scheduler's words.
    Unschedulable { fits: bool, unschedulable: String },
    /// Short of room by the node's own account: a review's checks were put
    /// out or refused for want of it, or others' wait for it.
    Short { fits: bool, short: String },
}

impl Room {
    pub fn unschedulable(said: impl Into<String>) -> Self {
        Room::Unschedulable {
            fits: false,
            unschedulable: said.into(),
        }
    }

    /// Short of room, as `said` says.
    pub fn short(said: impl Into<String>) -> Self {
        Room::Short {
            fits: false,
            short: said.into(),
        }
    }

    pub fn is_full(&self) -> bool {
        match self {
            Room::Read(fit) => !fit.fits,
            Room::Unread { .. } => false,
            Room::Unschedulable { .. } | Room::Short { .. } => true,
        }
    }
}

impl std::fmt::Display for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Room::Read(fit) => fit.fmt(f),
            Room::Unread { unread } => write!(f, "its room was not read: {unread}"),
            Room::Unschedulable { unschedulable, .. } => write!(f, "its pod {unschedulable}"),
            Room::Short { short, .. } => write!(f, "{short}"),
        }
    }
}

impl Candidate {
    /// Full by its count (`capacity`) or by its cluster's room.
    pub fn is_full(&self) -> bool {
        self.capacity.is_full() || self.room.as_ref().is_some_and(Room::is_full)
    }

    /// Why it is full, in the placement's words.
    fn full(&self) -> String {
        match &self.room {
            Some(room) if room.is_full() => format!("{} is full ({room})", self.kind.as_str()),
            _ => format!("{} is full ({})", self.kind.as_str(), self.capacity),
        }
    }
}

/// The decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Placement {
    /// Run there.
    Place { provider: ProviderKind },
    /// Run nowhere.
    Refuse { reason: String },
}

/// Why a local provider cannot take the session, in the order they are
/// asked: one that could never take it is not called full or unhealthy.
enum Local<'a> {
    Free(&'a Candidate),
    Full(&'a Candidate),
    Unhealthy(&'a Candidate, &'a str),
    OverBudget(&'a Candidate, &'a str),
    Unsuitable(&'a Candidate, String),
}

fn local<'a>(c: &'a Candidate, requirements: &Requirements) -> Local<'a> {
    if let Err(why) = requirements.check(&c.capabilities) {
        return Local::Unsuitable(c, why);
    }
    if let Err(why) = &c.health {
        return Local::Unhealthy(c, why);
    }
    if let Err(why) = &c.spend {
        return Local::OverBudget(c, why);
    }
    if c.is_full() {
        return Local::Full(c);
    }
    Local::Free(c)
}

/// Decide where a session runs.
///
/// `providers` are the ones this node has enabled, in the order they are
/// preferred; `requirements` are what the session's channel and repository
/// resolved to (`requirements::Placement::resolve`).
pub fn place(providers: &[Candidate], requirements: &Requirements) -> Placement {
    let locals: Vec<Local> = providers.iter().map(|c| local(c, requirements)).collect();

    if let Some(c) = locals.iter().find_map(|l| match l {
        Local::Free(c) => Some(*c),
        _ => None,
    }) {
        return Placement::Place { provider: c.kind };
    }

    let full: Vec<String> = locals
        .iter()
        .filter_map(|l| match l {
            Local::Full(c) => Some(c.full()),
            _ => None,
        })
        .collect();
    if !full.is_empty() {
        return Placement::Refuse {
            reason: full.join("; "),
        };
    }

    let over_budget: Vec<String> = locals
        .iter()
        .filter_map(|l| match l {
            Local::OverBudget(c, why) => Some(format!("{} is billed and {why}", c.kind.as_str())),
            _ => None,
        })
        .collect();
    if !over_budget.is_empty() {
        return Placement::Refuse {
            reason: over_budget.join("; "),
        };
    }
    let unhealthy: Vec<String> = locals
        .iter()
        .filter_map(|l| match l {
            Local::Unhealthy(c, why) => Some(format!(
                "{}'s boundary is not verified: {why}",
                c.kind.as_str()
            )),
            _ => None,
        })
        .collect();
    let unsuitable: Vec<String> = locals
        .iter()
        .filter_map(|l| match l {
            Local::Unsuitable(c, why) => Some(format!("{}: {why}", c.kind.as_str())),
            _ => None,
        })
        .collect();
    let reason = if !unhealthy.is_empty() {
        unhealthy.join("; ")
    } else if !unsuitable.is_empty() {
        format!(
            "no local provider meets the requirements ({})",
            unsuitable.join("; ")
        )
    } else {
        "no local provider is enabled".to_string()
    };
    Placement::Refuse { reason }
}

/// Decide whether the runtime the operator `chosen` for a session can take
/// it: run there, or refuse with why. Never another runtime: the operator
/// already chose. `chosen` must be one of `providers`.
pub fn place_on(
    providers: &[Candidate],
    requirements: &Requirements,
    chosen: ProviderKind,
) -> Placement {
    let refuse = |why: String| Placement::Refuse {
        reason: format!("{} was chosen and cannot take it: {why}", chosen.as_str()),
    };
    let Some(c) = providers.iter().find(|c| c.kind == chosen) else {
        return refuse("it is not a runtime this node offers".into());
    };
    match local(c, requirements) {
        Local::Free(c) => Placement::Place { provider: c.kind },
        Local::Full(c) => refuse(c.full()),
        Local::Unhealthy(_, why) => refuse(format!("its boundary is not verified: {why}")),
        Local::OverBudget(_, why) => refuse(format!("it is billed and {why}")),
        Local::Unsuitable(_, why) => refuse(format!("it does not meet the requirements: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::capabilities::{
        Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
    };
    use super::*;

    fn container() -> Capabilities {
        Capabilities {
            tier: Tier::Container,
            route: Route::NodeOnly,
            dns: Dns::None,
            privilege: Privilege::Unprivileged,
            runtime_socket: RuntimeSocket::Absent,
            image_identity: ImageIdentityKind::Exact,
        }
    }

    fn free(kind: ProviderKind) -> Candidate {
        Candidate {
            kind,
            capabilities: container(),
            capacity: Capacity {
                running: 1,
                limit: Some(4),
            },
            health: Ok(()),
            room: None,
            spend: Ok(()),
        }
    }

    fn full(kind: ProviderKind) -> Candidate {
        Candidate {
            capacity: Capacity {
                running: 4,
                limit: Some(4),
            },
            ..free(kind)
        }
    }

    fn unhealthy(kind: ProviderKind) -> Candidate {
        Candidate {
            health: Err("network_isolated failed".into()),
            ..free(kind)
        }
    }

    /// A provider whose route is unverified: it satisfies personal work and
    /// nothing that asks for `node-only`.
    fn unsuitable(kind: ProviderKind) -> Candidate {
        let mut c = free(kind);
        c.capabilities.route = Route::Unverified;
        c
    }

    fn node_only() -> Requirements {
        Requirements {
            route: Some(vec![Route::NodeOnly]),
            ..Requirements::default()
        }
    }

    use ProviderKind::{Kubernetes, Podman};

    fn placed(p: &Placement) -> Option<ProviderKind> {
        match p {
            Placement::Place { provider } => Some(*provider),
            _ => None,
        }
    }

    fn refused(p: &Placement) -> bool {
        matches!(p, Placement::Refuse { .. })
    }

    #[test]
    fn a_free_local_provider_takes_the_session() {
        let p = place(&[free(Podman)], &Requirements::any());
        assert_eq!(placed(&p), Some(Podman));
    }

    #[test]
    fn at_capacity_is_refused_and_says_why() {
        let p = place(&[full(Podman)], &Requirements::any());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(reason, "podman is full (4 of 4)");
    }

    #[test]
    fn an_unhealthy_local_boundary_is_refused_and_says_why() {
        let p = place(&[unhealthy(Podman)], &Requirements::any());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(
            reason.contains("podman's boundary is not verified"),
            "{reason}"
        );
        assert!(reason.contains("network_isolated failed"), "{reason}");
    }

    #[test]
    fn work_held_to_the_node_runs_on_a_provider_that_meets_it() {
        let held = Requirements {
            dns: Some(vec![Dns::None, Dns::Node]),
            ..node_only()
        };
        assert_eq!(placed(&place(&[free(Podman)], &held)), Some(Podman));
        let open = Candidate {
            capabilities: Capabilities {
                dns: Dns::ProviderOpen,
                ..container()
            },
            ..free(Podman)
        };
        let p = place(&[open], &held);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(reason.contains("dns is provider-open"), "{reason}");
    }

    #[test]
    fn a_local_provider_that_meets_no_requirement_is_never_placed() {
        let p = place(&[unsuitable(Podman)], &node_only());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(
            reason.contains("no local provider meets the requirements"),
            "{reason}"
        );
        assert!(reason.contains("route is unverified"), "{reason}");
    }

    #[test]
    fn with_no_provider_it_is_refused() {
        let p = place(&[], &Requirements::any());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(reason, "no local provider is enabled");
    }

    #[test]
    fn locals_are_tried_in_order_and_past_one_that_cannot_take_it() {
        let any = Requirements::any();
        let p = place(&[free(Podman), free(Kubernetes)], &any);
        assert_eq!(placed(&p), Some(Podman));
        for first in [full(Podman), unhealthy(Podman)] {
            let p = place(&[first, free(Kubernetes)], &any);
            assert_eq!(placed(&p), Some(Kubernetes));
        }
        let p = place(&[unsuitable(Podman), free(Kubernetes)], &node_only());
        assert_eq!(placed(&p), Some(Kubernetes));
    }

    /// One full and another unhealthy: refused as full, since the one that
    /// would take it is only busy.
    #[test]
    fn full_beside_unhealthy_says_full() {
        let p = place(&[unhealthy(Podman), full(Kubernetes)], &Requirements::any());
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(reason, "kubernetes is full (4 of 4)");
    }

    #[test]
    fn an_unlimited_capacity_is_never_full() {
        let mut c = free(Podman);
        c.capacity = Capacity {
            running: 10_000,
            limit: None,
        };
        assert_eq!(placed(&place(&[c], &Requirements::any())), Some(Podman));
        assert!(Capacity {
            running: 0,
            limit: Some(0)
        }
        .is_full());
    }

    #[test]
    fn every_state_follows_the_rules() {
        for (c, expected) in [
            (free(Podman), "local"),
            (full(Podman), "refuse"),
            (unhealthy(Podman), "refuse"),
            (unsuitable(Podman), "refuse"),
        ] {
            let p = place(std::slice::from_ref(&c), &node_only());
            let got = match &p {
                Placement::Place { provider: Podman } => "local",
                Placement::Refuse { reason } => {
                    assert!(!reason.is_empty(), "{p:?}");
                    "refuse"
                }
                _ => "other",
            };
            assert_eq!(got, expected, "{c:?}: {p:?}");
        }
    }

    #[test]
    fn the_decision_serializes_with_its_reason() {
        let p = Placement::Refuse {
            reason: "podman's boundary is not verified".into(),
        };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({
                "decision": "refuse",
                "reason": "podman's boundary is not verified",
            })
        );
    }

    const GI: u64 = 1024 * 1024 * 1024;

    /// A Kubernetes runtime with no `local_limit` and `free` bytes free on
    /// its machine, against a session and its checks' 3 GiB.
    fn cluster(room: u64) -> Candidate {
        Candidate {
            capacity: Capacity {
                running: 4,
                limit: None,
            },
            room: Some(Room::Read(Fit {
                free_cpu: 2000,
                free_memory: room,
                needs_cpu: 750,
                needs_memory: 3 * GI,
                fits: room >= 3 * GI,
                ..Fit::default()
            })),
            ..free(Kubernetes)
        }
    }

    /// A billed runtime past the day's spend is passed over: the order
    /// goes on to the next, and with nowhere else the session is refused
    /// with the spend's reason; chosen, it refuses in the same words.
    #[test]
    fn a_billed_runtime_past_the_days_spend_is_passed_over() {
        use ProviderKind::Sprites;
        let any = Requirements::any();
        let spent = "today's infrastructure spend $5.10 reached [spend] infra_usd_per_day $5.00";
        let over = Candidate {
            spend: Err(spent.into()),
            ..free(Sprites)
        };
        assert_eq!(
            placed(&place(&[over.clone(), free(Podman)], &any)),
            Some(Podman)
        );
        // Podman full first, Sprites over budget: the full one is what it
        // waits for, and says so.
        let p = place(&[full(Podman), over.clone()], &any);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(reason, "podman is full (4 of 4)");
        let p = place(std::slice::from_ref(&over), &any);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(reason, format!("sprites is billed and {spent}"));
        let p = place_on(&[free(Podman), over], &any, Sprites);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert_eq!(
            reason,
            format!("sprites was chosen and cannot take it: it is billed and {spent}")
        );
        // Under the limit it is a runtime like another: overflow reaches it.
        assert_eq!(
            placed(&place(&[full(Podman), free(Sprites)], &any)),
            Some(Sprites)
        );
        assert_eq!(
            placed(&place_on(&[free(Podman), free(Sprites)], &any, Sprites)),
            Some(Sprites)
        );
    }

    /// A cluster without room for a session and one check is full with no
    /// `local_limit`, and says why.
    #[test]
    fn a_cluster_without_room_is_full() {
        let any = Requirements::any();
        let full = cluster(630 * 1024 * 1024);
        assert!(full.is_full());
        let p = place(&[full], &any);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(
            reason.contains(
                "kubernetes is full (the cluster has 630 Mi free, a session and its checks need 3 Gi)"
            ),
            "{reason}"
        );
        // A session that fits stays, whatever the count.
        assert_eq!(placed(&place(&[cluster(4 * GI)], &any)), Some(Kubernetes));
        // `local_limit` still caps it, whichever comes first.
        let mut capped = cluster(4 * GI);
        capped.capacity.limit = Some(4);
        assert!(refused(&place(&[capped], &any)));
    }

    /// Room that was not read leaves the count alone to decide, as before;
    /// a pod the scheduler refused makes it full, in the scheduler's words.
    #[test]
    fn unread_room_counts_sessions_and_an_unschedulable_pod_is_full() {
        let any = Requirements::any();
        let unread = Candidate {
            room: Some(Room::Unread {
                unread: "the node may not read node general-1".into(),
            }),
            ..cluster(0)
        };
        assert!(!unread.is_full());
        assert_eq!(placed(&place(&[unread], &any)), Some(Kubernetes));

        let refused = Candidate {
            room: Some(Room::unschedulable(
                "could not be scheduled: 0/1 nodes are available: 1 Insufficient memory.",
            )),
            ..cluster(4 * GI)
        };
        let p = place(&[refused], &any);
        let Placement::Refuse { reason } = p else {
            panic!("{p:?}")
        };
        assert!(reason.contains("1 Insufficient memory"), "{reason}");
    }

    #[test]
    fn a_chosen_runtime_takes_the_session_or_refuses_it_never_another() {
        let reqs = Requirements::default();
        let both = [free(Podman), free(Kubernetes)];
        assert_eq!(
            place_on(&both, &reqs, Kubernetes),
            Placement::Place {
                provider: Kubernetes
            }
        );
        assert_eq!(
            place_on(&both, &reqs, Podman),
            Placement::Place { provider: Podman }
        );
        // Full here: refused, not moved to another.
        let local_full = [full(Podman), free(Kubernetes)];
        let Placement::Refuse { reason } = place_on(&local_full, &reqs, Podman) else {
            panic!("a full chosen runtime must refuse");
        };
        assert!(reason.starts_with("podman was chosen"), "{reason}");
        let Placement::Refuse { reason } =
            place_on(&[unhealthy(Podman), free(Kubernetes)], &reqs, Podman)
        else {
            panic!("an unverified chosen runtime must refuse");
        };
        assert!(reason.contains("not verified"), "{reason}");
        assert!(refused(&place_on(&[free(Podman)], &reqs, Kubernetes)));
        assert!(refused(&place_on(
            &[unsuitable(Podman)],
            &node_only(),
            Podman
        )));
    }
}
