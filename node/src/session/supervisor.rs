//! One task per session: owns the harness handle, translates harness events
//! into persisted events and stream frames, routes permission requests to the
//! queue, and enforces the budget.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::{
    adapter::{
        AdapterError, ExitCause, HarnessAdapter, HarnessEvent, HarnessHandle, LaunchSpec,
        PermissionReply, PermissionRequest,
    },
    runner::Runner,
    session::{
        chunks::ChunkBuffer,
        put_away::{Away, Released, Waiting},
        state::{event_kind as ek, EndReason, SessionState},
    },
    store::{now_ms, NewEvent, PermissionRow, SessionPatch, Store},
    stream::{Bus, Frame},
};

/// Output of a tool call is capped before it reaches the log; a single read can
/// carry an entire file.
const MAX_TOOL_OUTPUT: usize = 64 * 1024;

/// A harness turn must not hold a session open indefinitely. The timeouts are
/// intentionally independent of a token budget: subscriptions need the same
/// runaway protection as metered providers.
///
/// Silence is what ends a turn: one that has gone this long without a single
/// event from the harness is stuck. A turn that keeps working keeps going — a
/// real implementation turn reads, edits and runs tests for well over twenty
/// minutes, and a wall-clock cap cut exactly those short.
const TURN_IDLE: Duration = Duration::from_secs(20 * 60);
/// The backstop for a turn that is busy but never ends.
const TURN_MAX: Duration = Duration::from_secs(4 * 60 * 60);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
/// A working sub-agent is recorded at most this often; a change of status
/// always is.
const SUBAGENT_EVERY: Duration = Duration::from_secs(5);
const PAUSE_QUIESCE_TIMEOUT: Duration = Duration::from_secs(30);
const WATCHDOG_FAILURE_LIMIT: u8 = 3;
/// Relaunches of a harness whose process died, per piece of work the operator
/// asked for and per session. Past either, the session ends as it always did:
/// a harness that keeps dying is not one to keep starting.
const RELAUNCHES_PER_TURN: u32 = 2;
const RELAUNCHES_PER_SESSION: u32 = 3;
/// How long a relaunched harness has to answer its handshake.
const RELAUNCH_TIMEOUT: Duration = Duration::from_secs(90);
/// How long a turn that failed because its harness died waits for the
/// process's exit, which says how it died, before the session is relaunched
/// or ended without it. Nothing is dispatched meanwhile.
const EXIT_WAIT: Duration = Duration::from_secs(10);

/// How many times the same tool call has to arrive back to back before the
/// run is worth saying out loud. Only an unchanged call repeated with nothing
/// in between counts: a fix-then-test loop reruns the same command all day
/// with edits between the runs, and that is work, not a runaway.
const REPETITION_RUN: u32 = 3;

/// What became of an operator's prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompted {
    /// Dispatched: it started the session's next turn.
    Sent,
    /// A turn was running, so it is held until it reaches the agent: in the
    /// next node tool result the session receives, or as the next prompt.
    Queued { message_id: String },
    /// The owner was unreachable, so it waits in this node's outbox and is
    /// delivered when the owner returns. Nothing has reached the session.
    QueuedForOwner { node_id: String },
}

/// Commands the HTTP layer sends to a running session.
#[derive(Debug)]
pub enum Command {
    Prompt {
        text: String,
        ack: oneshot::Sender<Result<Prompted, String>>,
    },
    /// A prompt the node wrote itself (a resume after a sign-in or a reset
    /// limit), taken as the operator's would be but recorded with
    /// `origin: "node"`, so the transcript never shows it as theirs; or a
    /// message from another agent (`session_message`), recorded with
    /// `origin: "agent"` beside its own `session_message` event.
    NodePrompt {
        text: String,
        origin: &'static str,
        ack: oneshot::Sender<Result<Prompted, String>>,
    },
    /// The operator asked the harness to compact its conversation: a turn of
    /// its own, run only while none is.
    Compact {
        ack: oneshot::Sender<Result<(), String>>,
    },
    /// The operator's word to one of the session's sub-agents, passed to
    /// its harness: a message, or a stop.
    Subagent {
        id: String,
        message: Option<String>,
        ack: oneshot::Sender<Result<(), String>>,
    },
    Answer {
        permission_id: String,
        option_id: String,
        /// The operator's rewrite of a brokered tool call's arguments.
        arguments: Option<serde_json::Value>,
        ack: oneshot::Sender<Result<(), String>>,
    },
    Pause {
        source: PauseSource,
        reason: String,
        ack: oneshot::Sender<Result<(), String>>,
    },
    Resume {
        source: PauseSource,
        reason: String,
        ack: oneshot::Sender<Result<(), String>>,
    },
    PauseQuiesceTimeout {
        turn_id: u64,
    },
    Kill,
    /// End the session now for a reason that is not the operator's: the node
    /// is shutting down underneath it.
    End(EndReason),
    /// Put an idle, published session away: its sandbox put away for up to
    /// `paused` where the runtime can (`session::put_away`), otherwise
    /// released: harness stopped, container removed, its egress grant
    /// revoked with the supervisor, workspace kept.
    Suspend {
        idle_ms: i64,
        paused: Duration,
    },
    /// Put the session away now, a turn and all: its repository's setup was
    /// rebuilt at the operator's word, and it is carried on in the new one.
    /// Harness stopped, sandbox released, workspace kept.
    SuspendForSetup,
    /// Put away a session nobody started by hand that has sat waiting on the
    /// operator: its sandbox put away for up to `paused` where the runtime
    /// can, brought back when what it waits on is decided; otherwise harness
    /// stopped, sandbox released, workspace and waits kept, carried on once
    /// what it waits on is decided.
    SuspendWaiting {
        idle_ms: i64,
        paused: Duration,
    },
    /// Release a sandbox put away, for `why` (its cap, or the node's need of
    /// its room), as one that could not be put away is released. `ack` hears
    /// whether there was one to release.
    Release {
        why: Released,
        ack: Option<oneshot::Sender<bool>>,
    },
    /// Bring a sandbox put away back now, ahead of something the node sends
    /// its harness (`why`). `ack` hears `false` when it could not be, and was
    /// released instead.
    BringBack {
        why: &'static str,
        ack: oneshot::Sender<bool>,
    },
    /// End the session once the running turn finishes (now, if none is):
    /// the work item closed, or the phase's artifact landed. A phase that is
    /// done still waits for what the session asked the operator.
    EndAfterTurn(EndReason),
    /// Something this session waits on may have been decided: look now
    /// rather than at the next tick.
    WaitMoved,
    /// A permission request that did not come from the harness: a brokered
    /// tool call the policy wants the operator to decide. Same queue, same
    /// expiry, same answer path.
    Permission {
        request: PermissionRequest,
        reply: oneshot::Sender<PermissionReply>,
    },
    /// Sent by a turn task when the harness finishes a turn. The supervisor
    /// records it rather than the task, so buffered text is flushed first and
    /// `turn_end` lands after the message it concludes.
    TurnDone {
        turn_id: u64,
        kind: &'static str,
        payload: serde_json::Value,
        tokens: i64,
    },
    /// The gateway saw the provider refuse this session's call as exhausted,
    /// and the manager decided what happens under the session's policy.
    Exhausted {
        seen: crate::store::exhaustion::Exhausted,
        decision: crate::session::exhaustion::Decision,
    },
}

impl Command {
    /// What reaches the session's harness, and so needs its sandbox back
    /// first when it is put away.
    fn needs_harness(&self) -> bool {
        matches!(
            self,
            Self::Prompt { .. }
                | Self::NodePrompt { .. }
                | Self::Compact { .. }
                | Self::Subagent { .. }
                | Self::Answer { .. }
                | Self::Pause { .. }
                | Self::Resume { .. }
                | Self::Exhausted { .. }
        )
    }

    /// What its sandbox is brought back for, as its event says.
    fn why_back(&self) -> &'static str {
        match self {
            Self::Prompt { .. } => "a prompt",
            Self::NodePrompt { .. } => "the node's prompt",
            Self::Compact { .. } => "a compaction",
            Self::Subagent { .. } => "a word to a sub-agent",
            Self::Answer { .. } => "an answer",
            Self::Pause { .. } => "a pause",
            Self::Resume { .. } => "a resume",
            Self::Exhausted { .. } => "its provider",
            _ => "the node",
        }
    }

    /// Answer what this asked with `why`, where it waits for an answer.
    fn refuse(self, why: String) {
        match self {
            Self::Prompt { ack, .. } | Self::NodePrompt { ack, .. } => {
                let _ = ack.send(Err(why));
            }
            Self::Compact { ack }
            | Self::Subagent { ack, .. }
            | Self::Answer { ack, .. }
            | Self::Pause { ack, .. }
            | Self::Resume { ack, .. } => {
                let _ = ack.send(Err(why));
            }
            _ => {}
        }
    }
}

/// A sandbox put away: since when, and what its session was put away
/// waiting on, which a release says in its stead.
#[derive(Debug, Clone)]
struct PutAwayNow {
    since_ms: i64,
    detail: serde_json::Value,
}

/// How a suspension ends the sandbox.
#[derive(Debug, Clone, Copy)]
enum Suspending {
    /// Released: its trees taken back, the harness closed, the sandbox
    /// removed. `saved` when its context was saved already.
    Release { saved: bool },
    /// Left put away, harness and all, for the next node process.
    Leave,
}

/// Why a pause occurred. The state transition is authoritative; this is
/// recorded so the operator can distinguish an intervention from a watchdog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseSource {
    Operator,
    Watchdog,
    /// The provider was exhausted.
    Exhausted,
    /// The node woke a session its provider's reset had come round for.
    Wake,
    /// The session spent its token budget. Held rather than ended, so the
    /// operator can raise the budget and let the same harness carry on.
    Budget,
    /// Its provider refused the sign-in, which can no longer be renewed:
    /// it waits for a new one (`session::sign_in`).
    SignIn,
}

/// What a session paused for the operator records on its row
/// (`SessionRow::paused_for`): the home queue lists it and the notifier
/// pushes it once.
pub fn paused_for(source: PauseSource, reason: &str, at_ms: i64) -> serde_json::Value {
    json!({ "source": source.as_str(), "reason": reason, "at_ms": at_ms })
}

impl PauseSource {
    /// Whether a pause from here waits on the operator and nothing else: a
    /// sign-in, a raised budget, a look after the watchdog. Not the
    /// operator's own pause, and not an exhaustion pause the node wakes by
    /// itself.
    pub fn waits_on_operator(self) -> bool {
        matches!(self, Self::Watchdog | Self::Budget | Self::SignIn)
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Watchdog => "watchdog",
            Self::Exhausted => "exhausted",
            Self::Wake => "wake",
            Self::Budget => "budget",
            Self::SignIn => "sign_in",
        }
    }
}

pub struct Supervisor {
    pub session_id: String,
    node_id: String,
    store: Arc<Store>,
    bus: Bus,
    handle: Arc<dyn HarnessHandle>,
    started: Instant,
    permission_timeout: Duration,
    /// Open permission requests, by id, with the channel back to the harness.
    open: Arc<Mutex<HashMap<String, oneshot::Sender<PermissionReply>>>>,
    chunks: ChunkBuffer,
    /// A handle back into this supervisor's own command channel, for turn tasks.
    self_tx: mpsc::Sender<Command>,
    /// Used to force-remove the harness container on teardown. Closing the
    /// harness session does not necessarily end its process, and a container
    /// left running holds the worktree and the credential mounts open.
    runner: Arc<dyn Runner>,
    container: String,
    policy: Arc<parking_lot::RwLock<crate::policy::Policy>>,
    channel: String,
    /// Set by `Command::EndAfterTurn` while a turn is running.
    end_after_turn: Option<EndReason>,
    /// The only completion allowed to update the current session. Clearing
    /// this fences a cancelled turn from resurrecting a paused or stopped row.
    active_turn: Option<u64>,
    next_turn: u64,
    /// The harness's running session cost when this turn was dispatched. What
    /// the harness reports is cumulative, so the turn's own share is the
    /// difference; `None` when the harness prices nothing.
    turn_start_cost_usd: Option<f64>,
    /// When the harness last said anything, for the turn's idle timeout.
    last_activity: Arc<std::sync::Mutex<tokio::time::Instant>>,
    consecutive_failures: u8,
    /// The signature of the last tool call this turn, and how many times it
    /// has arrived unchanged in a row. Surfaced as a signal; never a reason
    /// to pause.
    last_tool_call: Option<String>,
    repeated_tool_calls: u32,
    /// A fenced turn is still allowed to report completion, but resume waits
    /// for that exact receipt rather than trusting cancel's enqueue ack.
    paused_turn: Option<u64>,
    /// See `with_checks`.
    checks: Vec<String>,
    /// See `with_memory`.
    memory: Option<(crate::provider::memory::MemoryLimit, String)>,
    /// What the operator allowed for the rest of this session, by
    /// `policy::SessionGrant::key`. Consulted only after the signed policy
    /// asked, so a grant never reaches past a denial.
    grants: std::collections::HashSet<String>,
    /// The grant each open request offered, by permission id.
    offered: HashMap<String, crate::policy::SessionGrant>,
    /// What this session waits on the operator for, and what it was told.
    waits: crate::session::waits::Waits,
    /// Why the last decision could not be brought back, so a refusal that
    /// repeats on every tick is recorded once.
    delivery_error: Option<String>,
    /// Outcomes recorded without a turn (`waits::needs_turn`), one line
    /// each, to open the next prompt this session is sent.
    notices: Vec<String>,
    /// How to start this session's harness again, for one that is
    /// `restorable`; see `with_relaunch`.
    relaunch: Option<Relaunch>,
    relaunches: u32,
    /// Relaunches since the operator last prompted.
    turn_relaunches: u32,
    /// A turn whose harness died under it, settled already, waiting for the
    /// relaunch that carries its work on.
    died_in_turn: bool,
    /// The harness is known to be dead (a turn failed with
    /// `AdapterError::HarnessDied`) and its exit has not arrived: nothing is
    /// dispatched on its handle, and at this instant the session goes on as
    /// if it had exited with no status.
    exit_due: Option<tokio::time::Instant>,
    /// The last tool call this turn started, and what became of it: what a
    /// harness that died mid-turn was doing.
    last_call: Option<LastCall>,
    /// Said of the next prompt dispatched: who it is from, when not the operator.
    next_prompt_origin: Option<&'static str>,
    /// A `context_compacting` is recorded and its compaction has not ended,
    /// so the harness's own start signal for the same compaction is not
    /// recorded twice.
    compacting: bool,
    /// What this session's metric series are labelled with; see `with_series`.
    series: crate::telemetry::SessionSeries,
    /// Where its context is saved before a compaction or a restart; see
    /// `with_saver`.
    saver: Option<crate::session::saved::Saver>,
    /// The compaction now running was saved already, so the harness's own
    /// signals for it do not save it again.
    compaction_saved: bool,
    /// Each sub-agent's last recorded status and when, so a busy one is
    /// recorded every few seconds rather than on every message.
    subagents: HashMap<String, (String, Instant)>,
    /// Its sandbox is put away (`session::put_away`).
    put_away: Option<PutAwayNow>,
    /// What putting its sandbox away needs from the node; see
    /// `with_put_away`.
    away: Option<Away>,
}

