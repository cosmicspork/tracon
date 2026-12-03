//! The continuation view: one piece of work, whatever shape it took.
//!
//! A work item's attempts are the sessions that held it; a plain session's
//! are its lineage — what it continued and what continued it. Either way the
//! operator coming back to the work needs the same things in one place: what
//! it was for, what was decided, what was tried and how each try ended, what
//! is in the way, what to do next, where the work lives, and what it showed.
//! Everything here is read from recorded state. The next action is derived
//! from those records by fixed rules, never written by a model, so it cannot
//! claim more than the records say.

use serde::Serialize;
use tracon_sync::work::{Blocker, Readiness, WorkItem};

use crate::session::state::{event_kind as ek, EndReason, SessionState};
use crate::store::{continuation::Decided, SessionRow, Store, StoreError};

type Result<T> = std::result::Result<T, StoreError>;

/// What the view is of.
#[derive(Debug, Clone)]
pub enum Subject {
    Item(String),
    Session(String),
}

#[derive(Debug, Serialize)]
pub struct Continuation {
    /// `item` or `session`; `id` is the item's, or the lineage's first session.
    pub kind: &'static str,
    pub id: String,
    pub channel: String,
    pub intent: Intent,
    pub attempts: Vec<Attempt>,
    pub blockers: Vec<String>,
    pub next: NextAction,
    pub workspace: Option<Workspace>,
    pub decisions: Decisions,
    pub evidence: Evidence,
    /// The request the work was published as, as following it last saw it.
    pub follow: Option<Followed>,
    /// What the operator may do from here.
    pub actions: Actions,
}

#[derive(Debug, Serialize)]
pub struct Intent {
    pub title: String,
    pub body: String,
    /// `item` (its title and body) or `prompt` (the first thing the operator
    /// asked the first session), or `none` when neither was recorded.
    pub source: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Attempt {
    pub id: String,
    pub phase: String,
    pub model: String,
    pub harness: String,
    pub state: String,
    pub end_reason: Option<String>,
    pub last_error: Option<String>,
    pub tokens_used: i64,
    pub created_ms: i64,
    /// Lineage: the attempt this one carries on, and the one it was made from.
    pub continued_from: Option<String>,
    pub parent_session: Option<String>,
    pub archived: bool,
}

#[derive(Debug, Serialize)]
pub struct Workspace {
    /// The retained workspace the latest attempt worked in.
    pub id: String,
    pub branch: String,
    pub session_id: String,
}

#[derive(Debug, Serialize)]
pub struct Decisions {
    /// The item's plan document, when one was written.
    pub plan: Option<String>,
    pub answered: Vec<Decided>,
}

#[derive(Debug, Serialize)]
pub struct Evidence {
    pub reviews: Vec<ReviewSummary>,
    pub shown: Vec<ShownSummary>,
}

#[derive(Debug, Serialize)]
pub struct ReviewSummary {
    pub id: String,
    pub session_id: Option<String>,
    pub title: String,
    pub state: String,
    pub verdict_reason: Option<String>,
    pub publish_result: Option<String>,
    /// The published request as the forge last showed it: `open`, `merged`
    /// or `closed`. None until the node has looked at it once.
    pub forge_state: Option<String>,
    pub head_sha: String,
    pub created_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct ShownSummary {
    pub id: String,
    pub session_id: Option<String>,
    pub title: String,
    pub head_sha: String,
    pub stale: bool,
    pub created_ms: i64,
    /// A proposal for the operator to choose from, not an account of work done.
    pub proposal: bool,
}

/// The request the work's change was published as, from the snapshots
/// `follow` recorded on its sessions. While it is open the next action is
/// what it needs. Its merge closes the task, unless the task waits for the
/// operator's acceptance; then accepting it is what is left.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Followed {
    pub url: String,
    /// What the forge calls it: `PR #149`, or `MR !12` on GitLab.
    pub label: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    /// The checks that failed on the last look, by name.
    pub failed: Vec<String>,
    /// Comments and reviews that arrived since the latest attempt started.
    pub new_comments: u64,
    /// Changes were requested since the latest attempt started.
    pub changes_requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NextAction {
    /// `done`, `start`, `watch`, `answer`, `resume`, `unblock`, `execute`,
    /// `continue`, `change_approach`, `merge`, `accept` or `close`.
    pub kind: &'static str,
    pub text: String,
    /// The attempt the action is about, when it is about one.
    pub session_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Actions {
    /// The ended or suspended attempt a continuation or a change of
    /// approach carries on from; `None` while an attempt is live or nothing
    /// has run.
    pub continue_from: Option<String>,
    pub abandon: bool,
    /// The task is open and the operator may close it (`close_task`).
    pub close: bool,
    /// The candidate an acceptance would judge (`accept_task`): offered for a
    /// task set to need acceptance, once its change is published, until that
    /// candidate is accepted. A new candidate offers acceptance again.
    pub accept: Option<String>,
}

/// What the next action is derived from: the subject's own state and the
/// latest attempt's.
#[derive(Debug, Clone, Default)]
pub struct Situation<'a> {
    pub item_closed: bool,
    pub item_blockers: Vec<String>,
    pub item_planned: bool,
    pub is_item: bool,
    pub latest: Option<Latest<'a>>,
    /// Whether the latest attempt has already been continued.
    pub continued: bool,
    pub open_permissions: i64,
    pub open_questions: i64,
    pub abandoned: bool,
    /// The request the work was published as, when one is followed.
    pub follow: Option<Followed>,
    /// The task waits for the operator to accept its published change.
    pub awaiting_acceptance: bool,
}

/// The latest attempt, as far as the next action reads it.
#[derive(Debug, Clone, Copy)]
pub struct Latest<'a> {
    pub id: &'a str,
    pub state: &'a str,
    pub end_reason: Option<&'a str>,
    pub phase: &'a str,
    pub last_error: Option<&'a str>,
}

impl<'a> From<&'a SessionRow> for Latest<'a> {
    fn from(r: &'a SessionRow) -> Self {
        Self {
            id: &r.id,
            state: &r.state,
            end_reason: r.end_reason.as_deref(),
            phase: &r.phase,
            last_error: r.last_error.as_deref(),
        }
    }
}

