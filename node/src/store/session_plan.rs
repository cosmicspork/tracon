//! The plan a plan session wrote (`plan_write`): one per session, replaced
//! when it is written again.
//!
//! A row belongs to the session that wrote it, on whichever node that ran. A
//! peer learns a plan from the session's own `plan_artifact` event, which it
//! mirrors like any other ([`Store::append_mirrored_event`]).

use rusqlite::{params, Connection, OptionalExtension, Row};

use super::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPlanRow {
    pub session_id: String,
    /// Markdown, as the agent wrote it.
    pub body: String,
    pub hash: String,
    pub written_ms: i64,
}

impl SessionPlanRow {
    pub fn new(session_id: &str, body: &str, written_ms: i64) -> Self {
        Self {
            session_id: session_id.to_string(),
            body: body.to_string(),
            hash: crate::corpus::hash_body(body),
            written_ms,
        }
    }

    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            session_id: row.get("session_id")?,
            body: row.get("body")?,
            hash: row.get("hash")?,
            written_ms: row.get("written_ms")?,
        })
    }
}

/// Keep `row` as its session's plan, unless a later one is already kept: a
/// peer's events can be backfilled after newer ones arrived.
pub(super) fn put(conn: &Connection, row: &SessionPlanRow) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO session_plan (session_id, body, hash, written_ms) VALUES (?1,?2,?3,?4)
         ON CONFLICT(session_id) DO UPDATE SET
             body = excluded.body, hash = excluded.hash, written_ms = excluded.written_ms
          WHERE excluded.written_ms >= session_plan.written_ms",
        params![row.session_id, row.body, row.hash, row.written_ms],
    )?;
    Ok(())
}