/// Persist an event and publish it on the stream, as a supervisor records
/// one; for work it runs beside its own loop too.
#[allow(clippy::too_many_arguments)]
fn record_event(
    store: &Store,
    bus: &Bus,
    node_id: &str,
    session_id: &str,
    mono_ms: i64,
    kind: &str,
    ref_id: Option<String>,
    payload: serde_json::Value,
) {
    let e = NewEvent {
        session_id: session_id.to_string(),
        work_item_id: None,
        kind: kind.to_string(),
        ref_id,
        payload,
        at_ms: now_ms(),
        mono_ms,
    };
    match store.append_event(&e) {
        Ok(seq) => bus.publish(Frame::Event {
            seq,
            node_id: node_id.to_string(),
            session_id: e.session_id,
            kind: e.kind,
            ref_id: e.ref_id,
            payload: e.payload,
            at_ms: e.at_ms,
        }),
        Err(err) => tracing::error!(error = %err, "failed to persist event"),
    }
}

/// Take a save and record it as `context_saved`, or record why it could
/// not be taken: a compaction is never held up by its save.
async fn save_and_record(
    saver: crate::session::saved::Saver,
    store: Arc<Store>,
    bus: Bus,
    node_id: String,
    session_id: String,
    started: Instant,
    moment: crate::session::saved::Moment,
) {
    let payload = match saver.save(&store, &moment).await {
        Ok(manifest) => crate::session::saved::event_payload(&manifest),
        Err(error) => {
            tracing::warn!(session = %session_id, %error, "could not save the context");
            json!({ "before": moment.before, "trigger": moment.trigger, "error": error })
        }
    };
    record_event(
        &store,
        &bus,
        &node_id,
        &session_id,
        started.elapsed().as_millis() as i64,
        ek::CONTEXT_SAVED,
        None,
        payload,
    );
}

/// A tool call as a harness that died mid-turn left it.
#[derive(Debug, Clone)]
struct LastCall {
    id: String,
    title: String,
    status: Option<String>,
}

impl LastCall {
    /// How it stood, in a word or two.
    fn standing(&self) -> &str {
        match self.status.as_deref() {
            Some("completed") => "completed",
            Some("failed") => "failed",
            _ => "unfinished",
        }
    }
}

/// What a session is told when its harness died mid-turn and was started
/// again: that it died and how, the call it was in, and what went with it.
fn continue_after_death(how: &str, last: Option<&LastCall>) -> String {
    let mut text = format!(
        "The harness process died during the last turn ({how}) and was restarted; the \
         conversation was restored from its record. "
    );
    match last {
        Some(call) => text.push_str(&format!(
            "The last tool call was `{}` ({}). ",
            call.title,
            call.standing()
        )),
        None => text.push_str("No tool call had started in that turn. "),
    }
    text.push_str(
        "A call that was running or waiting when it died has no result you can rely on: its \
         outcome is unknown, and it may show as failed or not run. Commands it ran in the \
         background, and their output, are gone. Check what that call changed and rerun what \
         you need, then carry on with the task.",
    );
    text
}

/// What a turn does: answer a prompt, or compact the conversation.
enum Work {
    Prompt(String),
    Compact,
}

/// What starting a session's harness again takes: the adapter, and the launch
/// it was first given.
pub struct Relaunch {
    pub adapter: Arc<dyn HarnessAdapter>,
    pub spec: LaunchSpec,
}

