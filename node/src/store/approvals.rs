//! Approvals: what a caller asked the operator to allow, held until it is
//! decided and, once allowed, what running it produced.
//!
//! An approval is not a permission request. A permission request is a harness
//! waiting on an answer; an approval belongs to the channel, and nothing waits
//! on it: the caller polls `approval_status`, and the node runs the approved
//! call itself. Keeping the two apart keeps every sweep that closes a dead
//! session's requests away from approvals, which outlive any session.

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use super::{now_ms, PermissionIntent, PermissionRow, PermissionView, Result, Store};

/// Waiting on the operator.
pub const PENDING: &str = "pending";
/// Allowed and being run now.
pub const RUNNING: &str = "running";
pub const SUCCEEDED: &str = "succeeded";
pub const FAILED: &str = "failed";
/// How the reason of an approval failed as stale begins: the plugin found
/// what the operator's card showed had moved, and sent nothing.
pub const STALE_REASON: &str = "stale: ";
/// Run, but the remote outcome could not be confirmed.
pub const UNCERTAIN: &str = "uncertain";
pub const REJECTED: &str = "rejected";
/// Not run: the operator wants the caller to revise it and ask again.
pub const CHANGES_REQUESTED: &str = "changes_requested";
pub const EXPIRED: &str = "expired";
/// Taken back, while it waited, by the plugin that raised it
/// (`approval/withdraw`): the card was moot, so nobody decided it.
pub const WITHDRAWN: &str = "withdrawn";

/// The option an operator picks to send a call back for revision.
pub const OPTION_REQUEST_CHANGES: &str = "request_changes";

/// The answers an approval card offers: the two a tool card always has, and
/// a request for changes, which a client that does not know its kind skips.
pub const CARD_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Allow once","kind":"allow_once"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"},{"option_id":"request_changes","name":"Request changes","kind":"request_changes"}]"#;

/// The approval a session's refused connection, or its `request_egress`,
/// puts to the operator. Its arguments name the host; allowing it opens that
/// host to the session's own grant rather than running a call.
pub const EGRESS_TOOL: &str = "request_egress";

/// The approval a repository's warm-up puts to the operator for a host its
/// egress does not name. Its arguments name the host and the repository;
/// allowing it saves the host to that repository's egress and warms again.
pub const PREPARE_EGRESS_TOOL: &str = "prepare_egress";

/// Open the host for the rest of the session. ("Allow once" opens it for
/// the retry the refusal asked for, and no longer.)
pub const OPTION_ALLOW_SESSION: &str = "allow_session";
/// Open it for the rest of the session and add it to the repository's
/// `egress`, so the next session starts with it.
pub const OPTION_ALLOW_REPO: &str = "allow_repo";

/// What an egress card offers: how long the host stays open, or no.
pub const EGRESS_CARD_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Allow once","kind":"allow_once"},{"option_id":"allow_session","name":"For this session","kind":"allow_session"},{"option_id":"allow_repo","name":"Save to the repository's egress","kind":"allow_repo"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"}]"#;

/// What a warm-up's egress card offers: the warm-up is over by the time
/// anyone answers, so there is nothing to open once or for a session.
pub const PREPARE_EGRESS_CARD_OPTIONS: &str = r#"[{"option_id":"allow_repo","name":"Save to the repository's egress","kind":"allow_repo"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"}]"#;

/// The approval a `web_fetch` puts to the operator for a URL the channel's
/// fetch allow list does not cover (`mcp::fetch`). Allowing it fetches that
/// URL once; saving it to the channel adds its pattern to the allow list
/// first.
pub const FETCH_TOOL: &str = "web_fetch";

/// Add the card's pattern to the channel's fetch allow list, then fetch.
pub const OPTION_ALLOW_CHANNEL: &str = "allow_channel";

/// What a fetch card offers: this URL now, the pattern for the channel from
/// now on, or no.
pub const FETCH_CARD_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Fetch once","kind":"allow_once"},{"option_id":"allow_channel","name":"Save to channel","kind":"allow_channel"},{"option_id":"reject_once","name":"Deny","kind":"reject_once"}]"#;

/// The approval the node puts to the operator before it installs or updates
/// a plugin (`crate::plugin`). Its arguments name the exact build, by
/// digest; allowing it makes that build the plugin's active one.
pub const PLUGIN_INSTALL_TOOL: &str = "plugin_install";

/// What an install card offers: install the build as published, or not.
pub const PLUGIN_CARD_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Install","kind":"allow_once"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"}]"#;

/// A card a plugin raises for the operator through its node socket
/// (`approval/request`, `crate::mcp::plugin_host`). Its arguments are the
/// plugin's account of what it will do; allowing it runs nothing on the
/// node: the plugin, waiting on `approval/status`, does what it asked to.
pub const PLUGIN_CARD_TOOL: &str = "plugin_card";

