//! Plans: what a plan session writes, and the execute session after it
//! reads.
//!
//! A plan belongs to the session that wrote it (`store::session_plan`) and is
//! found again along the lineage: a session's own plan, or that of the
//! nearest session it continues. A session picked up on a task rather than
//! continued finds the latest plan a session of that task wrote. A plan an
//! older release wrote as the document `plan-<item id>` is still read, for an
//! item whose `phase_plan_slug` names it; nothing writes that slug now.

use serde::Serialize;
use tracon_sync::work::WorkItem;

use crate::store::session_plan::SessionPlanRow;
use crate::store::{Store, StoreError};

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

impl Plan {
    /// How an execute session reads the whole of it: `plan_read`, or
    /// `doc_read` for a document.
    pub fn read_with(&self) -> String {
        match &self.slug {
            Some(slug) => format!("`doc_read` for `{slug}`"),
            None => format!("`{}`", crate::mcp::plan::READ),
        }
    }
}

/// The plan of the item: the latest a session of it wrote, or an older
/// release's document.
pub fn of_item(store: &Store, item: &WorkItem) -> Result<Option<Plan>> {
    if let Some(row) = store.item_plan(&item.id)? {
        return Ok(Some(row.into()));
    }
    let Some(slug) = item.phase_plan_slug.as_deref() else {
        return Ok(None);
    };
    Ok(store.doc_get(&item.channel, slug)?.map(|doc| Plan {
        session: None,
        slug: Some(doc.slug),
        hash: doc.hash,
        body: doc.body,
    }))
}

/// The plan a session is to work from: its lineage's, else its item's.
/// `session` may be the one a new session will continue.
pub fn find(store: &Store, session: Option<&str>, item: Option<&str>) -> Result<Option<Plan>> {
    if let Some(row) = match session {
        Some(id) => store.lineage_plan(id)?,
        None => None,
    } {
        return Ok(Some(row.into()));
    }
    match item.map(|id| store.work_get(id)).transpose()?.flatten() {
        Some(item) => of_item(store, &item),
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
        serde_json::json!({
            "hash": row.hash, "body": row.body, "work_item_id": session.work_item_id,
        }),
    );
    manager.phase_done(&session.id).await;
    Ok(row.into())
}