impl Supervisor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        node_id: String,
        store: Arc<Store>,
        bus: Bus,
        handle: Arc<dyn HarnessHandle>,
        started: Instant,
        permission_timeout: Duration,
        self_tx: mpsc::Sender<Command>,
        runner: Arc<dyn Runner>,
        container: String,
        policy: Arc<parking_lot::RwLock<crate::policy::Policy>>,
        channel: String,
    ) -> Self {
        Self {
            policy,
            channel,
            end_after_turn: None,
            active_turn: None,
            next_turn: 0,
            turn_start_cost_usd: None,
            last_activity: Arc::new(std::sync::Mutex::new(tokio::time::Instant::now())),
            consecutive_failures: 0,
            last_tool_call: None,
            repeated_tool_calls: 0,
            compacting: false,
            paused_turn: None,
            checks: Vec::new(),
            memory: None,
            grants: Default::default(),
            offered: HashMap::new(),
            waits: crate::session::waits::Waits::new(
                store.clone(),
                Default::default(),
                Default::default(),
            ),
            delivery_error: None,
            notices: Vec::new(),
            relaunch: None,
            relaunches: 0,
            turn_relaunches: 0,
            died_in_turn: false,
            exit_due: None,
            last_call: None,
            next_prompt_origin: None,
            series: Default::default(),
            saver: None,
            compaction_saved: false,
            subagents: HashMap::new(),
            put_away: None,
            away: None,
            self_tx,
            runner,
            container,
            session_id,
            node_id,
            store,
            bus,
            handle,
            started,
            permission_timeout,
            open: Arc::new(Mutex::new(HashMap::new())),
            chunks: ChunkBuffer::default(),
        }
    }

    /// The operator's required check commands. Running one exactly as
    /// configured is what the operator already asked for at review, so it is
    /// not asked again before it runs.
    /// The phase, harness, repository and channel its end is counted under
    /// (`telemetry`).
    pub fn with_series(mut self, series: crate::telemetry::SessionSeries) -> Self {
        self.series = series;
        self
    }

    /// Save the session's conversation and scratchpad before each compaction
    /// and each restart of its harness (`session::saved`).
    pub fn with_saver(mut self, saver: crate::session::saved::Saver) -> Self {
        self.saver = Some(saver);
        self
    }

    /// What the session's sandbox is allowed in memory, and the node it
    /// runs on, for an out-of-memory end to say so.
    pub fn with_memory(
        mut self,
        memory: Option<(crate::provider::memory::MemoryLimit, String)>,
    ) -> Self {
        self.memory = memory;
        self
    }

    pub fn with_checks(mut self, checks: Vec<String>) -> Self {
        self.checks = checks
            .into_iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        self
    }

    /// A harness that can be started again when its process dies, carrying
    /// the session on (`HarnessAdapter::restorable`). Without it a dead
    /// harness ends the session.
    pub fn with_relaunch(mut self, relaunch: Relaunch) -> Self {
        self.relaunch = Some(relaunch);
        self
    }

    /// A first prompt that is the node's kickoff for the phase, not the
    /// operator's words: its `user_prompt` says so, so the transcript does
    /// not show it as something the operator typed.
    pub fn with_kickoff(mut self, kickoff: bool) -> Self {
        if kickoff {
            self.next_prompt_origin = Some("kickoff");
        }
        self
    }

    /// The node's view of what its sessions wait on: the checks it runs and
    /// what each session has been told. Without it a supervisor still sees
    /// what the store holds.
    pub fn with_waits(mut self, waits: crate::session::waits::Waits) -> Self {
        self.waits = waits;
        self
    }

    /// Where the session's sandbox counts against the runtime's sessions,
    /// and the egress grants it holds, so that putting it away while it
    /// waits frees its slot and holds its grants (`session::put_away`).
    /// Without it a waiting session's sandbox is released, as on a runtime
    /// that cannot put one away.
    pub fn with_put_away(mut self, away: Away) -> Self {
        self.away = Some(away);
        self
    }

    fn mono_ms(&self) -> i64 {
        self.started.elapsed().as_millis() as i64
    }

    /// Persist an event and publish it on the stream. The stored `seq` is the
    /// SSE id, so a reconnecting client can replay from where it left off.
    fn record(&self, kind: &str, ref_id: Option<String>, payload: serde_json::Value) {
        record_event(
            &self.store,
            &self.bus,
            &self.node_id,
            &self.session_id,
            self.mono_ms(),
            kind,
            ref_id,
            payload,
        );
    }

    /// What a save taken now is of.
    fn save_moment(
        &self,
        before: &'static str,
        trigger: Option<String>,
    ) -> crate::session::saved::Moment {
        crate::session::saved::Moment {
            before,
            trigger,
            harness_session_id: self.handle.harness_session_id().to_string(),
            container: self.container.clone(),
        }
    }

    /// Save the conversation and the scratchpad before they are compacted or
    /// the context rebuilt (`session::saved`), and say so in the log. Waits
    /// for the save: for a compaction the node is about to ask for and a
    /// harness about to be started again, which nothing is running under.
    async fn save_context(&mut self, before: &'static str, trigger: Option<String>) {
        let Some(saver) = self.saver.clone() else {
            return;
        };
        self.flush_chunks();
        let moment = self.save_moment(before, trigger);
        save_and_record(
            saver,
            self.store.clone(),
            self.bus.clone(),
            self.node_id.clone(),
            self.session_id.clone(),
            self.started,
            moment,
        )
        .await;
    }

    /// [`Self::save_context`] without waiting, for a compaction the harness
    /// began on its own mid-turn: the events it sends meanwhile are still
    /// read. Its record is appended to, not rewritten, so the save still
    /// holds everything before the compaction.
    fn save_context_meanwhile(&mut self, trigger: Option<String>) {
        let Some(saver) = self.saver.clone() else {
            return;
        };
        self.flush_chunks();
        let moment = self.save_moment(crate::session::saved::BEFORE_COMPACTION, trigger);
        tokio::spawn(save_and_record(
            saver,
            self.store.clone(),
            self.bus.clone(),
            self.node_id.clone(),
            self.session_id.clone(),
            self.started,
            moment,
        ));
    }

    /// Move the session, unless it has already ended. An ending is final:
    /// whatever this task was in the middle of when a Stop landed — a
    /// permission arriving, a turn completing, a pause quiescing — must not
    /// write over it. The refusal is recorded rather than swallowed, and the
    /// row is still republished so a client sees the state that really holds.
    fn set_state(&self, state: SessionState, end_reason: Option<EndReason>) {
        let patch = SessionPatch {
            state: Some(state.as_str().to_string()),
            end_reason: end_reason.map(|r| r.as_str().to_string()),
            ended_mono_ms: state.is_terminal().then(|| self.mono_ms()),
            turn_active: state.is_terminal().then_some(false),
            // Whatever a pause waited on is over once it leaves the pause.
            paused_for: (state != SessionState::Paused).then_some(None),
            ..Default::default()
        };
        match self
            .store
            .update_session_unless(&self.session_id, SessionState::TERMINAL, patch)
        {
            // The one write that ends a supervised session; the catch-up
            // below is the same ending seen twice and is not counted again.
            Ok(true) if state.is_terminal() => {
                crate::telemetry::telemetry().session_ended(
                    &self.series,
                    end_reason.map_or(state.as_str(), |reason| reason.as_str()),
                    Some(self.started.elapsed()),
                );
            }
            Ok(true) => {}
            Ok(false) => {
                // Ending a session that has already ended is this task
                // catching up with a Stop that wrote the row first, not
                // something trying to resurrect it: the outcome is the one
                // that is already recorded, and nothing is refused.
                if !state.is_terminal() {
                    self.refused("state", json!({ "attempted": state.as_str() }));
                }
                self.publish_session();
                return;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to update session state");
                return;
            }
        }
        self.record(
            ek::STATE,
            None,
            json!({ "state": state.as_str(), "end_reason": end_reason.map(|r| r.as_str()) }),
        );
        self.publish_session();
    }

    /// Write down that something arrived too late to be applied. `what` names
    /// the writer; the row's own state says what it was refused against.
    fn refused(&self, what: &str, mut detail: serde_json::Value) {
        let state = self
            .store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .map(|row| row.state)
            .unwrap_or_else(|| "gone".into());
        detail["what"] = json!(what);
        detail["state"] = json!(state);
        tracing::warn!(session = %self.session_id, %what, %state, "refused a late transition");
        self.record(ek::LATE_REFUSED, None, detail);
    }

    fn publish_session(&self) {
        if let Ok(Some(row)) = self.store.get_session(&self.session_id) {
            self.bus.publish(Frame::Session(Box::new(row)));
        }
        self.publish_queue();
    }

    fn publish_queue(&self) {
        if let Ok(open) = self.store.open_permission_views() {
            self.bus.publish(Frame::Queue { waiting: open });
        }
    }

    /// Drive the session until the harness exits or it is killed.
    pub async fn run(
        mut self,
        mut events: mpsc::Receiver<HarnessEvent>,
        mut commands: mpsc::Receiver<Command>,
    ) {
        let mut killed_by_us = false;
        // An exit found among the events a finished turn drained, handled
        // once that turn is settled.
        let mut exit_behind_turn: Option<(Option<i32>, ExitCause)> = None;
        // Stop can land between the startup handoff's last check and this
        // task's registration in `live`; only a row still `starting` may
        // become the one this task drives, so that race cannot resurrect a
        // row Stop already closed.
        if self.claim_running() {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                if let Some((code, cause)) = exit_behind_turn.take() {
                    match self.on_exit(code, cause).await {
                        Some(next) => {
                            events = next;
                            continue;
                        }
                        None => {
                            killed_by_us = true;
                            break;
                        }
                    }
                }
                let exit_due = self.exit_due;
                tokio::select! {
                    ev = events.recv() => match ev {
                        Some(HarnessEvent::Exited { code, cause }) => {
                            match self.on_exit(code, cause).await {
                                Some(next) => {
                                    events = next;
                                    continue;
                                }
                                None => {
                                    killed_by_us = true;
                                    break;
                                }
                            }
                        }
                        Some(ev) => {
                            if self.on_harness_event(ev).await {
                                break;
                            }
                        }
                        None => break,
                    },
                    // The harness died under a turn and its exit has not come:
                    // the sandbox stopped answering with it, or the runtime
                    // is slow to say. The session does not wait on it longer.
                    _ = tokio::time::sleep_until(exit_due.unwrap_or_else(tokio::time::Instant::now)), if exit_due.is_some() => {
                        exit_behind_turn = Some((
                            None,
                            ExitCause::unknown(format!(
                                "its turn failed as it died, and no exit was reported within {} s",
                                EXIT_WAIT.as_secs()
                            )),
                        ));
                    }
                    cmd = commands.recv() => {
                        let Some(cmd) = cmd else { break };
                        // A sandbox put away comes back before anything
                        // that needs its harness. What ends the session
                        // brings it back itself (`shutdown`, `suspend`).
                        if self.put_away.is_some() && cmd.needs_harness() {
                            if let Err((error, away)) = self.come_back(cmd.why_back()).await {
                                // Nothing it was sent can reach it: what was
                                // asked is refused saying so, and the session
                                // is released as it would have been, to be
                                // carried on from there.
                                cmd.refuse(format!(
                                    "its sandbox could not be brought back, so it was released; ask it again to carry it on: {error}"
                                ));
                                killed_by_us = true;
                                self.release_away(away, Released::BringBackFailed(error)).await;
                                break;
                            }
                        }
                        match cmd {
                            Command::Prompt { text, ack } => {
                                let _ = ack.send(self.on_operator_prompt(text).await);
                            }
                            Command::NodePrompt { text, origin, ack } => {
                                // Sent now, `dispatch` takes the origin; queued, it
                                // must not label whatever prompt comes next.
                                self.next_prompt_origin = Some(origin);
                                let prompted = self.on_operator_prompt(text).await;
                                self.next_prompt_origin = None;
                                let _ = ack.send(prompted);
                            }
                            Command::Compact { ack } => {
                                self.turn_relaunches = 0;
                                let _ = ack.send(self.dispatch(Work::Compact, Vec::new()).await);
                            }
                            Command::Subagent { id, message, ack } => {
                                let done = match &message {
                                    Some(text) => self.handle.message_subagent(&id, text).await,
                                    None => self.handle.stop_subagent(&id).await,
                                };
                                if done.is_ok() && message.is_none() {
                                    self.record(
                                        ek::SUBAGENT_STOPPED,
                                        None,
                                        json!({ "id": id, "by": "operator" }),
                                    );
                                }
                                let _ = ack.send(done.map_err(|e| e.to_string()));
                            }
                            Command::Answer { permission_id, option_id, arguments, ack } => {
                                let _ = ack.send(self.on_answer(&permission_id, &option_id, arguments).await);
                            }
                            Command::Pause { source, reason, ack } => {
                                let _ = ack.send(self.pause(source, &reason).await);
                            }
                            Command::Resume { source, reason, ack } => {
                                let _ = ack.send(self.resume(source, &reason).await);
                            }
                            Command::Exhausted { seen, decision } => {
                                if self.on_exhausted(seen, decision).await {
                                    killed_by_us = true;
                                    break;
                                }
                            }
                            Command::PauseQuiesceTimeout { turn_id } => {
                                if self.paused_turn == Some(turn_id) && self.is_paused() {
                                    killed_by_us = true;
                                    self.shutdown(EndReason::Error).await;
                                    break;
                                }
                            }
                            Command::TurnDone { turn_id, kind, payload, tokens } => {
                                if self.active_turn != Some(turn_id) {
                                    self.refused(
                                        "turn_done",
                                        json!({ "late_completion_ignored": true, "turn_id": turn_id }),
                                    );
                                    continue;
                                }
                                // The harness is dead: its handle takes no other
                                // turn, and nothing is dispatched until its exit is
                                // in, which relaunches it or ends the session.
                                let died = payload["harness_died"] == true;
                                if died {
                                    self.exit_due = Some(tokio::time::Instant::now() + EXIT_WAIT);
                                }
                                // It died under this turn. Settled as interrupted;
                                // the exit says what happens to its work.
                                if died && kind == ek::ERROR {
                                    self.active_turn = None;
                                    self.died_in_turn = true;
                                    if self.paused_turn == Some(turn_id) {
                                        self.paused_turn = None;
                                    }
                                    while let Ok(ev) = events.try_recv() {
                                        if let HarnessEvent::Exited { code, cause } = ev {
                                            exit_behind_turn = Some((code, cause));
                                            break;
                                        }
                                        let _ = self.on_harness_event(ev).await;
                                    }
                                    self.flush_chunks();
                                    self.settle_interrupted_turn(true);
                                    continue;
                                }
                                let turn_timeout = payload["turn_timeout"] == true;
                                let paused_completion = self.paused_turn == Some(turn_id);
                                self.active_turn = None;
                                // The adapter's barrier put everything the turn
                                // said ahead of its result on the event queue; take
                                // it before settling, or a request's own usage
                                // arrives after the turn it belongs to is closed.
                                while let Ok(ev) = events.try_recv() {
                                    if let HarnessEvent::Exited { code, cause } = ev {
                                        exit_behind_turn = Some((code, cause));
                                        break;
                                    }
                                    let _ = self.on_harness_event(ev).await;
                                }
                                self.on_turn_done(kind, payload, tokens).await;
                                if paused_completion {
                                    // The adapter's barrier drained its inbound reader
                                    // before it let TurnDone through. Drain the
                                    // supervisor queue too, while still fenced, so a
                                    // stale permission/output cannot cross Resume.
                                    while let Ok(event) = events.try_recv() {
                                        let _ = self.on_harness_event(event).await;
                                    }
                                    self.paused_turn = None;
                                    if self.reach_boundary().await {
                                        killed_by_us = true;
                                        break;
                                    }
                                    continue;
                                }
                                if turn_timeout {
                                    let reason = "watchdog stopped a session after its harness turn timed out";
                                    self.set_state(SessionState::Paused, None);
                                    self.record(
                                        ek::SESSION_PAUSED,
                                        None,
                                        json!({ "source": PauseSource::Watchdog.as_str(), "reason": reason }),
                                    );
                                    killed_by_us = true;
                                    self.shutdown(EndReason::Error).await;
                                    break;
                                }
                                if self.watchdog_pause_if_needed().await {
                                    continue;
                                }
                                // A closed item ends the session whatever it
                                // waits on; a finished phase waits with it.
                                if let Some(reason) = self
                                    .end_after_turn
                                    .take_if(|reason| *reason != EndReason::PhaseDone)
                                {
                                    killed_by_us = true;
                                    self.shutdown(reason).await;
                                    break;
                                }
                                if self.budget_pause_if_needed().await {
                                    continue;
                                }
                                if self.settle_waits().await {
                                    killed_by_us = true;
                                    break;
                                }
                            }
                            Command::EndAfterTurn(reason) => {
                                let turning = self
                                    .store
                                    .get_session(&self.session_id)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|s| s.turn_active != 0);
                                if turning {
                                    self.end_after_turn = Some(reason);
                                } else if reason == EndReason::PhaseDone {
                                    self.end_after_turn = Some(reason);
                                    if self.settle_waits().await {
                                        killed_by_us = true;
                                        break;
                                    }
                                } else {
                                    killed_by_us = true;
                                    self.shutdown(reason).await;
                                    break;
                                }
                            }
                            Command::WaitMoved => {
                                if self.settle_waits().await {
                                    killed_by_us = true;
                                    break;
                                }
                            }
                            Command::Permission { request, reply } => {
                                self.on_permission(request, reply).await;
                            }
                            Command::Kill => {
                                killed_by_us = true;
                                self.shutdown(EndReason::KilledUser).await;
                                break;
                            }
                            Command::End(reason) => {
                                killed_by_us = true;
                                // Put away when the node stops: it stays put
                                // away for the next node process, which
                                // brings it back when the session is needed.
                                if reason == EndReason::NodeRestart && self.put_away.is_some() {
                                    self.leave_put_away().await;
                                    break;
                                }
                                // The node is stopping under a session that is
                                // only waiting on the operator: nothing of it is
                                // running to be lost, so it is put away with its
                                // waits, and carried on once they are decided.
                                if reason == EndReason::NodeRestart && self.active_turn.is_none() {
                                    let mut open = self.waits.open(&self.session_id);
                                    open.retain(crate::session::waits::Wait::survives_restart);
                                    if !open.is_empty() {
                                        self.suspend(json!({
                                            "reason": "the node stopped while this session waited on the operator",
                                            "waiting_on": open.iter().map(|w| w.handle()).collect::<Vec<_>>(),
                                        }))
                                        .await;
                                        break;
                                    }
                                }
                                self.shutdown(reason).await;
                                break;
                            }
                            Command::Suspend { idle_ms, paused } => {
                                // Only an idle session is put away: a turn that
                                // started since the manager looked keeps it.
                                let idle = self.put_away.is_none()
                                    && self.active_turn.is_none()
                                    && self.exit_due.is_none()
                                    && self.open.lock().await.is_empty()
                                    && self.store.get_session(&self.session_id).ok().flatten()
                                        .is_some_and(|s| s.state == SessionState::Running.as_str() && s.turn_active == 0);
                                if idle && self.set_aside(json!({ "idle_ms": idle_ms }), paused).await {
                                    killed_by_us = true;
                                    break;
                                }
                            }
                            Command::SuspendForSetup => {
                                // The operator's call, so a running turn does
                                // not keep it: the turn is cut and settled as
                                // interrupted, and the new session is told.
                                let in_flight = self.active_turn.take().is_some();
                                if in_flight {
                                    let _ = tokio::time::timeout(CANCEL_TIMEOUT, self.handle.cancel()).await;
                                }
                                killed_by_us = true;
                                self.suspend(json!({
                                    "reason": "its repository's setup was rebuilt, and it is carried on in the new one",
                                }))
                                .await;
                                self.settle_interrupted_turn(in_flight);
                                break;
                            }
                            Command::SuspendWaiting { idle_ms, paused } => {
                                // Only a session still held on the operator, with
                                // nothing running, is put away; and only when
                                // every wait it holds is one the store keeps, so
                                // that its decision can carry it on (`checks:`
                                // and egress asks live in this process).
                                let held = self.put_away.is_none()
                                    && self.active_turn.is_none()
                                    && self.paused_turn.is_none()
                                    && self.exit_due.is_none()
                                    && self.open.lock().await.is_empty()
                                    && self.store.get_session(&self.session_id).ok().flatten()
                                        .is_some_and(|s| s.state == SessionState::WaitingOnYou.as_str() && s.turn_active == 0);
                                let open = self.waits.open(&self.session_id);
                                if held
                                    && !open.is_empty()
                                    && open.iter().all(crate::session::waits::Wait::survives_restart)
                                {
                                    let detail = json!({
                                        "reason": "nobody started it by hand, and it sat waiting on the operator",
                                        "idle_ms": idle_ms,
                                        "waiting_on": open.iter().map(|w| w.handle()).collect::<Vec<_>>(),
                                    });
                                    if self.set_aside(detail, paused).await {
                                        killed_by_us = true;
                                        break;
                                    }
                                }
                            }
                            Command::Release { why, ack } => {
                                let away = self.put_away.is_some();
                                if away {
                                    killed_by_us = true;
                                    self.release_put_away(why).await;
                                }
                                if let Some(ack) = ack {
                                    let _ = ack.send(away);
                                }
                                if away {
                                    break;
                                }
                            }
                            Command::BringBack { why, ack } => {
                                match self.come_back(why).await {
                                    Ok(()) => {
                                        let _ = ack.send(true);
                                    }
                                    Err((error, away)) => {
                                        killed_by_us = true;
                                        self.release_away(away, Released::BringBackFailed(error)).await;
                                        let _ = ack.send(false);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        self.expire_permissions().await;
                        // The backstop for a decision nothing announced.
                        if self.settle_waits().await {
                            killed_by_us = true;
                            break;
                        }
                    }
                }
            }
        }

        if !killed_by_us {
            self.finish_unexpected().await;
        }
        self.flush_chunks();
        self.remove_container().await;
    }

    /// The only path from `starting` to `running`: guarded so a Stop that
    /// closed the row in the gap between the startup handoff's last check
    /// and this task's registration cannot be overwritten back to running.
    fn claim_running(&self) -> bool {
        match self.store.update_session_if(
            &self.session_id,
            SessionState::Starting.as_str(),
            SessionPatch::state(SessionState::Running.as_str()),
        ) {
            Ok(true) => {
                self.record(
                    ek::STATE,
                    None,
                    json!({ "state": "running", "end_reason": null }),
                );
                self.publish_session();
                true
            }
            // The handoff lost: the row is no longer `starting`, so a Stop
            // (or a previous claim) owns it. Say so, rather than leaving the
            // operator to infer a silently abandoned startup.
            other => {
                if let Err(e) = other {
                    tracing::error!(session = %self.session_id, error = %e, "failed to claim the session");
                }
                self.refused("startup_handoff", json!({ "attempted": "running" }));
                false
            }
        }
    }

    fn is_paused(&self) -> bool {
        self.store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .is_some_and(|s| s.state == SessionState::Paused.as_str())
    }
    fn is_fenced(&self) -> bool {
        self.store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .is_some_and(|s| {
                let state = SessionState::from_stored(&s.state);
                state == SessionState::Paused || state.is_terminal()
            })
    }
    fn is_terminal(&self) -> bool {
        self.store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .is_some_and(|s| SessionState::from_stored(&s.state).is_terminal())
    }

    async fn pause(&mut self, source: PauseSource, reason: &str) -> Result<(), String> {
        let row = self
            .store
            .get_session(&self.session_id)
            .map_err(|e| e.to_string())?
            .ok_or("session is gone")?;
        if SessionState::from_stored(&row.state).is_terminal() {
            return Err("session is terminal".into());
        }
        if row.state == SessionState::Paused.as_str() {
            return Ok(());
        }

        // Fence first. Cancel only queues an interrupt, so keep the active
        // turn identity and wait for its matching completion before resume.
        let active = self.active_turn;
        self.set_state(SessionState::Paused, None);
        self.record(
            ek::SESSION_PAUSED,
            None,
            json!({ "source": source.as_str(), "reason": reason }),
        );
        if matches!(
            source,
            PauseSource::Watchdog
                | PauseSource::Exhausted
                | PauseSource::Budget
                | PauseSource::SignIn
        ) {
            let _ = self.store.update_session(
                &self.session_id,
                SessionPatch {
                    last_error: Some(reason.to_string()),
                    paused_for: source
                        .waits_on_operator()
                        .then(|| Some(paused_for(source, reason, now_ms()).to_string())),
                    ..Default::default()
                },
            );
            self.publish_session();
        }
        self.reject_open_permissions().await;
        if let Some(turn_id) = active {
            self.paused_turn = Some(turn_id);
            if tokio::time::timeout(CANCEL_TIMEOUT, self.handle.cancel())
                .await
                .is_err()
            {
                self.shutdown(EndReason::Error).await;
                return Err("could not queue the interrupt; the session was stopped".into());
            }
            let tx = self.self_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(PAUSE_QUIESCE_TIMEOUT).await;
                let _ = tx.send(Command::PauseQuiesceTimeout { turn_id }).await;
            });
        }
        Ok(())
    }

    async fn resume(&mut self, source: PauseSource, reason: &str) -> Result<(), String> {
        let row = self
            .store
            .get_session(&self.session_id)
            .map_err(|e| e.to_string())?
            .ok_or("session is gone")?;
        if row.state != SessionState::Paused.as_str() {
            return Err(format!("session is {}", row.state));
        }
        if self.paused_turn.is_some() {
            return Err("waiting for the paused turn to finish".into());
        }
        // Whatever paused it, a session over its budget would only be held
        // again at the end of its next turn.
        if row.budget_tokens > 0 && row.tokens_used >= row.budget_tokens {
            return Err(format!(
                "the session is at its token budget ({} of {}); raise the budget first",
                row.tokens_used, row.budget_tokens
            ));
        }
        self.consecutive_failures = 0;
        // The operator resuming an exhausted session takes it over: the node
        // will not wake it again, or carry it on, behind their back.
        if source == PauseSource::Operator
            && self
                .store
                .exhaustion_settle(
                    &self.session_id,
                    crate::session::exhaustion::OPERATOR,
                    None,
                    None,
                )
                .unwrap_or(false)
        {
            self.record(
                ek::EXHAUSTION_WAKE,
                None,
                json!({ "outcome": crate::session::exhaustion::OPERATOR,
                        "note": "Resumed by the operator before the node acted." }),
            );
        }
        self.set_state(SessionState::Running, None);
        self.record(
            ek::SESSION_RESUMED,
            None,
            json!({ "source": source.as_str(), "reason": reason }),
        );
        Ok(())
    }

    /// The provider is exhausted. Record the decision, then fence the session
    /// like any pause; once nothing of the fenced turn is still in flight,
    /// that is the safe boundary the work resumes or continues from. A second
    /// refused call arriving after the fence changes nothing. `true` when the
    /// session ended here to be carried on elsewhere.
    async fn on_exhausted(
        &mut self,
        seen: crate::store::exhaustion::Exhausted,
        decision: crate::session::exhaustion::Decision,
    ) -> bool {
        let state = self
            .store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .map(|row| SessionState::from_stored(&row.state));
        if !matches!(
            state,
            Some(SessionState::Running) | Some(SessionState::WaitingOnYou)
        ) {
            return false;
        }
        if let Err(e) = self
            .store
            .exhaustion_decided(&self.session_id, &seen, &decision)
        {
            tracing::error!(session = %self.session_id, error = %e, "could not record an exhaustion");
            return false;
        }
        self.record(
            ek::PROVIDER_EXHAUSTED,
            None,
            json!({
                "policy": decision.policy.as_str(),
                "outcome": decision.outcome,
                "provider": seen.provider,
                "model": seen.model,
                "status": seen.status,
                "reason": seen.reason,
                "reset_ms": seen.reset_ms,
                "next_wake_ms": decision.next_wake_ms,
                "fallback": decision.fallback,
                "note": decision.note,
            }),
        );
        let reason = exhausted_reason(&seen, &decision);
        if self.pause(PauseSource::Exhausted, &reason).await.is_err() {
            return self.is_terminal();
        }
        if self.paused_turn.is_none() {
            return self.reach_boundary().await;
        }
        false
    }

    /// Write the safe boundary of a pending exhaustion once its fenced turn
    /// has settled, and end the session if it is to be carried on to its
    /// fallback. `true` when it ended.
    async fn reach_boundary(&mut self) -> bool {
        let Ok(Some(row)) = self.store.exhaustion(&self.session_id) else {
            return false;
        };
        if !row.pending() || row.boundary_seq.is_some() {
            return false;
        }
        let Ok(seq) = self.store.exhaustion_boundary(&self.session_id) else {
            return false;
        };
        self.record(
            ek::EXHAUSTION_BOUNDARY,
            None,
            json!({ "boundary_seq": seq, "outcome": row.outcome }),
        );
        if row.outcome.as_deref() == Some(crate::session::exhaustion::FALLING_BACK) {
            self.shutdown(EndReason::ProviderExhausted).await;
            return true;
        }
        false
    }

    /// Between turns, see to what the session waits on the operator for. A
    /// decision it has not been told is brought back as its next prompt,
    /// unless it leaves the agent nothing to act on (`waits::needs_turn`):
    /// that is noted at the start of whatever prompt comes next. A
    /// wait still open holds it, as `waiting_on_you`, rather than letting it
    /// end: the agent may end its turn on an open wait, and the node owns the
    /// wait from there. With neither, a finished phase ends the session.
    /// `true` when the session ended here.
    async fn settle_waits(&mut self) -> bool {
        // A dead harness's exit is handled first: it may end the session.
        if self.active_turn.is_some() || self.paused_turn.is_some() || self.exit_due.is_some() {
            return false;
        }
        let Ok(Some(row)) = self.store.get_session(&self.session_id) else {
            return false;
        };
        let state = SessionState::from_stored(&row.state);
        // Checks in flight own the state until they settle; a fenced or
        // ended session is not this method's to move.
        if !matches!(state, SessionState::Running | SessionState::WaitingOnYou)
            || row.turn_active != 0
            || !self.open.lock().await.is_empty()
        {
            return false;
        }
        let (open, decided): (Vec<_>, Vec<_>) = self
            .waits
            .of(&self.session_id)
            .into_iter()
            .partition(crate::session::waits::Wait::is_open);
        let (wake, quiet): (Vec<_>, Vec<_>) = decided
            .into_iter()
            .filter(|w| !self.waits.was_told(&self.session_id, &w.key))
            .partition(crate::session::waits::needs_turn);
        // News the agent has nothing to act on starts no turn: it is
        // recorded as told, and said in a line at the start of whatever
        // prompt comes next. An AI verdict's findings are left unsent, so
        // review_status still carries its summary.
        for wait in &quiet {
            self.waits.tell(&self.session_id, &wait.key);
            if let Some(line) = crate::session::waits::notice(wait) {
                self.notices.push(line);
            }
        }
        // What is sent next reaches its harness: a sandbox put away comes
        // back first, or is released and carried on from there.
        let sends = !wake.is_empty()
            || self
                .store
                .queued_prompt_count(&self.session_id)
                .unwrap_or(0)
                > 0;
        if sends {
            if let Err((error, away)) = self.come_back("the operator's decision").await {
                self.release_away(away, Released::BringBackFailed(error))
                    .await;
                return true;
            }
        }
        if !wake.is_empty() {
            let text = crate::session::waits::prompt(&wake, &open);
            // The node's words, not the operator's: the transcript says so.
            self.next_prompt_origin = Some("node");
            let prompted = self.on_prompt(text).await;
            self.next_prompt_origin = None;
            match prompted {
                Ok(()) => {
                    self.delivery_error = None;
                    for wait in &wake {
                        self.waits.delivered(&self.session_id, wait);
                    }
                }
                Err(error) => {
                    if self.delivery_error.as_deref() != Some(error.as_str()) {
                        self.record(
                            ek::ERROR,
                            None,
                            json!({
                                "error": format!("could not bring the operator's decision back: {error}"),
                                "source": "waits",
                            }),
                        );
                        self.delivery_error = Some(error);
                    }
                    if state == SessionState::Running {
                        self.hold(&wake);
                    }
                }
            }
            return false;
        }
        // What the operator sent while the last turn ran, before anything
        // holds or ends the session on its own account.
        match self.deliver_queued().await {
            Ok(true) => {
                self.delivery_error = None;
                return false;
            }
            Ok(false) => {}
            Err(error) => self.queued_delivery_failed(error),
        }
        if !open.is_empty() {
            if state == SessionState::Running {
                self.hold(&open);
            }
            return false;
        }
        if let Some(reason) = self.end_after_turn.take() {
            self.shutdown(reason).await;
            return true;
        }
        if state == SessionState::WaitingOnYou {
            self.set_state(SessionState::Running, None);
        }
        false
    }

    /// Hold the session on what it waits for: not ended, not working, and
    /// saying so.
    fn hold(&self, waits: &[crate::session::waits::Wait]) {
        let moved = self.store.update_session_if(
            &self.session_id,
            SessionState::Running.as_str(),
            SessionPatch::state(SessionState::WaitingOnYou.as_str()),
        );
        if !matches!(moved, Ok(true)) {
            return;
        }
        self.record(
            ek::STATE,
            None,
            json!({
                "state": SessionState::WaitingOnYou.as_str(),
                "end_reason": null,
                "waiting_on": waits.iter().map(|w| w.handle()).collect::<Vec<_>>(),
            }),
        );
        self.publish_session();
    }

    async fn watchdog_pause_if_needed(&mut self) -> bool {
        if self.consecutive_failures < WATCHDOG_FAILURE_LIMIT || self.is_paused() {
            return false;
        }
        // Repeated failure is a signal the operator is owed, not a verdict on
        // how much progress was made, so the reason says what repeated and
        // what was done about it rather than reading as a scoreboard.
        let reason = format!(
            "the same failure repeated {} times in a row; paused on that signal so you can look",
            self.consecutive_failures
        );
        let _ = self.pause(PauseSource::Watchdog, &reason).await;
        true
    }

    /// Record a run of identical tool calls. This never pauses and never
    /// touches the session's state: a repeated call is evidence for the
    /// operator to read, and repetition on its own does not distinguish a
    /// stuck agent from an agent doing repetitive work. Only repeated
    /// failure, counted separately, is allowed to fence a session.
    fn note_repetition(&mut self, call: &crate::adapter::types::ToolCall) {
        // Waiting on the operator or a pipeline is done by calling the same
        // status tool again, as its description says. That is not a loop,
        // and it is something happening between the calls either side of it.
        if own_tool_name(&call.title)
            .is_some_and(|tool| crate::mcp::wait::is_poll(tool, call.raw_input.as_ref()))
        {
            self.last_tool_call = None;
            self.repeated_tool_calls = 0;
            return;
        }
        let signature = json!({
            "title": call.title, "kind": call.kind, "raw_input": call.raw_input,
        })
        .to_string();
        if self.last_tool_call.as_deref() != Some(signature.as_str()) {
            self.last_tool_call = Some(signature);
            self.repeated_tool_calls = 1;
            return;
        }
        self.repeated_tool_calls = self.repeated_tool_calls.saturating_add(1);
        let count = self.repeated_tool_calls;
        // Said once when the run reaches the threshold, then once per further
        // run of the same length: a loop of fifty calls is one situation, not
        // forty-eight of them.
        if count < REPETITION_RUN || !count.is_multiple_of(REPETITION_RUN) {
            return;
        }
        self.record(
            ek::REPETITION,
            None,
            json!({
                "what": "tool_call",
                "count": count,
                "title": call.title,
                "kind": call.kind,
                "paused": false,
            }),
        );
    }

    async fn on_harness_event(&mut self, ev: HarnessEvent) -> bool {
        *self.last_activity.lock().unwrap() = tokio::time::Instant::now();
        if self.is_fenced() {
            // A session that has ended is not merely quiet: work still
            // arriving for it is a late completion, and the log says so once
            // rather than absorbing it silently.
            let terminal = self.is_terminal();
            match ev {
                HarnessEvent::Permission { reply, .. } => {
                    if terminal {
                        self.refused("harness_permission", json!({}));
                    }
                    let _ = reply.send(PermissionReply::Cancelled);
                }
                HarnessEvent::Exited { code, .. } => {
                    self.record(ek::ERROR, None, json!({ "harness_exit_code": code }));
                    return true;
                }
                _ => {
                    if terminal {
                        self.refused("harness_event", json!({}));
                    }
                }
            }
            return false;
        }
        match ev {
            HarnessEvent::MessageChunk { message_id, text } => {
                self.bus.publish(Frame::Chunk {
                    session_id: self.session_id.clone(),
                    message_id: message_id.clone(),
                    kind: ek::MESSAGE,
                    text: text.clone(),
                });
                if let Some((kind, id, whole)) = self.chunks.push(ek::MESSAGE, message_id, &text) {
                    self.record(kind, id, json!({ "text": whole }));
                }
            }
            HarnessEvent::ThoughtChunk { message_id, text } => {
                self.bus.publish(Frame::Chunk {
                    session_id: self.session_id.clone(),
                    message_id: message_id.clone(),
                    kind: ek::THOUGHT,
                    text: text.clone(),
                });
                if let Some((kind, id, whole)) = self.chunks.push(ek::THOUGHT, message_id, &text) {
                    self.record(kind, id, json!({ "text": whole }));
                }
            }
            HarnessEvent::ToolCall(t) => {
                self.flush_chunks();
                self.last_call = Some(LastCall {
                    id: t.tool_call_id.clone(),
                    title: t.title.clone(),
                    status: t.status.clone(),
                });
                self.record(
                    ek::TOOL_CALL,
                    Some(t.tool_call_id.clone()),
                    json!({
                        "title": t.title, "kind": t.kind, "status": t.status,
                        "raw_input": t.raw_input, "locations": t.locations,
                        "parent": t.parent_tool_call_id,
                    }),
                );
                self.note_repetition(&t);
            }
            HarnessEvent::ToolCallUpdate(t) => {
                if let Some(call) = self
                    .last_call
                    .as_mut()
                    .filter(|call| call.id == t.tool_call_id)
                {
                    if t.status.is_some() {
                        call.status = t.status.clone();
                    }
                }
                // Updates are cumulative; only the terminal one is worth keeping.
                self.bus.publish(Frame::ToolUpdate {
                    session_id: self.session_id.clone(),
                    tool_call_id: t.tool_call_id.clone(),
                    status: t.status.clone(),
                    output: (!t.is_terminal())
                        .then(|| output_tail(t.raw_output.as_ref()))
                        .flatten(),
                });
                if t.is_terminal() {
                    let (output, truncated) = truncate(t.raw_output.as_ref());
                    self.record(
                        ek::TOOL_RESULT,
                        Some(t.tool_call_id.clone()),
                        json!({ "status": t.status, "output": output, "truncated": truncated }),
                    );
                }
            }
            HarnessEvent::Plan(p) => {
                self.flush_chunks();
                self.record(ek::PLAN, None, p);
            }
            HarnessEvent::Usage {
                size,
                used,
                cost_usd,
            } => {
                let _ = self.store.update_session(
                    &self.session_id,
                    SessionPatch {
                        cost_usd,
                        context_used: used.map(|u| u as i64),
                        context_size: size.map(|s| s as i64),
                        ..Default::default()
                    },
                );
                self.record(
                    ek::USAGE,
                    None,
                    json!({ "size": size, "used": used, "cost_usd": cost_usd }),
                );
                self.publish_session();
            }
            HarnessEvent::RequestUsage(request) => {
                crate::metrics::record_harness_request(&self.store, &self.session_id, &request);
            }
            HarnessEvent::Permission { request, reply } => {
                self.flush_chunks();
                self.on_permission(request, reply).await;
            }
            HarnessEvent::Other(v) => {
                if let Some(retry) = retry_notice(&v) {
                    // A harness that states its own bound is recovering and
                    // will end the turn in error if it gives up, which the
                    // turn's end counts. Pausing on its early attempts cut
                    // turns short on a one-second network blip. A harness
                    // that states no bound may retry for ever, so its
                    // notices still count.
                    if retry.max_retries.is_none() {
                        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                    }
                    let attempt = retry.attempt.unwrap_or_else(|| {
                        self.store
                            .count_events_this_turn(&self.session_id, ek::PROVIDER_ERROR)
                            .unwrap_or(0)
                            + 1
                    });
                    let mut payload = json!({
                        "provider": retry.provider,
                        "status": retry.status,
                        "message": retry.message,
                        "attempt": attempt,
                        "max_retries": retry.max_retries,
                        "source": "harness",
                    });
                    // A retry that names no cause is kept as the harness sent
                    // it, so it can be explained afterwards.
                    if retry.unexplained() {
                        payload["frame"] = json!(raw_frame(&v));
                    }
                    self.record(ek::PROVIDER_ERROR, None, payload);
                    let _ = self.watchdog_pause_if_needed().await;
                } else if v["sessionUpdate"] == "context_compacting" {
                    // Recorded already when the operator asked for it.
                    if !self.compacting {
                        self.compacting = true;
                        self.record(
                            ek::CONTEXT_COMPACTING,
                            None,
                            json!({ "trigger": v["trigger"] }),
                        );
                    }
                    if !self.compaction_saved {
                        self.compaction_saved = true;
                        self.save_context_meanwhile(v["trigger"].as_str().map(str::to_string));
                    }
                } else if v["sessionUpdate"] == "subagent" {
                    self.on_subagent(&v);
                } else if v["sessionUpdate"] == "subagent_message" {
                    self.flush_chunks();
                    self.record(
                        ek::SUBAGENT_MESSAGE,
                        None,
                        json!({
                            "from": v["from"],
                            "from_id": v["fromId"],
                            "to": v["to"],
                            "to_id": v["toId"],
                            "text": v["text"],
                        }),
                    );
                } else if v["sessionUpdate"] == "context_compacted" {
                    // A compaction that said nothing as it began is saved
                    // as it ends: its harness's record still holds what it
                    // replaced.
                    if !self.compaction_saved {
                        self.save_context_meanwhile(v["trigger"].as_str().map(str::to_string));
                    }
                    self.compaction_saved = false;
                    self.compacting = false;
                    self.record(
                        ek::CONTEXT_COMPACTED,
                        None,
                        json!({
                            "trigger": v["trigger"],
                            "tokens_before": v["tokensBefore"],
                            "tokens_after": v["tokensAfter"],
                            "pruned_results": v["prunedResults"],
                            "summarised_messages": v["summarisedMessages"],
                            "first_kept_call": v["firstKeptCall"],
                            "summary": v["summary"],
                            "context_window": v["contextWindow"],
                        }),
                    );
                }
            }
            HarnessEvent::Decided(request) => {
                self.flush_chunks();
                self.on_decided(request);
            }
            HarnessEvent::Models(_) => {}
            HarnessEvent::Exited { code, .. } => {
                self.record(ek::ERROR, None, json!({ "harness_exit_code": code }));
                return true;
            }
        }
        false
    }

    /// A harness's word on one of its sub-agents, recorded as the node
    /// says it: whenever its status changes, and otherwise at most every
    /// [`SUBAGENT_EVERY`].
    fn on_subagent(&mut self, v: &serde_json::Value) {
        let Some(id) = v["subagentId"].as_str() else {
            return;
        };
        let status = v["status"].as_str().unwrap_or("working");
        let now = Instant::now();
        if let Some((last, at)) = self.subagents.get(id) {
            if last == status && now.duration_since(*at) < SUBAGENT_EVERY {
                return;
            }
        }
        self.subagents
            .insert(id.to_string(), (status.to_string(), now));
        let u = &v["usage"];
        self.record(
            ek::SUBAGENT,
            None,
            json!({
                "id": id,
                "name": v["name"],
                "agent_type": v["agentType"],
                "model": v["model"],
                "parent_tool_call_id": v["parentToolCallId"],
                "status": status,
                "last_activity": v["lastActivity"],
                "usage": {
                    "input_tokens": u["inputTokens"],
                    "output_tokens": u["outputTokens"],
                    "cached_read_tokens": u["cachedReadTokens"],
                    "requests": u["requests"],
                    "cost_usd": u["costUsd"],
                },
            }),
        );
    }

    fn flush_chunks(&mut self) {
        let mut pending = Vec::new();
        self.chunks
            .flush_all(|kind, id, text| pending.push((kind, id, text)));
        for (kind, id, text) in pending {
            self.record(kind, id, json!({ "text": text }));
        }
    }

    /// What the node answers for a harness's request without the operator:
    /// its policy, then the operator's required checks and the grants made
    /// earlier in this session, which only ever turn an ask into an allow.
    fn decide(
        &self,
        request: &PermissionRequest,
    ) -> (crate::policy::Decision, Option<crate::policy::SessionGrant>) {
        let subject = crate::policy::Request {
            channel: &self.channel,
            action: &request.action,
            kind: request.kind.as_deref(),
            resource: request.resource.as_deref(),
            command: request.command.as_deref(),
            arguments: None,
            doc_kinds: None,
            server_read_hint: false,
        };
        let mut decision = self.policy.read().decide(&subject);
        let grant = crate::policy::session_grant(&subject);
        if decision.verdict == crate::policy::Verdict::Ask {
            let check = request.kind.as_deref() == Some("execute")
                && request
                    .command
                    .as_deref()
                    .is_some_and(|c| self.checks.iter().any(|k| k == c.trim()));
            if check {
                decision = crate::policy::Decision {
                    verdict: crate::policy::Verdict::Allow,
                    rule_id: Some("operator-checks".into()),
                    reason: Some(
                        "One of the operator's required checks, exactly as configured.".into(),
                    ),
                };
            } else if grant.as_ref().is_some_and(|g| self.grants.contains(&g.key)) {
                decision = crate::policy::Decision {
                    verdict: crate::policy::Verdict::Allow,
                    rule_id: Some("session-grant".into()),
                    reason: Some("The operator allowed this for the rest of the session.".into()),
                };
            }
        }
        (decision, grant)
    }

    /// A tool call the harness ran on its own permission rules, never asking
    /// the node: Claude Code lets reads and searches through without a
    /// `can_use_tool`, where tracon-agent asks for every one. The ledger records
    /// the decision the node's policy makes for it all the same, so what a
    /// session's log says was allowed does not depend on which harness ran.
    /// The call has already run; when the policy would not have allowed it,
    /// the record says so rather than pretending it did.
    fn on_decided(&mut self, request: PermissionRequest) {
        let (verdict, rule, reason) = if node_tool(&request.action) {
            (
                crate::policy::Verdict::Allow,
                Some("node-tool".to_string()),
                Some(
                    "The node's own tool; it is decided when the call reaches the node."
                        .to_string(),
                ),
            )
        } else {
            let (decision, _) = self.decide(&request);
            (decision.verdict, decision.rule_id, decision.reason)
        };
        let policy = match verdict {
            crate::policy::Verdict::Allow => "allow",
            crate::policy::Verdict::Deny => "deny",
            crate::policy::Verdict::Ask => "ask",
        };
        let (rule, reason) = match verdict {
            crate::policy::Verdict::Allow => (rule, reason),
            _ => {
                tracing::warn!(
                    session = %self.session_id,
                    action = %request.action,
                    policy,
                    "the harness ran a tool call the node's policy would not have allowed"
                );
                (
                    Some("harness".to_string()),
                    Some(format!(
                        "The harness ran this by its own rules without asking; the node's policy would have {}.",
                        if policy == "deny" { "denied it" } else { "asked" }
                    )),
                )
            }
        };
        self.record(
            ek::POLICY_ALLOWED,
            None,
            json!({
                "title": request.title,
                "action": request.action,
                "kind": request.kind,
                "resource": request.resource,
                "command": request.command,
                "rule": rule,
                "reason": reason,
                "tool_call_id": request.tool_call_id,
                "decided_by": "harness",
                "policy": policy,
            }),
        );
    }

    async fn on_permission(
        &mut self,
        mut request: PermissionRequest,
        reply: oneshot::Sender<PermissionReply>,
    ) {
        // Policy sees the adapter's canonical subject, never the display
        // title. An unknown action has no semantic kind and falls through to
        // Ask unless an explicit denial catches its target.
        if self.is_fenced() {
            let _ = reply.send(PermissionReply::Cancelled);
            return;
        }
        // The node's own MCP tools are gated where they run: the MCP server
        // decides each call against the same policy and queues what it must
        // ask (`mcp::Tools::call`). A harness asking first would put every
        // read of a document or the work item in front of the operator twice,
        // and the plan document the phase exists to write behind a prompt the
        // server deliberately does not raise.
        if node_tool(&request.action) {
            let _ = reply.send(PermissionReply::Selected(
                crate::adapter::types::OPTION_ALLOW_ONCE.into(),
            ));
            self.record(
                ek::POLICY_ALLOWED,
                None,
                json!({
                    "title": request.title,
                    "action": request.action,
                    "kind": request.kind,
                    "resource": request.resource,
                    "command": request.command,
                    "rule": "node-tool",
                    "reason": "The node's own tool; it is decided when the call reaches the node.",
                    "tool_call_id": request.tool_call_id,
                    "parent": request.parent_tool_call_id,
                }),
            );
            return;
        }
        let (decision, grant) = self.decide(&request);
        match decision.verdict {
            crate::policy::Verdict::Allow | crate::policy::Verdict::Deny => {
                let allow = decision.verdict == crate::policy::Verdict::Allow;
                let _ = reply.send(if allow {
                    PermissionReply::Selected(crate::adapter::types::OPTION_ALLOW_ONCE.into())
                } else {
                    PermissionReply::Refused {
                        rule: decision.rule_id.clone(),
                        reason: decision.reason.clone(),
                    }
                });
                self.record(
                    if allow {
                        ek::POLICY_ALLOWED
                    } else {
                        ek::POLICY_DENIED
                    },
                    None,
                    json!({
                        "title": request.title,
                        "action": request.action,
                        "kind": request.kind,
                        "resource": request.resource,
                        "command": request.command,
                        "rule": decision.rule_id,
                        "reason": decision.reason,
                        "tool_call_id": request.tool_call_id,
                        "parent": request.parent_tool_call_id,
                    }),
                );
                return;
            }
            crate::policy::Verdict::Ask => {}
        }

        if let Some(grant) = &grant {
            request
                .options
                .push(crate::adapter::types::PermissionOption {
                    option_id: crate::adapter::types::OPTION_ALLOW_SESSION.into(),
                    name: grant.label.clone(),
                    kind: crate::adapter::types::OPTION_ALLOW_SESSION.into(),
                });
        }
        let row = permission_row(
            &self.session_id,
            &self.node_id,
            self.mono_ms(),
            self.permission_timeout,
            &request,
        );
        let id = row.id.clone();
        if let Err(e) = self.store.insert_permission(&row) {
            tracing::error!(error = %e, "failed to record permission request");
            let _ = reply.send(PermissionReply::Refused {
                rule: None,
                reason: Some("the node could not record the request to ask the operator".into()),
            });
            return;
        }
        self.open.lock().await.insert(id.clone(), reply);
        if let Some(grant) = grant {
            self.offered.insert(id.clone(), grant);
        }
        self.record(
            ek::PERMISSION_REQUEST,
            Some(id.clone()),
            json!({
                "permission_id": id, "title": request.title, "action": request.action,
                "kind": request.kind, "resource": request.resource, "command": request.command,
                "raw_input": request.raw_input, "options": request.options,
                "expires_ms": row.expires_ms, "tool_call_id": request.tool_call_id,
                "parent": request.parent_tool_call_id,
            }),
        );
        self.set_state(SessionState::WaitingOnYou, None);
    }

    async fn on_answer(
        &mut self,
        permission_id: &str,
        option_id: &str,
        arguments: Option<serde_json::Value>,
    ) -> Result<(), String> {
        if self.is_fenced() {
            return Err("session is paused".into());
        }
        // A session grant answers this request as an ordinary allow; the
        // harness never learns a wider answer than once. What widens is the
        // node's own memory of what the operator said.
        let grant = if option_id == crate::adapter::types::OPTION_ALLOW_SESSION {
            if arguments.is_some() {
                return Err("a session grant allows the call as asked, not edited".into());
            }
            Some(
                self.offered
                    .get(permission_id)
                    .cloned()
                    .ok_or("this request offered no session grant")?,
            )
        } else {
            None
        };
        let reply_option = if grant.is_some() {
            crate::adapter::types::OPTION_ALLOW_ONCE
        } else {
            option_id
        };
        on_answer_row(
            &self.store,
            &mut *self.open.lock().await,
            permission_id,
            reply_option,
            arguments.clone(),
            self.mono_ms(),
        )?;
        self.offered.remove(permission_id);
        if let Some(grant) = &grant {
            self.grants.insert(grant.key.clone());
        }
        self.record(
            ek::PERMISSION_ANSWER,
            Some(permission_id.to_string()),
            json!({
                "permission_id": permission_id, "option_id": option_id, "arguments": arguments,
                "grant": grant.map(|g| g.key),
            }),
        );
        self.back_to_running().await;
        Ok(())
    }

    /// Deny-by-default: an unanswered request is rejected once, and the log
    /// says so at the point the harness asked.
    /// Deny what nobody answered in time. Time is this supervisor's monotonic
    /// clock, which does not run while the host sleeps: a card's deadline
    /// counts only time the node was awake, so a host that wakes from a long
    /// suspend does not wake to every waiting card already denied.
    async fn expire_permissions(&mut self) {
        let now = self.mono_ms();
        let timeout = self.permission_timeout.as_millis() as i64;
        let due: Vec<String> = match self.store.open_permissions() {
            Ok(rows) => rows
                .into_iter()
                .filter(|r| {
                    r.session_id.as_deref() == Some(self.session_id.as_str())
                        && now - r.created_mono_ms >= timeout
                })
                .map(|r| r.id)
                .collect(),
            Err(_) => return,
        };
        if due.is_empty() {
            // Nothing expired this tick; do not republish the queue on every
            // idle heartbeat.
            return;
        }
        for id in due {
            // Unanswered, not declined: the harness says so.
            if let Some(sender) = self.open.lock().await.remove(&id) {
                let _ = sender.send(PermissionReply::Cancelled);
            }
            self.offered.remove(&id);
            let _ = self
                .store
                .resolve_permission(&id, "expired", None, self.mono_ms());
            self.record(
                ek::PERMISSION_EXPIRED,
                Some(id.clone()),
                json!({ "permission_id": id, "reason": "denied: unanswered" }),
            );
        }
        self.back_to_running().await;
    }

    async fn back_to_running(&mut self) {
        let still_open = self
            .store
            .open_permissions()
            .map(|r| {
                r.iter()
                    .any(|p| p.session_id.as_deref() == Some(self.session_id.as_str()))
            })
            .unwrap_or(false);
        if !still_open {
            if let Ok(Some(s)) = self.store.get_session(&self.session_id) {
                if s.state == SessionState::WaitingOnYou.as_str() {
                    self.set_state(SessionState::Running, None);
                    return;
                }
            }
        }
        self.publish_queue();
    }

    /// An operator's prompt. A session that can take one now is sent it; one
    /// whose turn is still running, or whose checks are, holds it for the
    /// agent instead of refusing it. Once anything is held, a later prompt
    /// queues behind it, so what the operator said arrives in the order they
    /// said it.
    async fn on_operator_prompt(&mut self, text: String) -> Result<Prompted, String> {
        self.turn_relaunches = 0;
        let s = self
            .store
            .get_session(&self.session_id)
            .map_err(|e| e.to_string())?
            .ok_or("session is gone")?;
        let state = SessionState::from_stored(&s.state);
        let queueable = matches!(
            state,
            SessionState::Running
                | SessionState::WaitingOnYou
                | SessionState::WaitingOnCheck
                | SessionState::QueuedForCheck
        );
        // A harness that died is relaunched or the session ended first; what
        // the operator said waits for the relaunched one.
        let checking = matches!(
            state,
            SessionState::WaitingOnCheck | SessionState::QueuedForCheck
        );
        let busy = s.turn_active != 0 || checking || self.exit_due.is_some();
        let behind = self
            .store
            .queued_prompt_count(&self.session_id)
            .map_err(|e| e.to_string())?
            > 0;
        if !queueable || !(busy || behind) {
            return self.on_prompt(text).await.map(|()| Prompted::Sent);
        }
        if s.budget_tokens > 0 && s.tokens_used >= s.budget_tokens {
            return Err("session is over budget".into());
        }
        let queued = self
            .store
            .queue_prompt(&self.session_id, &text)
            .map_err(|e| e.to_string())?;
        // Sent, as far as the operator's box is concerned: the node holds it
        // now, and a draft save still in flight must not bring it back.
        let _ = self.store.set_draft(&self.session_id, None);
        // Held for later, it is still not the operator's when it is not.
        let mut payload = json!({ "message_id": queued.id, "text": text });
        if let Some(origin) = self.next_prompt_origin {
            payload["origin"] = json!(origin);
        }
        self.record(ek::PROMPT_QUEUED, Some(queued.id.clone()), payload);
        if !busy {
            // Idle with older messages still held: send them all now. If the
            // session cannot take a prompt yet they stay held, and the next
            // look between turns tries again.
            if let Err(error) = self.deliver_queued().await {
                self.queued_delivery_failed(error);
            }
        }
        Ok(Prompted::Queued {
            message_id: queued.id,
        })
    }

    /// Send what the operator queued during a turn as the next prompt.
    /// `Ok(true)` when a turn started with it. Claimed before the dispatch,
    /// so a node tool call from the turn it starts cannot deliver it again,
    /// and put back if the dispatch is refused.
    async fn deliver_queued(&mut self) -> Result<bool, String> {
        let held = self
            .store
            .claim_queued_prompts(&self.session_id, "prompt")
            .map_err(|e| e.to_string())?;
        if held.is_empty() {
            return Ok(false);
        }
        let ids: Vec<String> = held.iter().map(|q| q.id.clone()).collect();
        let text = held
            .iter()
            .map(|q| q.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        match self.dispatch_prompt(text, ids.clone()).await {
            Ok(()) => Ok(true),
            Err(error) => {
                let _ = self.store.release_queued_prompts(&ids);
                Err(error)
            }
        }
    }

    /// Say once why queued messages could not be sent; they stay held.
    fn queued_delivery_failed(&mut self, error: String) {
        if self.delivery_error.as_deref() == Some(error.as_str()) {
            return;
        }
        self.record(
            ek::ERROR,
            None,
            json!({
                "error": format!("could not send the operator's queued message: {error}"),
                "source": "queued_prompt",
            }),
        );
        self.delivery_error = Some(error);
    }

    async fn on_prompt(&mut self, text: String) -> Result<(), String> {
        self.dispatch_prompt(text, Vec::new()).await
    }

    /// Start a turn with `text`. `queued` names the queued messages it
    /// carries, when it is their delivery.
    async fn dispatch_prompt(&mut self, text: String, queued: Vec<String>) -> Result<(), String> {
        self.dispatch(Work::Prompt(text), queued).await
    }

    /// Start a turn doing `work`, under the same guards, budget and usage
    /// ledger whatever it is.
    async fn dispatch(&mut self, work: Work, queued: Vec<String>) -> Result<(), String> {
        // Whose words these are holds for this prompt only, sent or not: a
        // refused kickoff must not label the operator's next prompt. A
        // compaction is nobody's words and leaves it for the prompt it is.
        let origin = match work {
            Work::Prompt(_) => self.next_prompt_origin.take(),
            Work::Compact => None,
        };
        if self.exit_due.is_some() {
            return Err(
                "its harness process died; it is being started again or the session \
                        ended"
                    .into(),
            );
        }
        // Brought back before anything is sent (the loop and the waits do
        // so); a turn on a frozen harness would only time out.
        if self.put_away.is_some() {
            return Err("its sandbox is put away".into());
        }
        let s = self
            .store
            .get_session(&self.session_id)
            .map_err(|e| e.to_string())?
            .ok_or("session is gone")?;
        if s.turn_active != 0 {
            return Err("a turn is already running".into());
        }
        if s.budget_tokens > 0 && s.tokens_used >= s.budget_tokens {
            return Err("session is over budget".into());
        }
        // A session held between turns on what it asked the operator takes a
        // prompt like an idle one: the decision it brings, or the operator's
        // own word. One waiting on a permission mid-turn does not.
        let held = s.state == SessionState::WaitingOnYou.as_str()
            && self.active_turn.is_none()
            && self.open.lock().await.is_empty();
        if s.state != SessionState::Running.as_str() && !held {
            return Err(format!("session is {}", s.state));
        }
        if held {
            self.set_state(SessionState::Running, None);
        }
        // What was recorded without a turn opens the prompt that starts one.
        let work = match work {
            Work::Prompt(text) if !self.notices.is_empty() => Work::Prompt(format!(
                "{}\n{text}",
                crate::session::waits::noticed(&std::mem::take(&mut self.notices))
            )),
            work => work,
        };
        self.next_turn = self.next_turn.wrapping_add(1);
        let turn_id = self.next_turn;
        self.active_turn = Some(turn_id);
        self.last_call = None;
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                turn_active: Some(true),
                ..Default::default()
            },
        );
        // Sent is sent: the operator's box is empty from here, and a draft
        // save still in flight from the client must not resurrect it. Queued
        // messages left the box when they were queued; what is in it now is
        // something newer. A compaction leaves the box alone.
        if queued.is_empty() && matches!(work, Work::Prompt(_)) {
            let _ = self.store.set_draft(&self.session_id, None);
        }
        // Open the turn's usage ledger before anything can spend against it.
        // The gateway attributes every model call to the session's current
        // turn, so the row has to exist first or the first call of the turn
        // would land on the previous one.
        let _ = self.store.begin_turn(&self.session_id);
        self.turn_start_cost_usd = self
            .store
            .get_session(&self.session_id)
            .ok()
            .flatten()
            .and_then(|s| s.cost_usd);
        if let Work::Prompt(text) = &work {
            let mut payload = json!({ "text": text });
            if !queued.is_empty() {
                payload["queued"] = json!(queued);
            }
            if let Some(origin) = origin {
                payload["origin"] = json!(origin);
            }
            self.record(ek::USER_PROMPT, None, payload);
        }
        // Said now, not when it is done: the harness may take a minute over
        // it and say nothing until the end.
        self.compacting = matches!(work, Work::Compact);
        if self.compacting {
            self.record(ek::CONTEXT_COMPACTING, None, json!({ "trigger": "manual" }));
            // Before the harness is asked: what it compacts is saved first.
            self.save_context(
                crate::session::saved::BEFORE_COMPACTION,
                Some("manual".into()),
            )
            .await;
            self.compaction_saved = true;
        }
        self.publish_session();

        let handle = self.handle.clone();
        let done = self.self_tx.clone();
        let activity = self.last_activity.clone();
        *activity.lock().unwrap() = tokio::time::Instant::now();
        // Where its sandbox keeps files on its own disk, what the turn changes
        // comes back to the node while it runs and when it ends.
        let container = self.container.clone();
        crate::runner::sandbox_files::turn_began(&container);
        // The supervisor owns the result: a stalled harness cannot leave a
        // permanently active turn, and a late answer carries this turn id.
        tokio::spawn(async move {
            let compact = matches!(work, Work::Compact);
            let turn = async {
                match work {
                    Work::Prompt(text) => handle.prompt(text).await,
                    Work::Compact => handle.compact().await,
                }
            };
            // The harness died under the turn, as the turn itself or the
            // event barrier after it said.
            let mut died = false;
            let (kind, mut payload, tokens) =
                match until_silent(turn, &activity, TURN_IDLE, TURN_MAX).await {
                    // A harness that counted nothing is not said to have
                    // spent zero: the turn is settled from the gateway alone.
                    Ok(Ok(turn)) if turn.unreported => (
                        ek::TURN_END,
                        json!({ "stop_reason": turn.stop_reason, "usage_unreported": true }),
                        0,
                    ),
                    Ok(Ok(turn)) => (
                        ek::TURN_END,
                        json!({
                            "stop_reason": turn.stop_reason,
                            "usage": {
                                "input_tokens": turn.usage.input_tokens,
                                "output_tokens": turn.usage.output_tokens,
                                "total_tokens": turn.usage.total_tokens,
                                "cached_read_tokens": turn.usage.cached_read_tokens,
                                "cache_write_tokens": turn.usage.cache_write_tokens,
                            }
                        }),
                        turn.usage.charged() as i64,
                    ),
                    Ok(Err(e)) => {
                        died = matches!(e, AdapterError::HarnessDied(_));
                        (ek::ERROR, json!({ "error": e.to_string() }), 0)
                    }
                    Err(_) => {
                        let cancel_confirmed = matches!(
                            tokio::time::timeout(CANCEL_TIMEOUT, handle.cancel()).await,
                            Ok(Ok(()))
                        );
                        (
                            ek::ERROR,
                            json!({
                                "error": "harness turn timed out",
                                "turn_timeout": true,
                                "cancel_confirmed": cancel_confirmed,
                            }),
                            0,
                        )
                    }
                };
            if compact {
                payload["compact"] = json!(true);
            }
            match tokio::time::timeout(CANCEL_TIMEOUT, handle.quiesce_events()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    died |= matches!(error, AdapterError::HarnessDied(_));
                    payload["event_barrier_error"] = json!(error.to_string());
                }
                Err(_) => payload["event_barrier_error"] = json!("event barrier timed out"),
            }
            if died {
                payload["harness_died"] = json!(true);
            }
            crate::runner::sandbox_files::turn_ended(&container).await;
            let _ = done
                .send(Command::TurnDone {
                    turn_id,
                    kind,
                    payload,
                    tokens,
                })
                .await;
        });
        Ok(())
    }

    /// Record the end of a turn: flush whatever text was still streaming, log
    /// the outcome, reconcile the two usage sources, and charge the session.
    async fn on_turn_done(
        &mut self,
        kind: &'static str,
        mut payload: serde_json::Value,
        tokens: i64,
    ) {
        self.flush_chunks();
        let session = self.store.get_session(&self.session_id).ok().flatten();
        let previous = session.as_ref().map(|s| s.tokens_used).unwrap_or(0);
        // A turn that errored reports nothing rather than zero: there is a
        // difference between a harness that said "no tokens" and one that
        // never got to say anything, and only the first can agree with the
        // gateway.
        let harness_tokens = (kind != ek::ERROR).then_some(tokens);
        let cost = self.turn_cost(session.as_ref());
        let usage = if kind == ek::TURN_END && payload["usage_unreported"] == true {
            let usage = crate::metrics::settle_unreported_turn(&self.store, &self.session_id, cost);
            // The turn's line shows what it spent, which only the gateway saw.
            payload["charged_tokens"] = json!(usage.charged);
            usage
        } else {
            crate::metrics::settle_turn(&self.store, &self.session_id, harness_tokens, cost)
        };
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                turn_active: Some(false),
                tokens_used: Some(previous + usage.charged),
                ..Default::default()
            },
        );
        if kind == ek::ERROR {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        } else {
            self.consecutive_failures = 0;
        }
        // A run of identical calls is only meaningful inside the turn that
        // made it; the next turn starts from a different prompt.
        self.last_tool_call = None;
        self.repeated_tool_calls = 0;
        self.compacting = false;
        self.compaction_saved = false;
        self.record(kind, None, payload);
        // After the turn it is about, not before: a note on what a turn spent
        // reads as nonsense above the line saying the turn ended.
        if let Some(usage_kind) = usage.event_kind() {
            self.record(usage_kind, None, usage.detail());
        }
        self.publish_session();
    }
    /// Budget is checked at turn end, when the turn's spend is settled, so a
    /// single long turn can overshoot (the gateway refuses its model calls
    /// once the open turn's count reaches the budget). Enforced by holding the
    /// session, not ending it: the harness and its context stay, and raising
    /// the budget lets the same session carry on.
    async fn budget_pause_if_needed(&mut self) -> bool {
        let Ok(Some(s)) = self.store.get_session(&self.session_id) else {
            return false;
        };
        let state = SessionState::from_stored(&s.state);
        if s.budget_tokens <= 0
            || s.tokens_used < s.budget_tokens
            || state == SessionState::Paused
            || state.is_terminal()
        {
            return false;
        }
        let reason = format!(
            "reached its token budget: {} of {} tokens; raise the budget to carry on",
            s.tokens_used, s.budget_tokens
        );
        let _ = self.pause(PauseSource::Budget, &reason).await;
        true
    }
    async fn remove_container(&self) {
        // The session's services first: they live in its network namespace,
        // and nothing would remove them once the session's row is closed.
        if tokio::time::timeout(
            CANCEL_TIMEOUT,
            crate::sidecars::stop_all(self.runner.as_ref(), &self.store, &self.session_id),
        )
        .await
        .is_err()
        {
            tracing::warn!(container = %self.container, "timed out removing a session's services");
        }
        match tokio::time::timeout(CANCEL_TIMEOUT, self.runner.kill(&self.container)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::warn!(container = %self.container, error = %e, "could not remove harness container")
            }
            Err(_) => {
                tracing::warn!(container = %self.container, "timed out removing harness container")
            }
        }
    }

    /// The harness's cost for the turn now ending: what it reports is
    /// cumulative, so the turn's share is the difference.
    fn turn_cost(&mut self, session: Option<&crate::store::SessionRow>) -> Option<f64> {
        let cost = match (session.and_then(|s| s.cost_usd), self.turn_start_cost_usd) {
            (Some(now), Some(before)) => Some((now - before).max(0.0)),
            (Some(now), None) => Some(now),
            _ => None,
        };
        self.turn_start_cost_usd = None;
        cost
    }

    /// Charge a turn the session is ending under. Its completion will never
    /// be accepted (the turn is fenced before it is cancelled), so this is the
    /// only place its spend can land: from the gateway, which saw every call.
    fn settle_interrupted_turn(&mut self, in_flight: bool) {
        if !in_flight {
            return;
        }
        let Some(session) = self.store.get_session(&self.session_id).ok().flatten() else {
            return;
        };
        self.compacting = false;
        self.compaction_saved = false;
        let cost = self.turn_cost(Some(&session));
        let usage = crate::metrics::settle_interrupted_turn(&self.store, &self.session_id, cost);
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                turn_active: Some(false),
                tokens_used: Some(session.tokens_used + usage.charged),
                ..Default::default()
            },
        );
        self.record(
            ek::TURN_END,
            None,
            json!({ "stop_reason": "interrupted", "usage": usage.detail() }),
        );
    }

    async fn shutdown(&mut self, reason: EndReason) {
        // Back first, so what runs in it gets its stop signal and its trees
        // come back; a sandbox that will not come back is removed regardless.
        if self.put_away.is_some() {
            let _ = self.unpause().await;
        }
        let state = match reason {
            EndReason::Budget => SessionState::KilledBudget,
            EndReason::Error => SessionState::Failed,
            _ => SessionState::Closed,
        };
        // Fence first. A turn or model request that wakes after this point
        // cannot move a terminal session back into active work. Whether one was
        // in flight is read before the fence clears it.
        let in_flight = self.active_turn.take().is_some();
        self.set_state(state, Some(reason));
        let _ = tokio::time::timeout(CANCEL_TIMEOUT, self.handle.cancel()).await;
        let _ = tokio::time::timeout(CANCEL_TIMEOUT, self.handle.close()).await;
        self.record_resume_point();
        // After close, so a model stream the cancel cut has been counted.
        self.settle_interrupted_turn(in_flight);
        self.remove_container().await;
        self.reject_open_permissions().await;
    }

    /// Not an end: the row stays non-terminal and says `suspended`, and what
    /// it held (the harness, its container, its egress grant, its token) goes
    /// with this supervisor. The workspace is the runtime's and stays.
    /// `detail` says why: how long a published session sat idle (`idle_ms`),
    /// or what a session the node stopped under was waiting on
    /// (`waiting_on`), which is what carries it on once that is decided.
    async fn suspend(&mut self, detail: serde_json::Value) {
        self.suspend_with(detail, Suspending::Release { saved: false })
            .await
    }

    /// [`Self::suspend`], releasing the sandbox (its context saved already
    /// when `saved`), or leaving it put away for the next node process.
    async fn suspend_with(&mut self, detail: serde_json::Value, how: Suspending) {
        let leave = matches!(how, Suspending::Leave);
        if !leave && self.put_away.is_some() {
            let _ = self.unpause().await;
        }
        let suspended = self.store.update_session_unless(
            &self.session_id,
            SessionState::TERMINAL,
            SessionPatch {
                state: Some(SessionState::Suspended.as_str().into()),
                turn_active: Some(false),
                held_on: detail.get("waiting_on").map(|w| w.to_string()),
                sandbox_paused_ms: (!leave).then_some(None),
                ..Default::default()
            },
        );
        if let Ok(true) = suspended {
            crate::telemetry::telemetry().session_ran(
                &self.series,
                "suspended",
                self.started.elapsed(),
            );
        }
        let mut state = json!({ "state": SessionState::Suspended.as_str(), "end_reason": null });
        if let Some(waiting_on) = detail.get("waiting_on") {
            state["waiting_on"] = waiting_on.clone();
        }
        if let Some(reason) = detail.get("reason") {
            state["reason"] = reason.clone();
        }
        self.record(ek::SESSION_SUSPENDED, None, detail);
        self.record(ek::STATE, None, state);
        self.publish_session();
        match how {
            Suspending::Release { saved } => {
                // What it had is kept for whatever carries it on: its
                // conversation, transcript and scratchpad, from the
                // sandbox's trees taken back now.
                if !saved {
                    self.save_context(crate::session::saved::BEFORE_SUSPEND, None)
                        .await;
                }
                let _ = tokio::time::timeout(CANCEL_TIMEOUT, self.handle.close()).await;
                self.record_resume_point();
                self.remove_container().await;
            }
            // Its harness is frozen with the rest: the next node process
            // starts another in the sandbox, on the conversation's record,
            // as it does for a sandbox left running.
            Suspending::Leave => self.record_resume_point(),
        }
        self.reject_open_permissions().await;
    }

    /// A waiting session's sandbox: put away where the runtime can and
    /// `paused` allows (`session::put_away`), released otherwise, saying why.
    /// `true` when it was released, and this supervisor is done.
    async fn set_aside(&mut self, detail: serde_json::Value, paused: Duration) -> bool {
        let keeps = self
            .away
            .as_ref()
            .and_then(|_| self.runner.keeps_put_away());
        let kept = match crate::session::put_away::choose(paused, keeps) {
            Waiting::Release(why) => {
                self.record_released(&why, None);
                self.suspend(detail).await;
                return true;
            }
            Waiting::PutAway(kept) => kept,
        };
        // Saved now, as a release would save it: one later, a node that
        // restarts while it is away, or one that crashes, then loses nothing
        // a release now would have kept. Its trees come back with it.
        self.save_context(crate::session::saved::BEFORE_SUSPEND, None)
            .await;
        let since = now_ms();
        if let Err(error) = self.runner.put_away(&self.container, since).await {
            self.record_released(&Released::PauseFailed(error.to_string()), None);
            self.suspend_with(detail, Suspending::Release { saved: true })
                .await;
            return true;
        }
        self.note_put_away(since, detail, kept);
        false
    }

    /// Its sandbox is put away since `since`: its slot freed, its egress
    /// held, the row and the log saying so. The harness, its services and
    /// its connection stay as they are.
    fn note_put_away(&mut self, since: i64, detail: serde_json::Value, kept: crate::driver::Kept) {
        if let Some(away) = &self.away {
            if let Some(grants) = &away.grants {
                grants.hold_session(&self.session_id, true);
            }
            let memory = match kept.frees() {
                crate::driver::Frees::Cpu => {
                    self.memory.as_ref().and_then(|(limit, _)| limit.bytes)
                }
                crate::driver::Frees::CpuAndMemory => None,
            };
            away.slots.put_away(&self.session_id, since, memory);
        }
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                sandbox_paused_ms: Some(Some(since)),
                ..Default::default()
            },
        );
        let mut payload = json!({
            "frees": kept.frees(),
            "reason": detail
                .get("reason")
                .cloned()
                .unwrap_or_else(|| json!("its work is published and it went idle")),
        });
        for key in ["idle_ms", "waiting_on"] {
            if let Some(value) = detail.get(key) {
                payload[key] = value.clone();
            }
        }
        self.record(ek::SANDBOX_PAUSED, None, payload);
        self.publish_session();
        self.put_away = Some(PutAwayNow {
            since_ms: since,
            detail,
        });
    }

    /// Bring a sandbox put away back, and let go of what held it away. What
    /// it was put away as, or why it could not be brought back.
    async fn unpause(&mut self) -> Result<PutAwayNow, (String, PutAwayNow)> {
        let away = self
            .put_away
            .take()
            .expect("unpause is asked only of a sandbox put away");
        let back = self.runner.bring_back(&self.container).await;
        if let Some(held) = &self.away {
            if let Some(grants) = &held.grants {
                grants.hold_session(&self.session_id, false);
            }
            held.slots.brought_back(&self.session_id);
        }
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                sandbox_paused_ms: Some(None),
                ..Default::default()
            },
        );
        match back {
            Ok(()) => Ok(away),
            Err(error) => {
                tracing::warn!(session = %self.session_id, %error, "could not bring a sandbox back");
                Err((error.to_string(), away))
            }
        }
    }

    /// Bring a sandbox put away back for `why`, saying so. Nothing to do for
    /// one that is not.
    async fn come_back(&mut self, why: &str) -> Result<(), (String, PutAwayNow)> {
        if self.put_away.is_none() {
            return Ok(());
        }
        let away = self.unpause().await?;
        self.record(
            ek::SANDBOX_BROUGHT_BACK,
            None,
            json!({ "why": why, "paused_ms": now_ms() - away.since_ms }),
        );
        self.publish_session();
        Ok(())
    }

    /// Release a sandbox put away, for `why`: back first, for an orderly
    /// stop and its last take-back, then as one that could not be put away.
    async fn release_put_away(&mut self, why: Released) {
        if self.put_away.is_none() {
            return;
        }
        let away = match self.unpause().await {
            Ok(away) | Err((_, away)) => away,
        };
        self.release_away(away, why).await;
    }

    /// Release the sandbox `away` was, saying why: its context was saved
    /// when it was put away, and nothing has run in it since.
    async fn release_away(&mut self, away: PutAwayNow, why: Released) {
        self.record_released(&why, Some(away.since_ms));
        self.suspend_with(away.detail, Suspending::Release { saved: true })
            .await;
    }

    /// The node is stopping with the sandbox put away: it stays so, and the
    /// session is suspended with what it waits on, its pause time kept, for
    /// the next node process to bring it back (`runner::reattach`).
    async fn leave_put_away(&mut self) {
        let Some(away) = self.put_away.take() else {
            return;
        };
        if let Some(held) = &self.away {
            held.slots.brought_back(&self.session_id);
        }
        let mut detail = away.detail;
        detail["reason"] = json!(
            "the node stopped while its sandbox was put away; it stays put away for the next node process"
        );
        detail["sandbox_paused_ms"] = json!(away.since_ms);
        self.suspend_with(detail, Suspending::Leave).await;
    }

    fn record_released(&self, why: &Released, since_ms: Option<i64>) {
        let mut payload = json!({ "reason": why.code(), "why": why.words() });
        if let Some(since) = since_ms {
            payload["paused_ms"] = json!(now_ms() - since);
        }
        self.record(ek::SANDBOX_RELEASED, None, payload);
    }

    /// Record where the harness's conversation stands, for a reopening to
    /// carry on from ([`ek::HARNESS_RESUME_POINT`]). Nothing for a harness
    /// with no resume point.
    fn record_resume_point(&self) {
        if let Some(resume) = self.handle.resume_point() {
            self.record(
                ek::HARNESS_RESUME_POINT,
                None,
                json!({
                    "harness_session_id": resume.harness_session_id,
                    "last_seq": resume.last_seq,
                }),
            );
        }
    }

    /// Whether a harness exit is one this supervisor starts the harness again
    /// for: a restorable harness, on a session that is still live.
    fn relaunchable(&self) -> bool {
        self.relaunch.is_some() && !self.is_fenced()
    }

    /// Start the harness again on the session it was running, after its
    /// process died. The turn it died in is settled as interrupted and carried
    /// on with one prompt from the node. `None` when it may not or could not
    /// be started, and the exit ends the session as before.
    async fn relaunch(
        &mut self,
        code: Option<i32>,
        cause: &ExitCause,
    ) -> Option<mpsc::Receiver<HarnessEvent>> {
        let how = cause.describe(code);
        let in_flight = self.active_turn.take().is_some();
        let interrupted = in_flight || std::mem::take(&mut self.died_in_turn);
        // Settled before anything else, so its spend is charged whatever the
        // relaunch comes to.
        self.settle_interrupted_turn(in_flight);
        if self.relaunches >= RELAUNCHES_PER_SESSION || self.turn_relaunches >= RELAUNCHES_PER_TURN
        {
            self.record(
                ek::HARNESS_RESTARTED,
                None,
                json!({
                    "outcome": "refused",
                    "exit_code": code,
                    "cause": how,
                    "reason": format!(
                        "the harness died again after {} restarts; the session ends",
                        self.relaunches
                    ),
                }),
            );
            return None;
        }
        let resume = self.handle.resume_point()?;
        self.record_resume_point();
        self.reject_open_permissions_because("denied: the harness restarted")
            .await;
        // The new process rebuilds its context from the harness's record:
        // what the dead one held is saved first, as before a compaction.
        self.save_context(crate::session::saved::BEFORE_RESTART, None)
            .await;
        // The dead process's container may still be on its way out; the new
        // one takes its name.
        self.remove_container().await;
        let relaunch = self.relaunch.as_ref()?;
        let mut spec = relaunch.spec.clone();
        spec.resume = Some(resume.clone());
        // A harness that died before it recorded anything has nothing to
        // carry on; a launch would fail its first turn saying so.
        let kept = tokio::time::timeout(
            RELAUNCH_TIMEOUT,
            relaunch.adapter.has_conversation(
                self.runner.as_ref(),
                &spec,
                &resume.harness_session_id,
            ),
        )
        .await;
        if let Ok(Ok(false)) = kept {
            return self.relaunch_failed(
                code,
                "the harness has no record of the conversation to carry on".into(),
            );
        }
        let container = spec.container_name.clone();
        let launched = crate::runner::send_clock::within_sends(
            &container,
            RELAUNCH_TIMEOUT,
            relaunch.adapter.launch(self.runner.as_ref(), spec),
        )
        .await
        .ok_or(());
        let (handle, events) = match launched {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return self.relaunch_failed(code, e.to_string()),
            Err(_) => return self.relaunch_failed(code, "the handshake timed out".into()),
        };
        self.handle = Arc::from(handle);
        self.relaunches += 1;
        self.turn_relaunches += 1;
        self.record(
            ek::HARNESS_RESTARTED,
            None,
            json!({
                "outcome": "restored",
                "exit_code": code,
                "cause": how,
                "attempt": self.relaunches,
                "harness_session_id": resume.harness_session_id,
                "resumed_after_seq": resume.last_seq,
                "interrupted_turn": interrupted,
            }),
        );
        if interrupted {
            self.next_prompt_origin = Some("node");
            let text = continue_after_death(&how, self.last_call.as_ref());
            if let Err(e) = self.dispatch_prompt(text, Vec::new()).await {
                self.next_prompt_origin = None;
                self.record(
                    ek::ERROR,
                    None,
                    json!({ "error": format!("could not carry the turn on after the restart: {e}") }),
                );
            }
        }
        Some(events)
    }

    /// The harness process is gone. A restorable harness on a live session
    /// is started again, unless the out-of-memory killer ended it (it would
    /// die the same way); otherwise the session ends saying how it died.
    /// `Some` with the new process's events when it was started again.
    async fn on_exit(
        &mut self,
        code: Option<i32>,
        mut cause: ExitCause,
    ) -> Option<mpsc::Receiver<HarnessEvent>> {
        self.exit_due = None;
        // Gone while it was put away (removed from outside): nothing of it
        // is away any more.
        if self.put_away.is_some() {
            let _ = self.unpause().await;
        }
        if cause.memory.is_none() {
            cause.memory = self.memory.clone();
        }
        if self.is_terminal() {
            // Ended from outside; its harness went with it.
            self.record(ek::ERROR, None, json!({ "harness_exit_code": code }));
            return None;
        }
        // Ended by the node over a refused handshake, which the turn that
        // elicited it already said: nothing died, and it is not started again.
        if cause.refused {
            self.record(ek::ERROR, None, json!({ "harness_exit_code": code }));
            self.finish_unexpected().await;
            return None;
        }
        let mid_turn = self.died_in_turn || self.active_turn.is_some();
        if self.relaunchable() {
            if cause.oom_killed {
                self.record(
                    ek::HARNESS_RESTARTED,
                    None,
                    json!({
                        "outcome": "refused",
                        "exit_code": code,
                        "cause": cause.describe(code),
                        "reason": "it ran out of memory and would die the same way again; \
                                   the session ends",
                    }),
                );
            } else if let Some(next) = self.relaunch(code, &cause).await {
                return Some(next);
            }
        }
        self.end_died(code, &cause, mid_turn).await;
        None
    }

    /// End the session on its harness's death: the error says how it died
    /// and, mid-turn, what it was doing; a turn still open is settled as
    /// interrupted. It can be carried on with `tracon session continue`.
    async fn end_died(&mut self, code: Option<i32>, cause: &ExitCause, mid_turn: bool) {
        self.flush_chunks();
        let mut error = format!(
            "the harness process died {}: {}",
            if mid_turn {
                "mid-turn"
            } else {
                "between turns"
            },
            cause.describe(code)
        );
        let mut detail = cause.detail(code);
        if mid_turn {
            if let Some(call) = &self.last_call {
                error.push_str(&format!(
                    "; its last tool call was `{}` ({})",
                    call.title,
                    call.standing()
                ));
                detail["last_tool_call"] = json!({ "title": call.title, "status": call.status });
            }
            error.push_str("; whatever it ran in the background is gone with it");
        }
        detail["error"] = json!(error);
        detail["source"] = json!("harness");
        self.record(ek::ERROR, None, detail);
        self.reject_open_permissions().await;
        let Ok(Some(s)) = self.store.get_session(&self.session_id) else {
            return;
        };
        self.died_in_turn = false;
        let in_flight = self.active_turn.take().is_some() || s.turn_active != 0;
        self.settle_interrupted_turn(in_flight);
        let Ok(Some(s)) = self.store.get_session(&self.session_id) else {
            return;
        };
        if s.budget_tokens > 0 && s.tokens_used >= s.budget_tokens {
            self.set_state(SessionState::KilledBudget, Some(EndReason::Budget));
            return;
        }
        let _ = self.store.update_session(
            &self.session_id,
            SessionPatch {
                last_error: Some(error),
                ..Default::default()
            },
        );
        self.set_state(SessionState::Closed, Some(EndReason::HarnessDied));
    }

    fn relaunch_failed(
        &mut self,
        code: Option<i32>,
        reason: String,
    ) -> Option<mpsc::Receiver<HarnessEvent>> {
        self.record(
            ek::HARNESS_RESTARTED,
            None,
            json!({ "outcome": "failed", "exit_code": code, "reason": reason }),
        );
        None
    }

    async fn finish_unexpected(&mut self) {
        let Ok(Some(s)) = self.store.get_session(&self.session_id) else {
            return;
        };
        if SessionState::from_stored(&s.state).is_terminal() {
            return;
        }
        self.reject_open_permissions().await;
        let in_flight = self.active_turn.take().is_some() || s.turn_active != 0;
        self.settle_interrupted_turn(in_flight);
        let Ok(Some(s)) = self.store.get_session(&self.session_id) else {
            return;
        };
        if s.budget_tokens > 0 && s.tokens_used >= s.budget_tokens {
            self.set_state(SessionState::KilledBudget, Some(EndReason::Budget));
        } else {
            self.set_state(SessionState::Closed, Some(EndReason::HarnessExit));
        }
    }

    async fn reject_open_permissions(&mut self) {
        self.reject_open_permissions_because("denied: session ended")
            .await;
    }

    async fn reject_open_permissions_because(&mut self, reason: &str) {
        let ids: Vec<String> = self.open.lock().await.keys().cloned().collect();
        for id in ids {
            if let Some(sender) = self.open.lock().await.remove(&id) {
                let _ = sender.send(PermissionReply::Cancelled);
            }
            let _ = self
                .store
                .resolve_permission(&id, "expired", None, self.mono_ms());
            self.record(
                ek::PERMISSION_EXPIRED,
                Some(id.clone()),
                json!({ "permission_id": id, "reason": reason }),
            );
        }
        self.publish_queue();
    }
}