/// The tool a repository setup proposal is asked as (`mcp::setup::PROPOSE`).
pub const SETUP_PROPOSE_TOOL: &str = "repo_setup_propose";

/// Write the proposed entry, rebuild the repository's setup, and carry the
/// session that proposed it on in the new one.
pub const OPTION_ALLOW_RESTART: &str = "allow_restart";

/// What a setup proposal a session raised offers: write the entry and leave
/// the session in its old sandbox, write it and restart the session in the
/// new setup, or no.
pub const SETUP_CARD_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Allow","kind":"allow_once"},{"option_id":"allow_restart","name":"Allow and restart session","kind":"allow_restart"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"},{"option_id":"request_changes","name":"Request changes","kind":"request_changes"}]"#;

/// The answers the card for `approval` offers: its tool's, and for a setup
/// proposal a session raised, the restart as well.
pub fn options_of(approval: &ApprovalRow) -> &'static str {
    if approval.tool == SETUP_PROPOSE_TOOL && approval.session_id.is_some() {
        return SETUP_CARD_OPTIONS;
    }
    card_options(&approval.tool)
}

/// The answers a card for `tool` offers.
pub fn card_options(tool: &str) -> &'static str {
    match tool {
        EGRESS_TOOL => EGRESS_CARD_OPTIONS,
        PREPARE_EGRESS_TOOL => PREPARE_EGRESS_CARD_OPTIONS,
        PLUGIN_INSTALL_TOOL => PLUGIN_CARD_OPTIONS,
        FETCH_TOOL => FETCH_CARD_OPTIONS,
        crate::mesh_cards::UNLISTED_MEMBER_TOOL => crate::mesh_cards::UNLISTED_MEMBER_OPTIONS,
        crate::mesh_cards::MESH_ADMIT_TOOL => crate::mesh_cards::MESH_ADMIT_OPTIONS,
        crate::mesh_cards::DEVICE_SIGN_IN_TOOL => crate::mesh_cards::DEVICE_SIGN_IN_OPTIONS,
        crate::mesh_cards::DEVICE_STEP_UP_TOOL => crate::mesh_cards::DEVICE_STEP_UP_OPTIONS,
        _ => CARD_OPTIONS,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRow {
    pub id: String,
    pub channel: String,
    pub session_id: Option<String>,
    pub node_id: String,
    pub lane: Option<String>,
    pub tool: String,
    /// The arguments as asked, as JSON.
    pub arguments: String,
    pub request_key: String,
    pub title: String,
    pub state: String,
    pub answer_option_id: Option<String>,
    /// The operator's rewrite, when they edited the call before allowing it.
    pub edited_arguments: Option<String>,
    /// The tool's result, as JSON, once it ran and succeeded.
    pub result: Option<String>,
    /// Why it was refused, expired, or failed.
    pub reason: Option<String>,
    /// What the operator said back with their answer: the notes on a request
    /// for changes, or a remark with an allow.
    pub operator_note: Option<String>,
    /// When an operator last opened it, while it waits.
    pub claimed_ms: Option<i64>,
    pub created_ms: i64,
    pub decided_ms: Option<i64>,
    pub finished_ms: Option<i64>,
    pub expires_ms: i64,
}

impl ApprovalRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            channel: r.get("channel")?,
            session_id: r.get("session_id")?,
            node_id: r.get("node_id")?,
            lane: r.get("lane")?,
            tool: r.get("tool")?,
            arguments: r.get("arguments")?,
            request_key: r.get("request_key")?,
            title: r.get("title")?,
            state: r.get("state")?,
            answer_option_id: r.get("answer_option_id")?,
            edited_arguments: r.get("edited_arguments")?,
            result: r.get("result")?,
            reason: r.get("reason")?,
            operator_note: r.get("operator_note")?,
            claimed_ms: r.get("claimed_ms")?,
            created_ms: r.get("created_ms")?,
            decided_ms: r.get("decided_ms")?,
            finished_ms: r.get("finished_ms")?,
            expires_ms: r.get("expires_ms")?,
        })
    }

    /// The hash of the arguments as asked ([`arguments_hash`]): what an
    /// operator's answer names to say which call it read.
    pub fn arguments_hash(&self) -> String {
        arguments_hash(&self.arguments)
    }

    /// Decided, and nothing more will happen to it.
    pub fn is_settled(&self) -> bool {
        matches!(
            self.state.as_str(),
            SUCCEEDED | FAILED | UNCERTAIN | REJECTED | CHANGES_REQUESTED | EXPIRED | WITHDRAWN
        )
    }

    /// The card the operator's queue shows for it. It reads like the
    /// permission request it replaces, so one card answers both, and its
    /// `raw_input` names the tool and arguments the operator may edit.
    pub fn as_card(&self, options: &str, intent: PermissionIntent) -> PermissionView {
        let arguments: serde_json::Value =
            serde_json::from_str(&self.arguments).unwrap_or(serde_json::Value::Null);
        PermissionView {
            request: PermissionRow {
                id: self.id.clone(),
                session_id: self.session_id.clone(),
                node_id: self.node_id.clone(),
                rpc_id: 0,
                tool_call_id: None,
                title: self.title.clone(),
                kind: Some("tool".into()),
                raw_input: Some(
                    serde_json::json!({
                        "tool": self.tool,
                        "arguments": arguments,
                        "approval_id": self.id,
                        "arguments_hash": self.arguments_hash(),
                        "lane": self.lane,
                    })
                    .to_string(),
                ),
                options: options.to_string(),
                state: "new".into(),
                answer_option_id: None,
                created_ms: self.created_ms,
                created_mono_ms: 0,
                resolved_mono_ms: None,
                expires_ms: self.expires_ms,
            },
            intent,
        }
    }
}