/// Whether an ended attempt left a plan to execute: a plan session that
/// finished its phase, on an item whose plan document is there. Carrying such
/// an attempt on executes the plan rather than planning again.
fn plan_written(phase: &str, end_reason: Option<&str>, item_planned: bool) -> bool {
    phase == "plan" && end_reason == Some(EndReason::PhaseDone.as_str()) && item_planned
}

/// The item's plan document, when its slug is recorded and the document is
/// there: what the node requires before it starts an execute session.
fn written_plan(store: &Store, item: &WorkItem) -> Result<Option<String>> {
    let Some(slug) = item.phase_plan_slug.as_deref() else {
        return Ok(None);
    };
    Ok(store
        .doc_get(&item.channel, slug)?
        .map(|_| slug.to_string()))
}

/// What a followed request needs next. "Continue" carries the attempt on;
/// starting it is the operator's call, never the request's, except on a
/// channel that has the node follow up a failed check on the revision it
/// published (`crate::follow::follow_up`), which brings the session back
/// itself and records a `ci_follow_up`.
fn follow_next(f: &Followed, latest: Latest<'_>, awaiting_acceptance: bool) -> NextAction {
    let (kind, text) = match f.state.as_str() {
        "merged" if awaiting_acceptance => (
            "accept",
            format!("{} merged · accept it to close the task", f.label),
        ),
        "merged" => ("close", format!("{} merged · close the task", f.label)),
        "closed" => (
            "continue",
            format!(
                "{} was closed without merging · continue, or close the task",
                f.label
            ),
        ),
        _ if !f.failed.is_empty() => (
            "continue",
            format!(
                "CI failed on {} · continue",
                f.failed
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
        _ if f.changes_requested => (
            "continue",
            format!("Changes requested on {} · continue", f.label),
        ),
        _ if f.new_comments > 0 => (
            "continue",
            format!(
                "{} new comment{} · continue",
                f.new_comments,
                if f.new_comments == 1 { "" } else { "s" }
            ),
        ),
        _ => ("merge", format!("{} is open · merge it", f.label)),
    };
    NextAction {
        kind,
        text,
        session_id: Some(latest.id.to_string()),
    }
}

/// The one thing to do next, by fixed rules over recorded state.
pub fn next_action(s: &Situation<'_>) -> NextAction {
    let at = |kind, text: String, row: Option<Latest<'_>>| NextAction {
        kind,
        text,
        session_id: row.map(|r| r.id.to_string()),
    };
    if s.item_closed {
        return at(
            "done",
            "The task is closed; nothing is left to do.".into(),
            None,
        );
    }
    if s.abandoned {
        return at("done", "Abandoned; nothing is left to do.".into(), None);
    }
    let Some(latest) = s.latest else {
        if !s.item_blockers.is_empty() {
            return at(
                "unblock",
                format!("Waits on {}.", s.item_blockers.join(", ")),
                None,
            );
        }
        // Execute is offered for an item only once its plan is written, so an
        // unplanned item is pointed at planning even where the channel would
        // let it execute without one.
        return at(
            "start",
            match (s.is_item, s.item_planned) {
                (true, false) => "Nothing has run yet: plan it.".into(),
                (true, true) => "Its plan is written and nothing has run yet: execute it.".into(),
                (false, _) => "Nothing has run yet: start a session on it.".into(),
            },
            None,
        );
    };
    let state = SessionState::from_stored(latest.state);
    let who = crate::names::session(latest.id);
    if !state.is_terminal() {
        if s.open_permissions + s.open_questions > 0 {
            let n = s.open_permissions + s.open_questions;
            return at(
                "answer",
                format!(
                    "{who} is waiting on you: {n} request{} to answer.",
                    if n == 1 { "" } else { "s" }
                ),
                Some(latest),
            );
        }
        // A suspended attempt waits on its request, and so does a live one
        // whose request is no longer open: the request says what is next.
        if let Some(f) = &s.follow {
            if state == SessionState::Suspended || f.state != "open" {
                return follow_next(f, latest, s.awaiting_acceptance);
            }
        }
        if state == SessionState::Paused {
            return at(
                "resume",
                match latest.last_error {
                    Some(why) => format!("{who} is paused: {why} Resume it or stop it."),
                    None => format!("{who} is paused. Resume it or stop it."),
                },
                Some(latest),
            );
        }
        return at("watch", format!("{who} is working on it."), Some(latest));
    }
    if s.continued {
        // Only reachable for a lineage whose newest row is not its tip, which
        // ordering prevents; said plainly rather than guessed at.
        return at(
            "watch",
            format!("{who} has already been carried on."),
            Some(latest),
        );
    }
    if !s.item_blockers.is_empty() {
        return at(
            "unblock",
            format!("Waits on {}.", s.item_blockers.join(", ")),
            Some(latest),
        );
    }
    // A session that failed says so while its request is still open; once
    // the request merged or closed, that is what matters.
    let failed = latest.end_reason.is_some_and(|r| {
        ![
            EndReason::PhaseDone,
            EndReason::ItemClose,
            EndReason::Continued,
            EndReason::Moved,
        ]
        .iter()
        .any(|ok| r == ok.as_str())
    });
    if let Some(f) = s
        .follow
        .as_ref()
        .filter(|f| latest.phase != "plan" && (!failed || f.state != "open"))
    {
        return follow_next(f, latest, s.awaiting_acceptance);
    }
    let reason = latest.end_reason.unwrap_or_default();
    let is = |r: EndReason| reason == r.as_str();
    if plan_written(latest.phase, latest.end_reason, s.item_planned) {
        return at(
            "execute",
            "The plan is written: execute it.".into(),
            Some(latest),
        );
    }
    if is(EndReason::PhaseDone) && latest.phase == "plan" {
        return at(
            "continue",
            format!("{who} ended without a written plan; continue planning from its workspace."),
            Some(latest),
        );
    }
    if is(EndReason::Moved) {
        return at(
            "watch",
            format!("{who} moved to another node, which carries the work on."),
            Some(latest),
        );
    }
    if is(EndReason::NodeRestart)
        || is(EndReason::Detached)
        || is(EndReason::KilledUser)
        || is(EndReason::HarnessDied)
    {
        let died = match latest.last_error {
            Some(e) if !e.is_empty() => format!("lost its harness ({e})"),
            _ => "lost its harness".to_string(),
        };
        return at(
            "continue",
            format!(
                "{who} {}; continue from its workspace.",
                match reason {
                    "node_restart" => "was cut off by a node restart",
                    "detached" => "was detached",
                    "harness_died" => died.as_str(),
                    _ => "was stopped",
                }
            ),
            Some(latest),
        );
    }
    let why = match reason {
        "budget" => "spent its budget".to_string(),
        "incompatible" => "ran on a harness the node could not drive".to_string(),
        "harness_exit" => "lost its harness".to_string(),
        _ => match latest.last_error {
            Some(e) => format!("failed: {e}"),
            None => "ended without finishing".to_string(),
        },
    };
    at(
        "change_approach",
        format!("{who} {why}. Continue with a different approach, or abandon it."),
        Some(latest),
    )
}

/// Assemble the view. `None` when the subject does not exist here.
pub fn view(store: &Store, subject: &Subject) -> Result<Option<Continuation>> {
    let (kind, id, channel, item, attempts) = match subject {
        Subject::Item(id) => {
            let Some(item) = store.work_get(id)? else {
                return Ok(None);
            };
            let attempts = store.sessions_of_work_item(id)?;
            (
                "item",
                id.clone(),
                item.channel.clone(),
                Some(item),
                attempts,
            )
        }
        Subject::Session(id) => {
            let attempts = store.session_lineage(id)?;
            let Some(first) = attempts.first() else {
                return Ok(None);
            };
            // A lineage that belongs to an item is that item's work.
            if let Some(item_id) = attempts.iter().find_map(|a| a.work_item_id.clone()) {
                return view(store, &Subject::Item(item_id));
            }
            (
                "session",
                first.id.clone(),
                first.channel.clone(),
                None,
                attempts,
            )
        }
    };
    let ids: Vec<String> = attempts.iter().map(|a| a.id.clone()).collect();
    let latest = attempts.last();

    let intent = match &item {
        Some(item) => Intent {
            title: item.title.clone(),
            body: item.body.clone(),
            source: "item",
        },
        None => match attempts
            .first()
            .and_then(|a| {
                store
                    .first_event_payload(&a.id, ek::USER_PROMPT)
                    .ok()
                    .flatten()
            })
            .and_then(|p| p["text"].as_str().map(str::to_string))
        {
            Some(text) => Intent {
                title: text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(120)
                    .collect(),
                body: text,
                source: "prompt",
            },
            None => Intent {
                title: String::new(),
                body: String::new(),
                source: "none",
            },
        },
    };

    let item_blockers = match &item {
        Some(item) => blockers_of(store, item)?,
        None => Vec::new(),
    };
    let open_permissions = store.open_permissions_of_sessions(&ids)?;
    let open_questions = store.open_questions_of_sessions(&ids)?;
    let mut blockers = item_blockers.clone();
    if let Some(l) = latest.filter(|l| !SessionState::from_stored(&l.state).is_terminal()) {
        if open_permissions + open_questions > 0 {
            blockers.push(format!(
                "{} waits on {} answer{}",
                crate::names::session(&l.id),
                open_permissions + open_questions,
                if open_permissions + open_questions == 1 {
                    ""
                } else {
                    "s"
                }
            ));
        }
        if l.state == SessionState::Paused.as_str() {
            blockers.push(format!("{} is paused", crate::names::session(&l.id)));
        }
    }

    // Abandoned is what the operator said, not what archiving implies: a
    // lineage put away with everything else that ended is not abandoned.
    let abandoned = item.is_none()
        && match latest {
            Some(l) => store.first_event_payload(&l.id, ek::ABANDONED)?.is_some(),
            None => false,
        };
    let item_closed = item
        .as_ref()
        .is_some_and(|i| i.state == tracon_sync::work::CLOSED);
    let continued = latest.is_some_and(|l| {
        attempts
            .iter()
            .any(|a| a.continued_from.as_deref() == Some(l.id.as_str()))
    });
    let item_planned = match &item {
        Some(item) => written_plan(store, item)?.is_some(),
        None => false,
    };
    let follow = followed(store, &ids, latest.map_or(0, |l| l.created_ms))?;
    let accept = item.as_ref().and_then(|i| {
        (i.state != tracon_sync::work::CLOSED && i.needs_acceptance() && !i.accepted())
            .then(|| i.change_candidate.clone())
            .flatten()
    });
    let next = next_action(&Situation {
        awaiting_acceptance: accept.is_some(),
        follow: follow.clone(),
        item_closed,
        item_blockers,
        item_planned,
        is_item: item.is_some(),
        latest: latest.map(Latest::from),
        continued,
        open_permissions,
        open_questions,
        abandoned,
    });

    let workspace = latest.map(|l| Workspace {
        id: l
            .repo_path
            .strip_prefix("workspace://")
            .unwrap_or(&l.id)
            .to_string(),
        branch: l.branch.clone(),
        session_id: l.id.clone(),
    });

    let mut reviews = Vec::new();
    for r in store.reviews_of_sessions(&ids)? {
        let forge_state = match &r.publish_result {
            Some(_) => crate::follow::forge_state(store, &r)?
                .and_then(|forge| forge["state"].as_str().map(str::to_string)),
            None => None,
        };
        reviews.push(ReviewSummary {
            title: r.approved_title().to_string(),
            id: r.id,
            session_id: r.session_id,
            state: r.state,
            verdict_reason: r.verdict_reason,
            publish_result: r.publish_result,
            forge_state,
            head_sha: r.head_sha,
            created_ms: r.created_ms,
        });
    }
    let mut shown = Vec::new();
    for id in &ids {
        for w in store.shown_work_for_session(id)? {
            shown.push(ShownSummary {
                id: w.row.id,
                session_id: w.row.session_id,
                title: w.row.title,
                head_sha: w.row.head_sha,
                stale: w.stale,
                created_ms: w.row.created_ms,
                proposal: w.row.proposal,
            });
        }
    }

    let terminal = latest.is_some_and(|l| SessionState::from_stored(&l.state).is_terminal());
    // A suspended attempt is carried on as an ended one is: what brings it
    // back (a CI failure, a review comment) is the operator's to act on.
    let suspended = latest.is_some_and(|l| l.state == SessionState::Suspended.as_str());
    let continuable = latest.filter(|l| {
        (terminal || suspended)
            && !continued
            && !item_closed
            && !abandoned
            && l.phase != "review"
            && l.harness_id != crate::session::external::HARNESS_ID
    });
    let actions = Actions {
        continue_from: continuable.map(|l| l.id.clone()),
        abandon: !item_closed && !abandoned && (item.is_some() || !attempts.is_empty()),
        close: item.is_some() && !item_closed,
        accept,
    };

    Ok(Some(Continuation {
        kind,
        id,
        channel,
        intent,
        attempts: attempts
            .iter()
            .map(|a| Attempt {
                id: a.id.clone(),
                phase: a.phase.clone(),
                model: a.model.clone(),
                harness: a.harness_id.clone(),
                state: a.state.clone(),
                end_reason: a.end_reason.clone(),
                last_error: a.last_error.clone(),
                tokens_used: a.tokens_used,
                created_ms: a.created_ms,
                continued_from: a.continued_from.clone(),
                parent_session: a.parent_session.clone(),
                archived: a.archived_ms.is_some(),
            })
            .collect(),
        blockers,
        next,
        workspace,
        decisions: Decisions {
            plan: item.as_ref().and_then(|i| i.phase_plan_slug.clone()),
            answered: store.decisions_of_sessions(&ids)?,
        },
        evidence: Evidence { reviews, shown },
        follow,
        actions,
    }))
}

/// The request these attempts' work was published as, as `follow` last saw
/// it: the one looked at most recently. What is new is measured from the
/// last look before `since`, when the latest attempt started (or a later one
/// that counted only comments made before it), or from the first look, which
/// is what the request already was when following began. A request for
/// changes is new when it was made after `since`, whatever the looks saw: a
/// reviewer asking again leaves the decision as it was, and one already
/// standing at the first look still needs the work carried on.
fn followed(store: &Store, ids: &[String], since: i64) -> Result<Option<Followed>> {
    let looks = store.forge_follows_of_sessions(ids)?;
    let Some((publication, _, last)) = looks.last() else {
        return Ok(None);
    };
    let snapshot = |payload: &serde_json::Value| {
        serde_json::from_value::<crate::follow::Snapshot>(payload["snapshot"].clone()).ok()
    };
    let Some(now) = snapshot(last) else {
        return Ok(None);
    };
    let of_it: Vec<_> = looks.iter().filter(|(p, ..)| p == publication).collect();
    let known = of_it
        .iter()
        .rev()
        .find(|(_, at, _)| *at <= since)
        .and_then(|(_, _, payload)| snapshot(payload));
    // A comment made before the latest attempt started was there for it to
    // read, though no look had counted it yet.
    let read = of_it.iter().rev().find(|(_, at, payload)| {
        *at <= since
            || snapshot(payload)
                .and_then(|s| s.commented_ms)
                .is_some_and(|commented| commented <= since)
    });
    let before = read
        .or(of_it.first())
        .and_then(|(_, _, payload)| snapshot(payload))
        .unwrap_or_default();
    let url = last["url"].as_str().unwrap_or_default().to_string();
    let label = match crate::follow::number_of(&url) {
        Some(n) if url.contains("/merge_requests/") => format!("MR !{n}"),
        Some(n) => format!("PR #{n}"),
        None => "The request".to_string(),
    };
    let asked = |s: &crate::follow::Snapshot| s.decision.as_deref() == Some("changes_requested");
    // A look recorded before snapshots kept the request's time: only the
    // looks can say whether it is new.
    let changes_requested = asked(&now)
        && match now.changes_requested_ms {
            Some(at) => at > since,
            None => !known.as_ref().is_some_and(asked),
        };
    Ok(Some(Followed {
        url,
        label,
        failed: now
            .checks
            .iter()
            .filter(|(_, verdict)| *verdict == "failed")
            .map(|(name, _)| name.clone())
            .collect(),
        new_comments: now.comments.saturating_sub(before.comments),
        changes_requested,
        state: now.state,
    }))
}

/// The item's blockers by title, as the operator knows them.
fn blockers_of(store: &Store, item: &WorkItem) -> Result<Vec<String>> {
    let view = store
        .work_status(&item.channel, None)?
        .into_iter()
        .find(|v| v.item.id == item.id);
    let Some(view) = view else {
        return Ok(Vec::new());
    };
    let Readiness::Blocked { by } = view.readiness else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for b in by {
        out.push(match b {
            Blocker::Open { id } => match store.work_get(&id)? {
                Some(dep) => format!("“{}” ({})", dep.title, crate::names::task(&id)),
                None => crate::names::task(&id),
            },
            Blocker::Unknown { id } => {
                format!("{} not seen on this node", crate::names::task(&id))
            }
            Blocker::Cycle => "a dependency cycle".into(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(
        state: &'a str,
        end: Option<&'a str>,
        phase: &'a str,
        err: Option<&'a str>,
    ) -> Latest<'a> {
        Latest {
            id: "0123456789ab",
            state,
            end_reason: end,
            phase,
            last_error: err,
        }
    }

    fn next(s: Situation<'_>) -> NextAction {
        next_action(&s)
    }

    /// An item with nothing run is pointed at the one start the interface
    /// enables: plan while it has no plan, execute once it has one.
    #[test]
    fn an_unplanned_item_is_offered_planning_alone() {
        let n = next(Situation {
            is_item: true,
            ..Default::default()
        });
        assert_eq!(n.kind, "start");
        assert_eq!(n.text, "Nothing has run yet: plan it.");
        let n = next(Situation {
            is_item: true,
            item_planned: true,
            ..Default::default()
        });
        assert!(n.text.ends_with("execute it."), "{}", n.text);
    }

    /// A published change's request says what is next while the attempt
    /// waits on it; a live attempt still working is watched, until the
    /// request is merged or closed under it.
    #[test]
    fn the_next_action_follows_the_published_request() {
        let pr = |state: &str| Followed {
            url: "https://github.test/o/r/pull/149".into(),
            label: "PR #149".into(),
            state: state.into(),
            ..Default::default()
        };
        let suspended = row("suspended", None, "execute", None);
        let with = |f: Followed, latest| {
            next(Situation {
                is_item: true,
                latest: Some(latest),
                follow: Some(f),
                ..Default::default()
            })
        };
        assert_eq!(
            with(pr("open"), suspended).text,
            "PR #149 is open · merge it"
        );
        let n = with(
            Followed {
                changes_requested: true,
                new_comments: 2,
                ..pr("open")
            },
            suspended,
        );
        assert_eq!(n.text, "Changes requested on PR #149 · continue");
        assert_eq!(n.kind, "continue");
        let n = with(pr("closed"), suspended);
        assert!(n.text.contains("closed without merging"), "{}", n.text);
        let running = row("running", None, "execute", None);
        assert_eq!(with(pr("open"), running).kind, "watch");
        assert_eq!(with(pr("merged"), running).kind, "close");
        // A merged change on an item that waits for acceptance asks for it.
        let n = next(Situation {
            is_item: true,
            latest: Some(suspended),
            follow: Some(pr("merged")),
            awaiting_acceptance: true,
            ..Default::default()
        });
        assert_eq!(n.kind, "accept");
        assert_eq!(n.text, "PR #149 merged · accept it to close the task");
        // An item the operator closed is done, whatever the request says.
        let n = next(Situation {
            is_item: true,
            item_closed: true,
            latest: Some(suspended),
            follow: Some(pr("open")),
            ..Default::default()
        });
        assert_eq!(n.kind, "done");
    }

    #[test]
    fn the_next_action_follows_the_records() {
        assert_eq!(
            next(Situation {
                is_item: true,
                ..Default::default()
            })
            .kind,
            "start"
        );
        assert_eq!(
            next(Situation {
                item_closed: true,
                ..Default::default()
            })
            .kind,
            "done"
        );
        assert_eq!(
            next(Situation {
                item_closed: true,
                ..Default::default()
            })
            .text,
            "The task is closed; nothing is left to do."
        );
        assert_eq!(
            next(Situation {
                item_blockers: vec!["“x” (1)".into()],
                ..Default::default()
            })
            .text,
            "Waits on “x” (1)."
        );
        let running = row("running", None, "execute", None);
        assert_eq!(
            next(Situation {
                latest: Some(running),
                ..Default::default()
            })
            .kind,
            "watch"
        );
        let n = next(Situation {
            latest: Some(running),
            open_permissions: 2,
            ..Default::default()
        });
        assert_eq!(n.kind, "answer");
        assert!(n.text.contains("2 requests"), "{}", n.text);
        let paused = row("paused", None, "execute", Some("limit reached."));
        assert!(next(Situation {
            latest: Some(paused),
            ..Default::default()
        })
        .text
        .contains("limit reached."));
        let planned = row("closed", Some("phase_done"), "plan", None);
        assert_eq!(
            next(Situation {
                is_item: true,
                item_planned: true,
                latest: Some(planned),
                ..Default::default()
            })
            .kind,
            "execute"
        );
        // A plan session that ended with no plan on the item is not followed
        // by execute, which the node would refuse.
        let n = next(Situation {
            is_item: true,
            latest: Some(planned),
            ..Default::default()
        });
        assert_eq!(n.kind, "continue");
        assert!(n.text.contains("continue planning"), "{}", n.text);
        let restarted = row("closed", Some("node_restart"), "execute", None);
        assert_eq!(
            next(Situation {
                latest: Some(restarted),
                ..Default::default()
            })
            .kind,
            "continue"
        );
        let failed = row(
            "failed",
            Some("error"),
            "execute",
            Some("tests never passed"),
        );
        let n = next(Situation {
            latest: Some(failed),
            ..Default::default()
        });
        assert_eq!(n.kind, "change_approach");
        assert!(n.text.contains("failed: tests never passed"), "{}", n.text);
        assert_eq!(n.session_id.as_deref(), Some("0123456789ab"));
        assert_eq!(
            next(Situation {
                latest: Some(failed),
                abandoned: true,
                ..Default::default()
            })
            .kind,
            "done"
        );
    }
}

/// What an operator asks for when they carry the work on.
#[derive(Debug, Default, serde::Deserialize)]
pub struct CarryOn {
    /// The ended attempt to carry on from.
    pub session_id: String,
    /// A changed approach, in the operator's words: handed to the new
    /// attempt as the first thing it reads after the handoff. Absent: a
    /// plain continuation.
    #[serde(default)]
    pub approach: Option<String>,
    /// Another model or harness for the new attempt. Absent: the old
    /// attempt's model, and its harness when the model is unchanged.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    /// The runtime the new attempt executes on, of those its node offers.
    /// Absent or empty: the node's placement rules decide
    /// (`NewSession::execute_on`).
    #[serde(default, deserialize_with = "crate::provider::de_execute_on")]
    pub execute_on: Option<crate::provider::ProviderKind>,
    /// What carries it on: the operator, unless the node does it itself
    /// (following up a failed check, `crate::follow::follow_up`). Never
    /// read from a request.
    #[serde(skip)]
    pub started_by: crate::session::StartedBy,
}

/// Continue the work from an ended or suspended attempt, or continue it with
/// a changed approach: a new session on the same workspace, branch and item,
/// with the lineage on its row and a handoff that says what it carries on and
/// what it does not inherit. Once per attempt, like every continuation. A
/// suspended attempt carried on as it was is told where its work landed
/// (`Manager::continue_interrupted`); either way it then ends, continued.
pub async fn carry_on(
    manager: &crate::session::Manager,
    ask: CarryOn,
) -> std::result::Result<SessionRow, crate::session::SessionError> {
    use crate::session::{external, NewSession, Phase, SessionError};
    let store = manager.store();
    let held = manager.continuing().await;
    let old = store
        .get_session(&ask.session_id)?
        .ok_or(SessionError::NotFound)?;
    let suspended = old.state == SessionState::Suspended.as_str();
    if !suspended && !SessionState::from_stored(&old.state).is_terminal() {
        return Err(SessionError::Rejected(
            "this session is still live; resume or stop it first".into(),
        ));
    }
    if old.harness_id == external::HARNESS_ID {
        return Err(SessionError::Rejected(
            "an external agent's work runs outside this node; start it again where it runs".into(),
        ));
    }
    if old.phase == Phase::Review.as_str() {
        return Err(SessionError::Rejected(
            "a review session is started by its review, not continued; resubmit the review".into(),
        ));
    }
    if let Some(next) = store
        .session_lineage(&old.id)?
        .into_iter()
        .find(|s| s.continued_from.as_deref() == Some(old.id.as_str()))
    {
        return Err(SessionError::Rejected(format!(
            "{} already continues this one",
            crate::names::session(&next.id)
        )));
    }
    let approach = ask
        .approach
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty());
    let model = ask
        .model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let named_harness = ask.harness.as_deref().is_some_and(|h| !h.trim().is_empty());
    let harness = ask
        .harness
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| {
            model.is_none().then(|| old.harness_id.clone()).filter(|h| {
                crate::adapter::KNOWN
                    .iter()
                    .chain(crate::adapter::EXPERIMENTAL)
                    .any(|id| *id == h.as_str())
            })
        });
    if suspended && approach.is_none() && model.is_none() && !named_harness {
        return manager.continue_interrupted_held(&held, &old.id).await;
    }
    let plan = match old.work_item_id.as_deref() {
        Some(id) => match store.work_get(id)? {
            Some(item) => written_plan(store, &item)?,
            None => None,
        },
        None => None,
    };
    let plan = plan.filter(|_| plan_written(&old.phase, old.end_reason.as_deref(), true));
    let workspace_id = old
        .repo_path
        .strip_prefix("workspace://")
        .unwrap_or(&old.id)
        .to_string();
    let carried = store.carried_reviews(&old.id)?;
    let published = store.session_publications(&old.id)?;
    let spec = NewSession {
        channel: old.channel.clone(),
        repo_path: old.repo_path.clone(),
        branch: Some(old.branch.clone()),
        base: None,
        work_item_id: old.work_item_id.clone(),
        model: model.unwrap_or_else(|| old.model.clone()),
        budget_tokens: Some(old.budget_tokens),
        initial_prompt: Some(handoff(
            &old,
            approach.as_deref(),
            plan.as_deref(),
            &carried,
            &published,
        )),
        node_id: Some(old.node_id.clone()),
        // A written plan is carried on by executing it; an unfinished plan
        // goes on planning.
        phase: if old.phase == "plan" && plan.is_none() {
            Phase::Plan
        } else {
            Phase::Execute
        },
        review_id: None,
        base_sha: None,
        workspace_id: Some(workspace_id),
        parent_session: Some(old.id.clone()),
        continued_from: Some(old.id.clone()),
        forked_from: None,
        harness,
        // The policy the old attempt ran under carries over with the work.
        on_exhaustion: store.exhaustion(&old.id)?.map(|row| row.choice()),
        told_reviews: crate::session::told_reviews(&carried),
        execute_on: ask.execute_on,
        started_by: ask.started_by,
        sessions_budget_tokens: None,
        also_read: None,
        request_id: None,
        project_id: None,
    };
    let row = manager.create(spec).await?;
    if suspended {
        manager.hand_over_suspended(&old.id, &row.id).await?;
    }
    Ok(row)
}

/// The new attempt's first prompt: what it continues, how that ended, that
/// it inherits the workspace and nothing else, and the operator's changed
/// approach when there is one. After a written plan, `plan` names it and the
/// new attempt is told to carry it out. Either way it is told about each
/// review it takes over, `carried`, and where the old one's work was
/// `published`.
fn handoff(
    old: &SessionRow,
    approach: Option<&str>,
    plan: Option<&str>,
    carried: &[crate::store::ReviewRow],
    published: &[(String, String)],
) -> String {
    if let Some(slug) = plan {
        let item = old.work_item_id.as_deref().unwrap_or_default();
        let mut note = format!(
            "Carry out work item {item} by the plan session {} wrote for it: document \
             `{slug}`. Your orientation carries it, and `doc_read` returns it whole.\n\n\
             You inherit that session's workspace on branch `{}`, not its conversation. \
             Commit the work in the worktree and call `submit_review` when it is ready.",
            old.id, old.branch,
        );
        note.push_str(&crate::session::carried_note(carried));
        if let Some(approach) = approach {
            note.push_str(&format!(
                "\n\nThe operator has changed the approach. Work this way where the plan \
                 says otherwise:\n\n{approach}"
            ));
        }
        return note;
    }
    let ended = match old.end_reason.as_deref() {
        None if old.state == SessionState::Suspended.as_str() => {
            "was suspended, its workspace kept".to_string()
        }
        Some("node_restart") => "was cut off when its node restarted".to_string(),
        Some("provider_exhausted") => "stopped when its provider was exhausted".to_string(),
        Some("harness_died") => match old.last_error.as_deref() {
            Some(e) if !e.is_empty() => format!("lost its harness: {e}"),
            _ => "lost its harness".to_string(),
        },
        Some("phase_done") => "finished its phase".to_string(),
        Some("budget") => "spent its budget".to_string(),
        Some("killed_user") => "was stopped by the operator".to_string(),
        Some(other) => match old.last_error.as_deref() {
            Some(e) => format!("ended ({other}): {e}"),
            None => format!("ended ({other})"),
        },
        None => "ended".to_string(),
    };
    let mut note = format!(
        "This session continues session {}, which {ended}. You inherit none of its \
         context: not its conversation, not its plan, not what it had already tried.\n\n\
         What you do have is its workspace, exactly as it left it, on branch `{}`.\n\n\
         Start by reading the workspace — the diff against the branch point, and any \
         notes left in it — and say what you find before changing anything. If the \
         earlier session's transcript matters, it is readable in the interface under \
         that id; ask for what you need from it rather than guessing.",
        old.id, old.branch,
    );
    if let Some(item) = old.work_item_id.as_deref() {
        note.push_str(&format!(
            "\n\nIt was working on item {item}, which is still open."
        ));
    }
    if !published.is_empty() {
        let landed = published
            .iter()
            .map(|(_, url)| format!("- {url}"))
            .collect::<Vec<_>>()
            .join("\n");
        note.push_str(&format!(
            "\n\nIts work was published:\n\n{landed}\n\nRead the change on the forge \
             before changing anything, and carry that change on rather than opening another."
        ));
    }
    note.push_str(&crate::session::carried_note(carried));
    if let Some(approach) = approach {
        note.push_str(&format!(
            "\n\nThe operator has changed the approach. Work this way instead of \
             repeating what the earlier session did:\n\n{approach}"
        ));
    }
    note
}

/// Close the task: the operator's call, made once its change has landed.
/// The item closes and the session holding it ends: a live one once its turn
/// is over, a suspended one at once. No session closes its own item.
pub async fn close_task(
    manager: &crate::session::Manager,
    item_id: &str,
) -> std::result::Result<WorkItem, crate::session::SessionError> {
    use crate::session::SessionError;
    let store = manager.store();
    let item = store.work_get(item_id)?.ok_or(SessionError::NotFound)?;
    if item.state == tracon_sync::work::CLOSED {
        return Err(SessionError::Rejected("the task is already closed".into()));
    }
    let holder = store.session_holding(item_id)?;
    let item = crate::corpus::work::close(store, manager.bus(), manager.node_id(), item_id, None)
        .map_err(|e| SessionError::Rejected(e.to_string()))?;
    if let Some(h) = holder {
        manager.item_closed(&h.id, "closed by the operator").await;
    }
    Ok(item)
}

/// Accept the task's published change, as the candidate the operator judged
/// (`None`: the one it carries now). A candidate the task no longer carries
/// is refused. Once the accepted candidate has merged the task closes, as a
/// merge closes a task that needs no acceptance; accepted before the merge,
/// it closes when following sees the merge.
pub async fn accept_task(
    manager: &crate::session::Manager,
    item_id: &str,
    candidate: Option<&str>,
) -> std::result::Result<WorkItem, crate::session::SessionError> {
    use crate::corpus::work::WorkError;
    use crate::session::SessionError;
    let store = manager.store();
    let item =
        crate::corpus::work::accept(store, manager.bus(), manager.node_id(), item_id, candidate)
            .map_err(|e| match e {
                WorkError::Missing(_) => SessionError::NotFound,
                other => SessionError::Rejected(other.to_string()),
            })?;
    Ok(land(manager, item.clone(), "accepted by the operator")
        .await?
        .unwrap_or(item))
}

/// Close an item whose work has landed: its change merged, and was accepted
/// when the item asks for that. The session holding it ends as it does when
/// the operator closes the task. Returns the closed item, or `None` when the
/// item is not done yet (or is closed already).
pub async fn land(
    manager: &crate::session::Manager,
    item: WorkItem,
    summary: &str,
) -> Result<Option<WorkItem>> {
    if item.state == tracon_sync::work::CLOSED || !item.landed() {
        return Ok(None);
    }
    let store = manager.store();
    let holder = store.session_holding(&item.id)?;
    let closed =
        match crate::corpus::work::close(store, manager.bus(), manager.node_id(), &item.id, None) {
            Ok(closed) => closed,
            Err(crate::corpus::work::WorkError::Store(e)) => return Err(e),
            Err(_) => return Ok(None),
        };
    if let Some(h) = holder {
        manager.item_closed(&h.id, summary).await;
    }
    Ok(Some(closed))
}

/// Abandon the work: close the item (ending the attempt that holds it), or,
/// for a plain lineage, stop any live attempt and put every attempt away.
/// The reason is recorded on the latest attempt's log. Nothing is deleted:
/// an abandoned item can be reopened and an archived session restored.
pub async fn abandon(
    manager: &crate::session::Manager,
    subject: &Subject,
    reason: &str,
) -> std::result::Result<(), crate::session::SessionError> {
    use crate::session::SessionError;
    let store = manager.store();
    let reason = reason.trim();
    let item_id = match subject {
        Subject::Item(id) => Some(id.clone()),
        Subject::Session(id) => store
            .session_lineage(id)?
            .into_iter()
            .find_map(|a| a.work_item_id),
    };
    let attempts = match (&item_id, subject) {
        (Some(item), _) => store.sessions_of_work_item(item)?,
        (None, Subject::Session(id)) => store.session_lineage(id)?,
        (None, Subject::Item(_)) => Vec::new(),
    };
    let summary = if reason.is_empty() {
        "abandoned by the operator".to_string()
    } else {
        format!("abandoned by the operator: {reason}")
    };
    if let Some(item_id) = item_id {
        let item = store.work_get(&item_id)?.ok_or(SessionError::NotFound)?;
        if item.state == tracon_sync::work::CLOSED {
            return Err(SessionError::Rejected("the task is already closed".into()));
        }
        let holder = store.session_holding(&item_id)?;
        crate::corpus::work::close(
            store,
            manager.bus(),
            manager.node_id(),
            &item_id,
            holder.as_ref().map(|h| h.id.as_str()),
        )
        .map_err(|e| SessionError::Rejected(e.to_string()))?;
        if let Some(h) = holder {
            manager.item_closed(&h.id, &summary).await;
        }
    } else {
        if attempts.is_empty() {
            return Err(SessionError::NotFound);
        }
        for a in &attempts {
            if !SessionState::from_stored(&a.state).is_terminal() {
                manager.stop(&a.id).await?;
            }
        }
        let now = crate::store::now_ms();
        for a in &attempts {
            if let Some(row) = store.set_session_archived(&a.id, Some(now))? {
                manager
                    .bus()
                    .publish_untapped(crate::stream::Frame::Session(Box::new(row)));
            }
        }
    }
    if let Some(latest) = attempts.last() {
        manager.record_event(
            &latest.id,
            ek::ABANDONED,
            serde_json::json!({ "reason": reason, "summary": summary }),
        );
    }
    Ok(())
}
