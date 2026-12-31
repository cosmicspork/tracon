//! Commands across nodes. A command for a session another node owns is sealed
//! to that node, queued through the outbox, and answered with an ack the same
//! way. The owner executes exactly what it would for a local request, so a
//! remote verdict or answer is gated by the owner's own policy and store.
//!
//! Event backfill rides the same path: a node that starts mirroring a session
//! part-way asks the owner for the events before its first mirrored one.

use std::time::Duration;

use proto::frame::{Change, Command, Payload, MESH_CHANNEL};
use serde_json::Value;

use super::client::MeshClient;
use crate::store::{now_ms, EventRow, NewEvent};
use crate::stream::Frame;

/// What runs a command on the owning node. Implemented by the HTTP layer's
/// state, which has everything a local request would.
#[async_trait::async_trait]
pub trait CommandExecutor: Send + Sync {
    async fn execute(&self, sender: &str, command: Command) -> Result<Value, String>;

    /// A transfer package `sender` sent this node directly is staged under
    /// `transfer_id`. A fork's package starts its session here; anything
    /// else waits for an operator's import.
    async fn transfer_staged(&self, _sender: &str, _transfer_id: &str) {}

    /// Reviews this node owns that peers watch may have changed: push each
    /// watcher what changed in their detail.
    async fn push_reviews(&self, _ids: &[String]) {}
}

/// How far the owner's clock may run ahead of the sender's before a command
/// that is still inside its deadline reads as expired. The deadline exists to
/// stop a command running minutes or hours after its sender gave up; holding
/// it to the millisecond across two machines' clocks would refuse fresh ones.
pub const DEADLINE_SKEW_MS: i64 = 30_000;

/// How long a command this node stopped waiting on is remembered, for its
/// answer to be reconciled if it comes after all.
const LATE_ACK_KEPT: Duration = Duration::from_secs(15 * 60);

/// A command this node sent and stopped waiting on.
pub struct Late {
    node_id: String,
    /// A create, whose answer is the session row the owner made.
    create: bool,
    since: std::time::Instant,
}

impl Late {
    fn of(node_id: &str, command: &Command) -> Self {
        Self {
            node_id: node_id.to_string(),
            create: matches!(command, Command::Create { .. }),
            since: std::time::Instant::now(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("the owner did not answer in time (unreachable, or on an older build)")]
    Timeout,
    /// No answer from a peer that last announced an older build than this
    /// one. A build that predates a command drops it unread, so this is the
    /// likeliest reason, though not a certain one.
    #[error(
        "the owner did not answer in time and runs an older build ({peer}) than this node \
         ({local}); it may not understand this command, so upgrade it"
    )]
    OlderPeer { peer: String, local: String },
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Local(String),
}

/// What an owner says, refusing an answer to one of its cards or questions,
/// when that card or question is no longer waiting there: unknown, decided,
/// expired, or on a session that ended. These are the owner's own words
/// (`forwarded_scope` and `answer_question` in `http::api`,
/// `Tools::answer_approval`, the supervisor's answer, `SessionManager::send`),
/// which older builds use too. A refusal for any other reason (a channel the
/// sender left, an answer that does not fit) is not one.
const NOT_WAITING: [&str; 11] = [
    "no such permission",
    "no such approval",
    "this approval is no longer waiting",
    "this approval has expired",
    "no open permission request with that id",
    "permission request is no longer open",
    "session is not running on this node",
    "session is no longer running",
    "no such operator question",
    "this question was already answered or cancelled",
    "this question's session ended",
];

/// Whether an owner's `refusal` of a forwarded answer says the card or
/// question is no longer waiting there ([`NOT_WAITING`]), so the copy held
/// here can close.
pub fn no_longer_waiting(refusal: &str) -> bool {
    NOT_WAITING.iter().any(|words| refusal.starts_with(words))
}

impl MeshClient {
    /// Queue a command for `node_id` without waiting for its answer. It
    /// carries no deadline: the operator asked for it to wait in the outbox
    /// until the owner returns.
    pub fn send_command(&self, node_id: &str, command: Command) -> Result<String, CommandError> {
        let cmd_id = uuid::Uuid::now_v7().to_string();
        self.enqueue_direct(
            MESH_CHANNEL,
            node_id,
            &Payload::Command {
                cmd_id: cmd_id.clone(),
                command,
                not_after_ms: None,
            },
        )
        .map_err(|e| CommandError::Local(e.to_string()))?;
        Ok(cmd_id)
    }

