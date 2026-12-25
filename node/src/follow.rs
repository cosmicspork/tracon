//! Following a published request after it opens.
//!
//! Approval publishes a change; what happens to it next happens on the
//! forge: CI runs, the request is marked ready, reviewers approve or ask for
//! changes, comments arrive, it is merged or closed. The node polls each
//! request it opened, through the same brokered credential and the same
//! status calls the forge tools make, compares what it sees with what it saw
//! last, and records each change as an event on the session that submitted
//! the review, which carries the session's work item. A change is pushed to
//! the operator's phones named ("CI failed on `node`", "marked ready", "2 new
//! comments"); a session still attached reads the request itself with
//! `pr_status` or `mr_status`.
//!
//! What the request does is carried onto the session's work item too: open,
//! merged, or closed without merging. Its merge closes the item, and ends the
//! session that carries the work, with an item or without one.
//!
//! A request is followed until it is merged or closed. Following only reads
//! the forge: it never merges, approves, retries or comments. Polling only — webhooks
//! would need the node reachable from the forge — and only for reviews a
//! session submitted, since the events hang on that session. It starts
//! nothing on its own, with one exception a channel opts into
//! (`follow_up.ci`): a failed check on the revision the node published is
//! handed back to the session that made it ([`follow_up`]), whose fix comes
//! back as a new revision for the operator to approve.
//!
//! A pipeline an agent started (`pipeline_run`, `job_play`, `deploy`,
//! `pipeline_retry`) is followed on the same tick, for whoever started it:
//! each job result is an event on that session (or the channel's log, for a
//! harness the operator runs), and the pipeline finishing, failing or
//! stopping at a manual job is pushed. It is followed on its own, so it outlives the request whose merge
//! triggered it. Following a pipeline never retries, cancels or plays a job.
//! A GitHub Actions run an agent reran (`run_rerun`) or started
//! (`run_dispatch`) is followed the same way, a rerun from the attempt it
//! started.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mcp::{github, gitlab, CallContext, Tools};
use crate::session::state::event_kind as ek;
use crate::store::pipeline_follow::{NewPipelineFollow, PipelineFollowRow};
use crate::store::{now_ms, publication::PublicationRow, NewEvent};

/// How often each open request is read.
pub const EVERY: Duration = Duration::from_secs(120);

/// A followed pipeline that has not moved for this long is let go: no
/// runner picked it up, or a job hangs, and either is for a person to find.
pub const PIPELINE_STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// What one look at a request saw, kept on its event to compare the next
/// look with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    /// Each check's name and `passed`, `failed` or `pending`.
    pub checks: BTreeMap<String, String>,
    /// `approved`, `changes_requested`, or none.
    pub decision: Option<String>,
    /// Comments and reviews, counted together.
    pub comments: u64,
    /// When the newest of them was made, as the forge stamps it (epoch ms).
    #[serde(default)]
    pub commented_ms: Option<i64>,
    /// When the newest request for changes still standing was made: a
    /// reviewer asking again is a new round, though the decision reads the
    /// same. GitHub only; GitLab's status says nothing of one.
    #[serde(default)]
    pub changes_requested_ms: Option<i64>,
    /// The change's head commit as the forge has it now. `None` in a
    /// snapshot from before it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Each check's id on the forge where it has one (a GitHub Actions job's
    /// check run), for reading the end of its log when it failed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub check_ids: BTreeMap<String, u64>,
    /// Whether the change conflicts with its base: `None` while the forge
    /// has not worked it out yet (GitHub computes it in the background).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicts: Option<bool>,
    /// The commit `checks` ran on: always the head. A result for any other
    /// commit is never the change's state; it is kept in `stale_checks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_sha: Option<String>,
    /// Results the forge returned for a commit that is not the head now,
    /// by name, as `checks` spells them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stale_checks: BTreeMap<String, String>,
    /// Once merged: the commit the merge made on the base branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_sha: Option<String>,
    /// When following first saw it merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_ms: Option<i64>,
    /// The base branch's CI on `merge_sha`, by check, as `checks` spells it.
    /// Read after the merge until it settles ([`BASE_CI_SETTLED`]); nothing
    /// is started by a failure there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub base_checks: BTreeMap<String, String>,
    /// The base branch's CI on the merge commit is done, or was waited for
    /// long enough: it is read no more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub base_settled: bool,
}

/// How long after a merge the base branch's CI on the merge commit is read
/// for: a branch with no CI, or one that never finishes, is let go then.
pub const BASE_CI_SETTLED: Duration = Duration::from_secs(6 * 60 * 60);

impl Snapshot {
    pub fn closed(&self) -> bool {
        self.state == "merged" || self.state == "closed"
    }

