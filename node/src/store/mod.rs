//! The node's local SQLite store. Single writer, accessed through a mutex.
//!
//! Calls run synchronously on the async runtime. The database is local, indexed,
//! and single-operator, so queries are short; the two largest reads (a review
//! diff, the event replay) are bounded — the replay is paged in batches by the
//! stream. If a workload ever makes a query long enough to stall a runtime
//! worker, move that call behind `spawn_blocking`; today none is.

mod schema;

use std::{
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod approvals;
pub mod authority;
pub use authority::*;
pub mod config_audit;
pub mod continuation;
pub mod corpus;
pub mod credential_revokes;
pub mod device;
pub mod evidence;
pub mod exhaustion;
pub mod external;
pub mod follow_up;
pub mod holdings;
pub mod infra;
pub mod limits;
pub mod manifest;
pub mod metrics;
pub mod names;
pub mod operator;
pub mod outcome;
pub mod passkeys;
pub mod pipeline_follow;
pub mod plugin_events;
pub mod plugins;
pub mod policy_rollouts;
pub mod publication;
pub mod queued_prompt;
pub mod repo_image;
pub mod repo_records;
pub mod reports;
pub mod review_dependency;
pub mod review_draft;
pub mod review_session;
pub mod review_thread;
pub mod rollups;
pub mod schedule;
pub mod services;
pub mod session_agents;
pub mod session_plan;
pub mod setting_records;
pub mod shown;
pub mod snapshot;
pub mod transfers;
pub mod vectors;
pub use corpus::*;

/// The head of every query that reads whole `SessionRow`s: the columns, plus
/// the open turn's spend as `open_turn_tokens`, which no column stores. It is
/// [`Store::open_turn_spend`] as a correlated subquery, so the two never
/// disagree. Callers append `WHERE`/`ORDER BY` against `session` unaliased.
pub(crate) const SESSION_SELECT: &str = "SELECT session.*, \
    (SELECT COALESCE(SUM(m.input_tokens + m.output_tokens), 0) \
       FROM turn_usage t JOIN model_usage m ON m.session_id = t.session_id AND m.turn = t.turn \
      WHERE t.session_id = session.id AND t.turn = session.turn AND t.state = 'open') \
    AS open_turn_tokens FROM session";
pub use credential_revokes::*;
pub use device::*;
pub use evidence::*;
pub use infra::*;
pub use limits::*;
pub use manifest::*;
pub use operator::*;
pub use passkeys::*;
pub use policy_rollouts::*;
pub use publication::*;
pub use records::*;
pub use repo_image::*;
pub use services::ServiceVolumeRow;
pub use transfers::*;

pub struct Store {
    conn: Mutex<Connection>,
}

/// Why a session that had not ended was ended by the legacy archive. Stored
/// on the row, so the home says what happened rather than showing a session
/// that stopped for no stated reason.
pub const LEGACY_END_REASON: &str = "harness_retired";

/// Why a pending approval on a legacy session was closed. It lands in
/// `answer_option_id`, which is what the approval card renders, so an
/// operator reading the history sees the reason and not a blank answer.
pub const LEGACY_APPROVAL_REASON: &str = "closed: the harness that asked was retired";

/// What one `archive-legacy` run put away, for the operator who ran it.
#[derive(Debug, Clone, Default)]
pub struct LegacyArchive {
    /// The sessions, as they now are.
    pub sessions: Vec<SessionRow>,
    /// Pending approvals closed because nothing could answer them.
    pub approvals_closed: usize,
    /// The workspaces those sessions leave behind. Retained here: the work in
    /// them is the operator's, and a reopened session is given one back.
    /// Only an operator's storage sweep (`crate::gc`) removes them.
    pub workspaces: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

type Result<T> = std::result::Result<T, StoreError>;

/// What `Store::archive_aged_ended_sessions` did.
#[derive(Debug, Default)]
pub struct AgedArchive {
    /// The rows it archived, as they now are, to publish.
    pub archived: Vec<SessionRow>,
    /// Sessions old enough that it left alone: their review or its
    /// publication still reads their workspace.
    pub held: Vec<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The `WHERE` clause that binds a verdict to the exact review revision the
/// operator inspected, compared inside the statement that records the
/// decision rather than read first and trusted afterwards. `param` is the
/// bound revision id and `?1` is the review id.
///
/// A `NULL` revision means the caller named none — an older client or a peer
/// on an older build — and is held to the commit alone, as before. Otherwise
/// the named revision must still be the review's latest, so a resubmission
/// landing between the operator reading the screen and this write loses
/// rather than inheriting a verdict decided against the revision it replaced.
/// The commit cannot stand in for the revision: a resubmission may carry the
/// same `head_sha` with different requirements or prose.
fn decided_revision_is_current(param: u8) -> String {
    format!(
        "AND (?{param} IS NULL OR ?{param} = (SELECT rr.id FROM review_revision rr \
         WHERE rr.review_id=?1 ORDER BY rr.created_ms DESC, rr.id DESC LIMIT 1))"
    )
}

/// Register `sqlite-vec` with SQLite itself, once per process, before any
/// connection is opened. It is compiled in rather than loaded at run time, so
/// there is no `.so` to ship beside the binary and nothing to go missing on a
/// host — which is what keeps the single static binary a single static binary.
///
/// The signature is spelled with `c_char` rather than `i8` deliberately: it is
/// signed on x86_64 and unsigned on aarch64, and both are release targets.
fn register_vec() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(
                *mut rusqlite::ffi::sqlite3,
                *mut *mut std::os::raw::c_char,
                *const rusqlite::ffi::sqlite3_api_routines,
            ) -> i32,
        >(
            sqlite_vec::sqlite3_vec_init as *const ()
        )));
    });
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        register_vec();
        let conn = Connection::open(path)?;
        schema::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        register_vec();
        let conn = Connection::open_in_memory()?;
        schema::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }
    /// Mark any `running` check as `interrupted`. Only the serving node's own
    /// startup should call this (see `schema::reconcile_interrupted_runs`); a
    /// CLI subcommand opening the same database must not interrupt a check the
    /// serving node is actually running right now.
    pub fn reconcile_interrupted_runs(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| StoreError::Invalid("store lock poisoned".into()))?;
        schema::reconcile_interrupted_runs(&conn)?;
        Ok(())
    }

    // ---- node ----

    pub fn put_node(&self, n: &NodeRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO node (id, name, state, failed_check, failed_detail, harness_id,
                harness_pinned, harness_found, models_json, checked_at_ms, is_self, x25519_pub,
                last_seen_ms, reachable, providers_json, app_version, wire_contract,
                policy_identity, policy_sha256, policy_receipt_v1, harnesses_json, runtimes_json,
                holds_operator_key, transfer_version)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)
             ON CONFLICT(id) DO UPDATE SET name=?2, state=?3, failed_check=?4, failed_detail=?5,
                harness_id=?6, harness_pinned=?7, harness_found=?8, models_json=?9, checked_at_ms=?10,
                is_self=?11, x25519_pub=?12, last_seen_ms=?13, reachable=?14, providers_json=?15,
                app_version=?16, wire_contract=?17, policy_identity=?18, policy_sha256=?19,
                policy_receipt_v1=?20, harnesses_json=?21, runtimes_json=?22,
                holds_operator_key=?23, transfer_version=?24",
            rusqlite::params![
                n.id, n.name, n.state, n.failed_check, n.failed_detail, n.harness_id,
                n.harness_pinned, n.harness_found, n.models_json, n.checked_at_ms, n.is_self,
                n.x25519_pub, n.last_seen_ms, n.reachable, n.providers_json, n.app_version,
                n.wire_contract, n.policy_identity, n.policy_sha256, n.policy_receipt_v1.map(i64::from),
                n.harnesses_json, n.runtimes_json, n.holds_operator_key.map(i64::from),
                n.transfer_version
            ],
        )?;
        Ok(())
    }

    /// The row for this node, if it has run before. Peers live in the same
    /// table, so the self row is the one flagged, never "the first".
    pub fn self_node_id(&self) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT id FROM node WHERE is_self=1 LIMIT 1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(Into::into)
    }

    /// Update only this node's provider summary, for the hello and the mirror.
    pub fn set_node_providers(&self, id: &str, providers_json: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE node SET providers_json=?2 WHERE id=?1",
            [id, providers_json],
        )?;
        Ok(())
    }

    /// Refresh the signed-policy facts this node will advertise in its next
    /// hello. Receipt support is explicit so an absent field remains legacy or
    /// unknown, never an implied acknowledgement capability.
    pub fn set_node_policy_metadata(
        &self,
        id: &str,
        identity: Option<&str>,
        sha256: Option<&str>,
        receipt_v1: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE node
             SET policy_identity=?2, policy_sha256=?3, policy_receipt_v1=?4
             WHERE id=?1",
            rusqlite::params![id, identity, sha256, i64::from(receipt_v1)],
        )?;
        Ok(())
    }

    /// Record whether `id` holds the operator key, as this node last learned
    /// it: its own on a share or a drop, a peer's from a receipt before its
    /// next hello says so.
    pub fn set_node_holds_operator_key(&self, id: &str, holds: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE node SET holds_operator_key=?2 WHERE id=?1",
            rusqlite::params![id, i64::from(holds)],
        )?;
        Ok(())
    }

    pub fn list_nodes(&self) -> Result<Vec<NodeRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM node ORDER BY is_self DESC, name ASC")?;
        let rows = stmt
            .query_map([], NodeRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Move this node's identity from `old` to `new` across every table that
    /// names it, in one transaction. The pre-identity node id was a uuid; the
    /// mesh id is the Ed25519 key. Also claims permission rows written with an
    /// empty node id by an earlier build.
    pub fn rekey_self_node(&self, old: &str, new: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
        tx.execute("UPDATE node SET id=?2 WHERE id=?1", [old, new])?;
        tx.execute("UPDATE session SET node_id=?2 WHERE node_id=?1", [old, new])?;
        tx.execute(
            "UPDATE permission_request SET node_id=?2 WHERE node_id=?1 OR node_id=''",
            [old, new],
        )?;
        tx.execute("UPDATE review SET node_id=?2 WHERE node_id=?1", [old, new])?;
        tx.execute("UPDATE event SET node_id=?2 WHERE node_id=?1", [old, new])?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_node(&self, id: &str) -> Result<Option<NodeRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT * FROM node WHERE id=?1", [id], NodeRow::from_row)
            .optional()
            .map_err(Into::into)
    }

    /// A node as text the node writes names it: its own name when this node
    /// knows it, else its generated `node-…` name.
    pub fn node_display_name(&self, id: &str) -> String {
        let name = self.get_node(id).ok().flatten().map(|n| n.name);
        crate::names::node(id, name.as_deref())
    }

    // ---- session ----

    pub fn insert_session(&self, s: &SessionRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO session (id, node_id, channel, work_item_id, repo_path, worktree_path,
                branch, harness_id, harness_version, harness_session_id, container_name, model,
                budget_tokens, tokens_used, cost_usd, context_used, context_size, state, end_reason,
                last_error, turn_active, draft, draft_updated_ms, created_ms, started_mono_ms,
                ended_mono_ms, updated_ms, project_id, phase, policy_version, review_id,
                harness_agent, harness_found, harness_protocol, parent_session, continued_from,
                forked_from, request_id, started_by, origin)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,
                ?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40)",
            rusqlite::params![
                s.id,
                s.node_id,
                s.channel,
                s.work_item_id,
                s.repo_path,
                s.worktree_path,
                s.branch,
                s.harness_id,
                s.harness_version,
                s.harness_session_id,
                s.container_name,
                s.model,
                s.budget_tokens,
                s.tokens_used,
                s.cost_usd,
                s.context_used,
                s.context_size,
                s.state,
                s.end_reason,
                s.last_error,
                s.turn_active,
                s.draft,
                s.draft_updated_ms,
                s.created_ms,
                s.started_mono_ms,
                s.ended_mono_ms,
                s.updated_ms,
                s.project_id,
                s.phase,
                s.policy_version,
                s.review_id,
                s.harness_agent,
                s.harness_found,
                s.harness_protocol,
                s.parent_session,
                s.continued_from,
                s.forked_from,
                s.request_id,
                s.started_by,
                s.origin
            ],
        )?;
        // A session taking an item a plugin created changes who holds it.
        if let Some(item) = s.work_item_id.as_deref().filter(|_| s.phase != "review") {
            plugin_events::record_held(&conn, item)?;
        }
        Ok(())
    }

    /// The session `node_id` made on `channel` for the create that carried
    /// `request_id`: its own, or a peer's as mirrored here.
    pub fn session_by_request(
        &self,
        node_id: &str,
        channel: &str,
        request_id: &str,
    ) -> Result<Option<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("{SESSION_SELECT} WHERE node_id=?1 AND channel=?2 AND request_id=?3"),
            [node_id, channel, request_id],
            SessionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("{SESSION_SELECT} WHERE id=?1"),
            [id],
            SessionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The newest of this node's sessions whose sandbox (container) is named
    /// `name`, as the launch records it before the sandbox exists.
    pub fn session_by_container(&self, node_id: &str, name: &str) -> Result<Option<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM session WHERE container_name=?1 AND node_id=?2
             ORDER BY created_ms DESC LIMIT 1",
            [name, node_id],
            SessionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The channel of the newest session working in `repo_path`, spelled as
    /// sessions record it.
    pub fn newest_session_channel(&self, repo_path: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT channel FROM session WHERE repo_path=?1 ORDER BY created_ms DESC LIMIT 1",
            [repo_path],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every session that ever held an item, oldest first.
    pub fn sessions_of_work_item(&self, work_item_id: &str) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE work_item_id=?1 ORDER BY created_ms"
        ))?;
        let rows = stmt
            .query_map([work_item_id], SessionRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every session, or every session in one state. Archived rows are
    /// included: this is the whole history, and the screens that want the
    /// short list ask [`Store::queue_sessions`] instead.
    pub fn list_sessions(&self, state: Option<&str>) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&match state {
            Some(_) => format!("{SESSION_SELECT} WHERE state=?1 ORDER BY created_ms DESC"),
            None => format!("{SESSION_SELECT} ORDER BY created_ms DESC"),
        })?;
        let rows = match state {
            Some(s) => stmt
                .query_map([s], SessionRow::from_row)?
                .collect::<std::result::Result<_, _>>()?,
            None => stmt
                .query_map([], SessionRow::from_row)?
                .collect::<std::result::Result<_, _>>()?,
        };
        Ok(rows)
    }

    /// What the home shows: sessions still going, and the last few that ended
    /// and have not been put away. Both bounds are the database's, so a node
    /// with ten thousand ended sessions reads the same number of rows as a new
    /// one. The terminal states are `SessionState::is_terminal`, spelled out
    /// here because SQL cannot ask it.
    pub fn queue_sessions(&self, ended_limit: usize) -> Result<(Vec<SessionRow>, Vec<SessionRow>)> {
        const TERMINAL: &str = "('closed','killed_budget','failed')";
        let conn = self.conn.lock().unwrap();
        let mut running = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE state NOT IN {TERMINAL} ORDER BY created_ms DESC"
        ))?;
        let running: Vec<SessionRow> = running
            .query_map([], SessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        let mut ended = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE state IN {TERMINAL} AND archived_ms IS NULL \
             ORDER BY created_ms DESC LIMIT ?1"
        ))?;
        let ended: Vec<SessionRow> = ended
            .query_map([ended_limit as i64], SessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok((running, ended))
    }

    /// Sessions the node paused for the operator (`paused_for`), still paused.
    pub fn sessions_paused_for_operator(&self) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE state = 'paused' AND paused_for IS NOT NULL \
             ORDER BY created_ms"
        ))?;
        let rows = stmt
            .query_map([], SessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Put one session away, or bring it back. Returns the row as it now is,
    /// so the caller can publish it.
    pub fn set_session_archived(&self, id: &str, ms: Option<i64>) -> Result<Option<SessionRow>> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE session SET archived_ms=?2 WHERE id=?1",
                rusqlite::params![id, ms],
            )?;
        }
        self.get_session(id)
    }

    /// Put away everything that has ended. A running session is left alone:
    /// archiving is for what is over.
    pub fn archive_ended_sessions(&self, ms: i64) -> Result<Vec<SessionRow>> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id FROM session WHERE state IN ('closed','killed_budget','failed') \
                 AND archived_ms IS NULL",
            )?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            conn.execute(
                "UPDATE session SET archived_ms=?1 WHERE state IN ('closed','killed_budget','failed') \
                 AND archived_ms IS NULL",
                [ms],
            )?;
            ids
        };
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(r) = self.get_session(&id)? {
                rows.push(r);
            }
        }
        Ok(rows)
    }

    /// Put away `node_id`'s own ended sessions untouched since before
    /// `before_ms`, at `ms`: what the scheduled storage sweep archives
    /// (`crate::gc_schedule`). A peer's mirrored row is never touched, and
    /// neither is a running, starting or paused session, however old.
    ///
    /// A session whose review is still open, or whose review has a
    /// publication not yet settled, is held back: approving the review and
    /// retrying the publication both snapshot the submitting session's
    /// workspace again, which archiving would let the sweep remove. Those
    /// come back as `held`, in the same order.
    pub fn archive_aged_ended_sessions(
        &self,
        node_id: &str,
        before_ms: i64,
        ms: i64,
    ) -> Result<AgedArchive> {
        let (ids, held) = {
            let conn = self.conn.lock().unwrap();
            let aged = "FROM session s WHERE s.node_id=?1 \
                 AND s.state IN ('closed','killed_budget','failed') \
                 AND s.archived_ms IS NULL AND s.updated_ms < ?2";
            let pending = "EXISTS (SELECT 1 FROM review r WHERE r.session_id=s.id \
                 AND (r.state IN ('new','claimed','revising','publishing') \
                 OR EXISTS (SELECT 1 FROM publication p WHERE p.review_id=r.id \
                 AND p.state NOT IN ('opened','failed'))))";
            let select = |held: bool| -> Result<Vec<String>> {
                let not = if held { "" } else { "NOT" };
                let mut stmt = conn.prepare(&format!(
                    "SELECT s.id {aged} AND {not} {pending} ORDER BY s.created_ms"
                ))?;
                let ids = stmt
                    .query_map(rusqlite::params![node_id, before_ms], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(ids)
            };
            let ids = select(false)?;
            let held = select(true)?;
            for id in &ids {
                conn.execute(
                    "UPDATE session SET archived_ms=?2 WHERE id=?1 AND archived_ms IS NULL",
                    rusqlite::params![id, ms],
                )?;
            }
            (ids, held)
        };
        let mut archived = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(r) = self.get_session(&id)? {
                archived.push(r);
            }
        }
        Ok(AgedArchive { archived, held })
    }

    /// How many sessions of `harness_id` are not yet marked legacy: what
    /// `archive_legacy_sessions` would put away.
    pub fn unarchived_legacy_sessions(&self, harness_id: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM session WHERE harness_id=?1 AND legacy_ms IS NULL",
            [harness_id],
            |r| r.get(0),
        )?)
    }

    /// Put every session that ran `harness_id` away read-only.
    ///
    /// This is the migration step for a harness this build no longer has an
    /// adapter for. It is deliberately not deletion: the row keeps its
    /// harness identity and version, its transcript, its evidence and its
    /// workspace, so the session stays readable and interpretable against the
    /// thing that produced it. What it loses is the ability to run — nothing
    /// resolves its harness, and `legacy_ms` says so durably rather than
    /// leaving it to be re-derived.
    ///
    /// A session that had not ended is ended here, because the process behind
    /// it is long gone and a row that says `running` for ever is a lie the
    /// home would keep showing. Its pending approvals are closed for the same
    /// reason: nothing is waiting on the answer, and an approval card that can
    /// never be answered is worse than none.
    ///
    /// Idempotent: a session already marked legacy is left exactly as it is,
    /// so running it twice reports nothing the second time.
    pub fn archive_legacy_sessions(&self, harness_id: &str, ms: i64) -> Result<LegacyArchive> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt =
                conn.prepare("SELECT id FROM session WHERE harness_id=?1 AND legacy_ms IS NULL")?;
            let ids = stmt
                .query_map([harness_id], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            ids
        };
        if ids.is_empty() {
            return Ok(LegacyArchive::default());
        }
        let approvals_closed = {
            let conn = self.conn.lock().unwrap();
            // Ended, archived, and marked legacy in one statement so a crash
            // between them cannot leave a session launchable but archived.
            conn.execute(
                "UPDATE session
                 SET legacy_ms=?2,
                     archived_ms=COALESCE(archived_ms, ?2),
                     state=CASE WHEN state IN ('closed','killed_budget','failed')
                                THEN state ELSE 'closed' END,
                     -- Only a session this run actually ended gets the
                     -- reason. One that had already ended keeps whatever it
                     -- ended for, including nothing: claiming the retirement
                     -- ended a session that closed on its own months earlier
                     -- would be a plausible-looking lie in the one place the
                     -- operator goes to find out what happened.
                     end_reason=CASE WHEN state IN ('closed','killed_budget','failed')
                                     THEN end_reason ELSE ?3 END,
                     updated_ms=?2
                 WHERE harness_id=?1 AND legacy_ms IS NULL",
                rusqlite::params![harness_id, ms, LEGACY_END_REASON],
            )?;
            conn.execute(
                "UPDATE permission_request
                 SET state='expired', answer_option_id=?2, resolved_mono_ms=0
                 WHERE state='new'
                   AND session_id IN (SELECT id FROM session WHERE harness_id=?1)",
                rusqlite::params![harness_id, LEGACY_APPROVAL_REASON],
            )?
        };
        let mut sessions = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(row) = self.get_session(&id)? {
                sessions.push(row);
            }
        }
        let mut workspaces: Vec<String> = sessions
            .iter()
            .filter_map(|row| row.worktree_path.clone())
            .collect();
        workspaces.sort();
        workspaces.dedup();
        Ok(LegacyArchive {
            sessions,
            approvals_closed,
            workspaces,
        })
    }

    /// Every repository sessions have run against, most recently used first.
    /// The session table is never pruned, so this is the node's whole memory
    /// of where work happens.
    pub fn recent_repos(&self, limit: usize) -> Result<Vec<RecentRepo>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            // An externally attached harness ran against no repository, so
            // its row must not offer an empty path in the picker.
            "SELECT repo_path, MAX(created_ms), COUNT(*) FROM session \
             WHERE harness_id <> 'external' \
             GROUP BY repo_path ORDER BY 2 DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit as i64], |row| {
                Ok(RecentRepo {
                    repo_path: row.get(0)?,
                    last_used_ms: row.get(1)?,
                    sessions: row.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Applies a set of column updates to one session and stamps `updated_ms`.
    pub fn update_session(&self, id: &str, patch: SessionPatch) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        patch.apply(&conn, id)
    }

    /// Same as `update_session`, but only when the row is still in
    /// `expected_state`; returns whether it matched. Guards a multi-step
    /// transition (e.g. a startup handoff) from resurrecting a row a
    /// concurrent Stop already made terminal underneath it.
    pub fn update_session_if(
        &self,
        id: &str,
        expected_state: &str,
        patch: SessionPatch,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        patch.apply_if(&conn, id, expected_state)
    }

    /// Same as `update_session`, but refused outright while the row sits in
    /// one of `excluded` states; returns whether it was applied. This is the
    /// one write every transition writer outside the startup handoff uses:
    /// passing `SessionState::TERMINAL` makes a session's ending final, so a
    /// harness event, a check finishing, or a permission arriving after the
    /// operator stopped it cannot put the row back into active work. The
    /// comparison is in the UPDATE, so nothing can land between a caller's
    /// read and its write.
    pub fn update_session_unless(
        &self,
        id: &str,
        excluded: &[&str],
        patch: SessionPatch,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        patch.apply_unless(&conn, id, excluded)
    }

    /// Put a session that ended or was suspended back to `starting`, the
    /// same row, for the operator to ask it again in its own conversation:
    /// its ending is cleared, and nothing else about it changes. Only while it
    /// is still `from` and neither archived nor legacy; returns whether it
    /// was.
    pub fn reopen_session(&self, id: &str, from: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE session SET state='starting', end_reason=NULL, last_error=NULL, \
             ended_mono_ms=NULL, turn_active=0, updated_ms=?3 \
             WHERE id=?1 AND state=?2 AND archived_ms IS NULL AND legacy_ms IS NULL",
            rusqlite::params![id, from, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Undo `reopen_session` for a relaunch that did not start: the row goes
    /// back to how it ended, or to `suspended`. Only while it is still
    /// `starting`, so a Stop that landed meanwhile stands.
    pub fn restore_session(&self, id: &str, was: &SessionRow) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE session SET state=?2, end_reason=?3, last_error=?4, ended_mono_ms=?5, \
             turn_active=0, updated_ms=?6 WHERE id=?1 AND state='starting'",
            rusqlite::params![
                id,
                was.state,
                was.end_reason,
                was.last_error,
                was.ended_mono_ms,
                now_ms()
            ],
        )?;
        Ok(n == 1)
    }

    /// Rename a session's branch from `from` to `to`, only while it is still
    /// `from`: the push target its first review chose in place of the node's
    /// placeholder. Returns whether it was renamed.
    pub fn rename_session_branch(&self, id: &str, from: &str, to: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE session SET branch=?3, updated_ms=?4 WHERE id=?1 AND branch=?2",
            rusqlite::params![id, from, to, now_ms()],
        )?;
        Ok(n == 1)
    }

    pub fn set_draft(&self, id: &str, text: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE session SET draft=?2, draft_updated_ms=?3, updated_ms=?3 WHERE id=?1",
            rusqlite::params![id, text, now_ms()],
        )?;
        Ok(())
    }

    /// The unsent prompt this session is holding, and when it was last
    /// written. `None` for a session that has none — or none any more,
    /// because the prompt was sent.
    pub fn get_draft(&self, id: &str) -> Result<Option<(String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT draft, COALESCE(draft_updated_ms, updated_ms) FROM session WHERE id=?1",
                rusqlite::params![id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(text, at)| text.map(|t| (t, at))))
    }

    // ---- event ----

    /// Appends an event and returns its assigned `seq` (also the SSE id).
    pub fn append_event(&self, e: &NewEvent) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        // The owning node and work item are the session's; derived here so
        // no call site has to carry them, and per-item metrics are a group-by.
        conn.execute(
            "INSERT INTO event (session_id, work_item_id, kind, ref_id, payload, at_ms, mono_ms, node_id)
             VALUES (?1, COALESCE(?2, (SELECT work_item_id FROM session WHERE id=?1)),
                     ?3,?4,?5,?6,?7, (SELECT node_id FROM session WHERE id=?1))",
            rusqlite::params![
                e.session_id,
                e.work_item_id,
                e.kind,
                e.ref_id,
                serde_json::to_string(&e.payload)?,
                e.at_ms,
                e.mono_ms
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn events_after(
        &self,
        session_id: &str,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT seq, node_id, session_id, work_item_id, kind, ref_id, payload, at_ms, mono_ms
             FROM event WHERE session_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![session_id, after_seq, limit],
                EventRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Every persisted event across all sessions after `after_seq` (the stream
    /// replay path for `Last-Event-ID`).
    pub fn all_events_after(&self, after_seq: i64, limit: i64) -> Result<Vec<EventRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT seq, node_id, session_id, work_item_id, kind, ref_id, payload, at_ms, mono_ms
             FROM event WHERE seq>?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![after_seq, limit], EventRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- permission_request ----

    pub fn insert_permission(&self, p: &PermissionRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO permission_request (id, session_id, node_id, rpc_id, tool_call_id, title,
                kind, raw_input, options, state, answer_option_id, created_ms, created_mono_ms,
                resolved_mono_ms, expires_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            rusqlite::params![
                p.id,
                p.session_id,
                p.node_id,
                p.rpc_id,
                p.tool_call_id,
                p.title,
                p.kind,
                p.raw_input,
                p.options,
                p.state,
                p.answer_option_id,
                p.created_ms,
                p.created_mono_ms,
                p.resolved_mono_ms,
                p.expires_ms
            ],
        )?;
        Ok(())
    }

    pub fn resolve_permission(
        &self,
        id: &str,
        state: &str,
        option_id: Option<&str>,
        resolved_mono_ms: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE permission_request SET state=?2, answer_option_id=?3, resolved_mono_ms=?4
             WHERE id=?1 AND state='new'",
            rusqlite::params![id, state, option_id, resolved_mono_ms],
        )?;
        Ok(n == 1)
    }

    pub fn get_permission(&self, id: &str) -> Result<Option<PermissionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM permission_request WHERE id=?1",
            [id],
            PermissionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The waiting bay, ordered as DESIGN.md decided: permission requests before
    /// review approvals (reviews do not exist yet), then oldest first.
    /// Move every open request's deadline on by `by_ms`, for the time this
    /// node was asleep. This node's own requests only.
    pub fn extend_open_permissions(&self, node_id: &str, by_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE permission_request SET expires_ms = expires_ms + ?2
             WHERE state='new' AND node_id=?1",
            rusqlite::params![node_id, by_ms],
        )?)
    }

    pub fn open_permissions(&self) -> Result<Vec<PermissionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM permission_request WHERE state='new' ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map([], PermissionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The same bay, each request carrying the intent of the session that
    /// raised it. This is what the operator's queue is built from: answering
    /// "may I run this" without knowing what the session was started to do is
    /// the interruption this is meant to stop being.
    pub fn open_permission_views(&self) -> Result<Vec<PermissionView>> {
        let conn = self.conn.lock().unwrap();
        // Left joins throughout: a mirrored request can land before the
        // session that explains it, and a missing explanation must not remove
        // the request from the queue.
        let mut stmt = conn.prepare(
            "SELECT p.*, COALESCE(s.channel, p.channel) AS intent_channel, s.phase AS intent_phase,
                    s.branch AS intent_branch, s.state AS intent_session_state,
                    s.work_item_id AS intent_work_item_id,
                    w.title AS intent_work_item_title
             FROM permission_request p
             LEFT JOIN session s ON s.id = p.session_id
             LEFT JOIN work_item w ON w.id = s.work_item_id AND w.deleted = 0
             WHERE p.state='new' ORDER BY p.created_ms ASC",
        )?;
        let mut rows: Vec<PermissionView> = stmt
            .query_map([], PermissionView::from_joined_row)?
            .collect::<std::result::Result<_, _>>()?;
        drop(stmt);
        drop(conn);
        // Approvals wait in the same bay: one queue, one way to answer.
        rows.extend(self.open_approval_cards(approvals::CARD_OPTIONS)?);
        rows.sort_by_key(|r| r.created_ms);
        Ok(rows)
    }

    /// This node's requests whose session has ended. Deny-by-default is the
    /// contract for an unanswered request, and a supervisor that died with the
    /// process never got to apply it; the row is left open, counted as a
    /// decision, and no answer can reach a harness that is gone. The sweeper
    /// closes them so the count means what it says.
    pub fn orphaned_permissions(&self, node_id: &str) -> Result<Vec<PermissionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT p.* FROM permission_request p
             JOIN session s ON s.id = p.session_id
             WHERE p.state='new' AND p.node_id=?1
               AND s.state IN ('closed','killed_budget','failed')
             ORDER BY p.created_ms ASC",
        )?;
        let rows = stmt
            .query_map([node_id], PermissionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- model usage ----

    /// The turn a call belongs to is resolved here rather than passed in: the
    /// gateway knows the session that made the call, and the session row is
    /// the only durable record of which turn is open. A call from outside a
    /// session (a probe) lands on turn 0, which no settled turn claims.
    /// Returns the row's id, which a provider's limit snapshot from the same
    /// call points at.
    pub fn record_usage(&self, u: &UsageRow) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO model_usage (channel, node_id, session_id, provider, model, at_ms, input_tokens, output_tokens, requests, cache_read_tokens, cache_write_tokens, request_id, turn)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                     COALESCE((SELECT turn FROM session WHERE id = ?3), 0))",
            rusqlite::params![
                u.channel,
                u.node_id,
                u.session_id,
                u.provider,
                u.model,
                u.at_ms,
                u.input_tokens,
                u.output_tokens,
                u.requests,
                u.cache_read_tokens,
                u.cache_write_tokens,
                u.request_id
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// One upstream request as the harness counted it, against the session's
    /// open turn: the turn it was made in, which the gateway's own row of the
    /// same request may not carry (it is stamped when the stream finishes).
    pub fn record_harness_request(
        &self,
        session_id: &str,
        request_id: Option<&str>,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO harness_request_usage
                (session_id, turn, request_id, input_tokens, output_tokens, cache_read_tokens, at_ms)
             VALUES (?1, COALESCE((SELECT turn FROM session WHERE id = ?1), 0), ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                session_id,
                request_id,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// The harness's requests for a turn matched to the gateway's by response
    /// id, or `None` when the harness reported none for it. A harness request
    /// is looked for among the session's gateway rows of any turn, since the
    /// gateway may have stamped it on the next; it matches only when the two
    /// agree on input and output. A gateway request stamped on this turn is
    /// unmatched when the harness never named it, in this turn or any other.
    pub fn turn_request_match(&self, session_id: &str, turn: i64) -> Result<Option<RequestMatch>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT h.request_id, h.input_tokens + h.output_tokens,
                    (SELECT SUM(m.input_tokens + m.output_tokens) FROM model_usage m
                      WHERE m.session_id = h.session_id AND m.request_id = h.request_id)
             FROM harness_request_usage h
             WHERE h.session_id = ?1 AND h.turn = ?2
             ORDER BY h.at_ms, h.rowid",
        )?;
        let harness: Vec<(Option<String>, i64, Option<i64>)> = stmt
            .query_map(rusqlite::params![session_id, turn], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        if harness.is_empty() {
            return Ok(None);
        }
        let mut out = RequestMatch::default();
        for (id, tokens, gateway) in harness {
            if id.is_some() && gateway == Some(tokens) {
                out.matched += 1;
            } else {
                out.harness_only.push(id);
            }
        }
        let mut stmt = conn.prepare(
            "SELECT m.request_id FROM model_usage m
             WHERE m.session_id = ?1 AND m.turn = ?2 AND m.request_id IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM harness_request_usage h
                                WHERE h.session_id = m.session_id AND h.request_id = m.request_id)
             ORDER BY m.at_ms, m.rowid",
        )?;
        out.gateway_only = stmt
            .query_map(rusqlite::params![session_id, turn], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(Some(out))
    }

    /// Match again the settled turns before `turn` that were left with
    /// unmatched requests. A request whose stream finished after its turn
    /// settled has its gateway row written only then, on a later turn; once
    /// it is there the earlier turn's ledger says so. The verdict and charge
    /// the turn settled with stand: they were what was known when it closed.
    pub fn rematch_earlier_turns(&self, session_id: &str, turn: i64) -> Result<()> {
        let turns: Vec<i64> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT turn FROM turn_usage
                 WHERE session_id = ?1 AND turn < ?2 AND requests_unmatched > 0",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![session_id, turn], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            rows
        };
        for earlier in turns {
            let Some(found) = self.turn_request_match(session_id, earlier)? else {
                continue;
            };
            self.conn.lock().unwrap().execute(
                "UPDATE turn_usage SET requests_matched = ?3, requests_unmatched = ?4
                 WHERE session_id = ?1 AND turn = ?2",
                rusqlite::params![session_id, earlier, found.matched, found.unmatched()],
            )?;
        }
        Ok(())
    }

    // ---- the per-turn usage ledger ----

    /// Open a turn: bump the session's durable turn counter and write the
    /// ledger row the gateway's counts will accumulate against. Returns the
    /// turn number, which is what `model_usage.turn` will carry from here
    /// until the next turn opens.
    pub fn begin_turn(&self, session_id: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE session SET turn = turn + 1 WHERE id = ?1",
            rusqlite::params![session_id],
        )?;
        let (turn, channel): (i64, String) = conn.query_row(
            "SELECT turn, channel FROM session WHERE id = ?1",
            rusqlite::params![session_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO turn_usage (session_id, turn, channel, state, started_ms)
             VALUES (?1, ?2, ?3, 'open', ?4)",
            rusqlite::params![session_id, turn, channel, now_ms()],
        )?;
        Ok(turn)
    }

    /// The turn currently open on a session, or the last one that was.
    pub fn current_turn(&self, session_id: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT turn FROM session WHERE id = ?1",
                rusqlite::params![session_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// What the gateway counted on the wire for one turn: `(input, output,
    /// requests)`. Requests is the part that distinguishes "nothing was
    /// spent" from "something was spent and could not be counted".
    /// What the gateway saw read from a provider's cache during a turn: shown
    /// beside the charge, never part of it.
    pub fn turn_gateway_cache_read(&self, session_id: &str, turn: i64) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COALESCE(SUM(cache_read_tokens), 0) FROM model_usage
             WHERE session_id = ?1 AND turn = ?2",
            rusqlite::params![session_id, turn],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    pub fn turn_gateway_counts(&self, session_id: &str, turn: i64) -> Result<(i64, i64, i64)> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(requests), 0)
             FROM model_usage WHERE session_id = ?1 AND turn = ?2",
            rusqlite::params![session_id, turn],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(Into::into)
    }

    /// What the gateway has counted for the session's turn while it is still
    /// open: spending that `session.tokens_used` does not hold until the turn
    /// settles. Zero between turns.
    pub fn open_turn_spend(&self, session_id: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COALESCE(SUM(m.input_tokens + m.output_tokens), 0)
             FROM session s
             JOIN turn_usage t ON t.session_id = s.id AND t.turn = s.turn AND t.state = 'open'
             JOIN model_usage m ON m.session_id = s.id AND m.turn = s.turn
             WHERE s.id = ?1",
            rusqlite::params![session_id],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    /// Close a turn's ledger row with both sources and the verdict between
    /// them. The row is written whether or not `begin_turn` ran, so a turn
    /// closed by reconciliation after a restart still lands.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_turn(
        &self,
        session_id: &str,
        turn: i64,
        gateway: (i64, i64, i64),
        gateway_cache_read: i64,
        harness_tokens: Option<i64>,
        harness_cost_usd: Option<f64>,
        charged: i64,
        state: &str,
        requests: Option<&RequestMatch>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO turn_usage
                (session_id, turn, channel, gateway_input, gateway_output, gateway_requests,
                 harness_tokens, harness_cost_usd, charged_tokens, state, started_ms, settled_ms,
                 gateway_cache_read, requests_matched, requests_unmatched)
             VALUES (?1, ?2, COALESCE((SELECT channel FROM session WHERE id = ?1), ''),
                     ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13)
             ON CONFLICT(session_id, turn) DO UPDATE SET
                gateway_input=?3, gateway_output=?4, gateway_requests=?5, harness_tokens=?6,
                harness_cost_usd=?7, charged_tokens=?8, state=?9, settled_ms=?10,
                gateway_cache_read=?11, requests_matched=?12, requests_unmatched=?13",
            rusqlite::params![
                session_id,
                turn,
                gateway.0,
                gateway.1,
                gateway.2,
                harness_tokens,
                harness_cost_usd,
                charged,
                state,
                now_ms(),
                gateway_cache_read,
                requests.map(|r| r.matched),
                requests.map(RequestMatch::unmatched),
            ],
        )?;
        Ok(())
    }

    /// The session's turns, newest first, for the session API.
    pub fn turn_ledger(&self, session_id: &str, limit: i64) -> Result<Vec<TurnUsageRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT turn, gateway_input, gateway_output, gateway_requests, harness_tokens,
                    harness_cost_usd, charged_tokens, state, started_ms, settled_ms,
                    gateway_cache_read, requests_matched, requests_unmatched
             FROM turn_usage WHERE session_id = ?1 ORDER BY turn DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![session_id, limit], |r| {
                Ok(TurnUsageRow {
                    turn: r.get(0)?,
                    gateway_input: r.get(1)?,
                    gateway_output: r.get(2)?,
                    gateway_requests: r.get(3)?,
                    harness_tokens: r.get(4)?,
                    harness_cost_usd: r.get(5)?,
                    charged_tokens: r.get(6)?,
                    state: r.get(7)?,
                    started_ms: r.get(8)?,
                    settled_ms: r.get(9)?,
                    gateway_cache_read: r.get(10)?,
                    requests_matched: r.get(11)?,
                    requests_unmatched: r.get(12)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Turns on a channel the gateway could not count, since `since_ms`. What
    /// keeps an unmetered turn from reading as a free one against a ceiling.
    pub fn unmetered_turns_since(&self, channel: &str, since_ms: i64) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM turn_usage
             WHERE channel = ?1 AND state = 'unmetered' AND COALESCE(settled_ms, started_ms) >= ?2",
            rusqlite::params![channel, since_ms],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    /// Tokens (input + output) a channel spent since `since_ms`, as the
    /// gateway counted them on this node.
    pub fn usage_tokens_since(&self, channel: &str, since_ms: i64) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COALESCE(SUM(input_tokens + output_tokens), 0) FROM model_usage
             WHERE channel = ?1 AND at_ms >= ?2",
            rusqlite::params![channel, since_ms],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    /// Per-session usage since `since_ms` on a channel: (session_id, provider,
    /// input, output, requests).
    pub fn usage_by_session(&self, channel: &str, since_ms: i64) -> Result<Vec<SessionUsage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT COALESCE(session_id, ''), provider, SUM(input_tokens), SUM(output_tokens), SUM(requests)
             FROM model_usage WHERE channel = ?1 AND at_ms >= ?2
             GROUP BY session_id, provider",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![channel, since_ms], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Reviews on a channel decided since `since_ms`, any final state.
    pub fn reviews_decided_since(&self, channel: &str, since_ms: i64) -> Result<Vec<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM review WHERE channel = ?1 AND state IN ('approved', 'rejected')
               AND updated_ms >= ?2 ORDER BY updated_ms",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![channel, since_ms], ReviewRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Decided code reviews, newest decision first, for the review history:
    /// the ones this node holds and the ones it mirrors, each once (a review
    /// is one row whoever holds it). `external` keeps only those from a
    /// harness the operator runs; `channel` narrows to one; `before` is the
    /// last row of the previous page, as `(decided_ms, id)`. When a review was
    /// decided is its latest approve or reject decision, or when its row last
    /// changed for one with no decision recorded (a mirrored review's, or one
    /// from before decisions were). Nothing about its session hides it:
    /// archiving a session leaves its reviews here.
    pub fn decided_reviews(
        &self,
        channel: Option<&str>,
        external: bool,
        before: Option<(i64, &str)>,
        limit: usize,
    ) -> Result<Vec<DecidedReview>> {
        self.review_history(
            &ReviewListing {
                view: ReviewView::Decided,
                channel,
                external,
                ..ReviewListing::default()
            },
            before,
            limit,
        )
    }

    /// The review history: code reviews in one view, newest first by when
    /// they were decided (or submitted, while open), a page at a time.
    pub fn review_history(
        &self,
        listing: &ReviewListing<'_>,
        before: Option<(i64, &str)>,
        limit: usize,
    ) -> Result<Vec<DecidedReview>> {
        let states = match listing.view {
            ReviewView::Open => "r.state IN ('new','claimed','revising','publishing')",
            ReviewView::Published => "r.state = 'approved'",
            ReviewView::Decided => "r.state IN ('approved','rejected')",
            ReviewView::All => "1",
        };
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT * FROM (
                SELECT r.id, r.node_id, r.channel, r.session_id, r.lane, r.kind, r.title,
                    r.edited_title, r.provider, r.target, r.state, r.publish_result, r.created_ms,
                    CASE WHEN r.state IN ('approved', 'rejected') THEN
                        COALESCE((SELECT MAX(d.decided_ms) FROM review_decision d
                                  WHERE d.review_id = r.id AND d.decision IN ('approved', 'rejected')),
                                 r.updated_ms)
                    END AS decided_ms
                FROM review r
                WHERE {states} AND r.kind != ?1
                  AND (?2 IS NULL OR r.channel = ?2)
                  AND (?3 = 0 OR r.session_id IS NULL)
                  AND (?7 IS NULL OR json_extract(r.target, '$.project') = ?7)
                  AND (?8 IS NULL
                       OR instr(lower(COALESCE(r.edited_title, '')), ?8) > 0
                       OR instr(lower(r.title), ?8) > 0
                       OR instr(lower(COALESCE(json_extract(r.target, '$.branch'), '')), ?8) > 0
                       OR instr(lower(COALESCE(r.publish_result, '')), ?8) > 0)
             )
             WHERE ?4 IS NULL OR COALESCE(decided_ms, created_ms) < ?4
                OR (COALESCE(decided_ms, created_ms) = ?4 AND id < ?5)
             ORDER BY COALESCE(decided_ms, created_ms) DESC, id DESC LIMIT ?6",
        ))?;
        let (before_ms, before_id) = match before {
            Some((ms, id)) => (Some(ms), id),
            None => (None, ""),
        };
        let search = listing
            .search
            .map(|q| q.trim().trim_start_matches(['#', '!']).to_lowercase())
            .filter(|q| !q.is_empty());
        let rows = stmt
            .query_map(
                rusqlite::params![
                    reports::KIND,
                    listing.channel,
                    listing.external,
                    before_ms,
                    before_id,
                    limit as i64,
                    listing.project,
                    search,
                ],
                |r| {
                    let title: String = r.get("title")?;
                    let edited: Option<String> = r.get("edited_title")?;
                    let target: String = r.get("target")?;
                    let target =
                        serde_json::from_str::<crate::review::publish::Target>(&target).ok();
                    let created_ms: i64 = r.get("created_ms")?;
                    let decided_ms: Option<i64> = r.get("decided_ms")?;
                    Ok(DecidedReview {
                        id: r.get("id")?,
                        node_id: r.get("node_id")?,
                        channel: r.get("channel")?,
                        session_id: r.get("session_id")?,
                        lane: r.get("lane")?,
                        title: edited.filter(|t| !t.trim().is_empty()).unwrap_or(title),
                        provider: r.get("provider")?,
                        project: target.as_ref().map(|t| t.project.clone()),
                        base: target.as_ref().map(|t| t.base.clone()),
                        branch: target.map(|t| t.branch),
                        state: r.get("state")?,
                        publish_result: r.get("publish_result")?,
                        decided_ms,
                        created_ms,
                        at_ms: decided_ms.unwrap_or(created_ms),
                    })
                },
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Permission requests on a channel's sessions answered since `since_ms`:
    /// (count, seconds of human latency, request→answer, monotonic on the node
    /// that observed both).
    pub fn permissions_answered_since(&self, channel: &str, since_ms: i64) -> Result<(i64, f64)> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(MAX(p.resolved_mono_ms - p.created_mono_ms, 0)), 0) / 1000.0
             FROM permission_request p JOIN session s ON s.id = p.session_id
             WHERE s.channel = ?1 AND p.answer_option_id IS NOT NULL AND p.created_ms >= ?2",
            rusqlite::params![channel, since_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(Into::into)
    }

    /// Sessions on a channel created since `since_ms`.
    pub fn sessions_on_channel_since(
        &self,
        channel: &str,
        since_ms: i64,
    ) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE channel = ?1 AND created_ms >= ?2 ORDER BY created_ms"
        ))?;
        let rows = stmt
            .query_map(rusqlite::params![channel, since_ms], SessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The review a commit came from: by the reviewed sha (a prefix will do)
    /// or by where it was published.
    pub fn review_by_sha(&self, sha: &str) -> Result<Option<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        let like = format!("{sha}%");
        let anywhere = format!("%{sha}%");
        conn.query_row(
            "SELECT * FROM review WHERE head_sha LIKE ?1 OR publish_result LIKE ?2
             ORDER BY updated_ms DESC LIMIT 1",
            rusqlite::params![like, anywhere],
            ReviewRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The payload of this session's first event of `kind`. Launch facts that
    /// belong to the session rather than to the node — which toolchain the
    /// image it started from actually had — are read back from where they
    /// were recorded, so a session opened later, or mirrored from a peer,
    /// still answers for its own launch rather than for this node's present.
    pub fn first_event_payload(
        &self,
        session_id: &str,
        kind: &str,
    ) -> Result<Option<serde_json::Value>> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT payload FROM event WHERE session_id = ?1 AND kind = ?2 ORDER BY seq LIMIT 1",
                rusqlite::params![session_id, kind],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|payload| serde_json::from_str(&payload).ok()))
    }

    /// The payload of this session's latest event of `kind`.
    pub fn last_event_payload(
        &self,
        session_id: &str,
        kind: &str,
    ) -> Result<Option<serde_json::Value>> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT payload FROM event WHERE session_id = ?1 AND kind = ?2 ORDER BY seq DESC LIMIT 1",
                rusqlite::params![session_id, kind],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|payload| serde_json::from_str(&payload).ok()))
    }

    /// The sequence number of this session's latest event of `kind`.
    pub fn last_event_seq(&self, session_id: &str, kind: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT MAX(seq) FROM event WHERE session_id = ?1 AND kind = ?2",
                rusqlite::params![session_id, kind],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn has_event(&self, session_id: &str, kind: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM event WHERE session_id = ?1 AND kind = ?2",
            rusqlite::params![session_id, kind],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// How many events of `kind` this session recorded since its current turn
    /// began — the last `user_prompt`, or the whole session before the first
    /// one. This is how a retry inside a turn gets an attempt number without
    /// anything having to hold a counter across the gateway and the
    /// supervisor, which both observe the same failure from different sides.
    pub fn count_events_this_turn(&self, session_id: &str, kind: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM event WHERE session_id = ?1 AND kind = ?2 AND seq >
                COALESCE((SELECT MAX(seq) FROM event WHERE session_id = ?1 AND kind = ?3), 0)",
            rusqlite::params![
                session_id,
                kind,
                crate::session::state::event_kind::USER_PROMPT
            ],
            |r| r.get(0),
        )?;
        Ok(n)
    }

    /// Totals per provider and model since `since_ms`, for one channel or all.
    pub fn usage_since(&self, channel: Option<&str>, since_ms: i64) -> Result<Vec<UsageTotal>> {
        self.usage_report(&UsageQuery {
            channel,
            since_ms,
            ..UsageQuery::default()
        })
    }

    /// What the gateway counted in a window, grouped the way `q.group` asks:
    /// per provider and model, per provider and local day (in the caller's
    /// zone, `q.tz_offset_minutes`), or per provider and session. Rows come
    /// back in a fixed order, so two reports of the same window are identical.
    /// Cost is left unpriced: prices live in the config, not the store
    /// (`metrics::price_usage`).
    pub fn usage_report(&self, q: &UsageQuery<'_>) -> Result<Vec<UsageTotal>> {
        // The caller's day boundary, or else the one the ceiling's "today" uses.
        let offset = q
            .tz_offset_minutes
            .unwrap_or_else(crate::corpus::promote::chrono_free::offset_minutes);
        let offset_ms = offset.saturating_mul(60_000);
        let (key, order) = match q.group {
            UsageGroup::Model => ("u.model", "u.channel, u.provider, u.model"),
            UsageGroup::Day => (
                "(u.at_ms + ?7) - ((u.at_ms + ?7) % 86400000) - ?7",
                "u.channel, k, u.provider",
            ),
            UsageGroup::Session => ("u.session_id", "u.channel, u.session_id, u.provider"),
        };
        let sql = format!(
            "SELECT u.channel, u.provider, {key} AS k, SUM(u.requests), SUM(u.input_tokens),
                    SUM(u.output_tokens), SUM(u.cache_read_tokens), SUM(u.cache_write_tokens),
                    COUNT(DISTINCT u.session_id)
             FROM model_usage u
             WHERE u.at_ms >= ?1 AND (?2 IS NULL OR u.at_ms < ?2)
               AND (?3 IS NULL OR u.channel = ?3) AND (?4 IS NULL OR u.provider = ?4)
               AND (?5 IS NULL OR u.model = ?5) AND (?6 IS NULL OR u.session_id = ?6)
               AND ?7 IS NOT NULL -- the day offset is bound in every grouping
             GROUP BY u.channel, u.provider, k ORDER BY {order}"
        );
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let params = rusqlite::params![
            q.since_ms,
            q.until_ms,
            q.channel,
            q.provider,
            q.model,
            q.session_id,
            offset_ms
        ];
        let mut rows: Vec<UsageTotal> = stmt
            .query_map(params, |r| {
                let mut t = UsageTotal {
                    channel: r.get(0)?,
                    provider: r.get(1)?,
                    model: None,
                    requests: r.get(3)?,
                    input_tokens: r.get(4)?,
                    output_tokens: r.get(5)?,
                    cache_read_tokens: r.get(6)?,
                    cache_write_tokens: r.get(7)?,
                    sessions: r.get(8)?,
                    cost_usd: None,
                    day: None,
                    session_id: None,
                    title: None,
                    work_item_id: None,
                    review: None,
                };
                match q.group {
                    UsageGroup::Model => t.model = r.get(2)?,
                    UsageGroup::Day => {
                        let start: i64 = r.get(2)?;
                        t.day = Some(crate::corpus::promote::chrono_free::local_date_at(
                            start, offset,
                        ));
                    }
                    UsageGroup::Session => t.session_id = r.get(2)?,
                }
                Ok(t)
            })?
            .collect::<std::result::Result<_, _>>()?;
        if q.group == UsageGroup::Session {
            // What the session was for, and how its work was judged: the
            // newest decided review of the change it made.
            let mut about = conn.prepare(
                "SELECT s.work_item_id,
                        COALESCE(w.title, (SELECT COALESCE(r.edited_title, r.title) FROM review r
                                           WHERE r.session_id = s.id ORDER BY r.updated_ms DESC LIMIT 1)),
                        (SELECT r.state FROM review r WHERE r.session_id = s.id
                           AND r.state IN ('approved', 'rejected') ORDER BY r.updated_ms DESC LIMIT 1)
                 FROM session s LEFT JOIN work_item w ON w.id = s.work_item_id
                 WHERE s.id = ?1",
            )?;
            for t in rows.iter_mut() {
                let Some(id) = t.session_id.as_deref() else {
                    continue;
                };
                if let Some((item, title, state)) = about
                    .query_row([id], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    })
                    .optional()?
                {
                    t.work_item_id = item;
                    t.title = title;
                    t.review = state.map(|s| {
                        if s == "approved" {
                            "accepted".to_string()
                        } else {
                            s
                        }
                    });
                }
            }
        }
        Ok(rows)
    }

    // ---- mesh: channels, cursors, outbox, seen ----

    pub fn channel_put(&self, name: &str, keyring: &[u8], bindings_json: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        conn.execute(
            "INSERT INTO channel (name, keyring, bindings_json, created_ms, updated_ms)
             VALUES (?1,?2,?3,?4,?4)
             ON CONFLICT(name) DO UPDATE SET keyring=?2, bindings_json=?3, updated_ms=?4",
            rusqlite::params![name, keyring, bindings_json, now],
        )?;
        Ok(())
    }

    pub fn channel_get(&self, name: &str) -> Result<Option<ChannelRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM channel WHERE name=?1",
            [name],
            ChannelRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Forget a channel on this node: its key and every node's membership
    /// row. Sessions, work and documents keep their channel column, so what
    /// ran on it is still history.
    pub fn channel_delete(&self, name: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM node_channel WHERE channel=?1", [name])?;
        tx.execute("DELETE FROM channel WHERE name=?1", [name])?;
        tx.commit()?;
        Ok(())
    }

    /// Sessions on a channel that have not ended.
    pub fn open_sessions_on_channel(&self, channel: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM session
             WHERE channel = ?1 AND state NOT IN ('closed', 'killed_budget', 'failed')",
            [channel],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    pub fn channel_list(&self) -> Result<Vec<ChannelRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM channel ORDER BY name")?;
        let rows = stmt
            .query_map([], ChannelRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Replace the set of channels a node is bound to.
    pub fn node_channels_set(&self, node_id: &str, channels: &[String]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM node_channel WHERE node_id=?1", [node_id])?;
        for c in channels {
            tx.execute(
                "INSERT OR IGNORE INTO node_channel (node_id, channel) VALUES (?1,?2)",
                [node_id, c],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn node_channel_add(&self, node_id: &str, channel: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO node_channel (node_id, channel) VALUES (?1,?2)",
            [node_id, channel],
        )?;
        Ok(())
    }

    pub fn node_channels(&self, node_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT channel FROM node_channel WHERE node_id=?1 ORDER BY channel")?;
        let rows = stmt
            .query_map([node_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The channels `node_id` is bound to that this node holds a key for:
    /// the only ones it can seal a frame on.
    pub fn node_channels_keyed(&self, node_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT nc.channel FROM node_channel nc JOIN channel c ON c.name = nc.channel
             WHERE nc.node_id=?1 ORDER BY nc.channel",
        )?;
        let rows = stmt
            .query_map([node_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn nodes_in_channel(&self, channel: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT node_id FROM node_channel WHERE channel=?1 ORDER BY node_id")?;
        let rows = stmt
            .query_map([channel], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn cursor_get(&self, channel: &str) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let v: Option<i64> = conn
            .query_row(
                "SELECT seq FROM mesh_cursor WHERE channel=?1",
                [channel],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v.unwrap_or(0).max(0) as u64)
    }

    pub fn cursor_set(&self, channel: &str, seq: u64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO mesh_cursor (channel, seq) VALUES (?1,?2)
             ON CONFLICT(channel) DO UPDATE SET seq=?2",
            rusqlite::params![channel, seq as i64],
        )?;
        Ok(())
    }

    pub fn outbox_push(&self, channel: &str, envelope: &str) -> Result<i64> {
        self.outbox_push_until(channel, envelope, None)
    }

    /// Queue a frame that is moot after `expires_ms`: past it,
    /// [`outbox_drop_expired`](Self::outbox_drop_expired) drops it unsent.
    /// `None` waits until delivered.
    pub fn outbox_push_until(
        &self,
        channel: &str,
        envelope: &str,
        expires_ms: Option<i64>,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO mesh_outbox (channel, envelope, created_ms, expires_ms) VALUES (?1,?2,?3,?4)",
            rusqlite::params![channel, envelope, now_ms(), expires_ms],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Remove every queued frame whose expiry is before `now`, unsent.
    /// Returns each one's `(channel, expires_ms)`.
    pub fn outbox_drop_expired(&self, now: i64) -> Result<Vec<(String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "DELETE FROM mesh_outbox WHERE expires_ms IS NOT NULL AND expires_ms < ?1 \
             RETURNING channel, expires_ms",
        )?;
        let rows = stmt
            .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Oldest first: `(id, channel, envelope)`.
    pub fn outbox_peek(&self, limit: i64) -> Result<Vec<(i64, String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, channel, envelope FROM mesh_outbox ORDER BY id LIMIT ?1")?;
        let rows = stmt
            .query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn outbox_delete(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM mesh_outbox WHERE id=?1", [id])?;
        Ok(())
    }

    /// How many frames the outbox holds, and when the oldest was queued.
    pub fn outbox_depth(&self) -> Result<(usize, Option<i64>)> {
        let conn = self.conn.lock().unwrap();
        let (n, oldest): (i64, Option<i64>) = conn.query_row(
            "SELECT COUNT(*), MIN(created_ms) FROM mesh_outbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as usize, oldest))
    }

    pub fn outbox_len(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM mesh_outbox", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// `true` if the frame id was not seen before.
    pub fn seen_insert(&self, frame_id: &str, at_ms: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT OR IGNORE INTO mesh_seen (frame_id, at_ms) VALUES (?1,?2)",
            rusqlite::params![frame_id, at_ms],
        )?;
        Ok(n == 1)
    }

    pub fn seen_prune(&self, older_than_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM mesh_seen WHERE at_ms < ?1", [older_than_ms])?;
        Ok(n)
    }

    // ---- mesh: frames held for a key that has not arrived ----

    /// Park a verified frame this node cannot open yet. `true` if it was not
    /// already parked, so the caller counts it once however often the hub
    /// replays it.
    pub fn held_put(
        &self,
        frame_id: &str,
        channel: &str,
        envelope: &str,
        at_ms: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT OR IGNORE INTO mesh_held (frame_id, channel, envelope, at_ms) VALUES (?1,?2,?3,?4)",
            rusqlite::params![frame_id, channel, envelope, at_ms],
        )?;
        Ok(n == 1)
    }

    /// What is parked for one channel, oldest first: `(frame_id, envelope)`.
    pub fn held_list(&self, channel: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT frame_id, envelope FROM mesh_held WHERE channel=?1 ORDER BY at_ms, frame_id",
        )?;
        let rows = stmt
            .query_map([channel], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Everything parked, oldest first: `(frame_id, envelope, at_ms)`.
    pub fn held_all(&self) -> Result<Vec<(String, String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT frame_id, envelope, at_ms FROM mesh_held ORDER BY at_ms, frame_id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The channels anything is parked for.
    pub fn held_channels(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT DISTINCT channel FROM mesh_held ORDER BY channel")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn held_delete(&self, frame_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM mesh_held WHERE frame_id=?1", [frame_id])?;
        Ok(())
    }

    pub fn held_len(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM mesh_held", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Forget frames whose key never came. Held beyond the hub's own retention
    /// they are unrecoverable anyway, and the sites' change logs are how the
    /// records behind them come back.
    pub fn held_prune(&self, older_than_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM mesh_held WHERE at_ms < ?1", [older_than_ms])?;
        Ok(n)
    }

    // ---- mesh: mirrored rows ----

    /// A minimal row for a peer we have rows about but no hello from yet, so
    /// foreign keys hold. A real hello replaces it.
    pub fn ensure_peer_node(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO node (id, name, state, harness_id, harness_pinned, is_self, reachable)
             VALUES (?1, '', 'unknown', '', '', 0, 0)",
            [id],
        )?;
        Ok(())
    }

    /// A peer's last request to the hub, as the hub reports it.
    pub fn set_last_seen(&self, id: &str, last_seen_ms: Option<i64>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE node SET last_seen_ms=?2 WHERE id=?1 AND is_self=0",
            rusqlite::params![id, last_seen_ms],
        )?;
        Ok(())
    }

    /// Mark a peer reachable or not; returns whether the flag changed.
    pub fn set_reachable(&self, id: &str, reachable: bool) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE node SET reachable=?2 WHERE id=?1 AND reachable<>?2",
            rusqlite::params![id, reachable as i64],
        )?;
        Ok(n == 1)
    }

    /// Insert or fully replace a peer's session, except the local draft.
    ///
    /// `legacy_ms` rides along with the rest: a peer's legacy session has to
    /// read as read-only here too, or this node's interface offers to prompt
    /// a session whose harness nobody has any more. The lineage columns ride
    /// with it so a mirrored continuation still names what it continues.
    pub fn upsert_session_mirror(&self, s: &SessionRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO session (id, node_id, channel, work_item_id, repo_path, worktree_path,
                branch, harness_id, harness_version, harness_session_id, container_name, model,
                budget_tokens, tokens_used, cost_usd, context_used, context_size, state, end_reason,
                last_error, turn_active, draft, draft_updated_ms, created_ms, started_mono_ms,
                ended_mono_ms, updated_ms, project_id, phase, policy_version, review_id,
                harness_agent, harness_found, harness_protocol, legacy_ms, parent_session,
                continued_from, forked_from, request_id, runs_on, runs_on_tier, started_by,
                held_on, sandbox_paused_ms, paused_for, origin)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,NULL,
                NULL,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,
                ?42,?43,?44)
             ON CONFLICT(id) DO UPDATE SET node_id=?2, channel=?3, work_item_id=?4, repo_path=?5,
                worktree_path=?6, branch=?7, harness_id=?8, harness_version=?9,
                harness_session_id=?10, container_name=?11, model=?12, budget_tokens=?13,
                tokens_used=?14, cost_usd=?15, context_used=?16, context_size=?17, state=?18,
                end_reason=?19, last_error=?20, turn_active=?21, created_ms=?22,
                started_mono_ms=?23, ended_mono_ms=?24, updated_ms=?25, project_id=?26,
                phase=?27, policy_version=?28, review_id=?29, harness_agent=?30,
                harness_found=?31, harness_protocol=?32, legacy_ms=?33, parent_session=?34,
                continued_from=?35, forked_from=?36, request_id=COALESCE(?37, request_id),
                runs_on=COALESCE(?38, runs_on), runs_on_tier=COALESCE(?39, runs_on_tier),
                started_by=COALESCE(?40, started_by), held_on=?41, sandbox_paused_ms=?42,
                paused_for=?43, origin=COALESCE(?44, origin)",
            rusqlite::params![
                s.id,
                s.node_id,
                s.channel,
                s.work_item_id,
                s.repo_path,
                s.worktree_path,
                s.branch,
                s.harness_id,
                s.harness_version,
                s.harness_session_id,
                s.container_name,
                s.model,
                s.budget_tokens,
                s.tokens_used,
                s.cost_usd,
                s.context_used,
                s.context_size,
                s.state,
                s.end_reason,
                s.last_error,
                s.turn_active,
                s.created_ms,
                s.started_mono_ms,
                s.ended_mono_ms,
                s.updated_ms,
                s.project_id,
                s.phase,
                s.policy_version,
                s.review_id,
                s.harness_agent,
                s.harness_found,
                s.harness_protocol,
                s.legacy_ms,
                s.parent_session,
                s.continued_from,
                s.forked_from,
                s.request_id,
                s.runs_on,
                s.runs_on_tier,
                s.started_by,
                s.held_on.as_ref().map(|v| v.to_string()),
                s.sandbox_paused_ms,
                s.paused_for.as_ref().map(|v| v.to_string()),
                s.origin
            ],
        )?;
        Ok(())
    }

    /// Every provider's kept model list (`catalogue::Catalogue`), by name.
    pub fn provider_catalogues(
        &self,
    ) -> Result<std::collections::BTreeMap<String, crate::catalogue::Catalogue>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT provider, catalogue FROM provider_catalogue")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (name, json) = row?;
            if let Ok(catalogue) = serde_json::from_str(&json) {
                out.insert(name, catalogue);
            }
        }
        Ok(out)
    }

    /// Keep `provider`'s model list as last fetched.
    pub fn put_provider_catalogue(
        &self,
        provider: &str,
        catalogue: &crate::catalogue::Catalogue,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO provider_catalogue (provider, catalogue) VALUES (?1, ?2)
             ON CONFLICT(provider) DO UPDATE SET catalogue = excluded.catalogue",
            rusqlite::params![provider, serde_json::to_string(catalogue)?],
        )?;
        Ok(())
    }

    /// Drop the legacy model list kept for `provider` (`provider_catalogue`),
    /// once it is kept under the sign-in that fetched it.
    pub fn delete_provider_catalogue(&self, provider: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM provider_catalogue WHERE provider = ?1",
            [provider],
        )?;
        Ok(())
    }

    /// Every sign-in's kept model list (`catalogue::Catalogue`), by provider
    /// and credential.
    pub fn sign_in_catalogues(
        &self,
    ) -> Result<std::collections::BTreeMap<(String, String), crate::catalogue::Catalogue>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT provider, credential, catalogue FROM sign_in_catalogue")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (provider, credential, json) = row?;
            if let Ok(catalogue) = serde_json::from_str(&json) {
                out.insert((provider, credential), catalogue);
            }
        }
        Ok(out)
    }

    /// Keep the model list `provider` gave sign-in `credential`.
    pub fn put_sign_in_catalogue(
        &self,
        provider: &str,
        credential: &str,
        catalogue: &crate::catalogue::Catalogue,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sign_in_catalogue (provider, credential, catalogue) VALUES (?1, ?2, ?3)
             ON CONFLICT(provider, credential) DO UPDATE SET catalogue = excluded.catalogue",
            rusqlite::params![provider, credential, serde_json::to_string(catalogue)?],
        )?;
        Ok(())
    }

    /// Forget the model list of a sign-in that is gone.
    pub fn delete_sign_in_catalogue(&self, provider: &str, credential: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM sign_in_catalogue WHERE provider = ?1 AND credential = ?2",
            [provider, credential],
        )?;
        Ok(())
    }

    /// What this node's searches (`web_search`) cost since `since_ms`: how
    /// many were sent, and the US dollars recorded with them. Sessions'
    /// searches are their `web_searched` events, an external harness's its
    /// external events of that kind; a peer's mirrored events are not this
    /// node's spend.
    pub fn web_search_spend_since(&self, node_id: &str, since_ms: i64) -> Result<(i64, f64)> {
        let conn = self.conn.lock().unwrap();
        let mut total = (0i64, 0f64);
        for table in ["event", "external_event"] {
            let (count, usd): (i64, f64) = conn.query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(COALESCE(json_extract(payload, '$.usd'), 0)), 0.0)
                       FROM {table}
                      WHERE kind = 'web_searched' AND node_id = ?1 AND at_ms >= ?2"
                ),
                rusqlite::params![node_id, since_ms],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            total.0 += count;
            total.1 += usd;
        }
        Ok(total)
    }

    /// Record where session `id` executes: the runtime placement put it on,
    /// and that runtime's tier.
    pub fn set_session_runs_on(&self, id: &str, runtime: &str, tier: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE session SET runs_on=?2, runs_on_tier=?3, updated_ms=?4 WHERE id=?1",
            rusqlite::params![id, runtime, tier, now_ms()],
        )?;
        Ok(())
    }

    /// Append a peer's event under its origin seq. `None` if already present.
    pub fn append_mirrored_event(
        &self,
        node_id: &str,
        origin_seq: i64,
        e: &NewEvent,
    ) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT OR IGNORE INTO event (session_id, work_item_id, kind, ref_id, payload, at_ms,
                mono_ms, node_id, origin_seq)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![
                e.session_id,
                e.work_item_id,
                e.kind,
                e.ref_id,
                serde_json::to_string(&e.payload)?,
                e.at_ms,
                e.mono_ms,
                node_id,
                origin_seq
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        let seq = conn.last_insert_rowid();
        // A peer's plan is kept here as its own is there: an execute session
        // on the same work may start on this node.
        if e.kind == crate::session::state::event_kind::PLAN_ARTIFACT {
            if let Some(body) = e.payload["body"].as_str() {
                session_plan::put(
                    &conn,
                    &session_plan::SessionPlanRow::new(&e.session_id, body, e.at_ms),
                )?;
            }
        }
        Ok(Some(seq))
    }

    /// The highest origin seq mirrored for a peer's session, if any.
    pub fn mirrored_origin_max(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT MAX(origin_seq) FROM event WHERE session_id=?1",
            [session_id],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    /// Upsert a request a peer listed as waiting on `channel`. The channel is
    /// kept for a card with no session, which has nothing else to place it.
    /// An id already held for another node is never rewritten, and nor is
    /// the id of one of this node's own approvals, which an answer looks up
    /// first: either is `false`.
    /// The channel a permission request is kept by: a peer's card, the one
    /// it was listed on.
    pub fn permission_channel(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT channel FROM permission_request WHERE id = ?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Upsert a permission or approval an owner listed to us. Returns
    /// `false` only when the id is already bound to another node or is one
    /// of this node's own approvals.
    ///
    /// A listing is the owner's open cards at the time it was sent, so one
    /// replayed or delivered late is stale against a copy already closed
    /// here: a closed copy is never set back to waiting. A listed card past
    /// its `expires_ms` is held as expired rather than opened.
    pub fn upsert_permission_mirror(&self, p: &PermissionRow, channel: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let own: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM approval WHERE id = ?1)",
            [&p.id],
            |r| r.get(0),
        )?;
        if own {
            return Ok(false);
        }
        let held: Option<(String, String)> = conn
            .query_row(
                "SELECT node_id, state FROM permission_request WHERE id = ?1",
                [&p.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match &held {
            Some((node_id, _)) if *node_id != p.node_id => return Ok(false),
            // Closed here: a listing that still calls it waiting is stale.
            Some((_, state)) if state != "new" && p.state == "new" => return Ok(true),
            _ => {}
        }
        let state = if p.state == "new" && p.expires_ms > 0 && p.expires_ms < now_ms() {
            "expired"
        } else {
            p.state.as_str()
        };
        let changed = conn.execute(
            "INSERT INTO permission_request (id, session_id, node_id, rpc_id, tool_call_id, title,
                kind, raw_input, options, state, answer_option_id, created_ms, created_mono_ms,
                resolved_mono_ms, expires_ms, channel)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
             ON CONFLICT(id) DO UPDATE SET state=?10, answer_option_id=?11, resolved_mono_ms=?14,
                expires_ms=?15, title=?6, options=?9
             WHERE permission_request.node_id=?3",
            rusqlite::params![
                p.id,
                p.session_id,
                p.node_id,
                p.rpc_id,
                p.tool_call_id,
                p.title,
                p.kind,
                p.raw_input,
                p.options,
                state,
                p.answer_option_id,
                p.created_ms,
                p.created_mono_ms,
                p.resolved_mono_ms,
                p.expires_ms,
                channel
            ],
        )?;
        Ok(changed == 1)
    }

    /// Open permission rows of `node_id` in `channel` not in `keep` are
    /// expired: the owner no longer lists them as waiting. A row with no
    /// session is placed by the channel it was mirrored on.
    pub fn expire_absent_permissions(
        &self,
        node_id: &str,
        channel: &str,
        keep: &[String],
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT p.id FROM permission_request p LEFT JOIN session s ON s.id = p.session_id
             WHERE p.node_id=?1 AND COALESCE(s.channel, p.channel)=?2 AND p.state='new'",
        )?;
        let open: Vec<String> = stmt
            .query_map([node_id, channel], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut n = 0;
        for id in open.into_iter().filter(|id| !keep.contains(id)) {
            n += conn.execute(
                "UPDATE permission_request SET state='expired' WHERE id=?1 AND state='new'",
                [&id],
            )?;
        }
        Ok(n)
    }

    /// Each peer and channel with a card or question of that peer's held
    /// open here: whom to ask for its current listing after this node could
    /// not hear from it for a while. A card is placed the way its owner
    /// lists it, by its session's channel or else the channel it was
    /// mirrored on.
    pub fn open_mirrored_listings(&self, self_id: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT p.node_id, COALESCE(s.channel, p.channel) AS c
             FROM permission_request p LEFT JOIN session s ON s.id = p.session_id
             WHERE p.state='new' AND p.node_id<>?1 AND COALESCE(s.channel, p.channel) IS NOT NULL
             UNION
             SELECT node_id, channel FROM operator_question
             WHERE state='unanswered' AND node_id<>?1 AND session_id IS NOT NULL
             ORDER BY 1, 2",
        )?;
        let rows = stmt
            .query_map([self_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Close a peer's card mirrored here that its owner says is no longer
    /// waiting there. Returns whether a copy was open.
    pub fn expire_mirrored_permission(&self, id: &str, self_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE permission_request SET state='expired'
             WHERE id=?1 AND node_id<>?2 AND state='new'",
            [id, self_id],
        )?;
        Ok(n == 1)
    }

    /// Open permission rows of `node_id` placed on a channel it is no longer
    /// a member of are expired: an owner that left a channel stops listing
    /// on it, so [`Self::expire_absent_permissions`] never runs there again,
    /// and an answer would reach an owner that refuses a non-member's word.
    /// A row is placed the same way, by its session's channel or else the
    /// channel it was mirrored on.
    ///
    /// A frame the owner queued before it left can still be pulled after
    /// this runs, since the hub checks only that the reader is on the
    /// channel. It no longer reopens the card: [`Self::upsert_permission_mirror`]
    /// never sets a copy closed here back to waiting, and an answer would be
    /// refused anyway. Gating mirrored rows on the sender's current channels
    /// would drop a newly admitted peer's first cards, which arrive before the
    /// member list that names it; those are inserts, not reopens.
    pub fn expire_permissions_off_channels(&self, node_id: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE permission_request SET state='expired'
             WHERE state='new' AND id IN (
                SELECT p.id FROM permission_request p LEFT JOIN session s ON s.id = p.session_id
                WHERE p.node_id=?1 AND p.state='new'
                  AND COALESCE(s.channel, p.channel) NOT IN
                      (SELECT channel FROM node_channel WHERE node_id=?1))",
            [node_id],
        )
        .map_err(Into::into)
    }

    /// Upsert a review an owner mirrored to us. An ID collision from a
    /// different owner/channel never rewrites the existing row.
    ///
    /// Returns `false` only for that rejected collision. The owner's
    /// reviewer and its verdict come with the row, so the review page here
    /// shows what the owner's reviewer found.
    pub fn upsert_review_mirror(&self, r: &ReviewRow) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT INTO review (id, session_id, node_id, channel, kind, title, body, edited_title,
                edited_body, provider, target, diff, files, head_sha, base_ref, added, removed, state,
                verdict_reason, publish_result, claimed_ms, created_ms, created_mono_ms,
                resolved_mono_ms, updated_ms, lane, checks_json, publication_failed,
                review_session_id, ai_verdict_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,
                ?23,?24,?25,?26,?27,?28,?29,?30)
             ON CONFLICT(id) DO UPDATE SET title=?6, body=?7, edited_title=?8, edited_body=?9,
                diff=?12, files=?13, head_sha=?14, added=?16, removed=?17, state=?18,
                verdict_reason=?19, publish_result=?20, claimed_ms=?21, resolved_mono_ms=?24,
                updated_ms=?25, checks_json=?27, publication_failed=?28,
                review_session_id=?29, ai_verdict_json=?30
             WHERE node_id=excluded.node_id AND channel=excluded.channel
                AND session_id IS excluded.session_id AND kind=excluded.kind",
            rusqlite::params![
                r.id,
                r.session_id,
                r.node_id,
                r.channel,
                r.kind,
                r.title,
                r.body,
                r.edited_title,
                r.edited_body,
                r.provider,
                r.target,
                r.diff,
                r.files,
                r.head_sha,
                r.base_ref,
                r.added,
                r.removed,
                r.state,
                r.verdict_reason,
                r.publish_result,
                r.claimed_ms,
                r.created_ms,
                r.created_mono_ms,
                r.resolved_mono_ms,
                r.updated_ms,
                r.lane,
                r.checks_json,
                r.publication_failed,
                r.review_session_id,
                r.ai_verdict_json
            ],
        )?;
        Ok(changed == 1)
    }

    /// Code reviews of `node_id` in `channel` held open here that are not in
    /// `keep`, the owner's current listing of its open ones. The owner listing
    /// them no more says only that they left its queue: one approved and
    /// published there leaves it too, so these are read again from the owner
    /// rather than written off. An open report absent from the listing is
    /// gone here at once, since its owner keeps listing it once received.
    pub fn absent_open_reviews(
        &self,
        node_id: &str,
        channel: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, kind FROM review WHERE node_id=?1 AND channel=?2
             AND state IN ('new','claimed','revising','publishing')",
        )?;
        let open: Vec<(String, String)> = stmt
            .query_map([node_id, channel], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut absent = Vec::new();
        for (id, kind) in open.into_iter().filter(|(id, _)| !keep.contains(id)) {
            if kind == reports::KIND {
                conn.execute(
                    "UPDATE review SET state='gone', updated_ms=?2 WHERE id=?1",
                    rusqlite::params![id, now_ms()],
                )?;
            } else {
                absent.push(id);
            }
        }
        Ok(absent)
    }

    /// A review's metadata as its owner told its channel, stored or updated
    /// here without a diff. A new head drops a diff held for the old one; a
    /// code review's description is left as held (its owner gives it when the
    /// review is read). Returns `false` only for an id already bound to
    /// another owner, channel, session or kind, which is never rewritten.
    pub fn upsert_review_meta(&self, m: &crate::mesh::review_events::ReviewMeta) -> Result<bool> {
        let r = m.row();
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT INTO review (id, session_id, node_id, channel, kind, title, body, provider,
                target, diff, files, head_sha, base_ref, added, removed, state, claimed_ms,
                created_ms, created_mono_ms, updated_ms, lane, publication_failed, verdict_reason)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'',?10,?11,?12,?13,?14,?15,?16,?17,0,?18,?19,?20,
                ?22)
             ON CONFLICT(id) DO UPDATE SET title=?6,
                body=CASE WHEN excluded.kind=?21 THEN ?7 ELSE review.body END,
                target=?9, files=?10,
                diff=CASE WHEN review.head_sha=?11 THEN review.diff ELSE '' END,
                head_sha=?11, base_ref=?12, added=?13, removed=?14, state=?15, claimed_ms=?16,
                updated_ms=?18, lane=?19, publication_failed=?20, verdict_reason=?22
             WHERE node_id=excluded.node_id AND channel=excluded.channel
                AND session_id IS excluded.session_id AND kind=excluded.kind",
            rusqlite::params![
                r.id,
                r.session_id,
                r.node_id,
                r.channel,
                r.kind,
                r.title,
                r.body,
                r.provider,
                r.target,
                r.files,
                r.head_sha,
                r.base_ref,
                r.added,
                r.removed,
                r.state,
                r.claimed_ms,
                r.created_ms,
                r.updated_ms,
                r.lane,
                r.publication_failed,
                reports::KIND,
                r.verdict_reason,
            ],
        )?;
        if changed == 1 {
            // The owner's list, as it listed it: kept with the copy.
            conn.execute("DELETE FROM review_dependency WHERE review_id=?1", [&r.id])?;
            for after in &r.after {
                conn.execute(
                    "INSERT OR IGNORE INTO review_dependency (review_id, after_id, created_ms)
                     VALUES (?1,?2,?3)",
                    rusqlite::params![r.id, after, now_ms()],
                )?;
            }
        }
        Ok(changed == 1)
    }

    /// A peer's review claimed or let go there: `claimed_ms` as its owner
    /// holds it, and `new` or `claimed` to match while it is waiting.
    /// Returns whether the copy here changed.
    pub fn apply_review_claim(
        &self,
        node_id: &str,
        channel: &str,
        id: &str,
        claimed_ms: Option<i64>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET claimed_ms=?4,
                state=CASE WHEN state IN ('new','claimed')
                      THEN CASE WHEN ?4 IS NULL THEN 'new' ELSE 'claimed' END ELSE state END
             WHERE id=?1 AND node_id=?2 AND channel=?3",
            rusqlite::params![id, node_id, channel, claimed_ms],
        )?;
        Ok(n == 1)
    }

    /// A peer's review that left its owner's queue: what became of it, taken
    /// onto the copy here while that copy is open, or gone without the owner
    /// having said so. Gone from the owner is gone here for good. Returns
    /// whether the copy changed.
    pub fn close_mirrored_review(
        &self,
        node_id: &str,
        channel: &str,
        c: &crate::mesh::review_events::ReviewClosed,
    ) -> Result<bool> {
        if crate::mesh::review_events::OPEN_STATES.contains(&c.state.as_str()) {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let gone = (c.state == "gone").then(now_ms);
        let n = conn.execute(
            "UPDATE review SET state=?4, verdict_reason=?5, publish_result=?6, updated_ms=?7,
                publication_failed=NULL, gone_confirmed_ms=COALESCE(?8, gone_confirmed_ms)
             WHERE id=?1 AND node_id=?2 AND channel=?3
             AND (state IN ('new','claimed','revising','publishing')
                  OR (state='gone' AND gone_confirmed_ms IS NULL)
                  OR (kind=?9 AND state=?10))",
            rusqlite::params![
                c.id,
                node_id,
                channel,
                c.state,
                c.verdict_reason,
                c.publish_result,
                c.updated_ms,
                gone,
                reports::KIND,
                reports::ACKNOWLEDGED,
            ],
        )?;
        Ok(n == 1)
    }

    /// A peer's review its owner says it does not hold is gone here, if it is
    /// still open, and confirmed so. Returns whether it was.
    pub fn gone_mirrored_review(&self, node_id: &str, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        let n = conn.execute(
            "UPDATE review SET state='gone', updated_ms=?3, gone_confirmed_ms=?3
             WHERE id=?1 AND node_id=?2 AND state IN ('new','claimed','revising','publishing')",
            rusqlite::params![id, node_id, now],
        )?;
        Ok(n == 1)
    }

    /// Code reviews of `node_id` in `channel` held here as gone that the owner
    /// never confirmed gone, the most recently changed first. Earlier builds
    /// wrote a peer's review off as soon as the owner's listing left it out,
    /// which deciding it also does, so these are read again from the owner
    /// once. A report is gone at once by design and is not among them.
    pub fn unconfirmed_gone_reviews(&self, node_id: &str, channel: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM review WHERE node_id=?1 AND channel=?2 AND state='gone'
             AND gone_confirmed_ms IS NULL AND kind != ?3
             ORDER BY updated_ms DESC",
        )?;
        let ids = stmt
            .query_map(rusqlite::params![node_id, channel, reports::KIND], |r| {
                r.get(0)
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// What became of the code reviews `node_id` owns on `channel` decided
    /// since `since_ms`, the most recent first and at most `limit` of them.
    pub fn decided_review_outcomes(
        &self,
        node_id: &str,
        channel: &str,
        since_ms: i64,
        limit: usize,
    ) -> Result<Vec<ReviewOutcome>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, state, verdict_reason, publish_result, edited_title,
                claimed_ms, resolved_mono_ms, updated_ms, checks_json
             FROM review WHERE node_id=?1 AND channel=?2 AND kind != ?3
             AND state IN ('approved','rejected') AND updated_ms >= ?4
             ORDER BY updated_ms DESC LIMIT ?5",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![node_id, channel, reports::KIND, since_ms, limit as i64],
                |r| {
                    Ok(ReviewOutcome {
                        id: r.get(0)?,
                        state: r.get(1)?,
                        verdict_reason: r.get(2)?,
                        publish_result: r.get(3)?,
                        edited_title: r.get(4)?,
                        // Left out: an approved body runs to kilobytes, and
                        // every listing carried up to 200 of them. A peer
                        // reads it from the owner. The checks stay: they are
                        // small, and a peer shows them for a decided review
                        // without asking.
                        edited_body: None,
                        claimed_ms: r.get(5)?,
                        resolved_mono_ms: r.get(6)?,
                        updated_ms: r.get(7)?,
                        checks_json: r.get(8)?,
                    })
                },
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// A decided outcome `node_id` listed for one of its code reviews on
    /// `channel`, taken onto the copy held here while that copy is open, or
    /// gone without the owner having said so. A copy already decided, one
    /// of another owner or channel, and an outcome that is no decision are
    /// left alone. Returns whether the copy changed.
    pub fn apply_review_outcome(
        &self,
        node_id: &str,
        channel: &str,
        o: &ReviewOutcome,
    ) -> Result<bool> {
        if !matches!(o.state.as_str(), "approved" | "rejected") {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET state=?4, verdict_reason=?5, publish_result=?6, edited_title=?7,
                edited_body=COALESCE(?8, edited_body), claimed_ms=?9, resolved_mono_ms=?10,
                updated_ms=?11, checks_json=COALESCE(?12, checks_json), publication_failed=NULL
             WHERE id=?1 AND node_id=?2 AND channel=?3 AND kind != ?13
             AND (state IN ('new','claimed','revising','publishing')
                  OR (state='gone' AND gone_confirmed_ms IS NULL))",
            rusqlite::params![
                o.id,
                node_id,
                channel,
                o.state,
                o.verdict_reason,
                o.publish_result,
                o.edited_title,
                o.edited_body,
                o.claimed_ms,
                o.resolved_mono_ms,
                o.updated_ms,
                o.checks_json,
                reports::KIND
            ],
        )?;
        Ok(n == 1)
    }

    /// Code reviews of `node_id` held here that its listing may yet leave out
    /// or that are read again from it: open ones, and gone ones it never
    /// confirmed gone. With each one's channel.
    pub fn rereadable_mirrored_reviews(&self, node_id: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, channel FROM review WHERE node_id=?1 AND kind != ?2
             AND (state IN ('new','claimed','revising','publishing')
                  OR (state='gone' AND gone_confirmed_ms IS NULL))",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![node_id, reports::KIND], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The owner of a peer's review answered for it, so a copy still gone
    /// here is gone for good and is not asked about again. Returns whether a
    /// copy was confirmed.
    pub fn confirm_gone_mirrored_review(&self, node_id: &str, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET gone_confirmed_ms=?3 WHERE id=?1 AND node_id=?2
             AND state='gone' AND gone_confirmed_ms IS NULL",
            rusqlite::params![id, node_id, now_ms()],
        )?;
        Ok(n == 1)
    }

    pub fn sessions_of_node(&self, node_id: &str) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{SESSION_SELECT} WHERE node_id=?1 ORDER BY created_ms DESC"
        ))?;
        let rows = stmt
            .query_map([node_id], SessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Non-terminal sessions of `node_id` in `channel` absent from its snapshot
    /// are closed: the owner lost them. Returns the ids closed.
    pub fn close_absent_sessions(
        &self,
        node_id: &str,
        channel: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM session WHERE node_id=?1 AND channel=?2
             AND state NOT IN ('closed','killed_budget','failed')",
        )?;
        let open: Vec<String> = stmt
            .query_map([node_id, channel], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut closed = Vec::new();
        for id in open.into_iter().filter(|id| !keep.contains(id)) {
            conn.execute(
                "UPDATE session SET state='closed', end_reason='harness_exit',
                    last_error='lost on owner', turn_active=0, updated_ms=?2 WHERE id=?1",
                rusqlite::params![id, now_ms()],
            )?;
            closed.push(id);
        }
        Ok(closed)
    }
}

impl Store {}

/// One model request as the gateway saw it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRow {
    pub channel: String,
    pub node_id: String,
    pub session_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub at_ms: i64,
    /// Prompt tokens not read from a cache: fresh input and cache writes,
    /// whatever the provider's own spelling. This is what a budget is charged.
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub requests: i64,
    /// Read from the provider's cache: recorded, never charged.
    #[serde(default)]
    pub cache_read_tokens: i64,
    /// Written to the provider's cache; already inside `input_tokens`.
    #[serde(default)]
    pub cache_write_tokens: i64,
    /// The provider's id for the response, when it gave one.
    #[serde(default)]
    pub request_id: Option<String>,
}