    /// Send a command and wait up to `timeout` for the owner's ack.
    ///
    /// What the deadline guarantees is narrow. The owner refuses a command
    /// that *arrives* later than `timeout` after it was sent (give or take
    /// [`DEADLINE_SKEW_MS`] of clock difference), so one that sat in the
    /// outbox or the hub never runs long after. It does not stop one that
    /// arrived in time and *finishes* late, nor one whose ack is lost or
    /// slow on the way back: [`CommandError::Timeout`] means the outcome is
    /// unknown, not that the command did not run. A mutating command's
    /// caller says so, and a late ack is reconciled when it comes (see
    /// [`late_ack`](Self::late_ack)).
    pub async fn command(
        &self,
        node_id: &str,
        command: Command,
        timeout: Duration,
    ) -> Result<Value, CommandError> {
        let deadline = now_ms().saturating_add(timeout.as_millis().min(i64::MAX as u128) as i64);
        self.command_until(node_id, command, timeout, Some(deadline))
            .await
    }

    /// As [`command`](Self::command), with the deadline the owner holds it
    /// to named outright. `None` is what a sender on an older build sends.
    #[doc(hidden)]
    pub async fn command_until(
        &self,
        node_id: &str,
        command: Command,
        timeout: Duration,
        not_after_ms: Option<i64>,
    ) -> Result<Value, CommandError> {
        // Past the deadline the owner refuses it unrun, so it is not sent.
        let expires_ms = not_after_ms.map(|deadline| deadline.saturating_add(DEADLINE_SKEW_MS));
        self.command_expiring(node_id, command, timeout, not_after_ms, expires_ms)
            .await
    }

    /// As [`command_until`](Self::command_until), queued with no expiry in
    /// the outbox, as a sender on a build before the outbox dropped expired
    /// commands would: the owner's own refusal of a late one is what stops
    /// it.
    #[doc(hidden)]
    pub async fn command_until_unexpiring(
        &self,
        node_id: &str,
        command: Command,
        timeout: Duration,
        not_after_ms: Option<i64>,
    ) -> Result<Value, CommandError> {
        self.command_expiring(node_id, command, timeout, not_after_ms, None)
            .await
    }

    async fn command_expiring(
        &self,
        node_id: &str,
        command: Command,
        timeout: Duration,
        not_after_ms: Option<i64>,
        expires_ms: Option<i64>,
    ) -> Result<Value, CommandError> {
        let late = Late::of(node_id, &command);
        self.await_ack(node_id, timeout, late, expires_ms, |cmd_id| {
            serde_json::to_vec(&Payload::Command {
                cmd_id,
                command,
                not_after_ms,
            })
            .map_err(|e| e.to_string())
        })
        .await
    }

    /// Send a command this build's [`Command`] cannot express, as a newer
    /// build would, and wait for the answer.
    #[doc(hidden)]
    pub async fn command_json(
        &self,
        node_id: &str,
        command: Value,
        timeout: Duration,
    ) -> Result<Value, CommandError> {
        let late = Late {
            node_id: node_id.to_string(),
            create: false,
            since: std::time::Instant::now(),
        };
        self.await_ack(node_id, timeout, late, None, |cmd_id| {
            serde_json::to_vec(&serde_json::json!({
                "kind": "command",
                "cmd_id": cmd_id,
                "command": command,
            }))
            .map_err(|e| e.to_string())
        })
        .await
    }

