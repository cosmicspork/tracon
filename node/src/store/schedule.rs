//! Schedules: session starts kept on the node that runs them (`schedule`),
//! and each time one fired (`schedule_run`).
//!
//! A schedule's next due instant is written with it, so a node that was down
//! when one fell due fires it once on start and then moves it to the next
//! instant after now: never once per missed time. The run row is written in
//! the same transaction that moves the schedule on, before the session is
//! asked for, and the session start carries the run's id as its request id,
//! so a node that stops between the two asks again on start and cannot make
//! a second session.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store};

/// A schedule as stored. `start` and `rule` are kept as JSON
/// (`crate::schedule::Start`, `crate::schedule::Rule`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleRow {
    pub id: String,
    pub node_id: String,
    pub channel: String,
    pub name: String,
    pub start: serde_json::Value,
    pub rule: serde_json::Value,
    /// `skip` or `start`: what to do when the last run is still going.
    pub overlap: String,
    /// Pause after this many failed runs in a row. `None`: never.
    pub pause_after: Option<i64>,
    pub paused_ms: Option<i64>,
    pub paused_reason: Option<String>,
    /// When it fires next. `None` while paused, and for a one-off that has
    /// fired and waits for its run to settle before it is removed.
    pub next_due_ms: Option<i64>,
    /// Its runs keep their sandbox while they wait on the operator, rather
    /// than giving it back after `[session] unattended_idle_secs`.
    pub keep_sandbox: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// One firing of a schedule.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduleRun {
    pub id: String,
    pub schedule_id: String,
    /// The instant it was due (for a run asked for by hand, when it was asked).
    pub due_ms: i64,
    pub fired_ms: i64,
    /// Asked for by hand (`POST /api/schedules/{id}/run`), not by the rule.
    pub manual: bool,
    pub session_id: Option<String>,
    pub work_item_id: Option<String>,
    /// `starting` (asked for, no answer yet), `started` (its session is
    /// going), `skipped` (the last run was still going), `failed` (refused,
    /// or its session failed or ran out of budget) or `succeeded` (its
    /// session ended otherwise).
    pub outcome: String,
    /// Why it was skipped or failed, in the words of whatever refused it.
    pub detail: Option<String>,
    pub ended_ms: Option<i64>,
}

pub const STARTING: &str = "starting";
pub const STARTED: &str = "started";
pub const SKIPPED: &str = "skipped";
pub const FAILED: &str = "failed";
pub const SUCCEEDED: &str = "succeeded";

impl ScheduleRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let json = |i: &str| -> rusqlite::Result<serde_json::Value> {
            let text: String = r.get(i)?;
            Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
        };
        Ok(Self {
            id: r.get("id")?,
            node_id: r.get("node_id")?,
            channel: r.get("channel")?,
            name: r.get("name")?,
            start: json("start_json")?,
            rule: json("rule_json")?,
            overlap: r.get("overlap")?,
            pause_after: r.get("pause_after")?,
            paused_ms: r.get("paused_ms")?,
            paused_reason: r.get("paused_reason")?,
            next_due_ms: r.get("next_due_ms")?,
            keep_sandbox: r.get::<_, i64>("keep_sandbox").unwrap_or(0) != 0,
            created_ms: r.get("created_ms")?,
            updated_ms: r.get("updated_ms")?,
        })
    }
}

impl ScheduleRun {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            schedule_id: r.get("schedule_id")?,
            due_ms: r.get("due_ms")?,
            fired_ms: r.get("fired_ms")?,
            manual: r.get::<_, i64>("manual")? != 0,
            session_id: r.get("session_id")?,
            work_item_id: r.get("work_item_id")?,
            outcome: r.get("outcome")?,
            detail: r.get("detail")?,
            ended_ms: r.get("ended_ms")?,
        })
    }
}