    /// From `pr_status`.
    pub fn from_github(status: &Value) -> Self {
        let state = if status["merged"] == true {
            "merged"
        } else if status["state"] == "closed" {
            "closed"
        } else {
            "open"
        };
        let head = status["head_sha"].as_str().filter(|sha| !sha.is_empty());
        let (mut checks, mut stale_checks) = (BTreeMap::new(), BTreeMap::new());
        let mut check_ids = BTreeMap::new();
        for run in status["checks"]["runs"].as_array().into_iter().flatten() {
            let Some(name) = run["name"].as_str() else {
                continue;
            };
            let verdict = match (run["status"].as_str(), run["conclusion"].as_str()) {
                (Some("completed"), Some("success" | "neutral" | "skipped")) => "passed",
                (Some("completed"), _) => "failed",
                _ => "pending",
            };
            // A run that names a commit other than the head is not the
            // change's state, whatever it says.
            let ran_on = run["head_sha"].as_str().filter(|sha| !sha.is_empty());
            let into = match (ran_on, head) {
                (Some(ran), Some(head)) if ran != head => &mut stale_checks,
                _ => {
                    if let Some(id) = run["id"].as_u64() {
                        check_ids.insert(name.to_string(), id);
                    }
                    &mut checks
                }
            };
            into.insert(name.to_string(), verdict.to_string());
        }
        let conflicts = match status["mergeable"].as_bool() {
            Some(mergeable) => Some(!mergeable),
            None => (status["mergeable_state"] == "dirty").then_some(true),
        };
        let decision = match status["review_decision"].as_str() {
            Some("APPROVED") | Some("approved") => Some("approved".to_string()),
            Some("CHANGES_REQUESTED") | Some("changes_requested") => {
                Some("changes_requested".to_string())
            }
            _ => None,
        };
        let reviews = status["reviews"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let at = |v: &Value| v.as_str().and_then(crate::session::exhaustion::rfc3339_ms);
        // The newest of the reviews, or of those in `state`.
        let submitted = |state: Option<&str>| {
            reviews
                .iter()
                .filter(|r| state.is_none_or(|state| r["state"] == state))
                .filter_map(|r| at(&r["submitted_at"]))
                .max()
        };
        Self {
            state: state.into(),
            draft: status["draft"] == true,
            checks,
            decision,
            comments: status["comments"].as_u64().unwrap_or(0) + reviews.len() as u64,
            commented_ms: submitted(None).max(at(&status["last_comment_at"])),
            changes_requested_ms: submitted(Some("CHANGES_REQUESTED")),
            head_sha: head.map(str::to_string),
            check_ids,
            conflicts,
            checks_sha: head.map(str::to_string),
            stale_checks,
            merge_sha: status["merge_commit_sha"]
                .as_str()
                .filter(|sha| !sha.is_empty())
                .map(str::to_string),
            ..Default::default()
        }
    }

    /// From `mr_status`.
    pub fn from_gitlab(status: &Value) -> Self {
        let state = match status["state"].as_str() {
            Some("merged") => "merged",
            Some("closed") => "closed",
            _ => "open",
        };
        let head = status["head_sha"].as_str().filter(|sha| !sha.is_empty());
        let (mut checks, mut stale_checks) = (BTreeMap::new(), BTreeMap::new());
        if let Some(pipeline) = status["pipeline"].as_str() {
            let verdict = match pipeline {
                "success" | "skipped" | "manual" => "passed",
                "failed" | "canceled" => "failed",
                _ => "pending",
            };
            let ran_on = status["pipeline_sha"]
                .as_str()
                .filter(|sha| !sha.is_empty());
            let into = match (ran_on, head) {
                (Some(ran), Some(head)) if ran != head => &mut stale_checks,
                _ => &mut checks,
            };
            into.insert("pipeline".to_string(), verdict.to_string());
        }
        Self {
            state: state.into(),
            draft: status["draft"] == true,
            checks,
            decision: (status["approved"] == true).then(|| "approved".to_string()),
            comments: status["notes"].as_u64().unwrap_or(0),
            commented_ms: status["last_note_at"]
                .as_str()
                .and_then(crate::session::exhaustion::rfc3339_ms),
            changes_requested_ms: None,
            head_sha: head.map(str::to_string),
            check_ids: BTreeMap::new(),
            conflicts: status["has_conflicts"].as_bool(),
            checks_sha: head.map(str::to_string),
            stale_checks,
            ..Default::default()
        }
    }
}

/// What changed between two looks, each in the words a push carries.
pub fn changes(before: &Snapshot, now: &Snapshot) -> Vec<String> {
    let mut said = Vec::new();
    if before.state != now.state {
        said.push(match now.state.as_str() {
            "merged" => "merged".to_string(),
            "closed" => "closed without merging".to_string(),
            _ => "reopened".to_string(),
        });
    }
    if before.draft && !now.draft {
        said.push("marked ready".into());
    } else if !before.draft && now.draft {
        said.push("converted to draft".into());
    }
    // New commits: what CI said of the old head says nothing of the new
    // one, so each result on it is news.
    let moved = matches!(
        (&before.head_sha, &now.head_sha),
        (Some(was), Some(is)) if was != is
    );
    if moved {
        said.push("new commits".into());
    }
    let none = BTreeMap::new();
    let before_checks = if moved { &none } else { &before.checks };
    for (name, verdict) in &now.checks {
        if verdict == "failed" && before_checks.get(name) != Some(verdict) {
            said.push(format!("CI failed on `{name}`"));
        }
    }
    let all_passed = |checks: &BTreeMap<String, String>| {
        !checks.is_empty() && checks.values().all(|verdict| verdict == "passed")
    };
    if all_passed(&now.checks) && !all_passed(before_checks) {
        said.push("CI passed".into());
    }
    match (before.conflicts, now.conflicts) {
        (Some(true), Some(false)) => said.push("no longer conflicts with its base".into()),
        (was, Some(true)) if was != Some(true) => said.push("conflicts with its base".into()),
        _ => {}
    }
    let again = matches!(
        (before.changes_requested_ms, now.changes_requested_ms),
        (Some(was), Some(is)) if is > was
    );
    if before.decision != now.decision || again {
        match now.decision.as_deref() {
            Some("approved") => said.push("approved".into()),
            Some("changes_requested") => said.push("changes requested".into()),
            _ => {}
        }
    }
    if now.comments > before.comments {
        let n = now.comments - before.comments;
        said.push(match n {
            1 => "1 new comment".to_string(),
            n => format!("{n} new comments"),
        });
    }
    said
}

/// Where `review`'s request stands on the forge, as following it last saw:
/// `{state, draft}` for its newest publication that opened one, or `None`
/// before the first look. A later attempt that failed leaves the request it
/// opened as it was.
pub fn forge_state(
    store: &crate::store::Store,
    review: &crate::store::ReviewRow,
) -> Result<Option<Value>, crate::store::StoreError> {
    let Some(session) = review.session_id.as_deref() else {
        return Ok(None);
    };
    let opened: Vec<PublicationRow> = store
        .publications_for_review(&review.id)?
        .into_iter()
        .filter(|row| row.state == "opened")
        .collect();
    let Some(newest) = opened.first() else {
        return Ok(None);
    };
    // A resubmission's publication follows the same request as the one
    // before it, so what was last seen may be recorded against either.
    let mut payload = None;
    for row in &opened {
        payload = store.latest_event_payload(session, ek::FORGE_FOLLOW, &row.id)?;
        if payload.is_some() {
            break;
        }
    }
    let paused = newest
        .result
        .as_deref()
        .and_then(host_of)
        .and_then(|host| paused_until(&host, now_ms()));
    Ok(payload.and_then(|payload| {
        let snapshot = &payload["snapshot"];
        snapshot["state"].as_str().map(|state| {
            json!({
                "state": state,
                "draft": snapshot["draft"].as_bool().unwrap_or(false),
                "head_sha": snapshot["head_sha"],
                "conflicts": snapshot["conflicts"],
                "paused_until_ms": paused,
                // The revision the node published, and each check's state
                // on the head it last saw: the review's after-publication
                // lane.
                "published_sha": payload["published_sha"],
                "checks": snapshot["checks"],
            })
        })
    }))
}

/// What the reviews list shows of a published change, from the follow
/// snapshots: where the request stands, its CI (on the head, or on the base
/// branch's merge commit once merged), comments the operator has not seen,
/// a follow-up running, and why it needs a look, if it does.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Standing {
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    /// `passed`, `failed` or `pending`; none when nothing ran.
    pub ci: Option<&'static str>,
    /// `head`, or `base` for the base branch's CI on the merge commit.
    pub ci_on: &'static str,
    pub conflicts: bool,
    /// Comments and reviews since the operator last opened the review.
    pub unread: u64,
    /// Follow-ups made, while following up is still on for it.
    pub follow_ups: i64,
    /// When following last recorded something.
    pub looked_ms: i64,
    /// Why it needs a look: `ci_failed`, `comments`, `conflicts`,
    /// `base_ci_failed`. Empty once the operator opened it after the last
    /// change, or when nothing calls for one.
    pub needs_look: Vec<&'static str>,
    /// Every comment and review the change has, for marking it seen.
    #[serde(skip)]
    pub comments: u64,
}

fn verdict_of(checks: &BTreeMap<String, String>) -> Option<&'static str> {
    if checks.is_empty() {
        None
    } else if checks.values().any(|v| v == "failed") {
        Some("failed")
    } else if checks.values().any(|v| v == "pending") {
        Some("pending")
    } else {
        Some("passed")
    }
}

