//! A node-local feed of changes to the work items plugins created, which a
//! plugin follows with `events/subscribe` (`crate::mcp::plugin_host`).
//!
//! The replication change log is per site, so it is no cursor a plugin can
//! keep: an item it created changes here, on a peer, or both. This feed is
//! this node's own, in the order the changes landed here, whichever site
//! made them. Every upsert or delete of a `work_item` row with an
//! `origin_plugin` (a local write through `corpus::write`, or a peer's
//! change applied here) appends one row, and so does a session taking such
//! an item, which changes who holds it. Rows older than [`RETAIN_MS`] are
//! pruned as new ones are written; a cursor before what is left is expired.

use rusqlite::{params, Connection, OptionalExtension};

use super::{now_ms, Result, Store};

pub const CREATED: &str = "created";
pub const UPDATED: &str = "updated";
pub const DELETED: &str = "deleted";

/// How long the feed keeps a change: a plugin away longer resyncs.
pub const RETAIN_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// One change in the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkEvent {
    pub seq: i64,
    pub item_id: String,
    pub kind: String,
}

/// Whether `id` is a live work item here.
pub(super) fn work_live(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM work_item WHERE id = ?1 AND deleted = 0",
            [id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// After a write to work item `id`, which was live before it when
/// `was_live`: append its change to the feed if a plugin created it.
pub(super) fn record_work(conn: &Connection, id: &str, was_live: bool) -> rusqlite::Result<()> {
    let row: Option<(String, Option<String>, bool)> = conn
        .query_row(
            "SELECT channel, origin_plugin, deleted FROM work_item WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
        )
        .optional()?;
    let Some((channel, Some(plugin), deleted)) = row else {
        return Ok(());
    };
    let kind = if deleted {
        DELETED
    } else if was_live {
        UPDATED
    } else {
        CREATED
    };
    append(conn, &channel, &plugin, id, kind)
}

/// A session took work item `id`: who holds it changed, so a plugin that
/// created it hears of it.
pub(super) fn record_held(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    if work_live(conn, id)? {
        record_work(conn, id, true)?;
    }
    Ok(())
}

fn append(
    conn: &Connection,
    channel: &str,
    plugin: &str,
    id: &str,
    kind: &str,
) -> rusqlite::Result<()> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO plugin_work_event (channel, plugin, item_id, kind, at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![channel, plugin, id, kind, now],
    )?;
    prune(conn, now - RETAIN_MS)?;
    Ok(())
}

/// Drop the feed's rows from before `before_ms`, remembering the last one
/// dropped so a cursor at or before it reads as expired.
fn prune(conn: &Connection, before_ms: i64) -> rusqlite::Result<usize> {
    let last: Option<i64> = conn.query_row(
        "SELECT max(seq) FROM plugin_work_event WHERE at_ms < ?1",
        [before_ms],
        |r| r.get(0),
    )?;
    let Some(last) = last else {
        return Ok(0);
    };
    let n = conn.execute("DELETE FROM plugin_work_event WHERE seq <= ?1", [last])?;
    conn.execute(
        "INSERT INTO plugin_work_event_pruned (id, through) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET through = max(through, excluded.through)",
        [last],
    )?;
    Ok(n)
}

impl Store {
    /// The feed's changes to items `plugin` created on `channel`, after
    /// `after`, oldest first, at most `limit`.
    pub fn plugin_work_events_after(
        &self,
        channel: &str,
        plugin: &str,
        after: i64,
        limit: usize,
    ) -> Result<Vec<WorkEvent>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT seq, item_id, kind FROM plugin_work_event
             WHERE channel = ?1 AND plugin = ?2 AND seq > ?3 ORDER BY seq LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![channel, plugin, after, limit as i64], |r| {
                Ok(WorkEvent {
                    seq: r.get(0)?,
                    item_id: r.get(1)?,
                    kind: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// `(pruned_through, last)`: a cursor is one this feed still has when it
    /// is at or after the first and at or before the second. Both are 0 on a
    /// feed that has had nothing.
    pub fn plugin_work_feed_bounds(&self) -> Result<(i64, i64)> {
        let conn = self.conn.lock().unwrap();
        let pruned: i64 = conn
            .query_row(
                "SELECT through FROM plugin_work_event_pruned WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let last: i64 = conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'plugin_work_event'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok((pruned, last))
    }

    /// Prune the feed's rows from before `before_ms` now, as each write does
    /// for those past [`RETAIN_MS`].
    pub fn prune_plugin_work_events(&self, before_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(prune(&conn, before_ms)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::work::{create, remove, NewWork};
    use crate::stream::Bus;

    /// Each with a title of its own: an item's id is made from its channel,
    /// site, title and the millisecond, so two alike made in one millisecond
    /// are one item, and the second create reads as an update of the first.
    fn new(origin: Option<&str>, title: &str) -> NewWork {
        NewWork {
            channel: "personal".into(),
            project_id: None,
            title: title.into(),
            body: String::new(),
            deps: vec![],
            priority: 2,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: origin.map(str::to_string),
            origin_ref: None,
        }
    }

    /// Only items a plugin created are fed, and the feed and its cursors
    /// outlive a restart of the node.
    #[test]
    fn the_feed_holds_plugin_items_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.db");
        let bus = Bus::new();
        let (mine, last) = {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.plugin_work_feed_bounds().unwrap(), (0, 0));
            create(&store, &bus, "s", new(None, "Someone's")).unwrap();
            let mine = create(&store, &bus, "s", new(Some("workboard"), "A plugin's")).unwrap();
            remove(&store, &bus, "s", &mine.id).unwrap();
            let events = store
                .plugin_work_events_after("personal", "workboard", 0, 10)
                .unwrap();
            let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
            assert_eq!(kinds, [CREATED, DELETED]);
            assert!(events.iter().all(|e| e.item_id == mine.id));
            (mine, store.plugin_work_feed_bounds().unwrap().1)
        };
        let store = Store::open(&path).unwrap();
        assert_eq!(store.plugin_work_feed_bounds().unwrap(), (0, last));
        assert_eq!(
            store
                .plugin_work_events_after("personal", "workboard", 0, 10)
                .unwrap()
                .len(),
            2
        );
        // Pruned rows leave the bound behind them, and sequence numbers are
        // never reused.
        store.prune_plugin_work_events(now_ms() + 1).unwrap();
        assert_eq!(store.plugin_work_feed_bounds().unwrap(), (last, last));
        create(
            &store,
            &bus,
            "s",
            new(Some("workboard"), "The plugin's next"),
        )
        .unwrap();
        let after = store
            .plugin_work_events_after("personal", "workboard", 0, 10)
            .unwrap();
        assert_eq!(after.len(), 1);
        assert!(after[0].seq > last);
        assert_ne!(after[0].item_id, mine.id);
    }
}