/// The SHA-256 of `arguments` in canonical form: object keys in order and no
/// whitespace, so the same call hashes the same however its JSON was spelled.
/// Text that is not JSON is hashed as it is.
pub fn arguments_hash(arguments: &str) -> String {
    let canonical = serde_json::from_str::<serde_json::Value>(arguments)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| arguments.to_string());
    crate::corpus::hash_body(&canonical)
}

/// The operator's answer to a pending approval, as it is recorded.
#[derive(Debug, Default)]
pub struct Decision<'a> {
    pub state: &'a str,
    pub option_id: &'a str,
    pub edited_arguments: Option<&'a str>,
    pub reason: Option<&'a str>,
    pub note: Option<&'a str>,
    /// The stored arguments the decision was made against. When given, the
    /// decision lands only if the row still holds exactly these, so an answer
    /// never applies to a call other than the one that was read.
    pub bound_to: Option<&'a str>,
    /// The preview token the operator's answer was given against. When
    /// given, the decision lands only if the row still keeps exactly it, so a
    /// later preview (another tab) is not decided on an older one's read.
    pub preview_token: Option<&'a str>,
    /// The arguments hash of the call a shown preview must have been of.
    /// When given, the decision lands only if the row's last preview was
    /// shown for exactly that call, so a preview that failed in another tab
    /// since this one was read is not decided past.
    pub preview_shown_for: Option<&'a str>,
}

/// A plugin preview a card showed ([`Store::set_preview`]).
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    /// The arguments hash of the call it was shown for.
    pub for_arguments: &'a str,
    /// The preview as the page showed it, as JSON.
    pub preview: &'a str,
}