/// [`Standing`] for `review`, or `None` before following first looked.
pub fn standing(
    store: &crate::store::Store,
    review: &crate::store::ReviewRow,
) -> Result<Option<Standing>, crate::store::StoreError> {
    let Some(session) = review.session_id.as_deref() else {
        return Ok(None);
    };
    let opened: Vec<PublicationRow> = store
        .publications_for_review(&review.id)?
        .into_iter()
        .filter(|row| row.state == "opened")
        .collect();
    let mut latest = None;
    for row in &opened {
        latest = store.event_at_end(session, ek::FORGE_FOLLOW, &row.id, true)?;
        if latest.is_some() {
            break;
        }
    }
    let Some((looked_ms, payload)) = latest else {
        return Ok(None);
    };
    let Ok(now) = serde_json::from_value::<Snapshot>(payload["snapshot"].clone()) else {
        return Ok(None);
    };
    // The comments the operator has seen: as many as there were when they
    // last opened it, else as many as the first look found.
    let mut first = None;
    for row in opened.iter().rev() {
        first = store.event_at_end(session, ek::FORGE_FOLLOW, &row.id, false)?;
        if first.is_some() {
            break;
        }
    }
    let seen = store.review_seen(&review.id)?;
    let baseline = match seen {
        Some((_, comments)) => comments,
        None => first
            .and_then(|(_, p)| p["snapshot"]["comments"].as_u64())
            .unwrap_or(0),
    };
    let merged = now.state == "merged";
    let (ci, ci_on) = if merged && !now.base_checks.is_empty() {
        (verdict_of(&now.base_checks), "base")
    } else {
        (verdict_of(&now.checks), "head")
    };
    let follow_ups = store
        .follow_up(&review.id)?
        .filter(|row| row.stopped_ms.is_none())
        .map_or(0, |row| row.count);
    let mut standing = Standing {
        state: now.state.clone(),
        draft: now.draft,
        ci,
        ci_on,
        conflicts: now.state == "open" && now.conflicts == Some(true),
        unread: now.comments.saturating_sub(baseline),
        follow_ups,
        looked_ms,
        needs_look: Vec::new(),
        comments: now.comments,
    };
    if now.state == "open" && verdict_of(&now.checks) == Some("failed") {
        standing.needs_look.push("ci_failed");
    }
    if standing.unread > 0 {
        standing.needs_look.push("comments");
    }
    if standing.conflicts {
        standing.needs_look.push("conflicts");
    }
    if merged && verdict_of(&now.base_checks) == Some("failed") {
        standing.needs_look.push("base_ci_failed");
    }
    // Opened since the last change: it has had its look.
    if seen.is_some_and(|(at, _)| at >= looked_ms) {
        standing.needs_look.clear();
    }
    Ok(Some(standing))
}

/// The operator opened `review`: what its change has now is seen, so it
/// leaves "needs a look" until something new happens.
pub fn mark_seen(
    store: &crate::store::Store,
    review: &crate::store::ReviewRow,
) -> Result<(), crate::store::StoreError> {
    if review.state != "approved" {
        return Ok(());
    }
    if let Some(standing) = standing(store, review)? {
        store.put_review_seen(&review.id, crate::store::now_ms(), standing.comments)?;
    }
    Ok(())
}

