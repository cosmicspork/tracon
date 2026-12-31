//! The tasks an older release kept, read only.
//!
//! The node kept a work ledger until tasks moved to Workboard. What it stored
//! stays in `work_item` on this node alone: nothing writes a row, a change to
//! one from an older peer is dropped (`tracon_sync::RETIRED_TABLES`), and
//! `tracon work export` prints them all. A session an older release started
//! on a task still names it on its row, and work carried on from that
//! session is told what the task said and reads its plan.

use rusqlite::{OptionalExtension, Row};
use serde_json::{json, Value};

use super::{Result, Store};

/// A stored task, as far as anything here still reads one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTask {
    pub id: String,
    pub channel: String,
    pub title: String,
    pub body: String,
    pub state: String,
    /// The document an older release wrote its plan as.
    pub plan_slug: Option<String>,
}

impl StoredTask {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            channel: r.get("channel")?,
            title: r.get("title")?,
            body: r.get("body")?,
            state: r.get("state")?,
            plan_slug: r.get("phase_plan_slug")?,
        })
    }
}

impl Store {
    pub fn stored_task(&self, id: &str) -> Result<Option<StoredTask>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM work_item WHERE id = ?1 AND deleted = 0",
                [id],
                StoredTask::from_row,
            )
            .optional()?)
    }

    /// The task `session`'s work began on: the one its row names, or that of
    /// the nearest session it continues.
    pub fn session_task(&self, session: &str) -> Result<Option<StoredTask>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "WITH RECURSIVE up(id, depth) AS (
                     SELECT ?1, 0
                     UNION
                     SELECT s.continued_from, up.depth + 1
                       FROM session s JOIN up ON s.id = up.id
                      WHERE s.continued_from IS NOT NULL AND up.depth < 1000
                 )
                 SELECT w.* FROM up JOIN session s ON s.id = up.id
                   JOIN work_item w ON w.id = s.work_item_id AND w.deleted = 0
                  ORDER BY up.depth LIMIT 1",
                [session],
                StoredTask::from_row,
            )
            .optional()?)
    }

    /// Every task of every channel this node holds, closed ones included and
    /// deleted ones not, oldest first: what `tracon work export` prints.
    /// Each has its project whole and its dependencies by id, so it reads on
    /// its own where the node is not.
    pub fn work_export(&self) -> Result<Vec<Value>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT w.*, p.name AS project_name, p.remote_url AS project_remote,
                    (SELECT s.id FROM session s
                      WHERE s.work_item_id = w.id AND s.phase != 'review'
                        AND s.state NOT IN ('closed', 'killed_budget', 'failed')
                      ORDER BY s.created_ms LIMIT 1) AS holder
               FROM work_item w LEFT JOIN project p ON p.id = w.project_id
              WHERE w.deleted = 0 ORDER BY w.created_ms, w.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let text = |column: &str| r.get::<_, Option<String>>(column);
                let deps: String = r.get("deps_json")?;
                let (name, remote) = (text("project_name")?, text("project_remote")?);
                let change_state = text("change_state")?;
                Ok(json!({
                    "id": text("id")?,
                    "channel": text("channel")?,
                    "title": text("title")?,
                    "body": text("body")?,
                    "state": text("state")?,
                    "priority": r.get::<_, i64>("priority")?,
                    "project": text("project_id")?.map(|id| json!({
                        "id": id, "name": name, "repo_remote": remote,
                    })),
                    "deps": serde_json::from_str::<Vec<String>>(&deps).unwrap_or_default(),
                    "holder": text("holder")?,
                    "change": text("change_url")?.map(|url| json!({
                        "url": url, "state": change_state,
                    })),
                    "created_ms": r.get::<_, i64>("created_ms")?,
                    "updated_ms": r.get::<_, i64>("updated_ms")?,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