impl SessionState {
    /// Parse a stored state string. Deliberately infallible: an unrecognised
    /// value means the row predates a rename, and treating it as ended is safer
    /// than refusing to read the session at all.
    pub fn from_stored(s: &str) -> Self {
        match s {
            "starting" => Self::Starting,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "waiting_on_you" => Self::WaitingOnYou,
            "waiting_on_check" => Self::WaitingOnCheck,
            "queued_for_check" => Self::QueuedForCheck,
            "suspended" => Self::Suspended,
            "killed_budget" => Self::KilledBudget,
            "failed" => Self::Failed,
            _ => Self::Closed,
        }
    }
}

/// What a harness said when it told the node it is retrying a provider call.
/// Every field is optional: the point of the notice is that it happened, and
/// the gateway records the authoritative status for calls it forwards.
#[derive(Debug, PartialEq)]
struct RetryNotice {
    provider: Option<String>,
    status: Option<i64>,
    message: Option<String>,
    attempt: Option<i64>,
    /// The harness's own bound on retries, when it states one.
    max_retries: Option<i64>,
}

impl RetryNotice {
    /// A notice that says nothing about why: no status, and no message or
    /// only "unknown", as Claude Code sent once on 2026-10-08.
    fn unexplained(&self) -> bool {
        self.status.is_none()
            && self.message.as_deref().is_none_or(|m| {
                let m = m.trim();
                m.is_empty() || m.eq_ignore_ascii_case("unknown")
            })
    }
}