/// Following up failed checks on `review`'s change, for its review page:
/// whether the channel does (`on`, `max`), how many were made, the session
/// the last went to, and whether the cap was reached or the operator
/// stopped it.
pub fn follow_up_view(
    store: &crate::store::Store,
    bindings: &Value,
    review: &crate::store::ReviewRow,
) -> Value {
    let policy = FollowUpPolicy::of(bindings);
    let row = store
        .follow_up(&review.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    json!({
        "on": policy.ci,
        "max": policy.max,
        "count": row.count,
        "session_id": row.session_id,
        "last_sha": row.last_sha,
        "last_ms": row.last_ms,
        "capped_ms": row.capped_ms,
        "stopped_ms": row.stopped_ms,
    })
}

/// Forge hosts whose rate limit paused following, each with when it may be
/// read again (epoch ms). Kept in memory: a restart reads once, and a host
/// still limited pauses again.
static PAUSED: std::sync::Mutex<BTreeMap<String, i64>> = std::sync::Mutex::new(BTreeMap::new());

/// Until when following is paused on `host`, if it is at `now`.
pub fn paused_until(host: &str, now: i64) -> Option<i64> {
    let mut paused = PAUSED.lock().unwrap_or_else(|p| p.into_inner());
    match paused.get(host).copied() {
        Some(until) if until > now => Some(until),
        Some(_) => {
            paused.remove(host);
            None
        }
        None => None,
    }
}

fn pause(host: &str, until: i64) {
    let mut paused = PAUSED.lock().unwrap_or_else(|p| p.into_inner());
    let at = paused.entry(host.to_string()).or_insert(until);
    *at = (*at).max(until);
}

/// The host of a request's URL: `github.com`, `gitlab.example.com`.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split('/').next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The request's number on its forge, from the URL publication recorded.
pub fn number_of(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// Where `review`'s opened request stands on the forge now, asked of it
/// once: for a review no session submitted, which following never reads
/// (its looks hang on the session). `None` when there is no such request or
/// the forge did not say within a few seconds.
pub async fn look_now(
    tools: &Tools,
    store: &crate::store::Store,
    review: &crate::store::ReviewRow,
) -> Option<String> {
    let publication = store
        .publications_for_review(&review.id)
        .ok()?
        .into_iter()
        .find(|row| row.state == "opened")?;
    let looked = tokio::time::timeout(Duration::from_secs(10), look(tools, &publication)).await;
    match looked {
        Ok(Ok(snapshot)) => Some(snapshot.state),
        Ok(Err(error)) => {
            tracing::debug!(review = %review.id, %error, "request not read");
            None
        }
        Err(_) => None,
    }
}

/// One look at one request, through the brokered credential.
async fn look(tools: &Tools, publication: &PublicationRow) -> Result<Snapshot, String> {
    let url = publication
        .result
        .as_deref()
        .ok_or("the publication recorded no request")?;
    let number = number_of(url).ok_or_else(|| format!("no request number in {url}"))?;
    let ctx = CallContext::external(None, &publication.channel, &publication.node_id);
    match publication.provider.as_str() {
        "github" => github::call(
            &tools.broker,
            &tools.http,
            &ctx,
            github::PR_STATUS,
            &json!({ "repo": publication.project, "number": number }),
            None,
        )
        .await
        .map(|status| Snapshot::from_github(&status)),
        "gitlab" => gitlab::call(
            &tools.broker,
            &tools.http,
            &ctx,
            gitlab::MR_STATUS,
            &json!({ "project": publication.project, "iid": number }),
            None,
        )
        .await
        .map(|status| Snapshot::from_gitlab(&status)),
        other => Err(format!("no forge named {other}")),
    }
}

/// What one pass found for one request.
#[derive(Debug, Clone, Serialize)]
pub struct Followed {
    pub publication_id: String,
    pub review_id: String,
    pub changes: Vec<String>,
}

/// Look at every request this node opened and has not seen close, record
/// what changed, and return it.
pub async fn tick(tools: &Tools) -> Vec<Followed> {
    let Some(access) = tools.session.get() else {
        return Vec::new();
    };
    let store = &access.store;
    let manager = &access.manager;
    let opened = store
        .publications_opened(manager.node_id())
        .unwrap_or_default();
    let mut followed = Vec::new();
    for rows in by_change(opened) {
        // The newest publication of the change is the one followed; the
        // ones a resubmission replaced are the same request.
        let Some(publication) = rows.last().cloned() else {
            continue;
        };
        let Ok(Some(review)) = store.get_review(&publication.review_id) else {
            continue;
        };
        let Some(session_id) = review.session_id.clone() else {
            continue;
        };
        let before: Option<Snapshot> = rows
            .iter()
            .rev()
            .find_map(|row| {
                store
                    .latest_event_payload(&session_id, ek::FORGE_FOLLOW, &row.id)
                    .ok()
                    .flatten()
            })
            .and_then(|payload| serde_json::from_value(payload["snapshot"].clone()).ok());
        if let Some(before) = before.as_ref().filter(|before| before.closed()) {
            if let Some(now) = after_merge(tools, &publication, before).await {
                said_after_merge(manager, &session_id, &review, &publication, before, now);
            }
            continue;
        }
        let host = publication.result.as_deref().and_then(host_of);
        if host
            .as_deref()
            .is_some_and(|host| paused_until(host, now_ms()).is_some())
        {
            continue;
        }
        let now = match look(tools, &publication).await {
            Ok(now) => now,
            Err(error) => {
                match (crate::forge::rate_limited_until(&error), host.as_deref()) {
                    (Some(until), Some(host)) => {
                        tracing::info!(%host, until_ms = until, "the forge rate-limited following; paused for that host");
                        pause(host, until);
                    }
                    _ => {
                        tracing::debug!(publication = %publication.id, %error, "request not read")
                    }
                }
                continue;
            }
        };
        // When it was first seen merged, kept on every look after.
        let mut now = now;
        if now.state == "merged" {
            now.merged_ms = before
                .as_ref()
                .and_then(|before| before.merged_ms)
                .or(Some(now_ms()));
        }
        // The first look is the baseline: what the request already was
        // when the node began following it is not news.
        let said = match &before {
            Some(before) if before == &now => continue,
            Some(before) => changes(before, &now),
            None => Vec::new(),
        };
        manager.record_new_event(NewEvent {
            session_id: session_id.clone(),
            work_item_id: None,
            kind: ek::FORGE_FOLLOW.into(),
            ref_id: Some(publication.id.clone()),
            payload: json!({
                "review_id": review.id,
                "url": publication.result,
                // The revision the node published: a CI result is the
                // published one's only while `snapshot.head_sha` is this.
                "published_sha": publication.pushed_sha.as_deref().unwrap_or(&publication.head_sha),
                "changes": said,
                "snapshot": now,
            }),
            at_ms: now_ms(),
            mono_ms: 0,
        });
        settle_item(manager, &session_id, &publication, &now).await;
        // The work is done once its change merges, with an item or without
        // one: the session carrying it ends. One suspended with nothing left
        // but this change ends now rather than on the next sweep.
        if now.state == "merged" {
            manager.change_merged(&session_id).await;
        }
        if now.closed() {
            manager.end_if_reviews_landed(&session_id);
        }
        follow_up(tools, manager, &review, &publication, &session_id, &now).await;
        if !said.is_empty() {
            notify(store, manager.cfg(), &review, &said).await;
            followed.push(Followed {
                publication_id: publication.id.clone(),
                review_id: review.id.clone(),
                changes: said,
            });
        }
    }
    followed
}

/// The base branch's CI on a merged change's merge commit, read again until
/// it settles: `Some` with the snapshot to record when it says something
/// new. GitHub only; a GitLab change, or one whose merge commit was not
/// read, is let go at its merge as before.
async fn after_merge(
    tools: &Tools,
    publication: &PublicationRow,
    before: &Snapshot,
) -> Option<Snapshot> {
    if before.state != "merged" || before.base_settled || publication.provider != "github" {
        return None;
    }
    let sha = before.merge_sha.as_deref()?;
    let ctx = CallContext::external(None, &publication.channel, &publication.node_id);
    let rollup = github::commit_checks(&tools.broker, &tools.http, &ctx, &publication.project, sha)
        .await
        .ok()?;
    let read = Snapshot::from_github(&json!({ "checks": rollup, "head_sha": sha }));
    let mut now = before.clone();
    now.base_checks = read.checks;
    let done =
        !now.base_checks.is_empty() && now.base_checks.values().all(|verdict| verdict != "pending");
    let waited = before
        .merged_ms
        .is_some_and(|at| now_ms() - at >= BASE_CI_SETTLED.as_millis() as i64);
    now.base_settled = done || waited;
    (now != *before).then_some(now)
}

/// Record what the base branch's CI said of a merged change, and push a
/// failure there once. Nothing is started by it.
fn said_after_merge(
    manager: &crate::session::Manager,
    session_id: &str,
    review: &crate::store::ReviewRow,
    publication: &PublicationRow,
    before: &Snapshot,
    now: Snapshot,
) {
    let mut said = Vec::new();
    for (name, verdict) in &now.base_checks {
        if verdict == "failed" && before.base_checks.get(name) != Some(verdict) {
            said.push(format!("CI failed on `{name}` on the base after the merge"));
        }
    }
    manager.record_new_event(NewEvent {
        session_id: session_id.to_string(),
        work_item_id: None,
        kind: ek::FORGE_FOLLOW.into(),
        ref_id: Some(publication.id.clone()),
        payload: json!({
            "review_id": review.id,
            "url": publication.result,
            "published_sha": publication.pushed_sha.as_deref().unwrap_or(&publication.head_sha),
            "changes": said,
            "snapshot": now,
        }),
        at_ms: now_ms(),
        mono_ms: 0,
    });
}

/// What a channel's `follow_up` binding asks of a failed check on a change
/// it published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUpPolicy {
    /// Off by default: `follow_up.ci = true` turns it on.
    pub ci: bool,
    /// The most follow-ups for one change (`follow_up.max`, default 2).
    pub max: i64,
    /// Only these checks (`follow_up.checks`); empty: any check that fails.
    pub checks: Vec<String>,
}

impl FollowUpPolicy {
    pub const DEFAULT_MAX: i64 = 2;

    pub fn of(bindings: &Value) -> Self {
        let b = &bindings["follow_up"];
        Self {
            ci: b["ci"] == true,
            max: b["max"].as_i64().unwrap_or(Self::DEFAULT_MAX).max(0),
            checks: b["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect(),
        }
    }
}

/// The checks that failed on the change's current head, when that head is
/// the revision the node published, the change is open and nothing else is
/// still running: what a follow-up would hand back. Empty otherwise.
pub fn failed_on_published(now: &Snapshot, published_sha: &str, only: &[String]) -> Vec<String> {
    if now.state != "open" || now.head_sha.as_deref() != Some(published_sha) {
        return Vec::new();
    }
    if now
        .checks_sha
        .as_deref()
        .is_some_and(|sha| sha != published_sha)
    {
        return Vec::new();
    }
    if now.checks.values().any(|v| v == "pending") {
        return Vec::new();
    }
    now.checks
        .iter()
        .filter(|(name, verdict)| {
            verdict.as_str() == "failed" && (only.is_empty() || only.contains(name))
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// How much of the end of a failed check's log a follow-up carries.
const LOG_TAIL_KIB: u64 = 4;

/// The end of a failed check's log, where the forge keeps one the node can
/// read (a GitHub Actions job); `None` otherwise.
async fn log_tail(tools: &Tools, publication: &PublicationRow, id: Option<u64>) -> Option<String> {
    let id = id?;
    if publication.provider != "github" {
        return None;
    }
    let ctx = CallContext::external(None, &publication.channel, &publication.node_id);
    let args = json!({ "repo": publication.project, "job_id": id, "kib": LOG_TAIL_KIB });
    let read = github::call(
        &tools.broker,
        &tools.http,
        &ctx,
        github::RUN_LOGS,
        &args,
        None,
    );
    match tokio::time::timeout(Duration::from_secs(20), read).await {
        Ok(Ok(v)) => v["log"].as_str().map(str::to_string),
        _ => None,
    }
}

/// The prompt a follow-up hands the session: which checks failed, on which
/// commit of which change, the end of the first one's log, and what to do.
pub fn follow_up_prompt(
    review_id: &str,
    url: Option<&str>,
    sha: &str,
    failed: &[String],
    log: Option<&str>,
    n: i64,
    max: i64,
) -> String {
    let names = failed
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let short = &sha[..sha.len().min(12)];
    let mut text = format!(
        "CI failed on {names} at {short}, the revision of review {review_id} the operator \
         approved and the node published{}. This is follow-up {n} of {max} the channel allows.\n\n",
        url.map(|u| format!(" ({u})")).unwrap_or_default(),
    );
    if let Some(log) = log.map(str::trim).filter(|l| !l.is_empty()) {
        text.push_str(&format!(
            "The end of the `{}` log:\n\n```\n{log}\n```\n\n",
            failed[0]
        ));
    }
    text.push_str(&format!(
        "Read the failure (pr_status or mr_status, then run_logs or job_trace), fix it on this \
         branch, and resubmit with submit_review and review_id {review_id}. Nothing reaches the \
         forge until the operator approves the new revision. Do not merge, approve, retry the \
         pipeline or comment on the change."
    ));
    text
}

/// A failed check on the revision the node published, on a channel that
/// asks for it (`FollowUpPolicy`): hand the failure back to the session
/// that made the change, once per head, up to the channel's cap. A live
/// session is prompted; one that ended or was suspended is reopened in its
/// own conversation; one that cannot be is carried on in a new session on
/// its workspace; failing that, why is recorded and the change waits on the
/// operator. The node still never merges, approves, retries or comments:
/// what the session makes comes back as a new revision to review.
pub async fn follow_up(
    tools: &Tools,
    manager: &crate::session::Manager,
    review: &crate::store::ReviewRow,
    publication: &PublicationRow,
    session_id: &str,
    now: &Snapshot,
) {
    let store = manager.store();
    let policy = FollowUpPolicy::of(&manager.bindings(&review.channel));
    if !policy.ci {
        return;
    }
    let published = publication
        .pushed_sha
        .as_deref()
        .unwrap_or(&publication.head_sha)
        .to_string();
    let failed = failed_on_published(now, &published, &policy.checks);
    if failed.is_empty() {
        return;
    }
    let row = store
        .follow_up(&review.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    if row.stopped_ms.is_some() || row.last_sha.as_deref() == Some(published.as_str()) {
        return;
    }
    let item = store
        .get_session(session_id)
        .ok()
        .flatten()
        .and_then(|s| s.work_item_id);
    let record = |session: &str, payload: Value| {
        manager.record_new_event(NewEvent {
            session_id: session.to_string(),
            work_item_id: item.clone(),
            kind: ek::CI_FOLLOW_UP.into(),
            ref_id: Some(review.id.clone()),
            payload,
            at_ms: now_ms(),
            mono_ms: 0,
        });
    };
    if row.count >= policy.max {
        if store.cap_follow_up(&review.id).unwrap_or(false) {
            record(
                session_id,
                json!({
                    "outcome": "capped", "review_id": review.id, "checks": failed,
                    "sha": published, "count": row.count, "max": policy.max,
                    "reason": format!(
                        "{} follow-up{} made, the most this channel allows; the change waits on the operator",
                        row.count, if row.count == 1 { "" } else { "s" }
                    ),
                }),
            );
        }
        return;
    }
    if !store
        .count_follow_up(&review.id, &published, session_id)
        .unwrap_or(false)
    {
        return;
    }
    let n = row.count + 1;
    let log = log_tail(tools, publication, now.check_ids.get(&failed[0]).copied()).await;
    let text = follow_up_prompt(
        &review.id,
        publication.result.as_deref(),
        &published,
        &failed,
        log.as_deref(),
        n,
        policy.max,
    );
    let base = json!({
        "review_id": review.id, "checks": failed, "sha": published,
        "count": n, "max": policy.max, "url": publication.result,
    });
    let with = |mut payload: Value, extra: Value| {
        if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        payload
    };
    match bring_back(manager, session_id, text).await {
        Ok((outcome, to)) => {
            if to != session_id {
                let _ = store.set_follow_up_session(&review.id, &to);
            }
            let payload = with(base, json!({ "outcome": outcome, "session_id": to }));
            record(session_id, payload.clone());
            if to != session_id {
                record(&to, payload);
            }
        }
        Err(reason) => {
            record(
                session_id,
                with(base, json!({ "outcome": "refused", "reason": reason })),
            );
        }
    }
}

/// Hand `text` back to the session that made the change: `(how, session)`,
/// or why it could not be.
async fn bring_back(
    manager: &crate::session::Manager,
    session_id: &str,
    text: String,
) -> Result<(&'static str, String), String> {
    use crate::session::state::SessionState;
    let row = manager
        .store()
        .get_session(session_id)
        .ok()
        .flatten()
        .ok_or("its session is gone")?;
    let state = SessionState::from_stored(&row.state);
    if !state.is_terminal() && state != SessionState::Suspended {
        return manager
            .node_prompt(session_id, text)
            .await
            .map(|_| ("prompted", session_id.to_string()))
            .map_err(|e| format!("it could not be prompted: {e}"));
    }
    // In its own conversation when it can be, as the node carries any
    // session on (`carry_on_in_place_or_handoff`); otherwise a new session.
    let why = match manager.reopen_for_node(session_id, text.clone()).await {
        Ok(row) => return Ok(("reopened", row.id)),
        Err(why) => why,
    };
    let carried = crate::lifecycle::carry_on(
        manager,
        crate::lifecycle::CarryOn {
            session_id: session_id.to_string(),
            node_note: Some(text),
            started_by: crate::session::StartedBy::FollowUp,
            ..Default::default()
        },
    )
    .await;
    match carried {
        Ok(row) => Ok(("continued", row.id)),
        Err(e) => Err(format!(
            "it could not be reopened ({why}), nor carried on in a new session ({e})"
        )),
    }
}

/// Opened publications grouped by the request they opened (forge, project
/// and number), each group oldest first. A resubmitted review publishes
/// again to the request it already opened; the request is still followed
/// once. A row with no request recorded is its own group.
fn by_change(opened: Vec<PublicationRow>) -> Vec<Vec<PublicationRow>> {
    let mut groups: Vec<Vec<PublicationRow>> = Vec::new();
    let mut at: BTreeMap<(String, String, u64), usize> = BTreeMap::new();
    for row in opened {
        let key = row
            .result
            .as_deref()
            .and_then(number_of)
            .map(|n| (row.provider.clone(), row.project.clone(), n));
        match key.and_then(|key| match at.get(&key) {
            Some(&i) => Some(i),
            None => {
                at.insert(key, groups.len());
                None
            }
        }) {
            Some(i) => groups[i].push(row),
            None => groups.push(vec![row]),
        }
    }
    groups
}

/// Carry what the forge shows onto the work item the submitting session
/// holds: its change is open, merged or closed without merging. A merge
/// closes the item, unless it waits for the operator to accept the candidate
/// that merged; a look at an earlier publication of the same work, whose
/// candidate the item no longer carries, changes nothing.
async fn settle_item(
    manager: &crate::session::Manager,
    session_id: &str,
    publication: &PublicationRow,
    now: &Snapshot,
) {
    let store = manager.store();
    let Some(item_id) = store
        .get_session(session_id)
        .ok()
        .flatten()
        .and_then(|s| s.work_item_id)
    else {
        return;
    };
    let state = match now.state.as_str() {
        "merged" => tracon_sync::work::CHANGE_MERGED,
        "closed" => tracon_sync::work::CHANGE_CLOSED,
        _ => tracon_sync::work::CHANGE_PUBLISHED,
    };
    let item = match crate::corpus::work::record_change_state(
        store,
        manager.bus(),
        manager.node_id(),
        &item_id,
        &publication.candidate_id,
        state,
    ) {
        Ok(Some(item)) => item,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(item = %item_id, %error, "the item's change state was not recorded");
            return;
        }
    };
    if let Err(error) = crate::lifecycle::land(manager, item, "its change merged").await {
        tracing::warn!(item = %item_id, %error, "the merged item was not closed");
    }
}

/// Push what changed to the phones subscribed here, unless the review's
/// channel is quiet.
async fn notify(
    store: &Arc<crate::store::Store>,
    cfg: &crate::config::Config,
    review: &crate::store::ReviewRow,
    said: &[String],
) {
    if !crate::notify::channel_pushes(store, &review.channel) {
        return;
    }
    let notification = crate::notify::Notification::forge(
        &review.id,
        review
            .edited_title
            .clone()
            .unwrap_or_else(|| review.title.clone()),
        said.join(" · "),
    );
    let devices = store.push_subscriptions_live(now_ms()).unwrap_or_default();
    for device in devices {
        crate::notify::deliver(store, cfg, &device, &notification, now_ms()).await;
    }
}

/// What one look at a pipeline saw.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineSnapshot {
    pub status: String,
    /// Each job by id.
    pub jobs: BTreeMap<i64, Job>,
    /// A GitHub run's attempt: the one a rerun started, until GitHub has
    /// started it, and the run's own after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub name: String,
    pub status: String,
}

impl PipelineSnapshot {
    /// From `pipeline_status`.
    pub fn from_gitlab(status: &Value) -> Self {
        Self {
            status: status["status"].as_str().unwrap_or_default().to_string(),
            jobs: status["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|job| {
                    Some((
                        job["id"].as_i64()?,
                        Job {
                            name: job["name"].as_str().unwrap_or_default().to_string(),
                            status: job["status"].as_str().unwrap_or_default().to_string(),
                        },
                    ))
                })
                .collect(),
            attempt: None,
        }
    }

    /// From `run_status` with `run_id`, in GitLab's words so one set of
    /// changes reads both. A run still on an attempt before `attempt` has not
    /// started the one being followed: it is pending, with no jobs yet.
    pub fn from_github(status: &Value, attempt: Option<i64>) -> Self {
        let run = &status["run"];
        let seen = run["attempt"].as_i64();
        if let (Some(want), Some(seen)) = (attempt, seen) {
            if seen < want {
                return Self {
                    status: "pending".into(),
                    jobs: BTreeMap::new(),
                    attempt: Some(want),
                };
            }
        }
        Self {
            status: github_status(&run["status"], &run["conclusion"]).into(),
            jobs: status["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|job| {
                    Some((
                        job["id"].as_i64()?,
                        Job {
                            name: job["name"].as_str().unwrap_or_default().to_string(),
                            status: github_status(&job["status"], &job["conclusion"]).into(),
                        },
                    ))
                })
                .collect(),
            attempt: seen.or(attempt),
        }
    }

    pub fn finished(&self) -> bool {
        gitlab::finished(&self.status)
    }
}

/// A GitHub run's or job's status and conclusion in GitLab's words. A run
/// waiting for someone to approve it is `manual`: nothing moves until a
/// person does something.
fn github_status(status: &Value, conclusion: &Value) -> &'static str {
    match (status.as_str(), conclusion.as_str()) {
        (Some("completed"), Some("success" | "neutral")) => "success",
        (Some("completed"), Some("cancelled")) => "canceled",
        (Some("completed"), Some("skipped" | "stale")) => "skipped",
        (Some("completed"), Some("action_required")) => "manual",
        (Some("completed"), _) => "failed",
        (Some("in_progress"), _) => "running",
        _ => "pending",
    }
}

/// What a pipeline did between two looks, and whether it is worth a push:
/// job results are recorded, the pipeline finishing, failing or stopping at
/// a manual job is pushed too. `noun` is what the forge calls it.
pub fn pipeline_changes(
    before: Option<&PipelineSnapshot>,
    now: &PipelineSnapshot,
    noun: &str,
) -> (Vec<String>, bool) {
    let mut said = Vec::new();
    for (id, job) in &now.jobs {
        let word = match job.status.as_str() {
            "success" => "passed",
            "failed" => "failed",
            "canceled" => "canceled",
            // A skipped job is what follows a failure; the failure is news.
            _ => continue,
        };
        if before.and_then(|b| b.jobs.get(id)).map(|j| &j.status) != Some(&job.status) {
            said.push(format!("`{}` {word}", job.name));
        }
    }
    if before.map(|b| &b.status) == Some(&now.status) {
        return (said, false);
    }
    let pipeline = match now.status.as_str() {
        "success" => format!("{noun} passed"),
        "failed" => format!("{noun} failed"),
        "canceled" => format!("{noun} canceled"),
        "skipped" => format!("{noun} skipped"),
        "manual" => {
            let waiting: Vec<String> = now
                .jobs
                .values()
                .filter(|job| job.status == "manual")
                .map(|job| format!("`{}`", job.name))
                .collect();
            if waiting.is_empty() {
                "waiting on a manual job".to_string()
            } else {
                format!("waiting on {} to be played", waiting.join(", "))
            }
        }
        _ => return (said, false),
    };
    said.push(pipeline);
    (said, true)
}

/// Who started a followed pipeline, as the call that reads it.
fn caller_of(row: &PipelineFollowRow) -> CallContext {
    match &row.session_id {
        Some(session_id) => CallContext::session(session_id, &row.channel, &row.node_id),
        None => CallContext::external(row.lane.clone(), &row.channel, &row.node_id),
    }
}

/// What a forge calls the thing being followed.
fn noun_of(provider: &str) -> &'static str {
    match provider {
        "github" => "run",
        _ => "pipeline",
    }
}