    async fn await_ack(
        &self,
        node_id: &str,
        timeout: Duration,
        late: Late,
        expires_ms: Option<i64>,
        payload: impl FnOnce(String) -> Result<Vec<u8>, String>,
    ) -> Result<Value, CommandError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let cmd_id = uuid::Uuid::now_v7().to_string();
        self.pending.lock().unwrap().insert(cmd_id.clone(), tx);
        let queued = payload(cmd_id.clone()).and_then(|plaintext| {
            self.enqueue_direct_plaintext(MESH_CHANNEL, node_id, &plaintext, expires_ms)
                .map_err(|e| e.to_string())
        });
        if let Err(e) = queued {
            self.pending.lock().unwrap().remove(&cmd_id);
            return Err(CommandError::Local(e));
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(m))) => Err(CommandError::Refused(m)),
            Ok(Err(_)) => Err(CommandError::Local("client shut down".into())),
            Err(_) => {
                self.pending.lock().unwrap().remove(&cmd_id);
                let mut waiting = self.late.lock().unwrap();
                waiting.retain(|_, l| l.since.elapsed() < LATE_ACK_KEPT);
                waiting.insert(
                    cmd_id,
                    Late {
                        since: std::time::Instant::now(),
                        ..late
                    },
                );
                drop(waiting);
                Err(self.timed_out(node_id))
            }
        }
    }

    /// An ack for a command this node no longer waits on: one it reported
    /// as timed out, whose owner answered after all. A create's answer is
    /// the session the owner made, so it is stored as the mirror it would
    /// have been, where a retry with the same request id, or the
    /// sessions list, finds it. Anything else is logged: the owner's own record of what it
    /// did reaches this node the way it always does.
    pub(super) fn late_ack(
        &self,
        sender: &str,
        cmd_id: &str,
        ok: Option<&Value>,
        err: Option<&str>,
    ) {
        let Some(late) = self.late.lock().unwrap().remove(cmd_id) else {
            tracing::debug!(from = %sender, cmd = %cmd_id, "ack for no command this node sent");
            return;
        };
        if late.node_id != sender {
            tracing::warn!(from = %sender, cmd = %cmd_id, "late ack from a node the command was not sent to");
            return;
        }
        let waited_ms = late.since.elapsed().as_millis() as u64;
        if let Some(refusal) = err {
            tracing::info!(from = %sender, cmd = %cmd_id, waited_ms, refusal, "late answer: the owner refused the command");
            return;
        }
        if !late.create {
            tracing::info!(from = %sender, cmd = %cmd_id, waited_ms, "late answer: the owner ran the command");
            return;
        }
        let row =
            ok.and_then(|v| serde_json::from_value::<crate::store::SessionRow>(v.clone()).ok());
        match row {
            Some(row) if row.node_id == sender => {
                tracing::info!(from = %sender, session = %row.id, waited_ms, "late answer: the owner created the session");
                let _ = self.store.ensure_peer_node(sender);
                if let Err(e) = self.store.upsert_session_mirror(&row) {
                    tracing::warn!(error = %e, "late-created session not stored");
                    return;
                }
                self.bus.publish_untapped(Frame::Session(Box::new(row)));
            }
            _ => {
                tracing::warn!(from = %sender, cmd = %cmd_id, "late answer to a create is not a session of its sender's");
            }
        }
    }

    /// What to say when a peer never answered: plain silence, unless the
    /// peer last announced an older build, which drops a command it cannot
    /// read.
    fn timed_out(&self, node_id: &str) -> CommandError {
        let local = env!("CARGO_PKG_VERSION");
        match self
            .store
            .get_node(node_id)
            .ok()
            .flatten()
            .and_then(|row| row.app_version)
        {
            Some(peer) if older_build(&peer, local) => CommandError::OlderPeer {
                peer,
                local: local.to_string(),
            },
            _ => CommandError::Timeout,
        }
    }

    /// Execute a command a peer sent us and ack it. Runs off the pull path so a
    /// slow command does not stall ingestion. A command that arrives past its
    /// sender's deadline is refused unrun: the sender has stopped waiting.
    /// One that arrived in time runs to the end however long it takes, and
    /// its ack goes back even if the sender has stopped waiting by then.
    pub(super) fn run_command(
        &self,
        sender: String,
        cmd_id: String,
        command: Command,
        not_after_ms: Option<i64>,
    ) {
        let Some(this) = self.weak.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let late_ms = not_after_ms.map(|deadline| now_ms().saturating_sub(deadline));
            let result = match (this.executor.get(), late_ms) {
                (_, Some(late)) if late > DEADLINE_SKEW_MS => {
                    let refusal = format!(
                        "this command expired {}s ago, after its sender stopped waiting; it was not run",
                        late / 1000
                    );
                    tracing::warn!(from = %sender, cmd = %cmd_id, late_ms = late, "expired mesh command refused");
                    this.note_refusal(format!("command from {sender}: {refusal}"));
                    Err(refusal)
                }
                (Some(executor), _) => executor.execute(&sender, command).await,
                (None, _) => Err("this node is not ready to run commands".into()),
            };
            this.ack(&sender, cmd_id, result);
        });
    }

    /// Answer a command whose payload this build could not parse: a newer
    /// sender's op or field shape. Without this the frame is dropped and the
    /// sender waits out its timeout with no reason.
    pub(super) fn refuse_unreadable_command(&self, sender: &str, payload: &Value, error: &str) {
        let Some(cmd_id) = payload["cmd_id"].as_str() else {
            return;
        };
        let op = payload["command"]["op"].as_str().unwrap_or("unknown");
        let refusal = format!(
            "the owner runs an older build ({}) that cannot read this `{op}` command ({error}); \
             upgrade it",
            env!("CARGO_PKG_VERSION")
        );
        tracing::warn!(from = %sender, op, error, "unreadable mesh command refused");
        self.note_refusal(format!("command from {sender}: {refusal}"));
        self.ack(sender, cmd_id.to_string(), Err(refusal));
    }

    fn ack(&self, to: &str, cmd_id: String, result: Result<Value, String>) {
        let (ok, err) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        if let Err(e) = self.enqueue_direct(MESH_CHANNEL, to, &Payload::Ack { cmd_id, ok, err }) {
            tracing::warn!(to = %to, error = %e, "could not queue an ack");
        }
    }

    /// Ask a session's owner for the events this node has not mirrored.
    pub fn request_backfill(&self, node_id: &str, session_id: &str) {
        let after = self
            .store
            .mirrored_origin_max(session_id)
            .ok()
            .flatten()
            .unwrap_or(0);
        if let Err(e) = self.enqueue_direct(
            MESH_CHANNEL,
            node_id,
            &Payload::EventsRequest {
                session_id: session_id.to_string(),
                after_origin_seq: after,
            },
        ) {
            tracing::debug!(error = %e, "backfill not requested");
        }
    }

    /// Ask a site for the record changes this node has not seen from it on a
    /// channel. Used on a sequence gap, after a retention resync, and when a
    /// channel key first arrives.
    pub fn request_changes_backfill(&self, site: &str, channel: &str) {
        if site == self.node_id() {
            return;
        }
        let after = self.store.change_log_max(site, channel).unwrap_or(0);
        if let Err(e) = self.enqueue_direct(
            MESH_CHANNEL,
            site,
            &Payload::ChangesRequest {
                channel: channel.to_string(),
                after_site_seq: after,
            },
        ) {
            tracing::debug!(error = %e, site, channel, "changes backfill not requested");
        }
    }

    /// Every site known on a channel, asked for what this node lacks.
    pub fn request_changes_backfill_all(&self, channel: &str) {
        let mut sites = self.store.nodes_in_channel(channel).unwrap_or_default();
        for s in self.store.sites_on_channel(channel).unwrap_or_default() {
            if !sites.contains(&s) {
                sites.push(s);
            }
        }
        for site in sites {
            self.request_changes_backfill(&site, channel);
        }
    }

    /// Only this site's own changes; a peer asking for another site's gets
    /// nothing, exactly as with events.
    pub(super) fn answer_changes_request(&self, sender: &str, channel: &str, after: i64) {
        let me = self.node_id();
        let mut after = after;
        loop {
            let changes = self
                .store
                .changes_of_site_after(&me, channel, after, 500)
                .unwrap_or_default();
            let done = changes.len() < 500;
            if changes.is_empty() && after > 0 {
                break;
            }
            after = changes.last().map(|c| c.site_seq).unwrap_or(after);
            let empty = changes.is_empty();
            let _ = self.enqueue_direct(
                MESH_CHANNEL,
                sender,
                &Payload::ChangesBatch {
                    channel: channel.to_string(),
                    changes,
                    done,
                },
            );
            if done || empty {
                break;
            }
        }
    }

    pub(super) fn apply_changes_batch(
        &self,
        sender: &str,
        channel: &str,
        changes: &[Change],
    ) -> usize {
        // A batch is a peer's own history on a channel this node reads; the
        // apply enforces that every change is the sender's.
        if self.store.channel_get(channel).ok().flatten().is_none() {
            return 0;
        }
        match self.store.apply_changes(sender, channel, changes) {
            Ok(results) => {
                let won: Vec<Change> = changes
                    .iter()
                    .zip(results.iter())
                    .filter(|(_, r)| **r == tracon_sync::Applied::Stored)
                    .map(|(c, _)| c.clone())
                    .collect();
                let n = won.len();
                if n > 0 {
                    self.bus.publish_untapped(Frame::Changes {
                        channel: channel.to_string(),
                        changes: won,
                    });
                }
                n
            }
            Err(e) => {
                tracing::warn!(error = %e, "changes batch not applied");
                0
            }
        }
    }

    pub(super) fn answer_events_request(&self, sender: &str, session_id: &str, after: i64) {
        // Only our own sessions; a peer asking about someone else's gets nothing.
        let Ok(Some(row)) = self.store.get_session(session_id) else {
            return;
        };
        if row.node_id != self.node_id() {
            return;
        }
        let mut after = after;
        loop {
            let rows: Vec<EventRow> = self
                .store
                .events_after(session_id, after, 500)
                .unwrap_or_default();
            let done = rows.len() < 500;
            if rows.is_empty() && after > 0 {
                break;
            }
            after = rows.last().map(|r| r.seq).unwrap_or(after);
            let events: Vec<Value> = rows.iter().map(|r| serde_json::json!(r)).collect();
            let empty = events.is_empty();
            let _ = self.enqueue_direct(
                MESH_CHANNEL,
                sender,
                &Payload::EventsBatch {
                    session_id: session_id.to_string(),
                    events,
                    done,
                },
            );
            if done || empty {
                break;
            }
        }
    }

    pub(super) fn apply_events_batch(
        &self,
        sender: &str,
        session_id: &str,
        events: &[Value],
    ) -> usize {
        let Ok(Some(row)) = self.store.get_session(session_id) else {
            return 0;
        };
        if row.node_id != sender {
            return 0;
        }
        let mut n = 0;
        for v in events {
            let Ok(e) = serde_json::from_value::<EventRow>(v.clone()) else {
                continue;
            };
            let ne = NewEvent {
                session_id: session_id.to_string(),
                work_item_id: e.work_item_id,
                kind: e.kind.clone(),
                ref_id: e.ref_id.clone(),
                payload: e.payload.clone(),
                at_ms: e.at_ms,
                mono_ms: e.mono_ms,
            };
            if let Ok(Some(seq)) = self.store.append_mirrored_event(sender, e.seq, &ne) {
                n += 1;
                self.bus.publish_untapped(Frame::Event {
                    seq,
                    node_id: sender.to_string(),
                    session_id: session_id.to_string(),
                    kind: e.kind,
                    ref_id: e.ref_id,
                    payload: e.payload,
                    at_ms: e.at_ms,
                });
            }
        }
        n
    }
}