/// `(session_id, provider, input_tokens, output_tokens, requests)`.
pub type SessionUsage = (String, String, i64, i64, i64);

/// One turn's ledger: what the gateway counted on the wire, what the harness
/// said it spent, what the budget was actually charged, and the verdict
/// between the two sources.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnUsageRow {
    pub turn: i64,
    pub gateway_input: i64,
    pub gateway_output: i64,
    pub gateway_requests: i64,
    pub harness_tokens: Option<i64>,
    pub harness_cost_usd: Option<f64>,
    pub charged_tokens: i64,
    pub state: String,
    pub started_ms: i64,
    pub settled_ms: Option<i64>,
    /// Read from a cache during the turn: shown, never charged.
    #[serde(default)]
    pub gateway_cache_read: i64,
    /// The harness's requests matched to the gateway's by id, and those on
    /// either side that were not. `None` when the harness reported nothing
    /// per request, as only the native harness does.
    #[serde(default)]
    pub requests_matched: Option<i64>,
    #[serde(default)]
    pub requests_unmatched: Option<i64>,
}

/// A turn's requests matched between the two sources by response id. An
/// unmatched harness request is named by its id, or null when it had none.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RequestMatch {
    pub matched: i64,
    /// Requests the harness reported that the gateway has no row for, or
    /// counted differently.
    pub harness_only: Vec<Option<String>>,
    /// Requests the gateway counted on this turn the harness never reported.
    pub gateway_only: Vec<String>,
}