/// Copy each `plan-<item>` document onto the item's latest plan session that
/// wrote it, so a plan written before plans moved to the session is found
/// there. The document stays, and still serves an item no session of which is
/// known here to have written it.
pub(super) fn copy_plan_documents(conn: &Connection) -> rusqlite::Result<()> {
    // The replicated tables are installed after the numbered migrations, so
    // a new store has none yet, and nothing to copy.
    let ready: i64 = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM pragma_table_info('work_item')
                  WHERE name = 'phase_plan_slug')
              * (SELECT COUNT(*) FROM pragma_table_info('document') WHERE name = 'body')",
        [],
        |r| r.get(0),
    )?;
    if ready == 0 {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, d.body, d.updated_ms
           FROM work_item w
           JOIN document d ON d.channel = w.channel AND d.slug = w.phase_plan_slug
            AND d.deleted = 0
           JOIN session s ON s.id = (
                SELECT p.id FROM session p
                 WHERE p.work_item_id = w.id AND p.phase = 'plan'
                   AND EXISTS (SELECT 1 FROM event e
                                WHERE e.session_id = p.id AND e.kind = 'plan_artifact')
                 ORDER BY p.created_ms DESC, p.id DESC LIMIT 1)
          WHERE w.deleted = 0",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SessionPlanRow::new(
                &r.get::<_, String>(0)?,
                &r.get::<_, String>(1)?,
                r.get(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for row in rows {
        put(conn, &row)?;
    }
    Ok(())
}

impl Store {
    pub fn put_session_plan(&self, row: &SessionPlanRow) -> Result<()> {
        Ok(put(&self.conn.lock().unwrap(), row)?)
    }

    /// The plan `session` itself wrote.
    pub fn session_plan(&self, session: &str) -> Result<Option<SessionPlanRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM session_plan WHERE session_id = ?1",
                [session],
                SessionPlanRow::from_row,
            )
            .optional()?)
    }

    /// The plan of `session`'s lineage: its own, or that of the nearest
    /// session it continues, through any number of continuations.
    pub fn lineage_plan(&self, session: &str) -> Result<Option<SessionPlanRow>> {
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
                 SELECT p.* FROM session_plan p JOIN up ON up.id = p.session_id
                  ORDER BY up.depth LIMIT 1",
                [session],
                SessionPlanRow::from_row,
            )
            .optional()?)
    }

    /// The latest plan a session of this item wrote.
    pub fn item_plan(&self, work_item_id: &str) -> Result<Option<SessionPlanRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT p.* FROM session_plan p JOIN session s ON s.id = p.session_id
                  WHERE s.work_item_id = ?1
                  ORDER BY p.written_ms DESC, p.session_id DESC LIMIT 1",
                [work_item_id],
                SessionPlanRow::from_row,
            )
            .optional()?)
    }

    /// The channel's items that have a plan: one a session of theirs wrote,
    /// or an older release's plan document.
    pub(super) fn planned_items(&self, channel: &str) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT s.work_item_id FROM session_plan p JOIN session s ON s.id = p.session_id
              WHERE s.channel = ?1 AND s.work_item_id IS NOT NULL
             UNION
             SELECT w.id FROM work_item w JOIN document d
                 ON d.channel = w.channel AND d.slug = w.phase_plan_slug AND d.deleted = 0
              WHERE w.channel = ?1",
        )?;
        let rows = stmt
            .query_map([channel], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{schema, NewEvent};
    use std::sync::Mutex;

    /// A store an older build left, before plans moved to the session: item
    /// `w1` planned twice, `w2` with a plan no session here wrote.
    fn older() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 122).unwrap();
        tracon_sync::schema::install(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO node (id, name, state, harness_id, harness_pinned)
                 VALUES ('n1','n','ready','omp','1');",
        )
        .unwrap();
        for (id, item, phase, at) in [
            ("old", "w1", "plan", 1),
            ("new", "w1", "plan", 2),
            ("cut", "w1", "plan", 3),
            ("built", "w1", "execute", 4),
            ("other", "w2", "execute", 5),
        ] {
            conn.execute(
                "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id,
                     harness_version, model, budget_tokens, state, work_item_id, phase,
                     created_ms, updated_ms)
                 VALUES (?1,'n1','personal','/r','b','omp','1','m',10,'closed',?2,?3,?4,?4)",
                params![id, item, phase, at],
            )
            .unwrap();
        }
        // `cut` ended before it wrote one.
        for id in ["old", "new"] {
            conn.execute(
                "INSERT INTO event (session_id, kind, payload, at_ms, mono_ms, node_id)
                 VALUES (?1, 'plan_artifact', '{}', 0, 0, 'n1')",
                [id],
            )
            .unwrap();
        }
        for item in ["w1", "w2"] {
            conn.execute(
                "INSERT INTO work_item (id, channel, title, phase_plan_slug, site, site_seq,
                     hlc_ms, created_ms, updated_ms)
                 VALUES (?1, 'personal', 't', 'plan-' || ?1, 'n1', 1, 1, 0, 0)",
                [item],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO document (id, channel, slug, title, body, hash, site, site_seq,
                     hlc_ms, created_ms, updated_ms)
                 VALUES ('d-' || ?1, 'personal', 'plan-' || ?1, 'Plan', 'Do ' || ?1, 'h',
                     'n1', 1, 1, 7, 7)",
                [item],
            )
            .unwrap();
        }
        conn
    }

    #[test]
    fn an_older_plan_document_moves_onto_the_session_that_wrote_it() {
        let conn = older();
        schema::migrate(&conn).unwrap();
        let store = Store {
            conn: Mutex::new(conn),
        };
        let plan = store.item_plan("w1").unwrap().unwrap();
        assert_eq!(plan, SessionPlanRow::new("new", "Do w1", 7));
        for id in ["old", "cut", "built", "other"] {
            assert_eq!(store.session_plan(id).unwrap(), None, "{id}");
        }
        // Nobody here wrote w2's, so its document goes on serving it.
        assert_eq!(store.item_plan("w2").unwrap(), None);
        let item = store.work_get("w2").unwrap().unwrap();
        let plan = crate::plans::of_item(&store, &item).unwrap().unwrap();
        assert_eq!(plan.slug.as_deref(), Some("plan-w2"));
        assert_eq!(plan.body, "Do w2");
        let planned = store.planned_items("personal").unwrap();
        assert_eq!(planned, ["w1".to_string(), "w2".to_string()].into());
    }

    #[test]
    fn a_peers_plan_is_kept_from_its_event_and_an_older_one_does_not_replace_it() {
        let conn = older();
        schema::migrate(&conn).unwrap();
        let store = Store {
            conn: Mutex::new(conn),
        };
        let event = |body: Option<&str>, at_ms| NewEvent {
            session_id: "cut".into(),
            work_item_id: None,
            kind: "plan_artifact".into(),
            ref_id: None,
            payload: match body {
                Some(body) => serde_json::json!({ "body": body }),
                None => serde_json::json!({ "slug": "plan-w1" }),
            },
            at_ms,
            mono_ms: 0,
        };
        // An older release's event names a document and carries no words.
        store
            .append_mirrored_event("n2", 1, &event(None, 10))
            .unwrap();
        assert_eq!(store.session_plan("cut").unwrap(), None);
        store
            .append_mirrored_event("n2", 3, &event(Some("second"), 30))
            .unwrap();
        store
            .append_mirrored_event("n2", 2, &event(Some("first"), 20))
            .unwrap();
        assert_eq!(store.session_plan("cut").unwrap().unwrap().body, "second");
    }
}