/// Whether `peer` names an earlier release than `local`. Only plain
/// `major.minor.patch` versions compare; anything else is not called older,
/// so an unreadable version never blames the peer's build.
fn older_build(peer: &str, local: &str) -> bool {
    fn parts(v: &str) -> Option<(u64, u64, u64)> {
        let core = v.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next()?;
        let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
        let parsed = (it.next()??, it.next()??, it.next()??);
        it.next().is_none().then_some(parsed)
    }
    matches!((parts(peer), parts(local)), (Some(p), Some(l)) if p < l)
}

#[cfg(test)]
mod tests {
    use super::{no_longer_waiting, older_build};

    /// #1232: the owner's words for a card it no longer has waiting close
    /// the copy here; any other refusal does not.
    #[test]
    fn an_owners_refusal_says_whether_its_card_is_still_waiting() {
        for refusal in [
            "no such permission",
            "this approval is no longer waiting",
            "this approval is no longer waiting (rejected)",
            "this approval has expired",
            "permission request is no longer open",
            "this question was already answered or cancelled",
            "this question's session ended; it remains inspectable but cannot be answered",
        ] {
            assert!(no_longer_waiting(refusal), "{refusal}");
        }
        for refusal in [
            "sender is not a member of this approval's channel",
            "the preview changed since you read it; nothing was decided. Open it again",
            "the owner did not answer in time (unreachable, or on an older build)",
            "",
        ] {
            assert!(!no_longer_waiting(refusal), "{refusal}");
        }
    }

    #[test]
    fn only_a_readable_earlier_release_is_older() {
        assert!(older_build("0.31.4", "0.32.0"));
        assert!(older_build("v0.9.9", "0.10.0"));
        assert!(!older_build("0.32.0", "0.32.0"));
        assert!(!older_build("0.33.0", "0.32.0"));
        assert!(!older_build("dev", "0.32.0"));
        assert!(!older_build("", "0.32.0"));
        assert!(!older_build("0.32", "0.32.0"));
    }
}