/// One look at a followed pipeline or run, with `before`'s attempt as the
/// least one a GitHub run must have reached.
async fn look_at_pipeline(
    tools: &Tools,
    ctx: &CallContext,
    provider: &str,
    project: &str,
    pipeline_id: i64,
    before: Option<&PipelineSnapshot>,
) -> Result<(PipelineSnapshot, Option<String>), String> {
    if provider == "github" {
        let status = github::call(
            &tools.broker,
            &tools.http,
            ctx,
            github::RUN_STATUS,
            &json!({ "repo": project, "run_id": pipeline_id }),
            None,
        )
        .await?;
        let url = status["run"]["url"].as_str().map(str::to_string);
        let attempt = before.and_then(|b| b.attempt);
        return Ok((PipelineSnapshot::from_github(&status, attempt), url));
    }
    let status = gitlab::call(
        &tools.broker,
        &tools.http,
        ctx,
        gitlab::PIPELINE_STATUS,
        &json!({ "project": project, "pipeline_id": pipeline_id }),
        None,
    )
    .await?;
    let url = status["web_url"].as_str().map(str::to_string);
    Ok((PipelineSnapshot::from_gitlab(&status), url))
}

/// After `pipeline_run`, `job_play`, `deploy`, `pipeline_retry`, `run_rerun`
/// or `run_dispatch` succeeded:
/// follow the pipeline or run it started for its caller, from what it looks
/// like now, and say so in the result.
pub async fn subscribe(
    tools: &Tools,
    ctx: &CallContext,
    name: &str,
    args: &Value,
    mut started: Value,
) -> Value {
    let Some(access) = tools.session.get() else {
        return started;
    };
    let (provider, project, pipeline_id) = match name {
        github::RUN_RERUN => ("github", &args["repo"], args["run_id"].as_i64()),
        // GitHub may not have said which run it started; then there is
        // nothing to follow.
        github::RUN_DISPATCH => ("github", &args["repo"], started["run_id"].as_i64()),
        gitlab::PIPELINE_RUN => ("gitlab", &args["project"], started["id"].as_i64()),
        gitlab::JOB_PLAY => ("gitlab", &args["project"], started["pipeline_id"].as_i64()),
        _ => ("gitlab", &args["project"], args["pipeline_id"].as_i64()),
    };
    let (Some(pipeline_id), Some(project)) = (pipeline_id, project.as_str()) else {
        return started;
    };
    // The baseline: what was already there when following began is not news.
    // A rerun's baseline is the attempt it started, not yet begun.
    let rerun = PipelineSnapshot {
        status: "pending".into(),
        attempt: started["attempt"].as_i64(),
        ..PipelineSnapshot::default()
    };
    let before = (name == github::RUN_RERUN).then_some(&rerun);
    let now = look_at_pipeline(tools, ctx, provider, project, pipeline_id, before)
        .await
        .ok();
    let snapshot = now
        .as_ref()
        .map(|(snapshot, _)| serde_json::to_value(snapshot).unwrap_or_default());
    let web_url = now.and_then(|(_, url)| url);
    let followed = access.store.follow_pipeline(&NewPipelineFollow {
        node_id: &ctx.node_id,
        channel: &ctx.channel,
        session_id: ctx.session_id(),
        lane: ctx.lane(),
        provider,
        project,
        pipeline_id,
        started_by: name,
        web_url: web_url.as_deref(),
        snapshot: snapshot.as_ref(),
        now_ms: now_ms(),
    });
    let id = match followed {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(%error, pipeline_id, "pipeline not followed");
            return started;
        }
    };
    access.manager.record_for(
        ctx,
        ek::PIPELINE_FOLLOW,
        Some(&id),
        json!({
            "provider": provider,
            "project": project,
            "pipeline_id": pipeline_id,
            "url": web_url,
            "started_by": name,
            "changes": ["following"],
        }),
    );
    if let Some(result) = started.as_object_mut() {
        let following = if provider == "github" {
            json!({
                "run_id": pipeline_id,
                "note": "The node follows this run: each job result is recorded and the \
                         operator is told when it finishes or fails. run_wait waits for it \
                         here, given the attempt when a rerun started one.",
            })
        } else {
            json!({
                "pipeline_id": pipeline_id,
                "note": "The node follows this pipeline: each job result is recorded and the \
                         operator is told when it finishes, fails or stops at a manual job. \
                         pipeline_wait waits for it here.",
            })
        };
        result.insert("following".into(), following);
    }
    started
}