impl RequestMatch {
    pub fn unmatched(&self) -> i64 {
        (self.harness_only.len() + self.gateway_only.len()) as i64
    }
}

impl TurnUsageRow {
    pub fn gateway_tokens(&self) -> i64 {
        self.gateway_input + self.gateway_output
    }
}

/// One row of a usage report: what the gateway counted for a channel and
/// provider, keyed further by model, local day or session (`UsageGroup`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageTotal {
    pub channel: String,
    pub provider: String,
    pub model: Option<String>,
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    /// Read from the provider's cache: recorded, never charged.
    #[serde(default)]
    pub cache_read_tokens: i64,
    /// Written to the provider's cache; already inside `input_tokens`.
    #[serde(default)]
    pub cache_write_tokens: i64,
    /// Distinct sessions behind the row; calls outside a session count none.
    #[serde(default)]
    pub sessions: i64,
    /// Priced where the provider carries a price; null otherwise.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// `YYYY-MM-DD`, the local day, when grouped by day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    /// When grouped by session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The session's work item title, else its review's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_item_id: Option<String>,
    /// `accepted` or `rejected`: the newest decided review of the session's change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
}

/// How a usage report keys its rows, past channel and provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UsageGroup {
    #[default]
    Model,
    Day,
    Session,
}