impl Store {
    pub fn insert_schedule(&self, s: &ScheduleRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO schedule (id, node_id, channel, name, start_json, rule_json, overlap,
                pause_after, paused_ms, paused_reason, next_due_ms, created_ms, updated_ms,
                keep_sandbox)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                s.id,
                s.node_id,
                s.channel,
                s.name,
                s.start.to_string(),
                s.rule.to_string(),
                s.overlap,
                s.pause_after,
                s.paused_ms,
                s.paused_reason,
                s.next_due_ms,
                s.created_ms,
                s.updated_ms,
                s.keep_sandbox,
            ],
        )?;
        Ok(())
    }

    /// Write every field of `s` but its id, node and creation time.
    pub fn update_schedule(&self, s: &ScheduleRow) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE schedule SET channel = ?2, name = ?3, start_json = ?4, rule_json = ?5,
                overlap = ?6, pause_after = ?7, paused_ms = ?8, paused_reason = ?9,
                next_due_ms = ?10, updated_ms = ?11, keep_sandbox = ?12
              WHERE id = ?1",
            params![
                s.id,
                s.channel,
                s.name,
                s.start.to_string(),
                s.rule.to_string(),
                s.overlap,
                s.pause_after,
                s.paused_ms,
                s.paused_reason,
                s.next_due_ms,
                now_ms(),
                s.keep_sandbox,
            ],
        )?;
        Ok(n > 0)
    }

    pub fn get_schedule(&self, id: &str) -> Result<Option<ScheduleRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM schedule WHERE id = ?1",
                params![id],
                ScheduleRow::from_row,
            )
            .optional()?)
    }

    /// Every schedule this store holds, by name.
    pub fn list_schedules(&self) -> Result<Vec<ScheduleRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM schedule ORDER BY name, created_ms")?;
        let rows = stmt.query_map([], ScheduleRow::from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Remove a schedule. Its runs are kept: they name the sessions it started.
    pub fn delete_schedule(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM schedule WHERE id = ?1", params![id])? > 0)
    }

    /// This node's schedules due at `now`, not paused, soonest first.
    pub fn due_schedules(&self, node_id: &str, now: i64) -> Result<Vec<ScheduleRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM schedule
              WHERE node_id = ?1 AND paused_ms IS NULL
                AND next_due_ms IS NOT NULL AND next_due_ms <= ?2
              ORDER BY next_due_ms, id",
        )?;
        let rows = stmt.query_map(params![node_id, now], ScheduleRow::from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Record `run` and move its schedule to `next_due_ms`, in one
    /// transaction, and only if the schedule is still due at `was_due_ms`:
    /// `false` when another caller fired it first.
    pub fn fire_schedule(
        &self,
        run: &ScheduleRun,
        was_due_ms: i64,
        next_due_ms: Option<i64>,
    ) -> Result<bool> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let moved = tx.execute(
            "UPDATE schedule SET next_due_ms = ?3, updated_ms = ?4
              WHERE id = ?1 AND next_due_ms = ?2 AND paused_ms IS NULL",
            params![run.schedule_id, was_due_ms, next_due_ms, now_ms()],
        )?;
        if moved == 0 {
            return Ok(false);
        }
        insert_run(&tx, run)?;
        tx.commit()?;
        Ok(true)
    }

    /// Record a run that moves no schedule: one asked for by hand.
    pub fn insert_schedule_run(&self, run: &ScheduleRun) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        insert_run(&conn, run)
    }

    pub fn settle_schedule_run(
        &self,
        id: &str,
        outcome: &str,
        session_id: Option<&str>,
        work_item_id: Option<&str>,
        detail: Option<&str>,
    ) -> Result<()> {
        let ended = matches!(outcome, FAILED | SUCCEEDED | SKIPPED).then(now_ms);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE schedule_run SET outcome = ?2,
                session_id = COALESCE(?3, session_id),
                work_item_id = COALESCE(?4, work_item_id),
                detail = COALESCE(?5, detail),
                ended_ms = COALESCE(?6, ended_ms)
              WHERE id = ?1",
            params![id, outcome, session_id, work_item_id, detail, ended],
        )?;
        Ok(())
    }

    /// A schedule's runs, latest first, at most `limit`.
    pub fn schedule_runs(&self, schedule_id: &str, limit: i64) -> Result<Vec<ScheduleRun>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM schedule_run WHERE schedule_id = ?1
              ORDER BY fired_ms DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![schedule_id, limit], ScheduleRun::from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Every run still `starting` or `started`, on any schedule.
    pub fn open_schedule_runs(&self) -> Result<Vec<ScheduleRun>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM schedule_run WHERE outcome IN ('starting', 'started')
              ORDER BY fired_ms, id",
        )?;
        let rows = stmt.query_map([], ScheduleRun::from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The run that started `session_id`, if a schedule started it.
    pub fn schedule_run_for_session(&self, session_id: &str) -> Result<Option<ScheduleRun>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM schedule_run WHERE session_id = ?1",
                params![session_id],
                ScheduleRun::from_row,
            )
            .optional()?)
    }
}

/// A peer's schedules on one channel, as it last reported them.
#[derive(Debug, Clone, Serialize)]
pub struct PeerSchedules {
    pub node_id: String,
    pub channel: String,
    pub schedules: Vec<serde_json::Value>,
    pub reported_ms: i64,
}

impl Store {
    /// Keep `node_id`'s schedules on `channel` as it reports them now.
    pub fn put_peer_schedules(
        &self,
        node_id: &str,
        channel: &str,
        schedules: &[serde_json::Value],
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO peer_schedule (node_id, channel, schedules_json, reported_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(node_id, channel) DO UPDATE SET
                schedules_json = excluded.schedules_json, reported_ms = excluded.reported_ms",
            params![
                node_id,
                channel,
                serde_json::to_string(schedules)?,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Every peer's schedules as last reported, but this node's own.
    pub fn peer_schedules(&self, self_id: &str) -> Result<Vec<PeerSchedules>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT node_id, channel, schedules_json, reported_ms FROM peer_schedule
              WHERE node_id != ?1 ORDER BY node_id, channel",
        )?;
        let rows = stmt.query_map(params![self_id], |r| {
            let json: String = r.get(2)?;
            Ok(PeerSchedules {
                node_id: r.get(0)?,
                channel: r.get(1)?,
                schedules: serde_json::from_str(&json).unwrap_or_default(),
                reported_ms: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

fn insert_run(conn: &rusqlite::Connection, run: &ScheduleRun) -> Result<()> {
    conn.execute(
        "INSERT INTO schedule_run (id, schedule_id, due_ms, fired_ms, manual, session_id,
            work_item_id, outcome, detail, ended_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            run.id,
            run.schedule_id,
            run.due_ms,
            run.fired_ms,
            run.manual as i64,
            run.session_id,
            run.work_item_id,
            run.outcome,
            run.detail,
            run.ended_ms,
        ],
    )?;
    Ok(())
}