/// What one pass found for one pipeline.
#[derive(Debug, Clone, Serialize)]
pub struct FollowedPipeline {
    pub id: String,
    pub pipeline_id: i64,
    pub changes: Vec<String>,
    pub pushed: bool,
}

/// Look at every pipeline this node follows, record what moved, push what
/// the operator should know, and return it.
pub async fn tick_pipelines(tools: &Tools) -> Vec<FollowedPipeline> {
    let Some(access) = tools.session.get() else {
        return Vec::new();
    };
    let store = &access.store;
    let manager = &access.manager;
    let followed = store
        .pipelines_followed(manager.node_id())
        .unwrap_or_default();
    let mut out = Vec::new();
    for row in followed {
        let ctx = caller_of(&row);
        if now_ms() - row.changed_ms > PIPELINE_STALE.as_millis() as i64 {
            let _ = store.pipeline_follow_drop(&row.id);
            manager.record_for(
                &ctx,
                ek::PIPELINE_FOLLOW,
                Some(&row.id),
                json!({
                    "provider": row.provider,
                    "project": row.project,
                    "pipeline_id": row.pipeline_id,
                    "url": row.web_url,
                    "changes": ["no longer followed: nothing moved in a day"],
                }),
            );
            continue;
        }
        let before: Option<PipelineSnapshot> = row
            .snapshot
            .clone()
            .and_then(|snapshot| serde_json::from_value(snapshot).ok());
        let now = match look_at_pipeline(
            tools,
            &ctx,
            &row.provider,
            &row.project,
            row.pipeline_id,
            before.as_ref(),
        )
        .await
        {
            Ok((now, _)) => now,
            Err(error) => {
                tracing::debug!(pipeline = %row.id, %error, "pipeline not read");
                continue;
            }
        };
        let moved = before.as_ref() != Some(&now);
        let noun = noun_of(&row.provider);
        let (said, push) = pipeline_changes(before.as_ref(), &now, noun);
        let snapshot = serde_json::to_value(&now).unwrap_or_default();
        if let Err(error) =
            store.pipeline_follow_seen(&row.id, &snapshot, moved, now.finished(), now_ms())
        {
            tracing::warn!(pipeline = %row.id, %error, "pipeline look not kept");
            continue;
        }
        if said.is_empty() {
            continue;
        }
        manager.record_for(
            &ctx,
            ek::PIPELINE_FOLLOW,
            Some(&row.id),
            json!({
                "provider": row.provider,
                "project": row.project,
                "pipeline_id": row.pipeline_id,
                "url": row.web_url,
                "status": now.status,
                "changes": said,
            }),
        );
        if push && crate::notify::channel_pushes(store, &row.channel) {
            let notification = crate::notify::Notification::pipeline(
                row.session_id.as_deref(),
                format!("{} {noun} {}", row.project, row.pipeline_id),
                said.join(" · "),
                &row.id,
            );
            let devices = store.push_subscriptions_live(now_ms()).unwrap_or_default();
            for device in devices {
                crate::notify::deliver(store, manager.cfg(), &device, &notification, now_ms())
                    .await;
            }
        }
        out.push(FollowedPipeline {
            id: row.id.clone(),
            pipeline_id: row.pipeline_id,
            changes: said,
            pushed: push,
        });
    }
    out
}