/// The most of a harness frame an event keeps.
const RAW_FRAME_MAX: usize = 8 * 1024;

/// A harness frame as the text it arrived as, cut to [`RAW_FRAME_MAX`] on a
/// character boundary.
fn raw_frame(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string(v).unwrap_or_default();
    if s.len() > RAW_FRAME_MAX {
        let mut cut = RAW_FRAME_MAX;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push('…');
    }
    s
}

/// Run a turn until it answers, goes `idle` without any harness activity, or
/// passes `max` in all. `Err` is the timeout, whichever bound it was.
async fn until_silent<F: std::future::Future>(
    turn: F,
    activity: &std::sync::Mutex<tokio::time::Instant>,
    idle: Duration,
    max: Duration,
) -> Result<F::Output, ()> {
    let started = tokio::time::Instant::now();
    tokio::pin!(turn);
    loop {
        let quiet = activity.lock().unwrap().elapsed();
        let wait = idle
            .saturating_sub(quiet)
            .min(max.saturating_sub(started.elapsed()));
        if wait.is_zero() {
            return Err(());
        }
        if let Ok(done) = tokio::time::timeout(wait, &mut turn).await {
            return Ok(done);
        }
    }
}

/// The pause reason an exhausted session shows: what refused, and what
/// happens next.
fn exhausted_reason(
    seen: &crate::store::exhaustion::Exhausted,
    decision: &crate::session::exhaustion::Decision,
) -> String {
    use crate::session::exhaustion as x;
    let what = format!("{} is exhausted ({})", seen.provider, seen.reason);
    let next = match decision.outcome {
        x::WAITING => format!(
            "it resumes when the provider's limit resets at {}",
            decision.next_wake_ms.map(x::utc).unwrap_or_default()
        ),
        x::FALLING_BACK => format!(
            "it continues on {}",
            decision.fallback.as_deref().unwrap_or("the fallback")
        ),
        _ => "it waits for you".into(),
    };
    match &decision.note {
        Some(note) => format!("{what}; {next}. {note}"),
        None => format!("{what}; {next}."),
    }
}