impl Store {
    pub fn insert_approval(&self, a: &ApprovalRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO approval (id, channel, session_id, node_id, lane, tool, arguments,
                request_key, title, state, answer_option_id, edited_arguments, result, reason,
                operator_note, claimed_ms, created_ms, decided_ms, finished_ms, expires_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
            rusqlite::params![
                a.id,
                a.channel,
                a.session_id,
                a.node_id,
                a.lane,
                a.tool,
                a.arguments,
                a.request_key,
                a.title,
                a.state,
                a.answer_option_id,
                a.edited_arguments,
                a.result,
                a.reason,
                a.operator_note,
                a.claimed_ms,
                a.created_ms,
                a.decided_ms,
                a.finished_ms,
                a.expires_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_approval(&self, id: &str) -> Result<Option<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM approval WHERE id=?1",
            [id],
            ApprovalRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The approval already waiting for this same request on this channel.
    pub fn pending_approval(
        &self,
        channel: &str,
        request_key: &str,
    ) -> Result<Option<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM approval WHERE channel=?1 AND request_key=?2 AND state=?3
             AND expires_ms > ?4 ORDER BY created_ms ASC LIMIT 1",
            rusqlite::params![channel, request_key, PENDING, now_ms()],
            ApprovalRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The approvals waiting on `channel` for `tool`, oldest first.
    pub fn pending_approvals_of_tool(&self, channel: &str, tool: &str) -> Result<Vec<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM approval WHERE channel=?1 AND tool=?2 AND state=?3
             AND expires_ms > ?4 ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![channel, tool, PENDING, now_ms()],
                ApprovalRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The newest approval for this request on this channel, in any state:
    /// whether it was already asked, and what became of it.
    pub fn latest_approval(&self, channel: &str, request_key: &str) -> Result<Option<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM approval WHERE channel=?1 AND request_key=?2
             ORDER BY created_ms DESC LIMIT 1",
            rusqlite::params![channel, request_key],
            ApprovalRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every approval a session asked for, in any state, oldest first.
    pub fn approvals_of_session(&self, session_id: &str) -> Result<Vec<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT * FROM approval WHERE session_id=?1 ORDER BY created_ms ASC")?;
        let rows = stmt
            .query_map([session_id], ApprovalRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Allowed calls that ended failed or uncertain since `since_ms`, most
    /// recent first, at most `limit`: what the home feed shows an operator
    /// who allowed a call and was not there to see it not run.
    pub fn failed_allowed_approvals(&self, since_ms: i64, limit: i64) -> Result<Vec<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM approval WHERE state IN (?1, ?2) AND decided_ms IS NOT NULL
             AND finished_ms >= ?3 ORDER BY finished_ms DESC LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![FAILED, UNCERTAIN, since_ms, limit],
                ApprovalRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The egress asks the operator allowed for `session_id`, oldest first:
    /// what a repository set up from that session is suggested to reach.
    pub fn allowed_egress_asks(&self, session_id: &str) -> Result<Vec<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM approval WHERE session_id=?1 AND tool=?2 AND state=?3
             ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map(
                rusqlite::params![session_id, EGRESS_TOOL, SUCCEEDED],
                ApprovalRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Move a pending approval to `state` with the operator's answer. False
    /// when it was no longer pending (answered twice, or expired first), or
    /// no longer holds the arguments the decision is bound to.
    pub fn decide_approval(&self, id: &str, decision: &Decision<'_>) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        let n = conn.execute(
            "UPDATE approval SET state=?2, answer_option_id=?3, edited_arguments=?4, reason=?5,
                operator_note=?6, claimed_ms=NULL, decided_ms=?7,
                finished_ms=CASE WHEN ?2 IN ('rejected','changes_requested') THEN ?7 ELSE NULL END
             WHERE id=?1 AND state='pending' AND expires_ms > ?7
               AND (?8 IS NULL OR arguments = ?8)
               AND (?9 IS NULL OR preview_token = ?9)
               AND (?10 IS NULL OR preview_shown_for = ?10)",
            rusqlite::params![
                id,
                decision.state,
                decision.option_id,
                decision.edited_arguments,
                decision.reason,
                decision.note,
                now,
                decision.bound_to,
                decision.preview_token,
                decision.preview_shown_for
            ],
        )?;
        Ok(n == 1)
    }

    /// Say again what a waiting card holds: its title, arguments and expiry,
    /// for a card that stands for a changing set of requests (the node's
    /// sign-in card, `crate::device_cards`). Whether anything changed.
    pub fn refresh_approval(
        &self,
        id: &str,
        title: &str,
        arguments: &str,
        expires_ms: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE approval SET title=?2, arguments=?3, expires_ms=?4
              WHERE id=?1 AND state='pending'
                AND (title<>?2 OR arguments<>?3 OR expires_ms<>?4)",
            rusqlite::params![id, title, arguments, expires_ms],
        )?;
        Ok(n == 1)
    }

    /// Retitle a waiting approval, as a plugin's shown preview names it.
    /// Whether the title changed: a decided approval keeps the title it was
    /// decided under.
    pub fn set_approval_title(&self, id: &str, title: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE approval SET title=?2 WHERE id=?1 AND state='pending' AND title<>?2",
            rusqlite::params![id, title],
        )?;
        Ok(n == 1)
    }

    /// Keep what a waiting approval's card last previewed: the preview's
    /// token, or none, the arguments hash of the call it was shown for and
    /// the preview as shown (JSON), or none of either when the plugin
    /// refused, failed or offered no preview. A decided approval keeps what
    /// it was decided on.
    pub fn set_preview(
        &self,
        id: &str,
        token: Option<&str>,
        shown: Option<Shown<'_>>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let (shown_for, preview) = shown.map(|s| (s.for_arguments, s.preview)).unzip();
        let n = conn.execute(
            "UPDATE approval SET preview_token=?2, preview_shown_for=?3, preview_shown=?4
             WHERE id=?1 AND state='pending'",
            rusqlite::params![id, token, shown_for, preview],
        )?;
        Ok(n == 1)
    }

    /// The plugin preview an approval's card last showed, as JSON, if its
    /// last preview was shown and was of the call whose arguments hash is
    /// `for_arguments`. Once decided, asked for the call as decided, it is
    /// what the operator decided on: a later preview of an edit the answer
    /// did not carry (another tab's, or one Allow was not held to) is not.
    pub fn preview_shown(&self, id: &str, for_arguments: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let shown = conn
            .query_row(
                "SELECT preview_shown FROM approval WHERE id=?1 AND preview_shown_for=?2",
                [id, for_arguments],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(shown.flatten())
    }

    /// The arguments hash of the call an approval's card last showed a
    /// plugin's preview of, if its last preview was shown.
    pub fn preview_shown_for(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let shown = conn
            .query_row(
                "SELECT preview_shown_for FROM approval WHERE id=?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(shown.flatten())
    }

    /// The token of the preview an approval's card last showed. Kept apart
    /// from [`ApprovalRow`], which pages and peers are sent.
    pub fn preview_token(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let token = conn
            .query_row(
                "SELECT preview_token FROM approval WHERE id=?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(token.flatten())
    }

    /// A session's events of the given kinds, oldest first: what its audit
    /// is read from.
    pub fn session_events_of_kinds(
        &self,
        session_id: &str,
        kinds: &[&str],
    ) -> Result<Vec<super::EventRow>> {
        if kinds.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        let marks = vec!["?"; kinds.len()].join(",");
        let mut stmt = conn.prepare(&format!(
            "SELECT seq, node_id, session_id, work_item_id, kind, ref_id, payload, at_ms, mono_ms
             FROM event WHERE session_id=? AND kind IN ({marks}) ORDER BY seq"
        ))?;
        let params = std::iter::once(session_id).chain(kinds.iter().copied());
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(params),
                super::EventRow::from_row,
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Mark a waiting approval as open in front of an operator. Each open
    /// refreshes it, so the sweeper lapses only one nobody is looking at.
    pub fn claim_approval(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approval SET claimed_ms=?2 WHERE id=?1 AND state='pending'",
            rusqlite::params![id, now_ms()],
        )?;
        Ok(())
    }

    pub fn release_approval(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approval SET claimed_ms=NULL WHERE id=?1 AND claimed_ms IS NOT NULL",
            [id],
        )?;
        Ok(())
    }

    /// Claims older than the grace period, for the sweeper.
    pub fn stale_approval_claims(&self, older_than_ms: i64) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id FROM approval WHERE claimed_ms < ?1")?;
        let rows = stmt
            .query_map([now_ms() - older_than_ms], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Record what running an approved call produced.
    pub fn finish_approval(
        &self,
        id: &str,
        state: &str,
        result: Option<&str>,
        reason: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approval SET state=?2, result=?3, reason=?4, finished_ms=?5
             WHERE id=?1 AND state='running'",
            rusqlite::params![id, state, result, reason, now_ms()],
        )?;
        Ok(())
    }

    /// Expire every pending approval whose time is up, returning them.
    /// Move every pending approval's deadline on by `by_ms`: the node was
    /// asleep that long, and an approval's deadline counts only time it was
    /// awake. This node's own; a peer's are its to judge.
    pub fn extend_pending_approvals(&self, node_id: &str, by_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE approval SET expires_ms = expires_ms + ?2 WHERE state='pending' AND node_id=?1",
            rusqlite::params![node_id, by_ms],
        )?)
    }

    /// Record the plugin build a plugin tool's call is asked on, by its
    /// archive digest.
    pub fn set_approval_plugin_digest(&self, id: &str, digest: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approval SET plugin_digest=?2 WHERE id=?1",
            rusqlite::params![id, digest],
        )?;
        Ok(())
    }

    /// The plugin build a call was asked on; `None` for a call to anything
    /// but a plugin's tool, and for one asked before builds were recorded.
    pub fn approval_plugin_digest(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT plugin_digest FROM approval WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Record that a call is a plugin's, held for the operator at its
    /// asking (`hold`): approved, it runs as that plugin, and the plugin
    /// reads it with `approval/status`.
    pub fn set_approval_held_for(&self, id: &str, plugin: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE approval SET held_for_plugin=?2 WHERE id=?1",
            rusqlite::params![id, plugin],
        )?;
        Ok(())
    }

    /// The plugin a held call is that plugin's; `None` for any other
    /// approval.
    pub fn approval_held_for(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT held_for_plugin FROM approval WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Expire one pending approval before its time, with why: what it asked
    /// for was superseded. False when it was no longer pending.
    pub fn expire_approval(&self, id: &str, reason: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE approval SET state='expired', reason=?2, claimed_ms=NULL, finished_ms=?3
             WHERE id=?1 AND state='pending'",
            rusqlite::params![id, reason, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Withdraw one pending approval, with why, for the plugin that raised
    /// it: it leaves the queue with nobody's decision. False when it was no
    /// longer pending (decided, expired or withdrawn first).
    pub fn withdraw_approval(&self, id: &str, reason: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE approval SET state='withdrawn', reason=?2, claimed_ms=NULL, finished_ms=?3
             WHERE id=?1 AND state='pending'",
            rusqlite::params![id, reason, now_ms()],
        )?;
        Ok(n == 1)
    }

    pub fn expire_due_approvals(&self) -> Result<Vec<ApprovalRow>> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        let due: Vec<ApprovalRow> = {
            let mut stmt =
                conn.prepare("SELECT * FROM approval WHERE state='pending' AND expires_ms <= ?1")?;
            let rows = stmt
                .query_map([now], ApprovalRow::from_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        let mut expired = Vec::new();
        for mut a in due {
            let n = conn.execute(
                "UPDATE approval SET state='expired', reason=?2, finished_ms=?3
                 WHERE id=?1 AND state='pending'",
                rusqlite::params![a.id, "unanswered before it expired", now],
            )?;
            if n == 1 {
                a.state = EXPIRED.into();
                a.reason = Some("unanswered before it expired".into());
                a.finished_ms = Some(now);
                expired.push(a);
            }
        }
        Ok(expired)
    }

    /// Pending approvals as the cards the operator's queue shows, each with
    /// the intent of the session that asked.
    /// `options` is what a card offers unless its tool has its own
    /// ([`card_options`]).
    pub fn open_approval_cards(&self, options: &str) -> Result<Vec<PermissionView>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT a.*, s.channel AS intent_channel, s.phase AS intent_phase,
                    s.branch AS intent_branch, s.state AS intent_session_state,
                    s.work_item_id AS intent_work_item_id,
                    w.title AS intent_work_item_title
             FROM approval a
             LEFT JOIN session s ON s.id = a.session_id
             LEFT JOIN work_item w ON w.id = s.work_item_id AND w.deleted = 0
             WHERE a.state='pending' AND a.expires_ms > ?1 ORDER BY a.created_ms ASC",
        )?;
        let rows = stmt
            .query_map([now_ms()], |r| {
                let approval = ApprovalRow::from_row(r)?;
                let intent = PermissionIntent {
                    channel: r
                        .get::<_, Option<String>>("intent_channel")?
                        .or_else(|| Some(approval.channel.clone())),
                    phase: r.get("intent_phase")?,
                    branch: r.get("intent_branch")?,
                    work_item_id: r.get("intent_work_item_id")?,
                    work_item_title: r.get("intent_work_item_title")?,
                    session_state: r.get("intent_session_state")?,
                };
                let options = match approval.tool.as_str() {
                    EGRESS_TOOL | PREPARE_EGRESS_TOOL | PLUGIN_INSTALL_TOOL | FETCH_TOOL => {
                        card_options(&approval.tool)
                    }
                    tool if crate::mesh_cards::is_mesh_card(tool) => card_options(tool),
                    SETUP_PROPOSE_TOOL => options_of(&approval),
                    _ => options,
                };
                Ok(approval.as_card(options, intent))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, key: &str, expires_ms: i64) -> ApprovalRow {
        ApprovalRow {
            id: id.into(),
            channel: "work".into(),
            session_id: Some("s1".into()),
            node_id: "n1".into(),
            lane: None,
            tool: "doc_write".into(),
            arguments: r#"{"slug":"plan-x","body":"b"}"#.into(),
            request_key: key.into(),
            title: "doc_write plan-x".into(),
            state: PENDING.into(),
            answer_option_id: None,
            edited_arguments: None,
            result: None,
            reason: None,
            operator_note: None,
            claimed_ms: None,
            created_ms: now_ms(),
            decided_ms: None,
            finished_ms: None,
            expires_ms,
        }
    }

    fn allow() -> Decision<'static> {
        Decision {
            state: RUNNING,
            option_id: "allow_once",
            ..Default::default()
        }
    }

    #[test]
    fn a_pending_approval_is_found_by_its_request_and_decided_once() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert_eq!(
            store.pending_approval("work", "k").unwrap().unwrap().id,
            "a1"
        );
        assert!(store.pending_approval("personal", "k").unwrap().is_none());
        assert!(store.decide_approval("a1", &allow()).unwrap());
        assert!(!store
            .decide_approval(
                "a1",
                &Decision {
                    state: REJECTED,
                    option_id: "reject_once",
                    ..Default::default()
                }
            )
            .unwrap());
        assert!(store.pending_approval("work", "k").unwrap().is_none());
        store
            .finish_approval("a1", SUCCEEDED, Some("{}"), None)
            .unwrap();
        assert!(store.get_approval("a1").unwrap().unwrap().is_settled());
    }

    #[test]
    fn allowed_calls_that_did_not_run_are_listed_most_recent_first() {
        let store = Store::open_in_memory().unwrap();
        let later = now_ms() + 60_000;
        for (id, state) in [
            ("ok", SUCCEEDED),
            ("f1", FAILED),
            ("u1", UNCERTAIN),
            ("waits", PENDING),
        ] {
            store.insert_approval(&row(id, id, later)).unwrap();
            if state != PENDING {
                assert!(store.decide_approval(id, &allow()).unwrap());
                store.finish_approval(id, state, None, Some("x")).unwrap();
            }
        }
        store.insert_approval(&row("no", "no", later)).unwrap();
        let refused = Decision {
            state: REJECTED,
            option_id: "reject_once",
            ..Default::default()
        };
        assert!(store.decide_approval("no", &refused).unwrap());
        let mut ids: Vec<String> = store
            .failed_allowed_approvals(0, 10)
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["f1", "u1"]);
        assert_eq!(store.failed_allowed_approvals(0, 1).unwrap().len(), 1);
        assert!(store
            .failed_allowed_approvals(now_ms() + 1_000, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn the_plugin_build_a_call_was_asked_on_is_kept_with_it() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert_eq!(store.approval_plugin_digest("a1").unwrap(), None);
        store.set_approval_plugin_digest("a1", "d1").unwrap();
        assert_eq!(
            store.approval_plugin_digest("a1").unwrap().as_deref(),
            Some("d1")
        );
        assert_eq!(store.approval_plugin_digest("gone").unwrap(), None);
    }

    #[test]
    fn an_unanswered_approval_expires_and_cannot_then_be_decided() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() - 1))
            .unwrap();
        assert!(store.open_approval_cards("[]").unwrap().is_empty());
        let expired = store.expire_due_approvals().unwrap();
        assert_eq!(expired.len(), 1);
        assert_eq!(store.get_approval("a1").unwrap().unwrap().state, EXPIRED);
        assert!(!store.decide_approval("a1", &allow()).unwrap());
    }