impl UsageGroup {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "model" => Some(Self::Model),
            "day" => Some(Self::Day),
            "session" => Some(Self::Session),
            _ => None,
        }
    }
}

/// Which usage a report covers: `[since_ms, until_ms)`, narrowed by any
/// filter that is set.
#[derive(Debug, Clone, Default)]
pub struct UsageQuery<'a> {
    pub channel: Option<&'a str>,
    pub since_ms: i64,
    pub until_ms: Option<i64>,
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub group: UsageGroup,
    /// Minutes east of UTC that a `Day` row's day is reckoned in. `None`
    /// takes the node's own offset (`TRACON_TZ_OFFSET_MINUTES`).
    pub tz_offset_minutes: Option<i64>,
}

/// The kv key holding the SHA-256 of the operator token. The token itself is
/// shown once by `tracon auth issue` and never stored anywhere.
pub const OPERATOR_TOKEN_KEY: &str = "operator_token_hash";

mod records {
    use super::*;

    /// One logged-in client. Keyed by the hash of its cookie, so a database
    /// read cannot mint a session.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct AuthSessionRow {
        pub token_hash: String,
        pub created_ms: i64,
        pub last_seen_ms: i64,
        pub expires_ms: i64,
        pub user_agent: Option<String>,
        /// When this client exchanged the operator token for its cookie: the
        /// start of its window to enroll the node's first passkey. `None` for
        /// a session from before passkeys.
        pub paired_ms: Option<i64>,
        /// For a session a signed-in browser approved for another window
        /// (`http::device`): what approved it, `local` or the approving
        /// session's short ID. Such a session never has `paired_ms`.
        #[serde(default)]
        pub delegated_from: Option<String>,
    }

    /// A phone (or any browser) this node pushes to. Keys are kept as the
    /// browser gave them, base64url.
    #[derive(Debug, Clone)]
    pub struct PushSubscriptionRow {
        pub id: String,
        /// The `auth_session` that registered it; `None` for a browser on
        /// this machine, which never logs in.
        pub session_hash: Option<String>,
        pub endpoint: String,
        pub p256dh: String,
        pub auth: String,
        pub user_agent: Option<String>,
        pub created_ms: i64,
        pub last_ok_ms: Option<i64>,
        pub fail_count: i64,
        /// What the push service said the last time it did not take a push,
        /// truncated; cleared by the next one it takes.
        pub last_error: Option<String>,
        pub last_error_ms: Option<i64>,
    }

    impl PushSubscriptionRow {
        pub fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
            Ok(Self {
                id: r.get("id")?,
                session_hash: r.get("session_hash")?,
                endpoint: r.get("endpoint")?,
                p256dh: r.get("p256dh")?,
                auth: r.get("auth")?,
                user_agent: r.get("user_agent")?,
                created_ms: r.get("created_ms")?,
                last_ok_ms: r.get("last_ok_ms")?,
                fail_count: r.get("fail_count")?,
                last_error: r.get("last_error")?,
                last_error_ms: r.get("last_error_ms")?,
            })
        }
    }

    impl AuthSessionRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                token_hash: r.get("token_hash")?,
                created_ms: r.get("created_ms")?,
                last_seen_ms: r.get("last_seen_ms")?,
                expires_ms: r.get("expires_ms")?,
                user_agent: r.get("user_agent")?,
                paired_ms: r.get("paired_ms")?,
                delegated_from: r.get("delegated_from")?,
            })
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ChannelRow {
        pub name: String,
        pub keyring: Vec<u8>,
        pub bindings_json: String,
        pub created_ms: i64,
        pub updated_ms: i64,
    }

    impl ChannelRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                name: r.get("name")?,
                keyring: r.get("keyring")?,
                bindings_json: r.get("bindings_json")?,
                created_ms: r.get("created_ms")?,
                updated_ms: r.get("updated_ms")?,
            })
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct NodeRow {
        pub id: String,
        pub name: String,
        pub state: String,
        pub failed_check: Option<String>,
        pub failed_detail: Option<String>,
        pub harness_id: String,
        pub harness_pinned: String,
        pub harness_found: Option<String>,
        pub models_json: Option<String>,
        pub checked_at_ms: Option<i64>,
        /// 1 for the row that is this node; peers are 0.
        #[serde(default)]
        pub is_self: i64,
        #[serde(default)]
        pub x25519_pub: Option<String>,
        #[serde(default)]
        pub last_seen_ms: Option<i64>,
        /// 0 once the hub has not heard from a peer within the presence window.
        #[serde(default = "one")]
        pub reachable: i64,
        /// The node's provider summary as its `Providers::list()` reports it,
        /// carried in the hello like `models_json`. NULL from older builds.
        #[serde(default)]
        pub providers_json: Option<String>,
        /// The application and mesh-wire revisions this node actually
        /// advertised in its hello. NULL means a legacy or not-yet-heard peer.
        #[serde(default)]
        pub app_version: Option<String>,
        #[serde(default)]
        pub wire_contract: Option<u32>,
        /// The verified policy signer and exact immutable bundle hash this
        /// node advertised. Absent is unknown, not a policy match.
        #[serde(default)]
        pub policy_identity: Option<String>,
        #[serde(default)]
        pub policy_sha256: Option<String>,
        /// `Some(true)` only when the peer advertises authenticated
        /// PolicyReceipt support. NULL means unknown or legacy.
        #[serde(default)]
        pub policy_receipt_v1: Option<bool>,
        /// Every harness this node runs, as `HarnessState`s. NULL from older
        /// builds, whose one harness is the `harness_*` columns.
        #[serde(default)]
        pub harnesses_json: Option<String>,
        /// The runtimes this node offers a session, as `OfferedRuntime`s: what a
        /// start's `execute_on` may name here. NULL from older builds, which
        /// take no `execute_on`.
        #[serde(default)]
        pub runtimes_json: Option<String>,
        /// Whether the node holds the operator key, as its hello says. NULL
        /// from older builds, and from a node that has not said.
        #[serde(default)]
        pub holds_operator_key: Option<bool>,
        /// The newest transfer package version the node reads
        /// (`transfers::TRANSFER_VERSION_*`), as its hello says. `None` for
        /// a node that has not said: version 2 at most.
        pub transfer_version: Option<u32>,
    }

    /// One runtime a node offers: its name, its tier, and whether it is
    /// what the node's placement rules pick now for a session that names
    /// none.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct OfferedRuntime {
        pub runtime: String,
        pub tier: String,
        #[serde(default)]
        pub default: bool,
        /// What a person calls it, and one line on what it is, as its
        /// driver says: so an interface that has never heard of a runtime a
        /// newer node runs can still name it. Absent from older builds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub about: Option<String>,
        /// The memory a session's sandbox gets there, when the node holds it
        /// to a figure (`provider::memory::limit`): what "start again with
        /// more memory" compares. Absent from older builds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub memory_bytes: Option<u64>,
        /// The CPUs a session gets there; none when the node sets none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cpu: Option<f64>,
        /// The disk a session gets there; none when the node sets none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub disk_bytes: Option<u64>,
        /// How many sessions run there at once; none for no limit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_sessions: Option<u32>,
        /// Whether a session can start there now, and why not when it
        /// cannot. Absent from older builds: unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ready: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub not_ready: Option<String>,
        /// Whether this build said its limits at all: false for an older
        /// one, whose figures are unknown rather than absent.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub limits: bool,
    }

    /// One harness a node runs: the version it pins and the one its image
    /// reported, and whether the image is built from this build's definitions.
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    pub struct HarnessState {
        pub id: String,
        pub pinned: String,
        #[serde(default)]
        pub found: Option<String>,
        /// The configured `[harness] id`, which breaks the tie for a model
        /// either harness runs.
        #[serde(default)]
        pub default: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub image: Option<String>,
        /// `current`, `stale`, `missing`, or `unknown` where the runtime
        /// cannot say (a label-less image, or a cluster that pulls on use).
        #[serde(default = "unknown")]
        pub image_state: String,
    }

    fn unknown() -> String {
        "unknown".into()
    }

    impl HarnessState {
        pub fn mismatch(&self) -> bool {
            self.found
                .as_ref()
                .is_some_and(|found| found != &self.pinned)
        }
    }

    fn one() -> i64 {
        1
    }

    impl NodeRow {
        /// Every harness this node runs. A row from an older build, or a
        /// peer that advertised none, runs its one configured harness.
        pub fn harnesses(&self) -> Vec<HarnessState> {
            self.harnesses_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<Vec<HarnessState>>(json).ok())
                .filter(|list| !list.is_empty())
                .unwrap_or_else(|| {
                    if self.harness_id.is_empty() {
                        return Vec::new();
                    }
                    vec![HarnessState {
                        id: self.harness_id.clone(),
                        pinned: self.harness_pinned.clone(),
                        found: self.harness_found.clone(),
                        default: true,
                        image: None,
                        image_state: unknown(),
                    }]
                })
        }

        /// The runtimes this node offers. Empty for a row from an older
        /// build, which takes no `execute_on`.
        pub fn runtimes(&self) -> Vec<OfferedRuntime> {
            self.runtimes_json
                .as_deref()
                .and_then(|json| serde_json::from_str(json).ok())
                .unwrap_or_default()
        }

        /// What fixes the failed check, for this node's runtime and error;
        /// `None` when no check failed.
        pub fn remedy(&self) -> Option<String> {
            let check = self.failed_check.as_deref()?;
            let local = self
                .runtimes()
                .iter()
                .find_map(|r| crate::provider::ProviderKind::parse(&r.runtime))
                .map(crate::provider::described::of);
            Some(crate::boundary::checks::remedy(
                check,
                self.failed_detail.as_deref().unwrap_or_default(),
                local,
            ))
        }

        /// The wire shape the interface and the mesh share.
        pub fn to_json(&self) -> Value {
            let models: Value = self
                .models_json
                .as_deref()
                .and_then(|m| serde_json::from_str(m).ok())
                .unwrap_or_else(|| serde_json::json!([]));
            serde_json::json!({
                "id": self.id,
                "name": self.name,
                "state": self.state,
                "failed_check": self.failed_check,
                "failed_detail": self.failed_detail,
                "remedy": self.remedy(),
                "harness": {
                    "id": self.harness_id,
                    "pinned": self.harness_pinned,
                    "found": self.harness_found,
                    "mismatch": self.harness_found.as_ref().map(|f| f != &self.harness_pinned).unwrap_or(false),
                },
                "harnesses": self.harnesses().into_iter().map(|h| {
                    let mismatch = h.mismatch();
                    let mut v = serde_json::to_value(h).unwrap_or_default();
                    v["mismatch"] = Value::Bool(mismatch);
                    v
                }).collect::<Vec<_>>(),
                "models": models,
                "runtimes": self.runtimes(),
                "checked_at_ms": self.checked_at_ms,
                "is_self": self.is_self != 0,
                "reachable": self.reachable != 0,
                "last_seen_ms": self.last_seen_ms,
                "x25519_pub": self.x25519_pub,
                "providers": self
                    .providers_json
                    .as_deref()
                    .and_then(|p| serde_json::from_str::<Value>(p).ok()),
                "application_version": self.app_version,
                "wire_contract": self.wire_contract,
                "policy": {
                    "identity": self.policy_identity,
                    "sha256": self.policy_sha256,
                    "receipt_v1": self.policy_receipt_v1,
                    "holds_key": self.holds_operator_key,
                },
                "transfer_version": self.transfer_version,
            })
        }

        /// A peer's row from its own wire shape. `is_self`, `reachable`, and
        /// `last_seen_ms` are the receiver's to set, never the sender's.
        pub fn from_json(v: &Value) -> Option<Self> {
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
            Some(Self {
                id: s("id")?,
                name: s("name").unwrap_or_default(),
                state: s("state").unwrap_or_else(|| "unknown".into()),
                failed_check: s("failed_check"),
                failed_detail: s("failed_detail"),
                harness_id: v["harness"]["id"].as_str().unwrap_or("").to_string(),
                harness_pinned: v["harness"]["pinned"].as_str().unwrap_or("").to_string(),
                harness_found: v["harness"]["found"].as_str().map(String::from),
                models_json: v.get("models").map(|m| m.to_string()),
                checked_at_ms: v.get("checked_at_ms").and_then(Value::as_i64),
                is_self: 0,
                x25519_pub: s("x25519_pub"),
                last_seen_ms: None,
                reachable: 1,
                providers_json: v
                    .get("providers")
                    .filter(|p| !p.is_null())
                    .map(|p| p.to_string()),
                app_version: s("application_version"),
                wire_contract: v
                    .get("wire_contract")
                    .and_then(Value::as_u64)
                    .and_then(|version| version.try_into().ok()),
                policy_identity: v["policy"]["identity"].as_str().map(String::from),
                policy_sha256: v["policy"]["sha256"].as_str().map(String::from),
                policy_receipt_v1: v["policy"]["receipt_v1"].as_bool(),
                holds_operator_key: v["policy"]["holds_key"].as_bool(),
                transfer_version: v
                    .get("transfer_version")
                    .and_then(Value::as_u64)
                    .and_then(|version| version.try_into().ok()),
                harnesses_json: v
                    .get("harnesses")
                    .and_then(|list| serde_json::from_value::<Vec<HarnessState>>(list.clone()).ok())
                    .filter(|list| !list.is_empty())
                    .and_then(|list| serde_json::to_string(&list).ok()),
                runtimes_json: v
                    .get("runtimes")
                    .and_then(|list| {
                        serde_json::from_value::<Vec<OfferedRuntime>>(list.clone()).ok()
                    })
                    .filter(|list| !list.is_empty())
                    .and_then(|list| serde_json::to_string(&list).ok()),
            })
        }
    }

    impl NodeRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                id: r.get("id")?,
                name: r.get("name")?,
                state: r.get("state")?,
                failed_check: r.get("failed_check")?,
                failed_detail: r.get("failed_detail")?,
                harness_id: r.get("harness_id")?,
                harness_pinned: r.get("harness_pinned")?,
                harness_found: r.get("harness_found")?,
                models_json: r.get("models_json")?,
                checked_at_ms: r.get("checked_at_ms")?,
                is_self: r.get("is_self")?,
                x25519_pub: r.get("x25519_pub")?,
                last_seen_ms: r.get("last_seen_ms")?,
                reachable: r.get("reachable")?,
                providers_json: r.get("providers_json")?,
                app_version: r.get("app_version")?,
                wire_contract: r.get("wire_contract")?,
                policy_identity: r.get("policy_identity")?,
                policy_sha256: r.get("policy_sha256")?,
                policy_receipt_v1: r
                    .get::<_, Option<i64>>("policy_receipt_v1")?
                    .map(|value| value != 0),
                harnesses_json: r.get("harnesses_json")?,
                runtimes_json: r.get("runtimes_json").unwrap_or(None),
                holds_operator_key: r
                    .get::<_, Option<i64>>("holds_operator_key")
                    .unwrap_or(None)
                    .map(|value| value != 0),
                transfer_version: r.get("transfer_version").unwrap_or(None),
            })
        }
    }

    /// One repository the node has run sessions against.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct RecentRepo {
        pub repo_path: String,
        pub last_used_ms: i64,
        pub sessions: i64,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SessionRow {
        pub id: String,
        pub node_id: String,
        pub channel: String,
        pub work_item_id: Option<String>,
        pub repo_path: String,
        pub worktree_path: Option<String>,
        pub branch: String,
        pub harness_id: String,
        /// What the node expected of the harness: the version it is pinned to.
        pub harness_version: String,
        /// What the harness said it was in its handshake, and the protocol
        /// revision this session negotiated. NULL until the handshake lands,
        /// and on rows written before these columns existed.
        #[serde(default)]
        pub harness_agent: Option<String>,
        #[serde(default)]
        pub harness_found: Option<String>,
        #[serde(default)]
        pub harness_protocol: Option<String>,
        pub harness_session_id: Option<String>,
        pub container_name: Option<String>,
        pub model: String,
        #[serde(default)]
        pub project_id: Option<String>,
        /// `plan`, `execute`, or `review`.
        #[serde(default = "default_phase")]
        pub phase: String,
        /// The policy bundle version the session started under.
        #[serde(default)]
        pub policy_version: Option<i64>,
        /// For a review session: the review it was spawned to read.
        #[serde(default)]
        pub review_id: Option<String>,
        pub budget_tokens: i64,
        pub tokens_used: i64,
        pub cost_usd: Option<f64>,
        pub context_used: Option<i64>,
        pub context_size: Option<i64>,
        pub state: String,
        pub end_reason: Option<String>,
        pub last_error: Option<String>,
        pub turn_active: i64,
        pub draft: Option<String>,
        pub draft_updated_ms: Option<i64>,
        pub created_ms: i64,
        pub started_mono_ms: Option<i64>,
        pub ended_mono_ms: Option<i64>,
        pub updated_ms: i64,
        /// When the operator put this session away. Presentation only: the
        /// state and the phase are untouched, and nothing about the session's
        /// history changes. NULL means it is still on the home.
        #[serde(default)]
        pub archived_ms: Option<i64>,
        /// When this session was archived as legacy: its harness is not one
        /// this build has an adapter for, so it is read-only for good. The
        /// row keeps `harness_id` and `harness_version` so the transcript
        /// stays interpretable against the thing that produced it. NULL for
        /// every session a supported harness ran.
        #[serde(default)]
        pub legacy_ms: Option<i64>,
        /// The session this one was created from, when it was. Set by
        /// `reopen`, which never reuses a legacy session's id.
        #[serde(default)]
        pub parent_session: Option<String>,
        /// The session whose work this one continues. Set by `reopen`
        /// alongside `parent_session`; they are separate because a fork has a
        /// parent and continues nothing.
        #[serde(default)]
        pub continued_from: Option<String>,
        /// The session this one was forked from: a new session started on a
        /// branch of its own from that session's branch and context, on this
        /// node or another, while that session carried on. Not a
        /// continuation, so not part of the lineage `continued_from` and
        /// `parent_session` make; the source records a `forked` event naming
        /// this session, and its forks are the sessions that name it here.
        #[serde(default)]
        pub forked_from: Option<String>,
        /// The launch manifest this session was staged from: the operator's
        /// skills, instructions, agents, approved plugins and the provider
        /// set and policy revision the launch settled, as one digest. Written
        /// once, at launch, and never afterwards — a later revision is for
        /// the next session, not this one. NULL on a session from a node that
        /// has no manifest, and on rows written before the column.
        #[serde(default)]
        pub manifest_digest: Option<String>,
        /// The id the caller gave the create that made this session, when it
        /// gave one: a create retried with the same id on the same owner and
        /// channel is answered with this row instead of making another.
        /// Written once, at creation. Omitted from the wire when absent, so
        /// a peer on an older build reads the row as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub request_id: Option<String>,
        /// What the open turn has spent so far through the gateway: input
        /// plus output of its `model_usage` rows, cache reads left out, the
        /// same figure the gateway's budget check adds to `tokens_used`
        /// ([`Store::open_turn_spend`]). Derived when the row is read and
        /// never stored: 0 between turns, and 0 again once the turn settles
        /// into `tokens_used`. A mirror carries the owner's figure on frames
        /// and reads 0 from its own store, which has no ledger rows.
        #[serde(default)]
        pub open_turn_tokens: i64,
        /// The runtime that executes the session (`podman`, `apple`,
        /// `kubernetes`; `digitalocean` on rows from older nodes), as
        /// placement resolved it, and that
        /// runtime's tier (`container`, `microvm`). `node_id` is the node
        /// that supervises it; this is where its sandbox is. Set when
        /// placement resolves and again if the session is placed again.
        /// NULL until then, and on rows from before; omitted from the wire
        /// when absent, so an older peer reads the row as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub runs_on: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub runs_on_tier: Option<String>,
        /// What started it: `operator`, `schedule`, `session` or
        /// `follow_up` (`session::StartedBy`). NULL on rows from before,
        /// read as the operator; omitted from the wire when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub started_by: Option<String>,
        /// A session put away while it waited on the operator: the waits it
        /// waits on, each `{tool, id, about}`, as it was put away. Cleared
        /// by nothing; the row is read with its state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub held_on: Option<serde_json::Value>,
        /// When its sandbox was put away while it waited (paused, everything
        /// in it kept) rather than released. NULL while it runs, and once it
        /// is brought back or released; omitted from the wire when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sandbox_paused_ms: Option<i64>,
        /// What a session the node paused for the operator waits on:
        /// `{source, reason, at_ms}` with `source` one of `sign_in`,
        /// `budget`, `watchdog`, and for a sign-in `provider`, `credential`,
        /// `node_id` and `deadline_ms`. NULL while it runs, when the operator
        /// paused it, and for an exhaustion pause the node wakes by itself;
        /// omitted from the wire when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub paused_for: Option<serde_json::Value>,
        /// The `https` page its work came from, when it was started from a
        /// link that named one ([`crate::session::origin`]). A session that
        /// continues this one keeps it; omitted from the wire when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub origin: Option<String>,
    }

    fn default_phase() -> String {
        "execute".into()
    }

    impl SessionRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                id: r.get("id")?,
                node_id: r.get("node_id")?,
                channel: r.get("channel")?,
                work_item_id: r.get("work_item_id")?,
                repo_path: r.get("repo_path")?,
                worktree_path: r.get("worktree_path")?,
                branch: r.get("branch")?,
                harness_id: r.get("harness_id")?,
                harness_version: r.get("harness_version")?,
                harness_agent: r.get("harness_agent")?,
                harness_found: r.get("harness_found")?,
                harness_protocol: r.get("harness_protocol")?,
                harness_session_id: r.get("harness_session_id")?,
                container_name: r.get("container_name")?,
                model: r.get("model")?,
                project_id: r.get("project_id")?,
                phase: r.get("phase")?,
                policy_version: r.get("policy_version")?,
                review_id: r.get("review_id")?,
                budget_tokens: r.get("budget_tokens")?,
                tokens_used: r.get("tokens_used")?,
                cost_usd: r.get("cost_usd")?,
                context_used: r.get("context_used")?,
                context_size: r.get("context_size")?,
                state: r.get("state")?,
                end_reason: r.get("end_reason")?,
                last_error: r.get("last_error")?,
                turn_active: r.get("turn_active")?,
                draft: r.get("draft")?,
                draft_updated_ms: r.get("draft_updated_ms")?,
                created_ms: r.get("created_ms")?,
                started_mono_ms: r.get("started_mono_ms")?,
                ended_mono_ms: r.get("ended_mono_ms")?,
                updated_ms: r.get("updated_ms")?,
                archived_ms: r.get("archived_ms")?,
                legacy_ms: r.get("legacy_ms")?,
                parent_session: r.get("parent_session")?,
                continued_from: r.get("continued_from")?,
                forked_from: r.get("forked_from")?,
                manifest_digest: r.get("manifest_digest")?,
                request_id: r.get("request_id")?,
                // Only the reads built on `SESSION_SELECT` compute it.
                open_turn_tokens: r.get("open_turn_tokens").unwrap_or(0),
                runs_on: r.get("runs_on").unwrap_or(None),
                runs_on_tier: r.get("runs_on_tier").unwrap_or(None),
                started_by: r.get("started_by").unwrap_or(None),
                held_on: r
                    .get::<_, Option<String>>("held_on")
                    .unwrap_or(None)
                    .and_then(|text| serde_json::from_str(&text).ok()),
                sandbox_paused_ms: r.get("sandbox_paused_ms").unwrap_or(None),
                paused_for: r
                    .get::<_, Option<String>>("paused_for")
                    .unwrap_or(None)
                    .and_then(|text| serde_json::from_str(&text).ok()),
                origin: r.get("origin").unwrap_or(None),
            })
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct EventRow {
        pub seq: i64,
        /// The owning node. Empty only for rows older than the column.
        #[serde(default)]
        pub node_id: String,
        pub session_id: String,
        pub work_item_id: Option<String>,
        pub kind: String,
        pub ref_id: Option<String>,
        pub payload: Value,
        pub at_ms: i64,
        pub mono_ms: i64,
    }

    impl EventRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            let payload: String = r.get("payload")?;
            Ok(Self {
                seq: r.get("seq")?,
                node_id: r.get::<_, Option<String>>("node_id")?.unwrap_or_default(),
                session_id: r.get("session_id")?,
                work_item_id: r.get("work_item_id")?,
                kind: r.get("kind")?,
                ref_id: r.get("ref_id")?,
                payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                at_ms: r.get("at_ms")?,
                mono_ms: r.get("mono_ms")?,
            })
        }
    }

    #[derive(Debug, Clone)]
    pub struct NewEvent {
        pub session_id: String,
        pub work_item_id: Option<String>,
        pub kind: String,
        pub ref_id: Option<String>,
        pub payload: Value,
        pub at_ms: i64,
        pub mono_ms: i64,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct PermissionRow {
        pub id: String,
        pub session_id: Option<String>,
        pub node_id: String,
        pub rpc_id: i64,
        pub tool_call_id: Option<String>,
        pub title: String,
        pub kind: Option<String>,
        pub raw_input: Option<String>,
        pub options: String,
        pub state: String,
        pub answer_option_id: Option<String>,
        pub created_ms: i64,
        pub created_mono_ms: i64,
        pub resolved_mono_ms: Option<i64>,
        pub expires_ms: i64,
    }

    impl PermissionRow {
        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                id: r.get("id")?,
                session_id: r.get("session_id")?,
                node_id: r.get("node_id")?,
                rpc_id: r.get("rpc_id")?,
                tool_call_id: r.get("tool_call_id")?,
                title: r.get("title")?,
                kind: r.get("kind")?,
                raw_input: r.get("raw_input")?,
                options: r.get("options")?,
                state: r.get("state")?,
                answer_option_id: r.get("answer_option_id")?,
                created_ms: r.get("created_ms")?,
                created_mono_ms: r.get("created_mono_ms")?,
                resolved_mono_ms: r.get("resolved_mono_ms")?,
                expires_ms: r.get("expires_ms")?,
            })
        }
    }

    /// What the session holding a request was started to do. Derived at read
    /// time from the session and its work item rather than stored on the
    /// request: the request is about one call, the intent is about the session
    /// that made it, and the two change independently. Every field is
    /// optional because a mirrored request can arrive before its session does.
    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct PermissionIntent {
        pub channel: Option<String>,
        pub phase: Option<String>,
        pub branch: Option<String>,
        pub work_item_id: Option<String>,
        pub work_item_title: Option<String>,
        /// The state of the session that raised it. A request whose session
        /// has ended can no longer reach a running harness, whatever the
        /// operator answers.
        pub session_state: Option<String>,
    }

    /// A waiting request with that intent beside it. The interface reads this;
    /// the row alone says what is being asked and nothing about why.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct PermissionView {
        #[serde(flatten)]
        pub request: PermissionRow,
        pub intent: PermissionIntent,
    }

    impl std::ops::Deref for PermissionView {
        type Target = PermissionRow;
        fn deref(&self) -> &PermissionRow {
            &self.request
        }
    }

    impl From<PermissionRow> for PermissionView {
        /// A request with nothing known about the session behind it. The
        /// queue always joins; this is for a caller holding a bare row.
        fn from(request: PermissionRow) -> Self {
            Self {
                request,
                intent: PermissionIntent::default(),
            }
        }
    }

    impl PermissionView {
        pub(in crate::store) fn from_joined_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                request: PermissionRow::from_row(r)?,
                intent: PermissionIntent {
                    channel: r.get("intent_channel")?,
                    phase: r.get("intent_phase")?,
                    branch: r.get("intent_branch")?,
                    work_item_id: r.get("intent_work_item_id")?,
                    work_item_title: r.get("intent_work_item_title")?,
                    session_state: r.get("intent_session_state")?,
                },
            })
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ReviewRow {
        pub id: String,
        /// The session that submitted it; none for a harness the operator
        /// runs themselves.
        pub session_id: Option<String>,
        pub node_id: String,
        pub channel: String,
        pub kind: String,
        pub title: String,
        pub body: String,
        pub edited_title: Option<String>,
        pub edited_body: Option<String>,
        pub provider: String,
        pub target: String,
        pub diff: String,
        pub files: String,
        pub head_sha: String,
        pub base_ref: String,
        pub added: i64,
        pub removed: i64,
        pub state: String,
        pub verdict_reason: Option<String>,
        pub publish_result: Option<String>,
        pub claimed_ms: Option<i64>,
        pub created_ms: i64,
        pub created_mono_ms: i64,
        pub resolved_mono_ms: Option<i64>,
        pub updated_ms: i64,
        /// The deterministic checks that passed at submit.
        #[serde(default)]
        pub checks_json: Option<String>,
        /// The fresh session that read this review, when one was spawned.
        #[serde(default)]
        pub review_session_id: Option<String>,
        /// That session's verdict: `{verdict, summary, findings}`.
        #[serde(default)]
        pub ai_verdict_json: Option<String>,
        /// A unified diff the operator edited by hand, carried back to the
        /// agent with the notes. The agent applies it and resubmits; nothing
        /// but the agent writes to the worktree.
        #[serde(default)]
        pub revision_patch: Option<String>,
        /// The label the submitting external harness gave, for display.
        #[serde(default)]
        pub lane: Option<String>,
        /// Why the latest approval failed to publish, while the review is
        /// back with the operator. `open_reviews` reads it off the publication
        /// record for a review of this node's; the column holds only what a
        /// peer's owner listed for its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub publication_failed: Option<String>,
        /// The reviews this one publishes after (`store::review_dependency`),
        /// by id. Read by the queries that list it (`AFTER_IDS`); empty from
        /// any other.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub after: Vec<String>,
    }

    /// One row of the review history (`Store::decided_reviews`).
    #[derive(Debug, Clone, PartialEq, Serialize)]
    pub struct DecidedReview {
        pub id: String,
        /// The node that holds it: this one, or the peer it is mirrored from.
        pub node_id: String,
        pub channel: String,
        /// The session that submitted it; none for a harness the operator
        /// runs.
        pub session_id: Option<String>,
        /// The label that harness gave, if any.
        pub lane: Option<String>,
        /// What it was approved as: the operator's edit, else the agent's.
        pub title: String,
        pub provider: String,
        /// The forge project, the branch it publishes to, and the branch
        /// it publishes.
        pub project: Option<String>,
        pub base: Option<String>,
        pub branch: Option<String>,
        /// The review's state: `approved` or `rejected` once decided.
        pub state: String,
        /// The published change's address, once there is one.
        pub publish_result: Option<String>,
        /// When it was decided; none while it is open.
        pub decided_ms: Option<i64>,
        pub created_ms: i64,
        /// What the history is ordered by: decided, else submitted.
        pub at_ms: i64,
    }

    /// Which reviews `Store::review_history` lists.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub enum ReviewView {
        Open,
        Published,
        #[default]
        Decided,
        All,
    }

    /// The filters of `Store::review_history`.
    #[derive(Debug, Clone, Default)]
    pub struct ReviewListing<'a> {
        pub view: ReviewView,
        pub channel: Option<&'a str>,
        /// Only reviews from a harness the operator runs.
        pub external: bool,
        /// The forge project (`owner/name`).
        pub project: Option<&'a str>,
        /// Matched against the title, the branch and the change's address.
        pub search: Option<&'a str>,
    }

    /// What became of a decided code review, as its owner lists it to peers:
    /// the verdict and what publishing it produced, without the diff a peer
    /// holding the review already has.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ReviewOutcome {
        pub id: String,
        pub state: String,
        pub verdict_reason: Option<String>,
        pub publish_result: Option<String>,
        pub edited_title: Option<String>,
        /// Not listed by the owner any more (see `decided_review_outcomes`);
        /// kept so an outcome that names one still applies it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub edited_body: Option<String>,
        pub claimed_ms: Option<i64>,
        pub resolved_mono_ms: Option<i64>,
        pub updated_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub checks_json: Option<String>,
    }

    impl ReviewRow {
        /// The text a verdict approves: what the operator edited if they did,
        /// otherwise what the agent wrote.
        pub fn approved_title(&self) -> &str {
            self.edited_title.as_deref().unwrap_or(&self.title)
        }
        pub fn approved_body(&self) -> &str {
            self.edited_body.as_deref().unwrap_or(&self.body)
        }

        pub(super) fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
            Ok(Self {
                id: r.get("id")?,
                session_id: r.get("session_id")?,
                node_id: r.get("node_id")?,
                channel: r.get("channel")?,
                kind: r.get("kind")?,
                title: r.get("title")?,
                body: r.get("body")?,
                edited_title: r.get("edited_title")?,
                edited_body: r.get("edited_body")?,
                provider: r.get("provider")?,
                target: r.get("target")?,
                diff: r.get("diff")?,
                files: r.get("files")?,
                head_sha: r.get("head_sha")?,
                base_ref: r.get("base_ref")?,
                added: r.get("added")?,
                removed: r.get("removed")?,
                state: r.get("state")?,
                verdict_reason: r.get("verdict_reason")?,
                publish_result: r.get("publish_result")?,
                claimed_ms: r.get("claimed_ms")?,
                created_ms: r.get("created_ms")?,
                created_mono_ms: r.get("created_mono_ms")?,
                resolved_mono_ms: r.get("resolved_mono_ms")?,
                updated_ms: r.get("updated_ms")?,
                checks_json: r.get("checks_json")?,
                review_session_id: r.get("review_session_id")?,
                ai_verdict_json: r.get("ai_verdict_json")?,
                revision_patch: r.get("revision_patch")?,
                lane: r.get("lane")?,
                publication_failed: r.get("publication_failed")?,
                // Only a query that selects `AFTER_IDS` has the column.
                after: r
                    .get::<_, Option<String>>("after_ids")
                    .ok()
                    .flatten()
                    .map(|ids| super::review_dependency::split_ids(&ids))
                    .unwrap_or_default(),
            })
        }
    }

    /// Sparse column updates for a session. Only `Some` fields are written.
    #[derive(Debug, Default)]
    pub struct SessionPatch {
        pub state: Option<String>,
        pub end_reason: Option<String>,
        pub last_error: Option<String>,
        pub worktree_path: Option<String>,
        pub harness_session_id: Option<String>,
        pub harness_agent: Option<String>,
        pub harness_found: Option<String>,
        pub harness_protocol: Option<String>,
        pub container_name: Option<String>,
        pub turn_active: Option<bool>,
        pub tokens_used: Option<i64>,
        pub cost_usd: Option<f64>,
        pub context_used: Option<i64>,
        pub context_size: Option<i64>,
        pub budget_tokens: Option<i64>,
        pub started_mono_ms: Option<i64>,
        pub ended_mono_ms: Option<i64>,
        /// Written once, at launch, when the manifest the session was staged
        /// from is known.
        pub manifest_digest: Option<String>,
        /// What a session put away waiting on the operator waits on, as JSON.
        pub held_on: Option<String>,
        /// When its sandbox was put away; `Some(None)` clears it.
        pub sandbox_paused_ms: Option<Option<i64>>,
        /// What a session the node paused waits on, as JSON; `Some(None)`
        /// clears it.
        pub paused_for: Option<Option<String>>,
    }

    impl SessionPatch {
        pub fn state(s: impl Into<String>) -> Self {
            Self {
                state: Some(s.into()),
                ..Default::default()
            }
        }

        fn columns(self) -> (Vec<&'static str>, Vec<Box<dyn rusqlite::ToSql>>) {
            let mut sets: Vec<&str> = Vec::new();
            let mut vals: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            macro_rules! push {
                ($col:literal, $field:expr) => {
                    if let Some(v) = $field {
                        sets.push(concat!($col, "=?"));
                        vals.push(Box::new(v));
                    }
                };
            }
            push!("state", self.state);
            push!("end_reason", self.end_reason);
            push!("last_error", self.last_error);
            push!("worktree_path", self.worktree_path);
            push!("harness_session_id", self.harness_session_id);
            push!("harness_agent", self.harness_agent);
            push!("harness_found", self.harness_found);
            push!("harness_protocol", self.harness_protocol);
            push!("container_name", self.container_name);
            push!("turn_active", self.turn_active.map(|b| b as i64));
            push!("tokens_used", self.tokens_used);
            push!("cost_usd", self.cost_usd);
            push!("context_used", self.context_used);
            push!("context_size", self.context_size);
            push!("budget_tokens", self.budget_tokens);
            push!("started_mono_ms", self.started_mono_ms);
            push!("ended_mono_ms", self.ended_mono_ms);
            push!("manifest_digest", self.manifest_digest);
            push!("held_on", self.held_on);
            push!("sandbox_paused_ms", self.sandbox_paused_ms);
            push!("paused_for", self.paused_for);
            (sets, vals)
        }

        pub(super) fn apply(self, conn: &Connection, id: &str) -> Result<()> {
            let (mut sets, mut vals) = self.columns();
            if sets.is_empty() {
                return Ok(());
            }
            sets.push("updated_ms=?");
            vals.push(Box::new(now_ms()));
            let sql = format!("UPDATE session SET {} WHERE id=?", sets.join(", "));
            let mut params: Vec<&dyn rusqlite::ToSql> = vals.iter().map(|b| b.as_ref()).collect();
            let id_owned = id.to_string();
            params.push(&id_owned);
            conn.execute(&sql, params.as_slice())?;
            Ok(())
        }

        /// Same, but only when the row is still in `expected_state`; reports
        /// whether it matched. A multi-step transition (starting -> running)
        /// uses this to refuse to resurrect a row a concurrent Stop already
        /// made terminal between the caller's last check and this write.
        pub(super) fn apply_if(
            self,
            conn: &Connection,
            id: &str,
            expected_state: &str,
        ) -> Result<bool> {
            let (mut sets, mut vals) = self.columns();
            if sets.is_empty() {
                return Ok(false);
            }
            sets.push("updated_ms=?");
            vals.push(Box::new(now_ms()));
            let sql = format!(
                "UPDATE session SET {} WHERE id=? AND state=?",
                sets.join(", ")
            );
            let mut params: Vec<&dyn rusqlite::ToSql> = vals.iter().map(|b| b.as_ref()).collect();
            let id_owned = id.to_string();
            let expected_owned = expected_state.to_string();
            params.push(&id_owned);
            params.push(&expected_owned);
            Ok(conn.execute(&sql, params.as_slice())? > 0)
        }

        /// Same, but refused while the row is in any of `excluded`; reports
        /// whether it applied. The exclusion is evaluated by SQLite as part
        /// of the write, which is what makes it a fence rather than a check
        /// a concurrent Stop can slip past.
        pub(super) fn apply_unless(
            self,
            conn: &Connection,
            id: &str,
            excluded: &[&str],
        ) -> Result<bool> {
            let (mut sets, mut vals) = self.columns();
            if sets.is_empty() {
                return Ok(false);
            }
            sets.push("updated_ms=?");
            vals.push(Box::new(now_ms()));
            let placeholders = vec!["?"; excluded.len()].join(",");
            let sql = format!(
                "UPDATE session SET {} WHERE id=? AND state NOT IN ({placeholders})",
                sets.join(", ")
            );
            let mut params: Vec<&dyn rusqlite::ToSql> = vals.iter().map(|b| b.as_ref()).collect();
            let id_owned = id.to_string();
            params.push(&id_owned);
            let excluded_owned: Vec<String> = excluded.iter().map(|s| s.to_string()).collect();
            for state in &excluded_owned {
                params.push(state);
            }
            Ok(conn.execute(&sql, params.as_slice())? > 0)
        }
    }
}