/// Whether a harness's ask names a tool the node's own MCP server serves, as
/// Claude Code spells it (`mcp__<server>__<tool>`, the server named `tracon`
/// where the session's MCP descriptor is built).
fn node_tool(action: &str) -> bool {
    action
        .strip_prefix("mcp__tracon__")
        .is_some_and(|tool| !tool.is_empty())
}

/// The name of the node's own MCP tool a harness's call names
/// (`mcp__tracon__<tool>`, as both harnesses spell it). The same tool on
/// another server is not the node's.
fn own_tool_name(title: &str) -> Option<&str> {
    title
        .strip_prefix("mcp__tracon__")
        .filter(|tool| !tool.is_empty())
}

/// Recognise a harness's own "the provider refused, I am retrying" notice.
///
/// Both harnesses send `{"type":"system","subtype":"api_retry",…}`, but its
/// fields are not in a schema the node shares, so match on the discriminator
/// wherever it sits and read whatever fields came with it.
fn retry_notice(v: &serde_json::Value) -> Option<RetryNotice> {
    let named_retry = [v["subtype"].as_str(), v["method"].as_str()]
        .into_iter()
        .flatten()
        .any(|name| name.contains("retry") || name.contains("retried"));
    if !named_retry {
        return None;
    }
    // The fields may sit on the notice itself or in whatever it wraps.
    let scopes = [v, &v["params"], &v["error"], &v["params"]["error"]];
    let string = |keys: &[&str]| {
        scopes.iter().find_map(|scope| {
            keys.iter()
                .find_map(|k| scope[*k].as_str())
                .map(str::to_string)
        })
    };
    let number = |keys: &[&str]| {
        scopes
            .iter()
            .find_map(|scope| keys.iter().find_map(|k| scope[*k].as_i64()))
    };
    Some(RetryNotice {
        provider: string(&["provider", "providerId", "providerID"]),
        status: number(&[
            "status",
            "statusCode",
            "status_code",
            "error_status",
            "code",
        ]),
        message: string(&["message", "reason", "error"]),
        attempt: number(&["attempt", "attempts", "retry"]).filter(|n| *n > 0),
        max_retries: number(&["max_retries", "maxRetries"]).filter(|n| *n > 0),
    })
}