    #[test]
    fn a_withdrawn_approval_leaves_the_queue_settled_and_cannot_then_be_decided() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        store.claim_approval("a1").unwrap();
        assert!(store.withdraw_approval("a1", "decided elsewhere").unwrap());
        let a = store.get_approval("a1").unwrap().unwrap();
        assert_eq!(a.state, WITHDRAWN);
        assert_eq!(a.reason.as_deref(), Some("decided elsewhere"));
        assert!(a.is_settled());
        assert_eq!(a.decided_ms, None, "nobody decided it");
        assert!(a.finished_ms.is_some());
        assert_eq!(a.claimed_ms, None);
        assert!(store.open_approval_cards("[]").unwrap().is_empty());
        assert!(!store.decide_approval("a1", &allow()).unwrap());
        assert!(!store.withdraw_approval("a1", "again").unwrap());
        assert_eq!(
            store.get_approval("a1").unwrap().unwrap().reason.as_deref(),
            Some("decided elsewhere")
        );
    }

    #[test]
    fn a_request_for_changes_settles_it_and_keeps_the_notes_past_a_run() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert!(store
            .decide_approval(
                "a1",
                &Decision {
                    state: CHANGES_REQUESTED,
                    option_id: OPTION_REQUEST_CHANGES,
                    note: Some("split the second section"),
                    ..Default::default()
                }
            )
            .unwrap());
        let a = store.get_approval("a1").unwrap().unwrap();
        assert!(a.is_settled());
        assert!(a.finished_ms.is_some());
        assert_eq!(a.operator_note.as_deref(), Some("split the second section"));
        assert!(store.pending_approval("work", "k").unwrap().is_none());

        store
            .insert_approval(&row("a2", "k2", now_ms() + 60_000))
            .unwrap();
        let allowed = Decision {
            note: Some("ship it"),
            ..allow()
        };
        assert!(store.decide_approval("a2", &allowed).unwrap());
        store
            .finish_approval("a2", FAILED, None, Some("jira said no"))
            .unwrap();
        let a = store.get_approval("a2").unwrap().unwrap();
        assert_eq!(a.reason.as_deref(), Some("jira said no"));
        assert_eq!(a.operator_note.as_deref(), Some("ship it"));
    }

    #[test]
    fn the_same_arguments_hash_the_same_however_they_were_spelled() {
        assert_eq!(
            arguments_hash(r#"{"slug":"plan-x","body":"b"}"#),
            arguments_hash("{ \"body\": \"b\",\n  \"slug\": \"plan-x\" }")
        );
        assert_ne!(
            arguments_hash(r#"{"slug":"plan-x","body":"b"}"#),
            arguments_hash(r#"{"slug":"plan-x","body":"c"}"#)
        );
        let a = row("a1", "k", now_ms() + 60_000);
        assert_eq!(a.arguments_hash(), arguments_hash(&a.arguments));
        let card = a.as_card("[]", PermissionIntent::default());
        let raw: serde_json::Value =
            serde_json::from_str(card.request.raw_input.as_deref().unwrap()).unwrap();
        assert_eq!(raw["arguments_hash"], a.arguments_hash());
    }

    /// A decision bound to the arguments it was made against does not land on
    /// a row that holds anything else, and a bound decision is still used once.
    #[test]
    fn a_decision_lands_only_on_the_arguments_it_was_made_against() {
        let store = Store::open_in_memory().unwrap();
        let asked = row("a1", "k", now_ms() + 60_000);
        store.insert_approval(&asked).unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE approval SET arguments=?2 WHERE id=?1",
                rusqlite::params!["a1", r#"{"slug":"plan-y","body":"b"}"#],
            )
            .unwrap();
        let bound = Decision {
            bound_to: Some(&asked.arguments),
            ..allow()
        };
        assert!(!store.decide_approval("a1", &bound).unwrap());
        assert_eq!(store.get_approval("a1").unwrap().unwrap().state, PENDING);

        let now_held = store.get_approval("a1").unwrap().unwrap().arguments;
        let bound = Decision {
            bound_to: Some(&now_held),
            ..allow()
        };
        assert!(store.decide_approval("a1", &bound).unwrap());
        assert!(!store.decide_approval("a1", &bound).unwrap());
    }

    /// The preview token is kept only while the approval waits, never on
    /// the row pages are sent, and a decision bound to one lands only while
    /// the row keeps it.
    #[test]
    fn a_preview_token_is_kept_while_waiting_and_binds_the_decision() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert_eq!(store.preview_token("a1").unwrap(), None);
        assert!(store.set_preview("a1", Some("v1"), None).unwrap());
        assert_eq!(store.preview_token("a1").unwrap().as_deref(), Some("v1"));
        let row = store.get_approval("a1").unwrap().unwrap();
        assert!(!serde_json::to_string(&row).unwrap().contains("v1"));

        assert!(store.set_preview("a1", Some("v2"), None).unwrap());
        let bound = Decision {
            preview_token: Some("v1"),
            ..allow()
        };
        assert!(!store.decide_approval("a1", &bound).unwrap());
        let bound = Decision {
            preview_token: Some("v2"),
            ..allow()
        };
        assert!(store.decide_approval("a1", &bound).unwrap());
        // Decided: the token it was decided on stays.
        assert!(!store.set_preview("a1", Some("v3"), None).unwrap());
        assert_eq!(store.preview_token("a1").unwrap().as_deref(), Some("v2"));
    }

    /// What a shown preview was of is kept with the token, cleared by a
    /// preview that was not shown, and binds the decision as the token does.
    #[test]
    fn the_call_a_preview_was_shown_for_binds_the_decision() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert_eq!(store.preview_shown_for("a1").unwrap(), None);
        assert!(store.set_preview("a1", None, Some(shown("h1"))).unwrap());
        assert_eq!(
            store.preview_shown_for("a1").unwrap().as_deref(),
            Some("h1")
        );
        // Another tab's preview failed: nothing is shown for any call now.
        assert!(store.set_preview("a1", None, None).unwrap());
        let bound = Decision {
            preview_shown_for: Some("h1"),
            ..allow()
        };
        assert!(!store.decide_approval("a1", &bound).unwrap());
        assert!(store
            .set_preview("a1", Some("v1"), Some(shown("h1")))
            .unwrap());
        assert!(store.decide_approval("a1", &bound).unwrap());
        assert!(!store.set_preview("a1", None, None).unwrap());
        assert_eq!(
            store.preview_shown_for("a1").unwrap().as_deref(),
            Some("h1")
        );
        assert_eq!(store.preview_shown_for("gone").unwrap(), None);
    }

    fn shown(for_arguments: &str) -> Shown<'_> {
        Shown {
            for_arguments,
            preview: r#"{"previewable":true,"summary":"1 row","body":"UPDATE t"}"#,
        }
    }

    /// The preview a card showed is kept with the approval, cleared by one
    /// that was not shown, and stays as it was decided on, so the decided
    /// page still shows what was approved.
    #[test]
    fn the_preview_a_card_showed_stays_once_decided() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        assert_eq!(store.preview_shown("a1", "h1").unwrap(), None);
        assert!(store
            .set_preview("a1", Some("v1"), Some(shown("h1")))
            .unwrap());
        assert!(store
            .preview_shown("a1", "h1")
            .unwrap()
            .unwrap()
            .contains("1 row"));
        assert!(store.set_preview("a1", None, None).unwrap());
        assert_eq!(store.preview_shown("a1", "h1").unwrap(), None);
        assert!(store
            .set_preview("a1", Some("v1"), Some(shown("h1")))
            .unwrap());
        // Kept apart from the row pages and peers are sent.
        let row = store.get_approval("a1").unwrap().unwrap();
        assert!(!serde_json::to_string(&row).unwrap().contains("1 row"));
        assert!(store.decide_approval("a1", &allow()).unwrap());
        assert!(!store.set_preview("a1", None, None).unwrap());
        assert!(store
            .preview_shown("a1", "h1")
            .unwrap()
            .unwrap()
            .contains("1 row"));
        // Not of the call as decided: not what was decided on.
        assert_eq!(store.preview_shown("a1", "h2").unwrap(), None);
        assert_eq!(store.preview_shown("gone", "h1").unwrap(), None);
    }

    #[test]
    fn a_claim_lapses_when_nobody_refreshes_it_and_ends_with_the_decision() {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_approval(&row("a1", "k", now_ms() + 60_000))
            .unwrap();
        store.claim_approval("a1").unwrap();
        let claimed = |store: &Store| store.get_approval("a1").unwrap().unwrap().claimed_ms;
        assert!(claimed(&store).is_some());
        assert!(store.stale_approval_claims(60_000).unwrap().is_empty());
        assert_eq!(store.stale_approval_claims(-1).unwrap(), vec!["a1"]);
        store.release_approval("a1").unwrap();
        assert!(claimed(&store).is_none());

        store.claim_approval("a1").unwrap();
        assert!(store.decide_approval("a1", &allow()).unwrap());
        assert!(claimed(&store).is_none());
        store.claim_approval("a1").unwrap();
        assert!(claimed(&store).is_none());
    }
}