impl Store {
    // ---- operator auth ----

    pub fn kv_get(&self, k: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    pub fn kv_put(&self, k: &str, v: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO kv (k, v, updated_ms) VALUES (?1,?2,?3)
             ON CONFLICT(k) DO UPDATE SET v=excluded.v, updated_ms=excluded.updated_ms",
            rusqlite::params![k, v, now_ms()],
        )?;
        Ok(())
    }

    pub fn kv_delete(&self, k: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM kv WHERE k=?1", [k])? > 0)
    }

    /// Every key under `prefix`, with its value and when it was written,
    /// in key order.
    pub fn kv_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT k, v, updated_ms FROM kv WHERE substr(k, 1, length(?1)) = ?1 ORDER BY k",
        )?;
        let rows = stmt
            .query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Set the operator token hash and drop every logged-in client in one
    /// transaction: rotating the token must not leave an old cookie working.
    pub fn set_operator_token(&self, hash: Option<&str>) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        match hash {
            Some(h) => {
                tx.execute(
                    "INSERT INTO kv (k, v, updated_ms) VALUES (?1,?2,?3)
                     ON CONFLICT(k) DO UPDATE SET v=excluded.v, updated_ms=excluded.updated_ms",
                    rusqlite::params![OPERATOR_TOKEN_KEY, h, now_ms()],
                )?;
            }
            None => {
                tx.execute("DELETE FROM kv WHERE k=?1", [OPERATOR_TOKEN_KEY])?;
            }
        }
        tx.execute("DELETE FROM auth_session", [])?;
        // Ceremonies in flight were bound to those sessions. The enrolled
        // passkeys stay: they belong to the operator, not to the token, and
        // rotating a leaked token must not also hand its holder a fresh
        // enrollment window.
        tx.execute("DELETE FROM webauthn_challenge", [])?;
        // So were device approvals still waiting or not yet collected: one
        // approved before the rotation must not mint a session after it.
        tx.execute(device::REVOKE_DEVICE_APPROVALS, [now_ms()])?;
        // The devices those clients registered go with them; a browser on
        // this machine has no session and stays.
        tx.execute(
            "DELETE FROM push_subscription WHERE session_hash IS NOT NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn auth_session_insert(&self, r: &AuthSessionRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO auth_session
               (token_hash, created_ms, last_seen_ms, expires_ms, user_agent, paired_ms, delegated_from)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            rusqlite::params![
                r.token_hash,
                r.created_ms,
                r.last_seen_ms,
                r.expires_ms,
                r.user_agent,
                r.paired_ms,
                r.delegated_from
            ],
        )?;
        Ok(())
    }

    /// The row for a presented cookie, if it exists and has not expired.
    pub fn auth_session_live(&self, token_hash: &str, now: i64) -> Result<Option<AuthSessionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM auth_session WHERE token_hash=?1 AND expires_ms > ?2",
            rusqlite::params![token_hash, now],
            AuthSessionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn auth_session_touch(&self, token_hash: &str, now: i64, expires_ms: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE auth_session SET last_seen_ms=?2, expires_ms=?3 WHERE token_hash=?1",
            rusqlite::params![token_hash, now, expires_ms],
        )?;
        Ok(())
    }

    pub fn auth_session_delete(&self, token_hash: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM auth_session WHERE token_hash=?1", [token_hash])?;
        Ok(())
    }

    pub fn auth_sessions(&self) -> Result<Vec<AuthSessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM auth_session ORDER BY created_ms DESC")?;
        let rows = stmt
            .query_map([], AuthSessionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Spend an operator assertion's nonce, kept until `until_ms`. Whether it
    /// was fresh.
    pub fn operator_assertion_spend(&self, nonce: &str, until_ms: i64, now: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM operator_assertion_spent WHERE until_ms < ?1",
            [now],
        )?;
        let n = conn.execute(
            "INSERT OR IGNORE INTO operator_assertion_spent (nonce, until_ms) VALUES (?1, ?2)",
            rusqlite::params![nonce, until_ms],
        )?;
        Ok(n == 1)
    }

    pub fn auth_sessions_purge(&self, now: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM auth_session WHERE expires_ms <= ?1", [now])?;
        conn.execute(
            "DELETE FROM push_subscription WHERE session_hash IS NOT NULL
             AND session_hash NOT IN (SELECT token_hash FROM auth_session)",
            [],
        )?;
        Ok(())
    }

    // ---- push subscriptions ----

    /// Register or refresh a device by its endpoint: a browser that
    /// resubscribes after a re-login re-binds the same endpoint to the new
    /// session rather than leaving an orphan.
    pub fn push_subscription_upsert(&self, r: &PushSubscriptionRow) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO push_subscription
                (id, session_hash, endpoint, p256dh, auth, user_agent, created_ms, last_ok_ms, fail_count)
             VALUES (?1,?2,?3,?4,?5,?6,?7,NULL,0)
             ON CONFLICT(endpoint) DO UPDATE SET
                session_hash=excluded.session_hash, p256dh=excluded.p256dh,
                auth=excluded.auth, user_agent=excluded.user_agent, fail_count=0",
            rusqlite::params![
                r.id,
                r.session_hash,
                r.endpoint,
                r.p256dh,
                r.auth,
                r.user_agent,
                r.created_ms
            ],
        )?;
        conn.query_row(
            "SELECT id FROM push_subscription WHERE endpoint=?1",
            [&r.endpoint],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }

    /// Every device whose session is still logged in, or that belongs to a
    /// browser on this machine.
    pub fn push_subscriptions_live(&self, now: i64) -> Result<Vec<PushSubscriptionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT p.* FROM push_subscription p
             LEFT JOIN auth_session a ON a.token_hash = p.session_hash
             WHERE p.session_hash IS NULL OR a.expires_ms > ?1
             ORDER BY p.created_ms",
        )?;
        let rows = stmt.query_map([now], PushSubscriptionRow::from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn push_subscriptions(&self) -> Result<Vec<PushSubscriptionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM push_subscription ORDER BY created_ms")?;
        let rows = stmt.query_map([], PushSubscriptionRow::from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn push_subscription_delete(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM push_subscription WHERE id=?1", [id])? > 0)
    }

    pub fn push_subscription_delete_endpoint(&self, endpoint: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "DELETE FROM push_subscription WHERE endpoint=?1",
            [endpoint],
        )? > 0)
    }

    /// A delivery landed: the device is alive, and any run of failures ends.
    pub fn push_subscription_ok(&self, id: &str, now: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE push_subscription
                SET last_ok_ms=?2, fail_count=0, last_error=NULL, last_error_ms=NULL
              WHERE id=?1",
            rusqlite::params![id, now],
        )?;
        Ok(())
    }

    /// A delivery did not land, for the reason given; returns the run of
    /// failures so far.
    pub fn push_subscription_failed(&self, id: &str, reason: &str, now: i64) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE push_subscription
                SET fail_count=fail_count+1, last_error=?2, last_error_ms=?3
              WHERE id=?1",
            rusqlite::params![id, reason, now],
        )?;
        conn.query_row(
            "SELECT fail_count FROM push_subscription WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    /// A push service took a push about these items.
    pub fn push_announced_mark(&self, tags: &[String], now: i64) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for tag in tags {
            tx.execute(
                "INSERT OR IGNORE INTO push_announced (tag, announced_ms) VALUES (?1, ?2)",
                rusqlite::params![tag, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Of the items waiting now, the ones some push service already took a
    /// push about; everything else is forgotten, since it no longer waits.
    pub fn push_announced_keep(
        &self,
        waiting: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let known: Vec<String> = {
            let mut stmt = tx.prepare("SELECT tag FROM push_announced")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let waiting: std::collections::HashSet<&String> = waiting.iter().collect();
        let mut kept = std::collections::HashSet::new();
        for tag in known {
            if waiting.contains(&tag) {
                kept.insert(tag);
            } else {
                tx.execute("DELETE FROM push_announced WHERE tag=?1", [&tag])?;
            }
        }
        tx.commit()?;
        Ok(kept)
    }

    // ---- review ----

    pub fn insert_review(&self, r: &ReviewRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO review (id, session_id, node_id, channel, kind, title, body, edited_title,
                edited_body, provider, target, diff, files, head_sha, base_ref, added, removed,
                state, verdict_reason, publish_result, claimed_ms, created_ms, created_mono_ms,
                resolved_mono_ms, updated_ms, checks_json, review_session_id, ai_verdict_json, revision_patch,
                lane)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,
                ?22,?23,?24,?25,?26,?27,?28,?29,?30)",
            rusqlite::params![
                r.id,
                r.session_id,
                r.node_id,
                r.channel,
                r.kind,
                r.title,
                r.body,
                r.edited_title,
                r.edited_body,
                r.provider,
                r.target,
                r.diff,
                r.files,
                r.head_sha,
                r.base_ref,
                r.added,
                r.removed,
                r.state,
                r.verdict_reason,
                r.publish_result,
                r.claimed_ms,
                r.created_ms,
                r.created_mono_ms,
                r.resolved_mono_ms,
                r.updated_ms,
                r.checks_json,
                r.review_session_id,
                r.ai_verdict_json,
                r.revision_patch,
                r.lane
            ],
        )?;
        Ok(())
    }

    pub fn set_checks(&self, id: &str, checks_json: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE review SET checks_json=?2, updated_ms=?3 WHERE id=?1",
            rusqlite::params![id, checks_json, now_ms()],
        )?;
        Ok(())
    }

    /// Record checks run on `head_sha` for a review, only while the review is
    /// still undecided and still of that commit: the check and the write are
    /// one statement, so a resubmission landing between them never gets
    /// another commit's results. Whether they were written.
    pub fn set_checks_at(&self, id: &str, head_sha: &str, checks_json: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            &format!(
                "UPDATE review SET checks_json=?3, updated_ms=?4
                 WHERE id=?1 AND head_sha=?2 AND state IN ({})",
                continuation::CARRIED
            ),
            rusqlite::params![id, head_sha, checks_json, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Clear a review's checks record if it is still `checks_json` on
    /// `head_sha`, whatever the review's state: what was said while checks
    /// ran, once they stopped without saying anything else. Whether it was.
    pub fn clear_checks_if(&self, id: &str, head_sha: &str, checks_json: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET checks_json=NULL, updated_ms=?4
             WHERE id=?1 AND head_sha=?2 AND checks_json=?3",
            rusqlite::params![id, head_sha, checks_json, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Replace the checks record of every undecided review `node_id` owns
    /// that still says its checks are running (one entry, outcome `running`)
    /// with `checks_json`: after a restart nothing is running them. A decided
    /// review is left as it is. The reviews it replaced.
    pub fn interrupt_running_checks(
        &self,
        node_id: &str,
        checks_json: &str,
    ) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT id FROM review
                 WHERE node_id=?1 AND state IN ({})
                   AND checks_json IS NOT NULL AND json_valid(checks_json)
                   AND json_array_length(checks_json)=1
                   AND json_extract(checks_json, '$[0].outcome')='running'",
                continuation::CARRIED
            ))?;
            let rows = stmt
                .query_map([node_id], |row| row.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            rows
        };
        for id in &ids {
            tx.execute(
                "UPDATE review SET checks_json=?2, updated_ms=?3 WHERE id=?1",
                rusqlite::params![id, checks_json, now_ms()],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// The undecided reviews `node_id` owns whose reason for having no
    /// reviewer yet begins with `waiting`.
    pub fn undecided_reviews_waiting(&self, node_id: &str, waiting: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT id FROM review
             WHERE node_id=?1 AND state IN ({})
               AND substr(review_session_reason, 1, length(?2))=?2",
            continuation::CARRIED
        ))?;
        let rows = stmt
            .query_map(rusqlite::params![node_id, waiting], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Whether a review is still undecided and still of `head_sha`: what
    /// [`Store::set_checks_at`] would write onto.
    pub fn review_undecided_at(&self, id: &str, head_sha: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                &format!(
                    "SELECT 1 FROM review WHERE id=?1 AND head_sha=?2 AND state IN ({})",
                    continuation::CARRIED
                ),
                rusqlite::params![id, head_sha],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Attach the review session the node spawned for a review.
    pub fn set_review_session(&self, id: &str, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE review SET review_session_id=?2, review_session_reason=NULL, updated_ms=?3
             WHERE id=?1",
            rusqlite::params![id, session_id, now_ms()],
        )?;
        Ok(())
    }

    /// Record why no review session started for a review. A reviewer that
    /// started before keeps its id, so its verdict still reads as its own.
    pub fn set_review_session_reason(&self, id: &str, reason: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE review SET review_session_reason=?2, updated_ms=?3 WHERE id=?1",
            rusqlite::params![id, reason, now_ms()],
        )?;
        Ok(())
    }

    /// Why the last attempt to start a review session for a review started
    /// none, if it did not.
    pub fn review_session_reason(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT review_session_reason FROM review WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map(Option::flatten)
        .map_err(Into::into)
    }

    /// Record a review session's verdict. Never a decision: the human's
    /// verdict is the only one that resolves the row. A review that has
    /// already been decided takes none: a reviewer finishing after the
    /// operator has approved or rejected is late, and writing its opinion
    /// onto a settled card would rewrite the record of what was decided
    /// against. Nor does a verdict on `revision_id` replace one already
    /// there on a later revision: a reviewer still reading an earlier one
    /// that finishes last would otherwise put its stale verdict over the
    /// current one.
    pub fn set_ai_verdict(
        &self,
        id: &str,
        verdict_json: &str,
        revision_id: Option<&str>,
    ) -> Result<VerdictRecorded> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET ai_verdict_json=?2, updated_ms=?3
             WHERE id=?1 AND state IN ('new','claimed','revising')
               AND NOT EXISTS (
                 SELECT 1 FROM review_revision placed, review_revision mine
                  WHERE mine.id=?4 AND mine.review_id=?1 AND placed.review_id=?1
                    AND placed.id=json_extract(review.ai_verdict_json, '$.revision_id')
                    AND (placed.created_ms, placed.id) > (mine.created_ms, mine.id))",
            rusqlite::params![id, verdict_json, now_ms(), revision_id],
        )?;
        if n == 1 {
            return Ok(VerdictRecorded::Recorded);
        }
        let state: Option<String> = conn
            .query_row("SELECT state FROM review WHERE id=?1", [id], |r| r.get(0))
            .optional()?;
        Ok(match state {
            Some(state) if matches!(state.as_str(), "new" | "claimed" | "revising") => {
                VerdictRecorded::Superseded
            }
            Some(state) => VerdictRecorded::Decided(state),
            None => VerdictRecorded::Gone,
        })
    }

    pub fn get_review(&self, id: &str) -> Result<Option<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!(
                "SELECT *, {} FROM review WHERE id=?1",
                review_dependency::AFTER_IDS
            ),
            [id],
            ReviewRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Code reviews of `head_sha` on this channel and node that nobody has
    /// decided or started revising, newest first.
    pub fn undecided_reviews_at(
        &self,
        channel: &str,
        node_id: &str,
        head_sha: &str,
    ) -> Result<Vec<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM review
             WHERE channel=?1 AND node_id=?2 AND head_sha=?3 AND kind<>?4
               AND state IN ('new','claimed')
             ORDER BY created_ms DESC",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![channel, node_id, head_sha, reports::KIND],
                ReviewRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Reviews still waiting on the operator, oldest first. Ordered after
    /// permission requests in the queue: requests expire, reviews do not.
    pub fn open_reviews(&self) -> Result<Vec<ReviewRow>> {
        let mut rows: Vec<ReviewRow> = {
            let conn = self.conn.lock().unwrap();
            // An interrupted publish remains visible for operator
            // reconciliation; it is never silently reset and retried.
            let mut stmt = conn.prepare(&format!(
                "SELECT *, {} FROM review
                     WHERE state IN ('new','claimed','revising','publishing')
                     ORDER BY created_ms ASC",
                review_dependency::AFTER_IDS
            ))?;
            let rows = stmt
                .query_map([], ReviewRow::from_row)?
                .collect::<std::result::Result<_, _>>()?;
            rows
        };
        for row in &mut rows {
            self.read_publication_failure(row)?;
        }
        Ok(rows)
    }

    /// Set why `row` last failed to publish: off this node's publication
    /// record for a review it owns, or as the owner listed it for a peer's,
    /// which has no record here.
    fn read_publication_failure(&self, row: &mut ReviewRow) -> Result<()> {
        let mirrored = row
            .publication_failed
            .take()
            .filter(|_| matches!(row.state.as_str(), "new" | "claimed"));
        row.publication_failed = match self.failed_publication(row)? {
            Some(failed) => Some(failed.note.unwrap_or_default()),
            None => mirrored,
        };
        Ok(())
    }

    /// Reviews that must cross the mesh. This intentionally includes
    /// acknowledged narrative reports so peers retain their terminal receipt,
    /// but keeps them out of the operator's waiting queue.
    pub fn mirrored_reviews(&self) -> Result<Vec<ReviewRow>> {
        let mut rows: Vec<ReviewRow> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&format!(
                "SELECT *, {} FROM review
                 WHERE state IN ('new','claimed','revising','publishing')
                    OR (kind=?1 AND state=?2)
                 ORDER BY created_ms ASC",
                review_dependency::AFTER_IDS
            ))?;
            let rows = stmt
                .query_map(
                    rusqlite::params![reports::KIND, reports::ACKNOWLEDGED],
                    ReviewRow::from_row,
                )?
                .collect::<std::result::Result<_, _>>()?;
            rows
        };
        for row in &mut rows {
            self.read_publication_failure(row)?;
        }
        Ok(rows)
    }

    /// Claim on open, as the design decided: a metric, not a lock. Only a
    /// review `node_id` owns is claimed: a peer's copy holds what its owner
    /// lists, and a claim here would be released here into an open review
    /// the owner may long since have decided.
    /// Whether it changed: one already claimed, decided or a peer's is not.
    pub fn claim_review(&self, node_id: &str, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET state='claimed', claimed_ms=COALESCE(claimed_ms, ?3), updated_ms=?3
             WHERE id=?1 AND node_id=?2 AND state='new'",
            rusqlite::params![id, node_id, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Keep a claim fresh while someone still has the review open, so the
    /// sweeper does not take it for abandoned: a peer renewing its watch.
    pub fn touch_claim(&self, node_id: &str, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE review SET updated_ms=?3 WHERE id=?1 AND node_id=?2 AND state='claimed'",
            rusqlite::params![id, node_id, now_ms()],
        )?;
        Ok(())
    }

    /// Resolve a review exactly once. Returns false if it was already decided,
    /// so a second verdict cannot overwrite the first, or if `revision_id`
    /// names a revision the review has since moved past. Used for rejection;
    /// an approval goes through `begin_publish` → `finish_publish`.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_review(
        &self,
        id: &str,
        state: &str,
        reason: Option<&str>,
        edited_title: Option<&str>,
        edited_body: Option<&str>,
        publish_result: Option<&str>,
        resolved_mono_ms: i64,
        revision_id: Option<&str>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            &format!(
                "UPDATE review SET state=?2, verdict_reason=?3, edited_title=COALESCE(?4, edited_title),
                    edited_body=COALESCE(?5, edited_body), publish_result=?6, resolved_mono_ms=?7,
                    updated_ms=?8
                 WHERE id=?1 AND state IN ('new','claimed','revising') {}",
                decided_revision_is_current(9),
            ),
            rusqlite::params![
                id, state, reason, edited_title, edited_body, publish_result, resolved_mono_ms,
                now_ms(), revision_id
            ],
        )?;
        Ok(n == 1)
    }

    /// Claim the publish. Moves a review awaiting a verdict into `publishing`
    /// and returns whether this call won. Only the winner may push, so two
    /// concurrent approvals open the change once, not once each. `revision_id`
    /// is the revision the caller validated and is about to publish; the claim
    /// only succeeds if it is still the latest one, so a resubmit that lands
    /// between validation and this call loses the race rather than silently
    /// having its bytes attributed to this approval.
    pub fn begin_publish(&self, id: &str, revision_id: Option<&str>) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let current: Option<String> = conn
            .query_row(
                "SELECT id FROM review_revision WHERE review_id=?1 ORDER BY created_ms DESC, id DESC LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if current.as_deref() != revision_id {
            return Ok(false);
        }
        let n = conn.execute(
            "UPDATE review SET state='publishing', updated_ms=?2
             WHERE id=?1 AND state IN ('new','claimed')",
            rusqlite::params![id, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Reclaim a publish a previous process left in flight. The review is
    /// already `publishing` — no other claim can be taken while it is — so
    /// there is nothing to win here; what this checks is that the revision
    /// being resumed is still the latest, exactly as `begin_publish` does, so
    /// a resubmission that landed since is not published under the old claim.
    pub fn reclaim_publish(&self, id: &str, revision_id: Option<&str>) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let current: Option<String> = conn
            .query_row(
                "SELECT id FROM review_revision WHERE review_id=?1 ORDER BY created_ms DESC, id DESC LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if current.as_deref() != revision_id {
            return Ok(false);
        }
        let n = conn.execute(
            "UPDATE review SET updated_ms=?2 WHERE id=?1 AND state='publishing'",
            rusqlite::params![id, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Complete a publish: record the approved bytes and where they landed. Only
    /// a row this call moved into `publishing` is finished.
    /// What a session's reviews put on the forge, oldest first: each
    /// published review's id and where it landed.
    pub fn session_publications(&self, session_id: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, publish_result FROM review
             WHERE session_id=?1 AND state='approved' AND publish_result IS NOT NULL
               AND publish_result != ''
             ORDER BY updated_ms",
        )?;
        let rows = stmt
            .query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// When anything was last recorded on a session: what idleness is
    /// measured from.
    pub fn last_event_ms(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT MAX(at_ms) FROM event WHERE session_id=?1",
            [session_id],
            |r| r.get(0),
        )?)
    }

    pub fn finish_publish(
        &self,
        id: &str,
        title: &str,
        body: &str,
        publish_result: &str,
        target: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET state='approved', edited_title=?2, edited_body=?3,
                publish_result=?4, resolved_mono_ms=0, updated_ms=?5, target=?6
             WHERE id=?1 AND state='publishing'",
            rusqlite::params![id, title, body, publish_result, now_ms(), target],
        )?;
        Ok(n == 1)
    }

    /// Undo a publish claim when the forge refused, so the review returns to the
    /// queue rather than being stuck mid-publish.
    pub fn abort_publish(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE review SET state='claimed', updated_ms=?2
             WHERE id=?1 AND state='publishing'",
            rusqlite::params![id, now_ms()],
        )?;
        Ok(())
    }

    /// Release a claim: the operator navigated away or their client went quiet.
    /// A claim measures attention, so one that never releases would report every
    /// review as attended forever. Only a review `node_id` owns: a peer's
    /// claim is its owner's to release.
    /// Whether it changed.
    pub fn release_review(&self, node_id: &str, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE review SET state='new', claimed_ms=NULL, updated_ms=?3
             WHERE id=?1 AND node_id=?2 AND state='claimed'",
            rusqlite::params![id, node_id, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Claims older than the grace period, for the sweeper. A dropped socket
    /// should not zero the attention count; a closed laptop should. Only
    /// claims on reviews `node_id` owns.
    pub fn stale_claims(&self, node_id: &str, older_than_ms: i64) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let cutoff = now_ms() - older_than_ms;
        let mut stmt = conn.prepare(
            "SELECT id FROM review WHERE node_id=?1 AND state='claimed'
             AND COALESCE(updated_ms, 0) < ?2",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![node_id, cutoff], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Changes requested: the review stays in the queue, marked so the operator
    /// can see it is waiting on the agent rather than on them. Returns false if
    /// the review was no longer awaiting a verdict, or if `revision_id` names a
    /// revision the review has since moved past.
    pub fn request_changes(
        &self,
        id: &str,
        notes: &str,
        patch: Option<&str>,
        revision_id: Option<&str>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            &format!(
                "UPDATE review SET state='revising', verdict_reason=?2, revision_patch=?4,
                    updated_ms=?3
                 WHERE id=?1 AND state IN ('new','claimed') {}",
                decided_revision_is_current(5),
            ),
            rusqlite::params![id, notes, now_ms(), patch, revision_id],
        )?;
        Ok(n == 1)
    }

    /// A resubmission keeps the same review, so the operator sees one evolving
    /// thread rather than a new card each time.
    pub fn revise_review(
        &self,
        id: &str,
        diff: &str,
        files: &str,
        head_sha: &str,
        added: i64,
        removed: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            // The patch is cleared with the notes: it described the diff that
            // has just been replaced.
            "UPDATE review SET diff=?2, files=?3, head_sha=?4, added=?5, removed=?6, state='new',
                verdict_reason=NULL, revision_patch=NULL, claimed_ms=NULL, resolved_mono_ms=NULL,
                updated_ms=?7
             WHERE id=?1 AND state='revising'",
            rusqlite::params![id, diff, files, head_sha, added, removed, now_ms()],
        )?;
        Ok(n == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn node(store: &Store) -> String {
        let n = NodeRow {
            id: "n1".into(),
            name: "test".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "omp".into(),
            harness_pinned: "18.0.4".into(),
            harness_found: Some("18.0.4".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: Some("1.0.0".into()),
            wire_contract: Some(3),
            policy_identity: Some("identity".into()),
            policy_sha256: Some("bundle".into()),
            policy_receipt_v1: Some(true),
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        };
        store.put_node(&n).unwrap();
        n.id
    }

    #[test]
    fn a_node_advertisement_round_trips_optional_compatibility_metadata() {
        let store = Store::open_in_memory().unwrap();
        let id = node(&store);
        let summary = r#"[{"name":"anthropic","state":"connected"}]"#;
        store.set_node_providers(&id, summary).unwrap();
        let v = store.get_node(&id).unwrap().unwrap().to_json();
        assert_eq!(v["providers"][0]["name"], "anthropic");
        // A peer reads the row off the wire: observed metadata survives.
        let back = NodeRow::from_json(&v).unwrap();
        assert_eq!(back.providers_json.as_deref(), Some(summary));
        assert_eq!(back.app_version.as_deref(), Some("1.0.0"));
        assert_eq!(back.wire_contract, Some(3));
        assert_eq!(back.policy_identity.as_deref(), Some("identity"));
        assert_eq!(back.policy_sha256.as_deref(), Some("bundle"));
        assert_eq!(back.policy_receipt_v1, Some(true));
        // Older advertisements omit these facts. Their absence is preserved as
        // unknown rather than reconstructed as compatibility.
        let mut old = v.clone();
        old.as_object_mut().unwrap().remove("providers");
        old.as_object_mut().unwrap().remove("application_version");
        old.as_object_mut().unwrap().remove("wire_contract");
        old["policy"].as_object_mut().unwrap().clear();
        let old = NodeRow::from_json(&old).unwrap();
        assert!(old.providers_json.is_none());
        assert!(old.app_version.is_none());
        assert!(old.wire_contract.is_none());
        assert!(old.policy_identity.is_none());
        assert!(old.policy_sha256.is_none());
        assert!(old.policy_receipt_v1.is_none());
    }

    #[test]
    fn a_node_advertises_every_harness_and_an_older_one_lists_its_only_one() {
        let store = Store::open_in_memory().unwrap();
        let id = node(&store);
        let mut row = store.get_node(&id).unwrap().unwrap();
        let harnesses = vec![
            HarnessState {
                id: "native".into(),
                pinned: "0.35.0".into(),
                found: Some("0.35.0".into()),
                default: true,
                image: Some("localhost/tracon-harness-native".into()),
                image_state: "current".into(),
            },
            HarnessState {
                id: "claude".into(),
                pinned: "2.1.295".into(),
                found: Some("2.1.200".into()),
                default: false,
                image: Some("localhost/tracon-harness-claude".into()),
                image_state: "stale".into(),
            },
        ];
        row.harnesses_json = Some(serde_json::to_string(&harnesses).unwrap());
        store.put_node(&row).unwrap();
        let v = store.get_node(&id).unwrap().unwrap().to_json();
        assert_eq!(v["harnesses"][1]["id"], "claude");
        assert_eq!(v["harnesses"][1]["mismatch"], true);
        assert_eq!(v["harnesses"][0]["mismatch"], false);
        assert_eq!(NodeRow::from_json(&v).unwrap().harnesses(), harnesses);

        // An older peer says nothing of harnesses: it runs its configured one.
        let mut old = v.clone();
        old.as_object_mut().unwrap().remove("harnesses");
        let old = NodeRow::from_json(&old).unwrap();
        assert!(old.harnesses_json.is_none());
        let only = old.harnesses();
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].id, old.harness_id);
        assert!(only[0].default);
        assert_eq!(only[0].image_state, "unknown");
    }

    pub(super) fn session(store: &Store, id: &str, node_id: &str) {
        store
            .insert_session(&SessionRow {
                id: id.into(),
                node_id: node_id.into(),
                channel: "personal".into(),
                work_item_id: None,
                repo_path: "/repo".into(),
                worktree_path: None,
                branch: "feat/x".into(),
                harness_id: "omp".into(),
                harness_version: "18.0.4".into(),
                harness_agent: None,
                harness_found: None,
                harness_protocol: None,
                harness_session_id: None,
                container_name: None,
                model: "m".into(),
                project_id: None,
                phase: "execute".into(),
                policy_version: None,
                review_id: None,
                budget_tokens: 1000,
                tokens_used: 0,
                cost_usd: None,
                context_used: None,
                context_size: None,
                state: "running".into(),
                end_reason: None,
                last_error: None,
                turn_active: 0,
                draft: None,
                draft_updated_ms: None,
                created_ms: now_ms(),
                started_mono_ms: Some(0),
                ended_mono_ms: None,
                updated_ms: now_ms(),
                archived_ms: None,
                legacy_ms: None,
                parent_session: None,
                continued_from: None,
                forked_from: None,
                manifest_digest: None,
                open_turn_tokens: 0,
                runs_on: None,
                runs_on_tier: None,
                started_by: None,
                held_on: None,
                sandbox_paused_ms: None,
                paused_for: None,
                origin: None,
                request_id: None,
            })
            .unwrap();
    }

    /// The review history lists decided code reviews newest decision first,
    /// held here or mirrored, each once, a page at a time, filtered to
    /// external ones or a channel, and never hidden by an archived session.
    #[test]
    fn decided_reviews_page_newest_first_and_filter() {
        let store = Store::open_in_memory().unwrap();
        let me = node(&store);
        store.ensure_peer_node("n2").unwrap();
        session(&store, "s1", &me);
        store.set_session_archived("s1", Some(7)).unwrap();
        let review = |id: &str,
                      session: Option<&str>,
                      holder: &str,
                      channel: &str,
                      state: &str,
                      updated: i64| {
            store
                .insert_review(&ReviewRow {
                    id: id.into(),
                    session_id: session.map(str::to_string),
                    node_id: holder.into(),
                    channel: channel.into(),
                    kind: "code".into(),
                    title: format!("title {id}"),
                    body: "b".into(),
                    edited_title: None,
                    edited_body: None,
                    provider: "github".into(),
                    target:
                        r#"{"provider":"github","project":"o/r","base":"main","branch":"feat/x"}"#
                            .into(),
                    diff: String::new(),
                    files: "[]".into(),
                    head_sha: "abc".into(),
                    base_ref: "main".into(),
                    added: 0,
                    removed: 0,
                    state: state.into(),
                    verdict_reason: None,
                    publish_result: (state == "approved")
                        .then(|| "https://github.com/o/r/pull/9".to_string()),
                    claimed_ms: None,
                    created_ms: 1,
                    created_mono_ms: 0,
                    resolved_mono_ms: None,
                    updated_ms: updated,
                    checks_json: None,
                    review_session_id: None,
                    ai_verdict_json: None,
                    revision_patch: None,
                    lane: session.is_none().then(|| "laptop".to_string()),
                    publication_failed: None,
                    after: Vec::new(),
                })
                .unwrap();
        };
        review("a", Some("s1"), &me, "work", "approved", 10);
        review("b", None, &me, "work", "rejected", 30);
        review("c", None, "n2", "personal", "approved", 20);
        review("d", None, &me, "work", "new", 40);
        let mut report = store.get_review("b").unwrap().unwrap();
        report.id = "e".into();
        report.kind = reports::KIND.into();
        store.insert_review(&report).unwrap();
        let ids = |rows: Vec<DecidedReview>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();

        let all = store.decided_reviews(None, false, None, 10).unwrap();
        assert_eq!(ids(all.clone()), ["b", "c", "a"]);
        assert_eq!(all[1].node_id, "n2");
        assert_eq!(all[1].lane.as_deref(), Some("laptop"));
        assert_eq!(all[2].project.as_deref(), Some("o/r"));
        assert_eq!(
            all[2].publish_result.as_deref(),
            Some("https://github.com/o/r/pull/9")
        );
        assert_eq!(
            ids(store.decided_reviews(None, true, None, 10).unwrap()),
            ["b", "c"]
        );
        assert_eq!(
            ids(store
                .decided_reviews(Some("work"), false, None, 10)
                .unwrap()),
            ["b", "a"]
        );
        let first = store.decided_reviews(None, false, None, 2).unwrap();
        let last = first.last().unwrap();
        assert_eq!(
            ids(store
                .decided_reviews(None, false, Some((last.at_ms, &last.id)), 2)
                .unwrap()),
            ["a"]
        );

        // A recorded decision says when, whatever the row's own time.
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO review_decision (id, review_id, revision_id, source, decision, decided_ms)
                 VALUES ('d1', 'a', 'rev', 'operator', 'approved', 50);
                 PRAGMA foreign_keys = ON;",
            )
            .unwrap();
        let all = store.decided_reviews(None, false, None, 10).unwrap();
        assert_eq!(ids(all.clone()), ["a", "b", "c"]);
        assert_eq!(all[0].decided_ms, Some(50));
    }

    /// The scheduled sweep archives only this node's own ended sessions,
    /// only once they are old enough, never a live one however old, and
    /// never one whose review or publication may still read its workspace.
    #[test]
    fn aged_archiving_takes_only_this_node_s_old_ended_sessions() {
        let store = Store::open_in_memory().unwrap();
        let me = node(&store);
        store.ensure_peer_node("n2").unwrap();
        let rows = [
            ("old-closed", me.as_str(), "closed", 100),
            ("old-killed", me.as_str(), "killed_budget", 100),
            ("old-failed", me.as_str(), "failed", 100),
            ("young-closed", me.as_str(), "closed", 5_000),
            ("old-running", me.as_str(), "running", 100),
            ("old-starting", me.as_str(), "starting", 100),
            ("old-paused", me.as_str(), "paused", 100),
            ("old-suspended", me.as_str(), "suspended", 100),
            ("peer-closed", "n2", "closed", 100),
            ("already", me.as_str(), "closed", 100),
            ("reviewing", me.as_str(), "closed", 100),
            ("publishing", me.as_str(), "closed", 100),
            ("published", me.as_str(), "closed", 100),
        ];
        for (id, node_id, state, updated) in rows {
            session(&store, id, node_id);
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE session SET state=?2, updated_ms=?3 WHERE id=?1",
                    rusqlite::params![id, state, updated],
                )
                .unwrap();
        }
        store.set_session_archived("already", Some(7)).unwrap();
        let review = |id: &str, session: &str, state: &str| {
            store
                .insert_review(&ReviewRow {
                    id: id.into(),
                    session_id: Some(session.into()),
                    node_id: me.clone(),
                    channel: "personal".into(),
                    kind: "code".into(),
                    title: "t".into(),
                    body: "b".into(),
                    edited_title: None,
                    edited_body: None,
                    provider: "github".into(),
                    target: "{}".into(),
                    diff: String::new(),
                    files: "[]".into(),
                    head_sha: "abc".into(),
                    base_ref: "main".into(),
                    added: 0,
                    removed: 0,
                    state: state.into(),
                    verdict_reason: None,
                    publish_result: None,
                    claimed_ms: None,
                    created_ms: 1,
                    created_mono_ms: 0,
                    resolved_mono_ms: None,
                    updated_ms: 1,
                    checks_json: None,
                    review_session_id: None,
                    ai_verdict_json: None,
                    revision_patch: None,
                    lane: None,
                    publication_failed: None,
                    after: Vec::new(),
                })
                .unwrap();
        };
        review("r-open", "reviewing", "new");
        review("r-pub", "publishing", "approved");
        review("r-done", "published", "approved");
        let publication = |id: &str, review_id: &str| {
            store
                .publication_begin(&PublicationBegin {
                    id,
                    review_id,
                    revision_id: None,
                    candidate_id: "c",
                    channel: "personal",
                    node_id: &me,
                    provider: "github",
                    project: "o/r",
                    base: "main",
                    branch: "b",
                    head_sha: "abc",
                    instance: "i",
                })
                .unwrap();
        };
        publication("p-pending", "r-pub");
        publication("p-opened", "r-done");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE publication SET state='opened' WHERE id='p-opened'",
                [],
            )
            .unwrap();

        let done = store.archive_aged_ended_sessions(&me, 1_000, 9).unwrap();
        let mut archived: Vec<&str> = done.archived.iter().map(|r| r.id.as_str()).collect();
        archived.sort();
        assert_eq!(
            archived,
            ["old-closed", "old-failed", "old-killed", "published"]
        );
        assert!(done.archived.iter().all(|r| r.archived_ms == Some(9)));
        let mut held = done.held.clone();
        held.sort();
        assert_eq!(held, ["publishing", "reviewing"]);
        for kept in [
            "young-closed",
            "old-running",
            "old-starting",
            "old-paused",
            "old-suspended",
            "peer-closed",
            "reviewing",
            "publishing",
        ] {
            let row = store.get_session(kept).unwrap().unwrap();
            assert_eq!(row.archived_ms, None, "{kept}");
        }
        assert_eq!(
            store.get_session("already").unwrap().unwrap().archived_ms,
            Some(7)
        );
        // Once they are, a second pass has nothing left to take.
        let again = store.archive_aged_ended_sessions(&me, 1_000, 10).unwrap();
        assert!(again.archived.is_empty());
    }

    #[test]
    fn mirrored_review_id_collision_cannot_cross_owner_or_channel() {
        let store = Store::open_in_memory().unwrap();
        let owner = node(&store);
        session(&store, "owner-session", &owner);
        store.ensure_peer_node("n2").unwrap();
        session(&store, "sender-session", "n2");

        let report = ReviewRow {
            id: "shared-id".into(),
            session_id: Some("owner-session".into()),
            node_id: owner.clone(),
            channel: "personal".into(),
            kind: reports::KIND.into(),
            title: "original".into(),
            body: "the original report".into(),
            edited_title: None,
            edited_body: None,
            provider: "none".into(),
            target: "{}".into(),
            diff: String::new(),
            files: "[]".into(),
            head_sha: "original-version".into(),
            base_ref: "none".into(),
            added: 0,
            removed: 0,
            state: reports::ACKNOWLEDGED.into(),
            verdict_reason: Some("received".into()),
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: Some(now_ms()),
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        };
        store.insert_review(&report).unwrap();

        let mut collision = report.clone();
        collision.session_id = Some("sender-session".into());
        collision.node_id = "n2".into();
        collision.channel = "other".into();
        collision.title = "attacker replacement".into();
        collision.body = "replacement".into();
        collision.state = "new".into();

        assert!(!store.upsert_review_mirror(&collision).unwrap());
        let preserved = store.get_review("shared-id").unwrap().unwrap();
        assert_eq!(preserved.node_id, owner);
        assert_eq!(preserved.channel, "personal");
        assert_eq!(preserved.title, "original");
        assert_eq!(preserved.state, reports::ACKNOWLEDGED);
    }

    /// A peer's review that names no session mirrors and re-mirrors: the
    /// owner check compares a missing session as equal to itself.
    #[test]
    fn a_session_less_review_mirrors_and_updates() {
        let store = Store::open_in_memory().unwrap();
        node(&store);
        store.ensure_peer_node("n2").unwrap();
        let mut review = ReviewRow {
            id: "external-review".into(),
            session_id: None,
            node_id: "n2".into(),
            channel: "personal".into(),
            kind: "github".into(),
            title: "t".into(),
            body: "b".into(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: String::new(),
            files: "[]".into(),
            head_sha: "h".into(),
            base_ref: "main".into(),
            added: 0,
            removed: 0,
            state: "new".into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: Some("tracon:main".into()),
            publication_failed: None,
            after: Vec::new(),
        };
        assert!(store.upsert_review_mirror(&review).unwrap());
        review.title = "retitled".into();
        assert!(store.upsert_review_mirror(&review).unwrap());
        let stored = store.get_review("external-review").unwrap().unwrap();
        assert_eq!(stored.title, "retitled");
        assert_eq!(stored.session_id, None);
    }

    #[test]
    fn migration_is_idempotent() {
        // Re-running migrate on the same connection must not fail.
        let store = Store::open_in_memory().unwrap();
        let conn = store.conn.lock().unwrap();
        schema::migrate(&conn).unwrap();
        schema::migrate(&conn).unwrap();
    }

    /// Re-opening the store (what a CLI subcommand does while the serving
    /// node has this database open too) must never interrupt a check that is
    /// genuinely still running. Only the serving node's own explicit
    /// `reconcile_interrupted_runs` call may do that.
    #[test]
    fn reopening_the_store_does_not_interrupt_a_running_check() {
        let store = Store::open_in_memory().unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO candidate
                    (id, head_sha, tree_sha, channel, owner_session_id, source_kind, captured_ms, capture_json)
                 VALUES ('c1','sha','tree','ch','s1','git',0,'{}')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO check_run
                    (id, candidate_id, session_id, definition_json, outcome, log, started_ms, metadata_json)
                 VALUES ('r1','c1','s1','{}','running','',0,'{}')",
                [],
            )
            .unwrap();
        }
        // What a second `Store::open` on the same file does: migrate again.
        {
            let conn = store.conn.lock().unwrap();
            schema::migrate(&conn).unwrap();
        }
        let outcome: String = {
            let conn = store.conn.lock().unwrap();
            conn.query_row("SELECT outcome FROM check_run WHERE id='r1'", [], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(outcome, "running", "a re-migrate must not touch a live run");

        store.reconcile_interrupted_runs().unwrap();
        let outcome: String = {
            let conn = store.conn.lock().unwrap();
            conn.query_row("SELECT outcome FROM check_run WHERE id='r1'", [], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(
            outcome, "interrupted",
            "the explicit reconcile call does interrupt it"
        );
    }

    /// A publish claim with no publication record behind it never reached
    /// anything outside this node — the record is written first. On the next
    /// start the review goes back in the queue instead of sitting in
    /// `publishing` forever; one that did reach the forge is left alone.
    #[test]
    fn a_publish_claim_that_never_reached_a_record_goes_back_in_the_queue() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        let mut review = ReviewRow {
            id: "rv1".into(),
            session_id: Some("s1".into()),
            node_id: nid,
            channel: "ch".into(),
            kind: "pr".into(),
            title: "t".into(),
            body: "b".into(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: "d".into(),
            files: "[]".into(),
            head_sha: "sha1".into(),
            base_ref: "main".into(),
            added: 1,
            removed: 0,
            state: "new".into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        };
        store.insert_review(&review).unwrap();
        review.id = "rv2".into();
        store.insert_review(&review).unwrap();
        assert!(store.begin_publish("rv1", None).unwrap());
        assert!(store.begin_publish("rv2", None).unwrap());
        store
            .publication_begin(&crate::store::PublicationBegin {
                id: "pub2",
                review_id: "rv2",
                revision_id: None,
                candidate_id: "cand1",
                channel: "ch",
                node_id: "n1",
                provider: "github",
                project: "owner/name",
                base: "main",
                branch: "feat/x",
                head_sha: "sha1",
                instance: "an-earlier-process",
            })
            .unwrap();

        assert_eq!(store.reconcile_publishing_without_record("n1").unwrap(), 1);
        assert_eq!(store.get_review("rv1").unwrap().unwrap().state, "claimed");
        assert_eq!(
            store.get_review("rv2").unwrap().unwrap().state,
            "publishing",
            "an attempt that recorded what it was about to do is not this call's to decide"
        );
    }

    /// A peer's review held here is what its owner last listed. Opening it
    /// here, the claim sweeper and the restart's publish reconciliation all
    /// leave it as it is: any of them would put back in the queue a review
    /// the owner may have decided while this node was not listening.
    #[test]
    fn a_peers_review_is_neither_claimed_released_nor_requeued_here() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        store.ensure_peer_node("peer").unwrap();
        let held = |id: &str, state: &str| ReviewRow {
            id: id.into(),
            session_id: None,
            node_id: "peer".into(),
            channel: "ch".into(),
            kind: "pr".into(),
            title: "t".into(),
            body: "b".into(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: "d".into(),
            files: "[]".into(),
            head_sha: "sha1".into(),
            base_ref: "main".into(),
            added: 1,
            removed: 0,
            state: state.into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: 0,
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: 0,
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        };
        for (id, state) in [
            ("new", "new"),
            ("claimed", "claimed"),
            ("publishing", "publishing"),
        ] {
            store.upsert_review_mirror(&held(id, state)).unwrap();
        }

        store.claim_review(&nid, "new").unwrap();
        assert!(store.stale_claims(&nid, -1).unwrap().is_empty());
        store.release_review(&nid, "claimed").unwrap();
        assert_eq!(store.reconcile_publishing_without_record(&nid).unwrap(), 0);
        for (id, state) in [
            ("new", "new"),
            ("claimed", "claimed"),
            ("publishing", "publishing"),
        ] {
            let row = store.get_review(id).unwrap().unwrap();
            assert_eq!(row.state, state, "{id}");
            assert_eq!(row.updated_ms, 0, "{id} was written here");
        }
    }

    /// A resubmission cannot land once an approval has claimed the publish:
    /// the revision an in-flight publish is about to record as approved
    /// cannot be swapped out from under it.
    #[test]
    fn a_resubmit_cannot_land_while_publishing() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        let review = ReviewRow {
            id: "rv1".into(),
            session_id: Some("s1".into()),
            node_id: nid,
            channel: "ch".into(),
            kind: "pr".into(),
            title: "t".into(),
            body: "b".into(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: "d".into(),
            files: "[]".into(),
            head_sha: "sha1".into(),
            base_ref: "main".into(),
            added: 1,
            removed: 0,
            state: "new".into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        };
        let revision_a = crate::store::ReviewRevisionRow {
            id: "revA".into(),
            review_id: "rv1".into(),
            candidate_id: "cand1".into(),
            title: "t".into(),
            body: "b".into(),
            diff: "d".into(),
            files: "[]".into(),
            head_sha: "sha1".into(),
            context_json: "[]".into(),
            requirements_work_item_id: None,
            requirements_title: None,
            requirements_body: None,
            requirements_hash: None,
            created_ms: now_ms(),
            intent_json: None,
        };
        store
            .insert_candidate(&crate::store::CandidateRow {
                id: "cand1".into(),
                head_sha: "sha1".into(),
                tree_sha: Some("tree".into()),
                channel: "ch".into(),
                owner_session_id: Some("s1".into()),
                source_kind: "git".into(),
                captured_ms: now_ms(),
                capture_json: "{}".into(),
            })
            .unwrap();
        store
            .insert_review_with_revision(&review, &revision_a)
            .unwrap();

        // The approval claims the publish against revision A.
        assert!(store.begin_publish("rv1", Some("revA")).unwrap());

        // A resubmit racing in now must be refused, not silently accepted.
        let revision_b = crate::store::ReviewRevisionRow {
            id: "revB".into(),
            ..revision_a.clone()
        };
        let revised = store
            .revise_review_with_revision(
                "rv1",
                "t2",
                "b2",
                &review.target,
                &review.base_ref,
                2,
                0,
                None,
                &revision_b,
            )
            .unwrap();
        assert!(
            !revised,
            "a resubmit must not land while the review is publishing"
        );
        assert_eq!(
            store.latest_review_revision("rv1").unwrap().unwrap().id,
            "revA",
            "the pinned revision is still the one the publish claimed"
        );

        // Once finished, a fresh begin_publish against the (now stale) revision A must fail.
        assert!(store
            .finish_publish("rv1", "t", "b", "https://example.com/pr/1", "{}")
            .unwrap());
        assert!(!store.begin_publish("rv1", Some("revA")).unwrap());
    }

    /// Checks run on one commit land only while the review is still of that
    /// commit and undecided: a resubmission to another, or a decision, made
    /// while they ran keeps what it has.
    #[test]
    fn checks_land_only_on_the_commit_they_ran_on() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        let review = ReviewRow {
            id: "rv1".into(),
            session_id: Some("s1".into()),
            node_id: nid,
            channel: "ch".into(),
            kind: "pr".into(),
            title: "t".into(),
            body: "b".into(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: "d".into(),
            files: "[]".into(),
            head_sha: "sha2".into(),
            base_ref: "main".into(),
            added: 1,
            removed: 0,
            state: "new".into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        };
        store.insert_review(&review).unwrap();
        // Run on sha1, which the review was resubmitted away from.
        assert!(!store.set_checks_at("rv1", "sha1", "[\"sha1\"]").unwrap());
        assert_eq!(store.get_review("rv1").unwrap().unwrap().checks_json, None);
        assert!(store.set_checks_at("rv1", "sha2", "[\"sha2\"]").unwrap());
        assert_eq!(
            store
                .get_review("rv1")
                .unwrap()
                .unwrap()
                .checks_json
                .as_deref(),
            Some("[\"sha2\"]")
        );
        // Decided: nothing more lands, whatever commit it names.
        assert!(store
            .resolve_review("rv1", "rejected", Some("no"), None, None, None, 0, None)
            .unwrap());
        assert!(!store.set_checks_at("rv1", "sha2", "[]").unwrap());
        assert_eq!(
            store
                .get_review("rv1")
                .unwrap()
                .unwrap()
                .checks_json
                .as_deref(),
            Some("[\"sha2\"]")
        );
    }

    #[test]
    fn event_seq_is_monotonic() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        let mut last = 0;
        for i in 0..5 {
            let seq = store
                .append_event(&NewEvent {
                    session_id: "s1".into(),
                    work_item_id: None,
                    kind: "message".into(),
                    ref_id: None,
                    payload: serde_json::json!({ "i": i }),
                    at_ms: now_ms(),
                    mono_ms: i,
                })
                .unwrap();
            assert!(seq > last);
            last = seq;
        }
        assert_eq!(store.events_after("s1", 0, 100).unwrap().len(), 5);
        assert_eq!(store.events_after("s1", last - 1, 100).unwrap().len(), 1);
    }

    #[test]
    fn permission_resolves_once() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        let p = PermissionRow {
            id: "p1".into(),
            session_id: Some("s1".into()),
            node_id: nid,
            rpc_id: 0,
            tool_call_id: Some("call|fc".into()),
            title: "run just test".into(),
            kind: Some("execute".into()),
            raw_input: None,
            options: "[]".into(),
            state: "new".into(),
            answer_option_id: None,
            created_ms: now_ms(),
            created_mono_ms: 10,
            resolved_mono_ms: None,
            expires_ms: now_ms() + 60_000,
        };
        store.insert_permission(&p).unwrap();
        assert_eq!(store.open_permissions().unwrap().len(), 1);
        assert!(store
            .resolve_permission("p1", "answered", Some("reject_once"), 50)
            .unwrap());
        // A second resolve is refused: the request is no longer `new`.
        assert!(!store
            .resolve_permission("p1", "answered", Some("allow_once"), 60)
            .unwrap());
        assert_eq!(store.open_permissions().unwrap().len(), 0);
    }

    /// The open turn's spend rides on every session read while the turn is
    /// open — the gateway's own figure, cache reads left out — and folds into
    /// `tokens_used` at settle, which is never less than the live total.
    #[test]
    fn a_session_read_carries_the_open_turn_spend_until_it_settles() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        session(&store, "s2", &nid);
        let call = |input: i64, output: i64, cache_read: i64| {
            store
                .record_usage(&UsageRow {
                    channel: "personal".into(),
                    node_id: nid.clone(),
                    session_id: Some("s1".into()),
                    provider: "anthropic".into(),
                    model: None,
                    at_ms: now_ms(),
                    input_tokens: input,
                    output_tokens: output,
                    requests: 1,
                    cache_read_tokens: cache_read,
                    cache_write_tokens: 0,
                    request_id: None,
                })
                .unwrap();
        };
        let live = |id: &str| store.get_session(id).unwrap().unwrap().open_turn_tokens;
        assert_eq!(live("s1"), 0, "between turns");

        store.begin_turn("s1").unwrap();
        call(100, 20, 50_000);
        call(30, 4, 70_000);
        assert_eq!(live("s1"), 154, "input and output only, never cache reads");
        assert_eq!(live("s1"), store.open_turn_spend("s1").unwrap());
        assert_eq!(live("s2"), 0, "another session's spend is not this one's");
        for list in [
            store.list_sessions(None).unwrap(),
            store.list_sessions(Some("running")).unwrap(),
            store.queue_sessions(10).unwrap().0,
            store.sessions_of_node(&nid).unwrap(),
            store.sessions_on_channel_since("personal", 0).unwrap(),
            store.session_lineage("s1").unwrap(),
        ] {
            let row = list.iter().find(|r| r.id == "s1").unwrap();
            assert_eq!(row.open_turn_tokens, 154);
        }

        let before = store.get_session("s1").unwrap().unwrap();
        let usage = crate::metrics::settle_turn(&store, "s1", Some(150), None);
        store
            .update_session(
                "s1",
                SessionPatch {
                    turn_active: Some(false),
                    tokens_used: Some(before.tokens_used + usage.charged),
                    ..Default::default()
                },
            )
            .unwrap();
        let after = store.get_session("s1").unwrap().unwrap();
        assert_eq!(after.open_turn_tokens, 0, "settled");
        assert!(after.tokens_used >= before.tokens_used + before.open_turn_tokens);
    }

    #[test]
    fn session_patch_writes_only_set_fields() {
        let store = Store::open_in_memory().unwrap();
        let nid = node(&store);
        session(&store, "s1", &nid);
        store
            .update_session(
                "s1",
                SessionPatch {
                    tokens_used: Some(1500),
                    ..SessionPatch::state("killed_budget")
                },
            )
            .unwrap();
        let s = store.get_session("s1").unwrap().unwrap();
        assert_eq!(s.state, "killed_budget");
        assert_eq!(s.tokens_used, 1500);
        assert_eq!(s.branch, "feat/x"); // untouched
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    /// A database as the Phase 1 build left it, migrated forward.
    #[test]
    fn v2_database_migrates_and_rekeys() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 2).unwrap();
        conn.execute_batch(
            "INSERT INTO node (id, name, state, harness_id, harness_pinned) VALUES ('u1','n','ready','omp','1');
             INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, state, created_ms, updated_ms)
                VALUES ('s1','u1','personal','/r','b','omp','1','m',10,'closed',0,0);
             INSERT INTO event (session_id, kind, payload, at_ms, mono_ms) VALUES ('s1','state','{}',0,0);
             INSERT INTO permission_request (id, session_id, node_id, rpc_id, title, options, state, created_ms,
                created_mono_ms, expires_ms) VALUES ('p1','s1','',0,'t','[]','expired',0,0,0);",
        )
        .unwrap();
        schema::migrate(&conn).unwrap();
        let store = Store {
            conn: Mutex::new(conn),
        };
        assert_eq!(store.self_node_id().unwrap().as_deref(), Some("u1"));
        let ev = store.events_after("s1", -1, 10).unwrap();
        assert_eq!(ev[0].node_id, "u1");

        store.rekey_self_node("u1", "abcd").unwrap();
        assert_eq!(store.self_node_id().unwrap().as_deref(), Some("abcd"));
        assert_eq!(store.get_session("s1").unwrap().unwrap().node_id, "abcd");
        assert_eq!(store.events_after("s1", -1, 10).unwrap()[0].node_id, "abcd");
        assert_eq!(store.get_permission("p1").unwrap().unwrap().node_id, "abcd");
        // Idempotent.
        store.rekey_self_node("abcd", "abcd").unwrap();
        assert_eq!(store.list_nodes().unwrap().len(), 1);
    }

    /// A caller with no session leaves the session columns empty, and a
    /// review that does name one must still name a real one.
    #[test]
    fn session_columns_accept_no_session_but_keep_their_references() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 50).unwrap();
        conn.execute_batch(
            "INSERT INTO node (id, name, state, harness_id, harness_pinned) VALUES ('u1','n','ready','omp','1');
             INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, state, created_ms, updated_ms)
                VALUES ('s1','u1','personal','/r','b','omp','1','m',10,'closed',0,0);",
        )
        .unwrap();
        let review = |id: &str, session: Option<&str>| {
            conn.execute(
                "INSERT INTO review (id, session_id, node_id, channel, kind, title, body, provider,
                    target, diff, files, head_sha, base_ref, state, created_ms, created_mono_ms,
                    updated_ms)
                 VALUES (?1, ?2, 'u1', 'personal', 'code', 't', 'b', 'github', '{}', '', '[]',
                    'h', 'main', 'new', 0, 0, 0)",
                rusqlite::params![id, session],
            )
        };
        review("r1", Some("s1")).unwrap();
        assert!(review("r0", None).is_err(), "still NOT NULL before 51");

        schema::migrate(&conn).unwrap();
        review("r2", None).unwrap();
        assert!(review("r3", Some("nobody")).is_err());
        for sql in [
            "INSERT INTO approval (id, channel, session_id, node_id, tool, arguments, request_key,
                title, state, created_ms, expires_ms)
             VALUES ('a1', 'personal', NULL, 'u1', 't', '{}', 'k', 't', 'pending', 0, 0)",
            "INSERT INTO operator_question (id, session_id, channel, node_id, prompt, choices_json,
                state, created_ms)
             VALUES ('q1', NULL, 'personal', 'u1', 'p', '[]', 'open', 0)",
            "INSERT INTO operator_issue (id, session_id, channel, title, body, attachments_json,
                state, created_ms)
             VALUES ('i1', NULL, 'personal', 't', 'b', '[]', 'draft', 0)",
            "INSERT INTO candidate (id, head_sha, channel, owner_session_id, source_kind,
                captured_ms, capture_json)
             VALUES ('c1', 'h', 'personal', NULL, 'worktree', 0, '{}')",
            "INSERT INTO authority_action (id, action, target, channel, session_id, evidence,
                state, created_ms, updated_ms)
             VALUES ('x1', 'merge', 't', 'personal', NULL, '{}', 'pending', 0, 0)",
        ] {
            conn.execute(sql, []).unwrap();
        }
        let dangling: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(dangling, 0);
    }

    /// An issue published before its number was recorded gets it back from
    /// the URL; anything that is not an issue URL is left alone.
    #[test]
    fn published_issue_drafts_recover_their_number() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 51).unwrap();
        let draft = |id: &str, state: &str, url: Option<&str>| {
            conn.execute(
                "INSERT INTO operator_issue (id, session_id, channel, title, body,
                    attachments_json, state, published_url, created_ms)
                 VALUES (?1, NULL, 'personal', 't', 'b', '[]', ?2, ?3, 0)",
                rusqlite::params![id, state, url],
            )
            .unwrap();
        };
        draft(
            "i1",
            "published",
            Some("https://github.com/acme/widgets/issues/361"),
        );
        draft(
            "i2",
            "published",
            Some("https://github.com/acme/widgets/pull/7"),
        );
        draft(
            "i3",
            "published",
            Some("https://github.com/acme/issues/issues/"),
        );
        draft("i4", "draft", None);
        schema::migrate(&conn).unwrap();
        let store = Store {
            conn: Mutex::new(conn),
        };
        let number = |id: &str| store.issue_draft(id).unwrap().unwrap().published_number;
        assert_eq!(number("i1"), Some(361));
        assert_eq!(number("i2"), None);
        assert_eq!(number("i3"), None);
        assert_eq!(number("i4"), None);
        let open = store.issue_draft("i4").unwrap().unwrap();
        assert_eq!(open.node_id, None);
        assert!(store.discard_issue_draft("i4", Some("duplicate")).unwrap());
        let discarded = store.issue_draft("i4").unwrap().unwrap();
        assert_eq!(discarded.state, "discarded");
        assert_eq!(discarded.discard_reason.as_deref(), Some("duplicate"));
        assert!(discarded.decided_ms.is_some());
        assert!(
            !store.discard_issue_draft("i1", None).unwrap(),
            "a published issue cannot be discarded"
        );
    }

    #[test]
    fn issue_numbers_come_only_from_issue_urls() {
        assert_eq!(issue_number("https://github.com/a/b/issues/12\n"), Some(12));
        assert_eq!(issue_number("https://github.com/a/b/issues/12/"), Some(12));
        assert_eq!(issue_number("https://github.com/a/b/pull/12"), None);
        assert_eq!(issue_number("https://github.com/a/b/issues/x12"), None);
        assert_eq!(issue_number("https://github.com/a/b/issues/"), None);
        assert_eq!(issue_number(""), None);
    }

    /// An approval waiting when the node upgrades is still waiting after,
    /// with nothing said back and nobody looking at it yet.
    #[test]
    fn an_approval_from_before_operator_notes_reads_as_unclaimed() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 51).unwrap();
        conn.execute(
            "INSERT INTO approval (id, channel, session_id, node_id, tool, arguments, request_key,
                title, state, created_ms, expires_ms)
             VALUES ('a1', 'work', NULL, 'u1', 't', '{}', 'k', 't', 'pending', 0, 0)",
            [],
        )
        .unwrap();
        schema::migrate(&conn).unwrap();
        let (note, claimed): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT operator_note, claimed_ms FROM approval WHERE id='a1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((note, claimed), (None, None));
    }

    #[test]
    fn append_event_derives_node_id_from_session() {
        let store = Store::open_in_memory().unwrap();
        store
            .put_node(&NodeRow {
                id: "n1".into(),
                name: "n".into(),
                state: "ready".into(),
                failed_check: None,
                failed_detail: None,
                harness_id: "omp".into(),
                harness_pinned: "1".into(),
                harness_found: None,
                models_json: None,
                checked_at_ms: None,
                is_self: 1,
                x25519_pub: None,
                last_seen_ms: None,
                reachable: 1,
                providers_json: None,
                app_version: None,
                wire_contract: None,
                policy_identity: None,
                policy_sha256: None,
                policy_receipt_v1: None,
                harnesses_json: None,
                runtimes_json: None,
                holds_operator_key: None,
                transfer_version: None,
            })
            .unwrap();
        let conn = store.conn.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, state, created_ms, updated_ms)
                VALUES ('s1','n1','personal','/r','b','omp','1','m',10,'running',0,0);",
        )
        .unwrap();
        drop(conn);
        store
            .append_event(&NewEvent {
                session_id: "s1".into(),
                work_item_id: None,
                kind: "state".into(),
                ref_id: None,
                payload: serde_json::json!({}),
                at_ms: 0,
                mono_ms: 0,
            })
            .unwrap();
        assert_eq!(store.all_events_after(-1, 10).unwrap()[0].node_id, "n1");
    }
}

/// What became of a reviewer's verdict ([`Store::set_ai_verdict`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerdictRecorded {
    Recorded,
    /// The review has a verdict on a later revision, which stays.
    Superseded,
    /// The review was already decided, in this state.
    Decided(String),
    Gone,
}