/// How much of a running call's output its progress frame carries.
const OUTPUT_TAIL: usize = 2 * 1024;

/// The end of what a running call has printed so far, as text, for the line
/// that shows it while it runs. Nothing when it has printed nothing.
fn output_tail(v: Option<&serde_json::Value>) -> Option<String> {
    let text = match v? {
        serde_json::Value::Null => return None,
        serde_json::Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    };
    if text.trim().is_empty() {
        return None;
    }
    let mut start = text.len().saturating_sub(OUTPUT_TAIL);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    Some(text[start..].to_string())
}

fn truncate(v: Option<&serde_json::Value>) -> (Option<String>, bool) {
    let Some(v) = v else { return (None, false) };
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.len() > MAX_TOOL_OUTPUT {
        // Cut on a char boundary: `serde_json` does not escape non-ASCII, so a
        // multibyte character can straddle the cap. Slicing mid-character would
        // panic and take the supervisor task — and the session's cleanup — with
        // it. `floor_char_boundary` is unstable, so walk down by hand.
        let mut cut = MAX_TOOL_OUTPUT;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        (Some(s[..cut].to_string()), true)
    } else {
        (Some(s), false)
    }
}

/// The row a request becomes on the queue. Shared with the external
/// attachment loop, which asks the same way without a harness behind it.
pub(super) fn permission_row(
    session_id: &str,
    node_id: &str,
    mono_ms: i64,
    timeout: Duration,
    request: &PermissionRequest,
) -> PermissionRow {
    PermissionRow {
        id: uuid::Uuid::now_v7().to_string(),
        session_id: Some(session_id.to_string()),
        node_id: node_id.to_string(),
        rpc_id: 0,
        tool_call_id: request.tool_call_id.clone(),
        title: request.title.clone(),
        kind: request.kind.clone(),
        raw_input: request
            .raw_input
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_default()),
        options: serde_json::to_string(&request.options).unwrap_or_else(|_| "[]".into()),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now_ms(),
        created_mono_ms: mono_ms,
        resolved_mono_ms: None,
        expires_ms: now_ms() + timeout.as_millis() as i64,
    }
}