/// Follow every request this node opened and every pipeline an agent
/// started, for as long as it runs.
pub async fn run(tools: Arc<Tools>) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        tick(&tools).await;
        tick_pipelines(&tools).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_up_is_for_a_failure_on_the_published_head_once_nothing_runs() {
        let mut now = snap("open", false, &[("node", "failed"), ("spa", "passed")], 0);
        now.head_sha = Some("abc".into());
        now.checks_sha = Some("abc".into());
        assert_eq!(failed_on_published(&now, "abc", &[]), ["node"]);
        assert!(
            failed_on_published(&now, "def", &[]).is_empty(),
            "another commit"
        );
        assert!(failed_on_published(&now, "abc", &["spa".into()]).is_empty());
        let mut running = now.clone();
        running.checks.insert("e2e".into(), "pending".into());
        assert!(failed_on_published(&running, "abc", &[]).is_empty());
        let mut closed = now.clone();
        closed.state = "closed".into();
        assert!(failed_on_published(&closed, "abc", &[]).is_empty());

        let policy = FollowUpPolicy::of(&json!({}));
        assert!(!policy.ci, "off by default");
        assert_eq!(policy.max, 2);
        let policy = FollowUpPolicy::of(&json!({ "follow_up": { "ci": true, "max": 3 } }));
        assert!(policy.ci);
        assert_eq!(policy.max, 3);

        let text = follow_up_prompt(
            "r1",
            Some("https://github.test/o/r/pull/7"),
            "abcdef0123456789",
            &["node".into()],
            Some("error[E0308]: mismatched types"),
            1,
            2,
        );
        assert!(
            text.contains("CI failed on `node` at abcdef012345"),
            "{text}"
        );
        assert!(text.contains("follow-up 1 of 2"), "{text}");
        assert!(text.contains("error[E0308]"), "{text}");
        assert!(text.contains("review_id r1"), "{text}");
    }

    fn snap(state: &str, draft: bool, checks: &[(&str, &str)], comments: u64) -> Snapshot {
        Snapshot {
            state: state.into(),
            draft,
            checks: checks
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            decision: None,
            comments,
            ..Default::default()
        }
    }

    #[test]
    fn each_change_is_named() {
        let before = snap("open", true, &[("node", "pending"), ("spa", "passed")], 1);
        let now = snap("open", false, &[("node", "failed"), ("spa", "passed")], 3);
        assert_eq!(
            changes(&before, &now),
            ["marked ready", "CI failed on `node`", "2 new comments"]
        );
        let fixed = snap("open", false, &[("node", "passed"), ("spa", "passed")], 3);
        assert_eq!(changes(&now, &fixed), ["CI passed"]);
        // A failure already reported is not reported again.
        assert!(changes(&now, &now).is_empty());
        let mut approved = fixed.clone();
        approved.decision = Some("approved".into());
        approved.state = "merged".into();
        assert_eq!(changes(&fixed, &approved), ["merged", "approved"]);
        assert!(approved.closed());
    }

    #[test]
    fn a_reviewer_asking_again_is_a_new_round() {
        let mut first = snap("open", false, &[], 2);
        first.decision = Some("changes_requested".into());
        first.changes_requested_ms = Some(10);
        let mut again = first.clone();
        again.changes_requested_ms = Some(20);
        assert_eq!(changes(&first, &again), ["changes requested"]);
        // A look from before the time was recorded is no round.
        let mut older = first.clone();
        older.changes_requested_ms = None;
        assert!(changes(&older, &again).is_empty());
    }

    #[test]
    fn a_forges_status_reads_as_one_snapshot() {
        let github = Snapshot::from_github(&json!({
            "state": "closed", "merged": true, "draft": false, "comments": 2,
            "review_decision": "APPROVED", "reviews": [{}, {}],
            "checks": { "runs": [
                { "name": "test", "status": "completed", "conclusion": "failure" },
                { "name": "lint", "status": "in_progress", "conclusion": null },
            ]},
        }));
        assert_eq!(github.state, "merged");
        assert_eq!(github.checks["test"], "failed");
        assert_eq!(github.checks["lint"], "pending");
        assert_eq!(github.decision.as_deref(), Some("approved"));
        assert_eq!(github.comments, 4);
        assert_eq!(github.commented_ms, None);
        let asked = Snapshot::from_github(&json!({
            "state": "open", "comments": 1, "last_comment_at": "2026-10-26T12:00:03Z",
            "review_decision": "changes_requested", "reviews": [
                { "user": "a", "state": "CHANGES_REQUESTED", "submitted_at": "2026-10-26T12:00:01Z" },
                { "user": "b", "state": "COMMENTED", "submitted_at": "2026-10-26T12:00:02Z" },
            ],
        }));
        let at = |s: &str| crate::session::exhaustion::rfc3339_ms(s);
        assert_eq!(asked.changes_requested_ms, at("2026-10-26T12:00:01Z"));
        assert_eq!(asked.commented_ms, at("2026-10-26T12:00:03Z"));
        let gitlab = Snapshot::from_gitlab(&json!({
            "state": "opened", "draft": true, "pipeline": "failed", "notes": 5, "approved": false,
            "last_note_at": "2026-10-26T12:00:04.123Z",
        }));
        assert_eq!(gitlab.commented_ms, at("2026-10-26T12:00:04.123Z"));
        assert_eq!(gitlab.state, "open");
        assert!(gitlab.draft);
        assert_eq!(gitlab.checks["pipeline"], "failed");
        assert_eq!(gitlab.decision, None);
    }

    fn pipeline(status: &str, jobs: &[(i64, &str, &str)]) -> PipelineSnapshot {
        PipelineSnapshot {
            status: status.into(),
            jobs: jobs
                .iter()
                .map(|(id, name, status)| {
                    (
                        *id,
                        Job {
                            name: name.to_string(),
                            status: status.to_string(),
                        },
                    )
                })
                .collect(),
            attempt: None,
        }
    }

    #[test]
    fn a_pipelines_job_results_are_recorded_and_its_end_is_pushed() {
        let started = pipeline(
            "running",
            &[(1, "build", "running"), (2, "test", "created")],
        );
        let built = pipeline(
            "running",
            &[(1, "build", "success"), (2, "test", "running")],
        );
        assert_eq!(
            pipeline_changes(Some(&started), &built, "pipeline"),
            (vec!["`build` passed".to_string()], false)
        );
        let failed = pipeline(
            "failed",
            &[
                (1, "build", "success"),
                (2, "test", "failed"),
                (3, "deploy", "skipped"),
            ],
        );
        assert_eq!(
            pipeline_changes(Some(&built), &failed, "pipeline"),
            (
                vec!["`test` failed".to_string(), "pipeline failed".to_string()],
                true
            )
        );
        assert!(failed.finished());
        let stopped = pipeline(
            "manual",
            &[(1, "build", "success"), (4, "staging", "manual")],
        );
        assert_eq!(
            pipeline_changes(Some(&built), &stopped, "pipeline"),
            (vec!["waiting on `staging` to be played".to_string()], true)
        );
        // Nothing moved, nothing said.
        assert_eq!(
            pipeline_changes(Some(&built), &built, "pipeline"),
            (vec![], false)
        );
        // Without a baseline every result so far is news.
        assert_eq!(
            pipeline_changes(None, &built, "pipeline").0,
            ["`build` passed"]
        );
    }

    #[test]
    fn a_github_run_reads_as_a_pipeline_from_the_attempt_followed() {
        let run = |attempt: i64, status: &str, conclusion: Value, jobs: Value| {
            json!({
                "run": { "attempt": attempt, "status": status, "conclusion": conclusion },
                "jobs": jobs,
            })
        };
        // Right after a rerun the run still reads as the attempt before it.
        let stale = run(
            1,
            "completed",
            json!("failure"),
            json!([{ "id": 1, "name": "test", "status": "completed", "conclusion": "failure" }]),
        );
        let waiting = PipelineSnapshot::from_github(&stale, Some(2));
        assert_eq!(waiting.status, "pending");
        assert!(waiting.jobs.is_empty());
        assert!(!waiting.finished());
        assert_eq!(waiting.attempt, Some(2));

        let running = PipelineSnapshot::from_github(
            &run(
                2,
                "in_progress",
                Value::Null,
                json!([
                    { "id": 3, "name": "lint", "status": "completed", "conclusion": "success" },
                    { "id": 4, "name": "test", "status": "in_progress", "conclusion": null },
                ]),
            ),
            waiting.attempt,
        );
        assert_eq!(running.status, "running");
        assert_eq!(
            pipeline_changes(Some(&waiting), &running, "run"),
            (vec!["`lint` passed".to_string()], false)
        );
        let failed = PipelineSnapshot::from_github(
            &run(
                2,
                "completed",
                json!("failure"),
                json!([
                    { "id": 3, "name": "lint", "status": "completed", "conclusion": "success" },
                    { "id": 4, "name": "test", "status": "completed", "conclusion": "timed_out" },
                ]),
            ),
            running.attempt,
        );
        assert!(failed.finished());
        assert_eq!(
            pipeline_changes(Some(&running), &failed, "run"),
            (
                vec!["`test` failed".to_string(), "run failed".to_string()],
                true
            )
        );
    }

    #[test]
    fn the_number_is_read_from_the_url() {
        assert_eq!(number_of("https://github.com/o/r/pull/12"), Some(12));
        assert_eq!(
            number_of("https://gitlab.com/g/p/-/merge_requests/7/"),
            Some(7)
        );
        assert_eq!(number_of("https://forge/x"), None);
    }
}
