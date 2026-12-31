//! Plans: what a plan session writes, and the execute session after it
//! reads.
//!
//! A plan belongs to the session that wrote it (`store::session_plan`) and is
//! found again along the lineage: a session's own plan, or that of the
//! nearest session it continues. Work an older release started on a task it
//! kept (`store::tasks`) finds that task's plan too: the latest a session of
//! it wrote, or the document `plan-<task id>` from before plans belonged to a
//! session.

use serde::Serialize;

use crate::store::session_plan::SessionPlanRow;
use crate::store::{tasks::StoredTask, Store, StoreError};

type Result<T> = std::result::Result<T, StoreError>;

/// The longest plan `plan_write` takes, in bytes. It is mirrored to the
/// channel's nodes in one frame, and an execute session is told all of it up
/// to `orientation::PLAN_CHARS`.
pub const MAX_BYTES: usize = 256 * 1024;

/// A plan as it is found: where it is, its hash and its words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// The session that wrote it. `None` for an older release's document.
    pub session: Option<String>,
    /// The document an older release wrote it as.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub hash: String,
    #[serde(skip)]
    pub body: String,
}

impl From<SessionPlanRow> for Plan {
    fn from(row: SessionPlanRow) -> Self {
        Self {
            session: Some(row.session_id),
            slug: None,
            hash: row.hash,
            body: row.body,
        }
    }
}

/// The plan of a stored task: the latest a session of it wrote, or an older
/// release's document.
pub fn of_task(store: &Store, task: &StoredTask) -> Result<Option<Plan>> {
    if let Some(row) = store.item_plan(&task.id)? {
        return Ok(Some(row.into()));
    }
    let Some(slug) = task.plan_slug.as_deref() else {
        return Ok(None);
    };
    Ok(store.doc_get(&task.channel, slug)?.map(|doc| Plan {
        session: None,
        slug: Some(doc.slug),
        hash: doc.hash,
        body: doc.body,
    }))
}

/// The plan `session` is to work from: its lineage's, else that of the task
/// an older release started the work on. `session` may be the one a new
/// session will continue.
pub fn find(store: &Store, session: &str) -> Result<Option<Plan>> {
    if let Some(row) = store.lineage_plan(session)? {
        return Ok(Some(row.into()));
    }
    match store.session_task(session)? {
        Some(task) => of_task(store, &task),
        None => Ok(None),
    }
}

/// Record the plan a plan session wrote, replacing what it wrote before, and
/// end its phase once this turn is over.
pub async fn write(
    manager: &crate::session::Manager,
    session: &crate::store::SessionRow,
    body: &str,
) -> std::result::Result<Plan, String> {
    if body.trim().is_empty() {
        return Err("the plan is empty".into());
    }
    if body.len() > MAX_BYTES {
        return Err(format!(
            "the plan is {} bytes; a plan is at most {MAX_BYTES}",
            body.len()
        ));
    }
    let row = SessionPlanRow::new(&session.id, body, crate::store::now_ms());
    manager
        .store()
        .put_session_plan(&row)
        .map_err(|e| e.to_string())?;
    // The body rides on the event: it is how the channel's other nodes learn
    // the plan (`Store::append_mirrored_event`).
    manager.record_event(
        &session.id,
        crate::session::state::event_kind::PLAN_ARTIFACT,
        serde_json::json!({ "hash": row.hash, "body": row.body }),
    );
    manager.phase_done(&session.id).await;
    Ok(row.into())
}
