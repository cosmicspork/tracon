//! How a piece of work goes on and ends: an ended attempt carried on from
//! its workspace, a task closed by the operator, and a task closed because
//! its change merged; and what a session or a task is linked to.
//!
//! A task ends when its change merges or when the operator closes it,
//! nothing else. Nothing here derives a next step: the interface offers a
//! small fixed set of actions by the session's or the task's state.

use serde::Serialize;
use tracon_sync::work::WorkItem;

use crate::session::state::{EndReason, SessionState};
use crate::store::{SessionRow, Store, StoreError};

type Result<T> = std::result::Result<T, StoreError>;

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

/// What the links are of.
#[derive(Debug, Clone)]
pub enum Subject {
    Item(String),
    Session(String),
}

/// Everything a session or a task is linked to, as recorded: no next step,
/// nothing derived. A session that belongs to a task is linked as that
/// task's work; a plain session as its lineage.
#[derive(Debug, Serialize)]
pub struct Links {
    pub channel: String,
    pub task: Option<LinkedTask>,
    /// The task's plan document, when it is there.
    pub plan: Option<String>,
    pub sessions: Vec<LinkedSession>,
    pub reviews: Vec<LinkedReview>,
    /// The latest session's branch.
    pub branch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LinkedTask {
    pub id: String,
    pub title: String,
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct LinkedSession {
    pub id: String,
    pub phase: String,
    pub state: String,
    pub end_reason: Option<String>,
    pub continued_from: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct LinkedReview {
    pub id: String,
    pub title: String,
    pub state: String,
    pub session_id: Option<String>,
    pub created_ms: i64,
    /// The pull or merge request it was published as.
    pub url: Option<String>,
    /// That request's state on the forge, as following last saw it.
    pub forge_state: Option<String>,
}

/// The links of a task, or of a session (its task's, when it has one).
/// `None` when there is no such task or session.
pub fn links(store: &Store, subject: &Subject) -> Result<Option<Links>> {
    let (item, sessions) = match subject {
        Subject::Item(id) => {
            let Some(item) = store.work_get(id)? else {
                return Ok(None);
            };
            let sessions = store.sessions_of_work_item(id)?;
            (Some(item), sessions)
        }
        Subject::Session(id) => {
            let lineage = store.session_lineage(id)?;
            if lineage.is_empty() {
                return Ok(None);
            }
            match lineage.iter().find_map(|a| a.work_item_id.clone()) {
                Some(item_id) => return links(store, &Subject::Item(item_id)),
                None => (None, lineage),
            }
        }
    };
    let channel = match (&item, sessions.first()) {
        (Some(item), _) => item.channel.clone(),
        (None, Some(first)) => first.channel.clone(),
        (None, None) => return Ok(None),
    };
    let plan = match &item {
        Some(item) => written_plan(store, item)?,
        None => None,
    };
    let ids: Vec<String> = sessions.iter().map(|s| s.id.clone()).collect();
    let mut reviews = Vec::new();
    for r in store.reviews_of_sessions(&ids)? {
        let url = r
            .publish_result
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string);
        let forge_state = match &url {
            Some(_) => crate::follow::forge_state(store, &r)?
                .and_then(|forge| forge["state"].as_str().map(str::to_string)),
            None => None,
        };
        reviews.push(LinkedReview {
            title: r.approved_title().to_string(),
            id: r.id,
            state: r.state,
            session_id: r.session_id,
            created_ms: r.created_ms,
            url,
            forge_state,
        });
    }
    reviews.sort_by_key(|r| r.created_ms);
    Ok(Some(Links {
        channel,
        task: item.as_ref().map(|i| LinkedTask {
            id: i.id.clone(),
            title: i.title.clone(),
            state: i.state.clone(),
        }),
        plan,
        branch: sessions
            .last()
            .map(|s| s.branch.clone())
            .filter(|b| !b.is_empty()),
        sessions: sessions
            .into_iter()
            .map(|s| LinkedSession {
                id: s.id,
                phase: s.phase,
                state: s.state,
                end_reason: s.end_reason,
                continued_from: s.continued_from,
                created_ms: s.created_ms,
            })
            .collect(),
        reviews,
    }))
}

/// What an operator asks for when they carry the work on.
#[derive(Debug, Default)]
pub struct CarryOn {
    /// The ended attempt to carry on from.
    pub session_id: String,
    /// Another model or harness for the new attempt. Absent: the old
    /// attempt's model, and its harness when the model is unchanged.
    pub model: Option<String>,
    pub harness: Option<String>,
    /// The runtime the new attempt executes on, of those its node offers.
    /// Absent or empty: the node's placement rules decide
    /// (`NewSession::execute_on`).
    pub execute_on: Option<crate::provider::ProviderKind>,
    /// The new attempt's token budget. Absent: what the old attempt had left
    /// of its own; an attempt that spent its budget needs one named.
    pub budget_tokens: Option<i64>,
    /// What the node tells the new attempt after the handoff: the failed
    /// check it follows up (`crate::follow::follow_up`). Never the operator's:
    /// they type a new direction in the message box once it runs.
    pub node_note: Option<String>,
    /// What carries it on: the operator, unless the node does it itself
    /// (following up a failed check, `crate::follow::follow_up`). Never
    /// read from a request.
    pub started_by: crate::session::StartedBy,
}

/// Continue the work from an ended or suspended attempt: a new session on the same workspace, branch and item,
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
    // Cut off rather than ended: carried on in place, in its own
    // conversation, unless the operator asks for another model or harness.
    let interrupted = [
        EndReason::NodeRestart,
        EndReason::ProviderExhausted,
        EndReason::HarnessDied,
    ]
    .iter()
    .any(|r| old.end_reason.as_deref() == Some(r.as_str()));
    let node_note = ask.node_note.filter(|n| !n.trim().is_empty());
    if (suspended || interrupted) && node_note.is_none() && model.is_none() && !named_harness {
        return manager
            .continue_interrupted_held(&held, &old.id, ask.budget_tokens)
            .await;
    }
    let budget = crate::session::successor_budget(&old, ask.budget_tokens)?;
    let ctx = manager.handoff_context(&old).await;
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
        branch: Some(ctx.branch().to_string()),
        base: None,
        work_item_id: old.work_item_id.clone(),
        model: model.unwrap_or_else(|| old.model.clone()),
        budget_tokens: Some(budget),
        initial_prompt: Some(handoff(
            &ctx,
            node_note.as_deref(),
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
        project_id: old.project_id.clone(),
    };
    let row = manager.create(spec).await?;
    manager.carry_starter(&old, &row);
    if suspended {
        manager.hand_over_suspended(&old.id, &row.id).await?;
    }
    Ok(row)
}

/// The new attempt's first prompt: what it continues, how that ended, and
/// that it inherits the workspace and nothing else, then what the node has
/// to tell it, `node_note`. After a written plan, `plan` names it and the
/// new attempt is told to carry it out. Either way it is told about each
/// review it takes over, `carried`, and where the old one's work was
/// `published`.
fn handoff(
    ctx: &crate::session::handoff::Context,
    node_note: Option<&str>,
    plan: Option<&str>,
    carried: &[crate::store::ReviewRow],
    published: &[(String, String)],
) -> String {
    let old = &ctx.old;
    if let Some(slug) = plan {
        let item = old.work_item_id.as_deref().unwrap_or_default();
        let why = format!(
            "Carry out work item {item} by the plan session {} wrote for it: document \
             `{slug}`. Your orientation carries it, and `doc_read` returns it whole. Commit the \
             work in the worktree and call `submit_review` when it is ready.",
            old.id,
        );
        let mut note = ctx.prompt(&why);
        note.push_str(&crate::session::carried_note(carried));
        if let Some(told) = node_note {
            note.push_str(&format!("\n\n{told}"));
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
    let mut note = ctx.prompt(&format!(
        "This session continues session {}, which {ended}.",
        old.id
    ));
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
    if let Some(told) = node_note {
        note.push_str(&format!("\n\n{told}"));
    }
    note
}

/// Close the task, whatever state it is in: the operator's call. The item
/// closes and the session holding it ends: a live one once its turn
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

/// Close an item whose work has landed: its change merged. The session holding it ends as it does when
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

/// Close every open task whose change has merged: before #1585 a task could
/// be set to wait for the operator's acceptance after its merge, and that
/// step is gone. Each closes as a merge closes it, `land`, and the session
/// holding it ends with "its change merged". Run once as the node starts.
pub async fn close_merged(manager: &crate::session::Manager) {
    let items = match manager.store().work_open_merged() {
        Ok(items) => items,
        Err(error) => {
            tracing::warn!(%error, "merged tasks were not read");
            return;
        }
    };
    for item in items {
        let id = item.id.clone();
        match land(manager, item, "its change merged").await {
            Ok(Some(_)) => tracing::info!(item = %id, "closed: its change had merged"),
            Ok(None) => {}
            Err(error) => tracing::warn!(item = %id, %error, "the merged task was not closed"),
        }
    }
}
