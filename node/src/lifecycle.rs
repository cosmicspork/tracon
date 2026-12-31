//! How a piece of work goes on: an ended attempt carried on from its
//! workspace, and what a session is linked to.
//!
//! Nothing here derives a next step: the interface offers a small fixed set
//! of actions by the session's state.

use serde::Serialize;

use crate::plans::Plan;
use crate::session::state::{EndReason, SessionState};
use crate::store::{SessionRow, Store, StoreError};

type Result<T> = std::result::Result<T, StoreError>;

/// Everything a session's lineage is linked to, as recorded: no next step,
/// nothing derived.
#[derive(Debug, Serialize)]
pub struct Links {
    pub channel: String,
    /// The lineage's plan.
    pub plan: Option<Plan>,
    pub sessions: Vec<LinkedSession>,
    pub reviews: Vec<LinkedReview>,
    /// The latest session's branch.
    pub branch: Option<String>,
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

/// The links of a session: its lineage's. `None` when there is no such
/// session.
pub fn links(store: &Store, session: &str) -> Result<Option<Links>> {
    let sessions = store.session_lineage(session)?;
    let (Some(first), Some(last)) = (sessions.first(), sessions.last()) else {
        return Ok(None);
    };
    let channel = first.channel.clone();
    let plan = crate::plans::find(store, &last.id)?;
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

/// Continue the work from an ended or suspended attempt: a new session on the same workspace and branch,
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
    // A plan session that finished its phase left a plan to execute: carrying
    // it on executes the plan rather than planning again.
    let plan = if old.phase == Phase::Plan.as_str()
        && old.end_reason.as_deref() == Some(EndReason::PhaseDone.as_str())
    {
        crate::plans::find(store, &old.id)?
    } else {
        None
    };
    let workspace_id = old
        .repo_path
        .strip_prefix("workspace://")
        .unwrap_or(&old.id)
        .to_string();
    let carried = store.carried_reviews(&old.id)?;
    let published = store.session_publications(&old.id)?;
    let spec = NewSession {
        origin: None,
        channel: old.channel.clone(),
        repo_path: old.repo_path.clone(),
        branch: Some(ctx.branch().to_string()),
        base: None,
        model: model.unwrap_or_else(|| old.model.clone()),
        budget_tokens: Some(budget),
        initial_prompt: Some(handoff(
            &ctx,
            node_note.as_deref(),
            plan.as_ref(),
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
    plan: Option<&Plan>,
    carried: &[crate::store::ReviewRow],
    published: &[(String, String)],
) -> String {
    let old = &ctx.old;
    if plan.is_some() {
        let why = format!(
            "Carry out the plan session {} wrote. Your orientation carries the plan, and `{}` returns it whole. \
             Commit the work in the worktree and call `submit_review` when it is ready.",
            old.id,
            crate::mcp::plan::READ,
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
        Some("merged") => "ended once its change merged".to_string(),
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