/// Resolve an open request with the operator's answer and hand it to whoever
/// is waiting. The caller records the event and republishes the session.
/// Edited arguments are accepted only on a brokered tool call: the node runs
/// that call itself, while a harness's own request would carry the edit back
/// to a harness that never asked for it.
pub(super) fn on_answer_row(
    store: &Store,
    open: &mut HashMap<String, oneshot::Sender<PermissionReply>>,
    permission_id: &str,
    option_id: &str,
    arguments: Option<serde_json::Value>,
    mono_ms: i64,
) -> Result<(), String> {
    if let Some(args) = &arguments {
        let tool = store
            .get_permission(permission_id)
            .map_err(|e| e.to_string())?
            .is_some_and(|p| p.kind.as_deref() == Some(crate::mcp::TOOL_KIND));
        if !tool {
            return Err("only a brokered tool call can be answered with edited arguments".into());
        }
        if !args.is_object() {
            return Err("edited arguments must be an object".into());
        }
    }
    let Some(sender) = open.remove(permission_id) else {
        return Err("no open permission request with that id".into());
    };
    if !store
        .resolve_permission(permission_id, "answered", Some(option_id), mono_ms)
        .map_err(|e| e.to_string())?
    {
        return Err("permission request is no longer open".into());
    }
    let reply = match arguments {
        Some(arguments) if option_id == crate::adapter::types::OPTION_ALLOW_ONCE => {
            PermissionReply::Edited {
                option_id: option_id.to_string(),
                arguments,
            }
        }
        _ => PermissionReply::Selected(option_id.to_string()),
    };
    let _ = sender.send(reply);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_output_is_capped() {
        let big = json!({ "text": "x".repeat(MAX_TOOL_OUTPUT * 2) });
        let (out, truncated) = truncate(Some(&big));
        assert!(truncated);
        assert_eq!(out.unwrap().len(), MAX_TOOL_OUTPUT);
        let (small, truncated) = truncate(Some(&json!({ "text": "ok" })));
        assert!(!truncated);
        assert!(small.unwrap().contains("ok"));
    }

    #[test]
    fn a_multibyte_character_on_the_cap_does_not_panic() {
        // `serde_json` emits non-ASCII raw, so a multibyte char can straddle the
        // cap. This must truncate on a boundary, not panic. `é` is two bytes;
        // padding so the cap lands inside one exercises the boundary walk.
        let pad = MAX_TOOL_OUTPUT - "{\"text\":\"".len();
        let text = format!("{}{}", "a".repeat(pad), "é".repeat(64));
        let (out, truncated) = truncate(Some(&json!({ "text": text })));
        assert!(truncated);
        let out = out.unwrap();
        assert!(out.len() <= MAX_TOOL_OUTPUT);
        // It is still valid UTF-8 (the assertion is that we got here at all).
        assert!(std::str::from_utf8(out.as_bytes()).is_ok());
    }

    #[tokio::test]
    async fn a_turn_that_keeps_talking_outlasts_the_idle_bound() {
        let activity = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now()));
        let ticker = activity.clone();
        let chatter = tokio::spawn(async move {
            for _ in 0..8 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                *ticker.lock().unwrap() = tokio::time::Instant::now();
            }
        });
        let turn = tokio::time::sleep(Duration::from_millis(400));
        let done = until_silent(
            turn,
            &activity,
            Duration::from_millis(150),
            Duration::from_secs(5),
        )
        .await;
        assert!(
            done.is_ok(),
            "a turn with steady activity must not time out"
        );
        chatter.await.unwrap();
    }

    #[tokio::test]
    async fn a_silent_turn_and_an_endless_one_are_both_cut() {
        let activity = std::sync::Mutex::new(tokio::time::Instant::now());
        let silent = until_silent(
            std::future::pending::<()>(),
            &activity,
            Duration::from_millis(100),
            Duration::from_secs(5),
        )
        .await;
        assert!(silent.is_err());

        let busy = Arc::new(std::sync::Mutex::new(tokio::time::Instant::now()));
        let ticker = busy.clone();
        let chatter = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(20)).await;
                *ticker.lock().unwrap() = tokio::time::Instant::now();
            }
        });
        let endless = until_silent(
            std::future::pending::<()>(),
            &busy,
            Duration::from_millis(100),
            Duration::from_millis(300),
        )
        .await;
        chatter.abort();
        assert!(endless.is_err(), "the absolute bound still holds");
    }

    #[test]
    fn only_the_node_s_own_tools_skip_the_harness_ask() {
        assert!(node_tool("mcp__tracon__work_show"));
        assert!(node_tool("mcp__tracon__doc_write"));
        assert!(!node_tool("mcp__tracon__"));
        assert!(!node_tool("mcp__other__doc_write"));
        assert!(!node_tool("Bash"));
        assert!(!node_tool("tracon_doc_write"));
    }

    #[test]
    fn the_node_s_own_tools_are_named_by_their_server() {
        assert_eq!(
            own_tool_name("mcp__tracon__review_status"),
            Some("review_status")
        );
        assert_eq!(own_tool_name("tracon_review_status"), None);
        assert_eq!(own_tool_name("mcp__other__review_status"), None);
        assert_eq!(own_tool_name("other_review_status"), None);
        assert_eq!(own_tool_name("mcp__tracon__"), None);
        assert_eq!(own_tool_name("review_status"), None);
    }

    #[test]
    fn a_running_call_shows_the_end_of_its_output() {
        assert_eq!(output_tail(None), None);
        assert_eq!(output_tail(Some(&json!(null))), None);
        assert_eq!(output_tail(Some(&json!("  \n"))), None);
        assert_eq!(
            output_tail(Some(&json!("Compiling a\nCompiling b\n"))).as_deref(),
            Some("Compiling a\nCompiling b\n")
        );
        let long = format!("{}end", "é".repeat(OUTPUT_TAIL));
        let tail = output_tail(Some(&json!(long))).unwrap();
        assert!(tail.len() <= OUTPUT_TAIL && tail.ends_with("end"));
        assert_eq!(
            output_tail(Some(&json!({ "stdout": "x" }))).as_deref(),
            Some(r#"{"stdout":"x"}"#)
        );
    }

    #[test]
    fn a_retry_notice_is_recognised_whichever_harness_sent_it() {
        // The Claude adapter's system message.
        let claude = retry_notice(&json!({
            "type": "system", "subtype": "api_retry", "provider": "anthropic",
            "status": 429, "message": "Error", "attempt": 2
        }))
        .expect("claude's api_retry");
        assert_eq!(
            claude,
            RetryNotice {
                provider: Some("anthropic".into()),
                status: Some(429),
                message: Some("Error".into()),
                attempt: Some(2),
                max_retries: None,
            }
        );
        // As Claude Code 2.1.247 actually sends it.
        let bounded = retry_notice(&json!({
            "type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 10,
            "retry_delay_ms": 582, "error_status": 502, "error": "server_error"
        }))
        .expect("claude's api_retry");
        assert_eq!(bounded.status, Some(502));
        assert_eq!(bounded.max_retries, Some(10));
        assert_eq!(bounded.message.as_deref(), Some("server_error"));
        // Anything else is not a retry, including a plain error.
        assert!(retry_notice(&json!({ "type": "system", "subtype": "init" })).is_none());
        // Every notice above says why; one that does not is kept whole.
        assert!(!claude.unexplained() && !bounded.unexplained());
        let unknown = retry_notice(&json!({
            "type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 10,
            "error": "unknown"
        }))
        .expect("claude's api_retry");
        assert!(unknown.unexplained());
        let bare = retry_notice(&json!({ "type": "system", "subtype": "api_retry" })).unwrap();
        assert!(bare.unexplained());
        let frame = raw_frame(&json!({ "subtype": "api_retry", "error": "unknown" }));
        assert!(frame.contains(r#""error":"unknown""#), "{frame}");
        let long = raw_frame(&json!({ "error": "é".repeat(RAW_FRAME_MAX) }));
        assert!(long.len() <= RAW_FRAME_MAX + '…'.len_utf8());
        assert!(long.ends_with('…'));
        assert!(retry_notice(&json!({ "method": "session.next.error" })).is_none());
        assert!(retry_notice(&json!({ "method": "session.updated" })).is_none());
    }

    #[test]
    fn unknown_state_strings_read_as_closed() {
        assert_eq!(SessionState::from_stored("running"), SessionState::Running);
        assert_eq!(SessionState::from_stored("nonsense"), SessionState::Closed);
    }
}
