//! Session and permission states, as `DESIGN.md` §3 defines them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Starting,
    Running,
    /// The supervisor has cancelled any active turn and fenced the harness's
    /// prompt, tool, and model paths. Its workspace and evidence stay intact.
    Paused,
    WaitingOnYou,
    /// Defined here because the schema and the interface both name it; nothing
    /// in this slice runs deterministic checks between turns yet.
    WaitingOnCheck,
    /// Its required checks wait in the node's line for room to run
    /// (`mcp::checking`): the machine had none, so the node runs its checks
    /// one at a time. Neither working nor waiting on the operator.
    QueuedForCheck,
    /// Its work is published and it went idle, so it was put away: container
    /// stopped, egress grant revoked, workspace kept. Not ended — ending it is
    /// the operator's — and carried on as a new session on that workspace
    /// when a CI failure or a review comment needs it.
    Suspended,
    Closed,
    KilledBudget,
    Failed,
}

impl SessionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::WaitingOnYou => "waiting_on_you",
            Self::WaitingOnCheck => "waiting_on_check",
            Self::QueuedForCheck => "queued_for_check",
            Self::Suspended => "suspended",
            Self::Closed => "closed",
            Self::KilledBudget => "killed_budget",
            Self::Failed => "failed",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Closed | Self::KilledBudget | Self::Failed)
    }

    /// The stored spellings of the states a session never leaves on its
    /// own, for the guarded writes that refuse to resurrect one. Only the
    /// operator asking it again in its own conversation (`Manager::ask`)
    /// starts one of them again, through a write of its own. Kept beside
    /// `is_terminal`, and tested against it, so a new terminal state cannot
    /// be added to one and forgotten in the other.
    pub const TERMINAL: &'static [&'static str] = &["closed", "killed_budget", "failed"];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    KilledUser,
    Budget,
    HarnessExit,
    ItemClose,
    /// The phase's artifact landed (a plan was written, a review verdict
    /// given); the session has nothing more to do.
    PhaseDone,
    /// An externally attached harness went quiet for the idle timeout, or the
    /// operator detached it. Nothing failed; nothing is running.
    Detached,
    /// The harness was not the one this node is built to drive: a version
    /// outside the pin, or a protocol revision the adapter does not speak.
    /// Distinct from `Error` because it is a fact about the image rather than
    /// about this session, and every session on this node will end the same
    /// way until the image or the pin changes.
    Incompatible,
    /// The operator carried a suspended session's work on in a new session,
    /// which `continued_from` names.
    Continued,
    /// The node stopped or restarted while the session was live: a graceful
    /// shutdown ended it, or the next start found its row still open. Not the
    /// operator's stop and not the harness's failure, and the work it was
    /// doing can be carried forward from its workspace.
    NodeRestart,
    /// The provider was exhausted and the channel's policy carries the work
    /// on to a fallback model: a continuation picks it up from the safe
    /// boundary this session reached.
    ProviderExhausted,
    /// The harness process died, mid-turn or between turns, and was not
    /// started again: its runtime gives no relaunch (a sandbox on another
    /// provider), it was killed for running out of memory, or it kept dying.
    /// The session's error says how it ended. Its work can be carried on
    /// from its workspace in a new session, as a node restart's can.
    HarnessDied,
    /// The work moved to a session on another node, which confirmed it had
    /// imported it: a `moved` event names that session. Its open reviews are
    /// left as they were, and its workspace is kept until gc.
    Moved,
    /// The change it published merged, and none of its work was still open:
    /// the work is done, with a work item or without one.
    Merged,
    /// A suspended session with no work item whose every change was closed
    /// without merging, and that waited on nothing: nothing was left for it
    /// to do.
    ChangeLanded,
    Error,
}

impl EndReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::KilledUser => "killed_user",
            Self::Budget => "budget",
            Self::HarnessExit => "harness_exit",
            Self::ItemClose => "item_close",
            Self::PhaseDone => "phase_done",
            Self::Detached => "detached",
            Self::Incompatible => "incompatible",
            Self::Continued => "continued",
            Self::NodeRestart => "node_restart",
            Self::ProviderExhausted => "provider_exhausted",
            Self::HarnessDied => "harness_died",
            Self::Moved => "moved",
            Self::Merged => "merged",
            Self::ChangeLanded => "change_landed",
            Self::Error => "error",
        }
    }
}

/// Event kinds written to the log. The SPA groups on these, and its log test
/// reads this module: a kind added here needs a line in `spa/src/lib/log.ts`
/// or markup in `Log.svelte`, keeping the `pub const NAME: &str = "kind";` form.
pub mod event_kind {
    pub const SESSION_STARTED: &str = "session_started";
    /// A schedule started this session (`schedule_id`, `name`, `run_id`,
    /// `due_ms`, `manual` when it was run by hand, `rule`, its words).
    pub const SCHEDULED_START: &str = "scheduled_start";
    /// The repository the session names is not cloned on this node yet,
    /// and is being cloned from its forge (`repo`, its identity) before the
    /// workspace is seeded. Once per repository per node.
    pub const CLONING: &str = "cloning";
    pub const WORKTREE: &str = "worktree";
    /// The repository's `prepare` ran on the workspace before the harness
    /// started (`outcome`: prepared, failed, timed_out, cancelled, not_run;
    /// `commands`, `ms`, and `detail` or `reason` when it did not prepare).
    pub const WORKSPACE_PREPARED: &str = "workspace_prepared";
    /// How taking the sandbox's trees back to the node went (`outcome`: ok,
    /// failed or timed_out; `why`: turn end, during a turn, exit; `files`,
    /// `bytes`, `ms`, `error`, `failures` in a row, `recovered` and
    /// `last_ok_ms`). Recorded for the first failure after a success, for
    /// the success that ends a run of them, and for the sandbox's last
    /// take-back whatever it came to: never for each periodic success.
    pub const WORKSPACE_SYNC: &str = "workspace_sync";
    /// The repository's image is being built before the harness can start in
    /// it (`status`, `repo`). Minutes, once per repository; the start event
    /// that follows says which image the session got.
    pub const REPO_IMAGE: &str = "repo_image";
    /// What the node saw a published request do on its forge since it last
    /// looked: CI, draft and ready, reviews, comments, merged or closed.
    pub const FORGE_FOLLOW: &str = "forge_follow";
    /// The node followed up a failed check on a change the session
    /// published (`crate::follow::follow_up`): which checks, on which
    /// commit, the count against the channel's cap, and how the work was
    /// brought back (`prompted`, `reopened`, `continued`), or why it could
    /// not be (`refused`), or that the cap was reached (`capped`).
    pub const CI_FOLLOW_UP: &str = "ci_follow_up";
    /// What a pipeline the session started did since the node last looked:
    /// following it began, a job finished, the pipeline finished, failed or
    /// stopped at a manual job.
    pub const PIPELINE_FOLLOW: &str = "pipeline_follow";
    /// The session asked for a host its repository does not open to it
    /// (`host`). Once per host: the agent saw a 403 from a package manager,
    /// and this is where the operator sees what it wanted.
    pub const EGRESS_REFUSED: &str = "egress_refused";
    /// A `web_fetch` the node made for the session, as evidence of what the
    /// agent read: the `url` asked, the `final_url` after redirects, the
    /// `status`, the body's `sha256` and `bytes`, the `redirects`, who
    /// allowed it (`decided_by`: `policy`, `grant` or `operator`, with the
    /// `rule` or `approval_id`), or the `error` that stopped it.
    pub const WEB_FETCHED: &str = "web_fetched";
    /// A web search went to the node's provider for the caller
    /// (`web_search`), or failed: `provider`, `query`, `recency`, `limit`,
    /// `status` (`ok` or why it failed), `results` and their `urls`, and
    /// `usd`, what it was counted as costing toward `[spend]
    /// infra_usd_per_day` (0 when the provider did not bill it). Never the
    /// credential.
    pub const WEB_SEARCHED: &str = "web_searched";
    /// A provider CLI ran on the node for the caller (`provider_cli_run`):
    /// `cli`, `argv` (secret-looking ones redacted), `credential` (its name),
    /// `prefix` (the allowed prefix it began with, if any), `exit`,
    /// `timed_out`, `ms`, `stdout` and `stderr` (`bytes` and `sha256` of
    /// everything each printed), `approval_id` when the operator allowed it,
    /// or `error` when it could not start.
    pub const PROVIDER_CLI_RAN: &str = "provider_cli_ran";
    /// What the session was told at start, so the transcript shows it.
    pub const ORIENTATION: &str = "orientation";
    /// Where the session runs, when placement decided it (`decision`:
    /// `place` with the `provider`, `ask` with the `reason` and the `offer`,
    /// or `refuse` with the `reason`; what it was held to and each
    /// provider's state). An `ask` is followed by a `place` naming the
    /// `approval_id` once the operator allowed it.
    pub const PLACEMENT: &str = "placement";
    pub const STATE: &str = "state";
    /// An operator, a failure watchdog, an exhausted provider or a spent
    /// budget fenced this session before it could start another turn.
    /// `source` says which; the state is decisive.
    pub const SESSION_PAUSED: &str = "session_paused";
    pub const SESSION_RESUMED: &str = "session_resumed";
    /// The harness process died and the node started it again on the same
    /// session (`outcome`: `restored`, `failed` or `refused`, with the
    /// `exit_code`, the `attempt`, and whether a turn was cut short).
    pub const HARNESS_RESTARTED: &str = "harness_restarted";
    /// The harness made its conversation smaller to fit the model's context
    /// window, or because the operator asked (`trigger`: `threshold`,
    /// `overflow` or `manual`; `tokens_before`, `tokens_after`, both its
    /// estimates; `pruned_results`, `summarised_messages`, the
    /// `first_kept_call` from which the session was kept as it was, and the
    /// `summary` the model now works from).
    pub const CONTEXT_COMPACTED: &str = "context_compacted";
    /// A sub-agent as it stands: started, working, and how it ended, with
    /// its usage. Throttled while it works; every change of status is kept.
    pub const SUBAGENT: &str = "subagent";
    /// A message between sessions (`session_message`): on the sender,
    /// `direction: "out"`; on the recipient, `direction: "in"`, beside the
    /// prompt that carried it. `from` and `to` are each `{session_id, name}`
    /// (`from.lane` and no `session_id` for a harness the operator runs),
    /// `sender` the key a mute names, and `text` what was said.
    pub const SESSION_MESSAGE: &str = "session_message";
    /// An agent started this session with `session_start`: `by` as it
    /// reads, and `by_session_id` or `by_lane` for which one.
    pub const SESSION_STARTED_BY_AGENT: &str = "session_started_by_agent";
    /// A message between a session's agents, or from the operator to a
    /// sub-agent: `from` and `to` by name (null for the session's own
    /// agent; `from: operator` for the operator), with each one's id
    /// (`from_id`, `to_id`) and the `text`.
    pub const SUBAGENT_MESSAGE: &str = "subagent_message";
    /// The operator stopped one sub-agent (`id`), and nothing else.
    pub const SUBAGENT_STOPPED: &str = "subagent_stopped";
    /// A compaction began: the operator asked for one (`trigger`: `manual`,
    /// recorded as its turn is dispatched), or the harness said it started
    /// one (`threshold` or `overflow`, or no `trigger` when the harness does
    /// not say why). The transcript shows it in progress until the
    /// `context_compacted` it ends with, or the turn's end.
    pub const CONTEXT_COMPACTING: &str = "context_compacting";
    /// The session's full-text conversation and its scratchpad were saved
    /// into its harness-state package before a compaction or a restart of
    /// its harness (`before`: `compaction` or `restart`; `trigger`, `index`,
    /// `name`, `through_seq`, `conversation_bytes`, `transcript_files`,
    /// `scratchpad_files`, `synced`, or `error` when it could not be).
    /// Read back with `GET /api/sessions/{id}/saved/{index}`.
    pub const CONTEXT_SAVED: &str = "context_saved";
    /// The operator asked a session that had ended or was suspended, and its
    /// harness was started again in its own conversation (`outcome`:
    /// `resumed`, or `failed` with the `reason`, and `gone` when the
    /// conversation itself cannot be restored; `from_state`, `end_reason`,
    /// what the row was, and `compact` when the operator asked for a
    /// compaction rather than with a message). The same session, not a
    /// continuation.
    pub const CONVERSATION_RESUMED: &str = "conversation_resumed";
    /// The node carried this session's work on with nothing about it
    /// changing (`how`: `in_place`, reopened in its own conversation, with
    /// `session_id` this one; or `new_session`, `session_id` the new row
    /// with the handoff, and the `reason` it was not reopened). `kind` says
    /// why it was carried on: `held` (what it waited on was decided),
    /// `interrupted` (a node restart, its harness's death, or a suspension),
    /// `setup` (its repository's setup was rebuilt) or `follow_up` (a CI
    /// result came back to it).
    pub const CARRIED_ON: &str = "carried_on";
    /// Where the harness's conversation stood when the supervisor stopped
    /// it or relaunched it (`harness_session_id`, `last_seq`): a reopening
    /// carries on from there, so the harness's replay of updates the node
    /// already recorded is not recorded again. Not shown in the log.
    pub const HARNESS_RESUME_POINT: &str = "harness_resume_point";
    /// The operator changed the session's token budget (`from`, `to`, and the
    /// `tokens_used` it was changed against). `0` is no budget.
    pub const BUDGET_CHANGED: &str = "budget_changed";
    /// The session's work was published (`url`, `review_id`): the change on
    /// the forge it is now answerable for.
    pub const PUBLISHED: &str = "published";
    /// A published session went idle and was put away (`idle_ms`).
    pub const SESSION_SUSPENDED: &str = "session_suspended";
    /// A waiting session's sandbox was put away rather than released
    /// (`session::put_away`): paused with everything in it kept. `reason` it
    /// waits, `frees` (`cpu`, or `cpu_and_memory`), and `idle_ms` and
    /// `waiting_on` as the suspension would have said them.
    pub const SANDBOX_PAUSED: &str = "sandbox_paused";
    /// Its sandbox was brought back as it was (`why`: what needed it;
    /// `paused_ms`: how long it was away). `restarted` when a node restart
    /// in between meant a new harness process was started in it.
    pub const SANDBOX_BROUGHT_BACK: &str = "sandbox_brought_back";
    /// A waiting session's sandbox was released rather than kept: `reason`
    /// (`cap`, `room`, `cannot_pause`, `pausing_off`, `pause_failed`,
    /// `bring_back_failed`, `session_gone`), `why` in words, and `paused_ms`
    /// when it had been put away first.
    pub const SANDBOX_RELEASED: &str = "sandbox_released";
    /// The host slept while this session was live (`asleep_ms`,
    /// `inhibitor_held`). An interruption, not a gap: the session's waiting
    /// cards had their deadlines moved on by the same time.
    pub const HOST_SUSPENDED: &str = "host_suspended";
    /// The operator's prompt. `queued` lists the queued messages
    /// (`prompt_queued`) it carries when it is their delivery at a turn's end.
    pub const USER_PROMPT: &str = "user_prompt";
    /// The operator sent a prompt while a turn was running (`message_id`,
    /// `text`). Held by the node, not refused: it reaches the agent in the
    /// next node tool result or as the next prompt, whichever comes first.
    pub const PROMPT_QUEUED: &str = "prompt_queued";
    /// Files the operator sent with a prompt were staged into the session's
    /// workspace before the prompt was sent (`dir`, and `attachments`: each
    /// one's `name`, `path`, `type`, `size` and `sha256`). The prompt that
    /// follows names each path; `ref_id` is the id in `dir`.
    pub const ATTACHMENTS_STAGED: &str = "attachments_staged";
    /// Queued messages reached the agent in a node tool's result
    /// (`message_ids`, `tool`). Delivery as the next prompt is the
    /// `user_prompt` naming them in `queued`.
    pub const PROMPT_DELIVERED: &str = "prompt_delivered";
    pub const MESSAGE: &str = "message";
    pub const THOUGHT: &str = "thought";
    pub const TOOL_CALL: &str = "tool_call";
    pub const TOOL_RESULT: &str = "tool_result";
    pub const PLAN: &str = "plan";
    pub const USAGE: &str = "usage";
    /// The gateway's on-the-wire count for a turn and the harness's own
    /// report disagreed beyond tolerance, or the harness reported nothing
    /// while the gateway counted something (`turn`, `gateway`, `harness`,
    /// `charged_tokens`). Both numbers are in the payload: a disagreement is
    /// a fact with two sides, and the operator is the one who can say which
    /// is wrong. The budget is charged the larger of the two, so a harness
    /// that under-reports cannot buy itself more room.
    pub const USAGE_MISMATCH: &str = "usage_mismatch";
    /// Model calls went through for this turn and the gateway could count
    /// none of them: the provider returned no usage and there is no
    /// estimator, so the honest answer is "unknown", not zero. Recorded so an
    /// unmetered turn is visible against a budget or a ceiling rather than
    /// silently free.
    pub const USAGE_UNMETERED: &str = "usage_unmetered";
    pub const TURN_END: &str = "turn_end";
    pub const PERMISSION_REQUEST: &str = "permission_request";
    pub const PERMISSION_ANSWER: &str = "permission_answer";
    pub const PERMISSION_EXPIRED: &str = "permission_expired";
    /// An approved call ran: `state` is how it ended.
    pub const APPROVAL_SETTLED: &str = "approval_settled";
    /// A call to the node's own tools and how it was decided (`tool`,
    /// redacted `arguments`, `decision`, `decided_by`, `rule`, `reason`,
    /// `approval_id` when it was held for the operator, `outcome`). The
    /// session's audit is read from these; the log shows the call itself.
    pub const TOOL_DECIDED: &str = "tool_decided";
    /// Answered by policy without interrupting the operator.
    pub const POLICY_ALLOWED: &str = "policy_allowed";
    pub const POLICY_DENIED: &str = "policy_denied";
    pub const ERROR: &str = "error";
    /// The session's work item was closed (by the agent or the operator);
    /// the session ends at the end of the turn.
    pub const WORK_CLOSED: &str = "work_closed";
    /// The session's work moved to another node, whose import is confirmed
    /// (`to_session`, `to_node`, `transfer_id`). The session ends with
    /// `moved` right after.
    pub const MOVED: &str = "moved";
    /// A fork of the session started (`to_session`, `to_node`, `branch`,
    /// `head_sha`, and `transfer_id` when it went to another node). The
    /// session carries on as it was.
    pub const FORKED: &str = "forked";
    /// A plan session wrote its plan (`hash`, `body`, `work_item_id`). One an
    /// older release recorded names the plan's document instead (`slug`).
    pub const PLAN_ARTIFACT: &str = "plan_artifact";
    /// The agent showed the operator its work (`id`, `title`, `format`,
    /// `head_sha`, `review_id`, `channel`, `slug`, `files`).
    pub const WORK_SHOWN: &str = "work_shown";
    /// Deterministic checks began at submit (`commands`).
    pub const CHECK_STARTED: &str = "check_started";
    /// A submission's checks joined the node's line for room
    /// (`candidate_id`, `commands`, `position`), and, after stopping short of
    /// room, why (`reason`) and how many times (`short_of_room`).
    pub const CHECK_QUEUED: &str = "check_queued";
    /// The node stopped trying a submission's checks after they stopped short
    /// of room too often (`reason`, `short_of_room`): held, not rejected,
    /// until the commit is submitted again.
    pub const CHECK_HELD: &str = "check_held";
    /// One check finished (`command`, `ok`, `exit`, `tail`, `ms`).
    pub const CHECK_RESULT: &str = "check_result";
    /// All nonempty operator-required checks passed (or exact immutable
    /// evidence was reused) for this candidate.
    pub const CANDIDATE_VERIFIED: &str = "candidate_verified";
    /// A submission was refused before a review existed: over the cap, a
    /// check failed, or the checks' preparation failed (`reason`; `stage` is
    /// `prepare` for the last).
    pub const REVIEW_REJECTED: &str = "review_rejected";
    /// A review session gave its verdict on the review it was spawned for.
    pub const REVIEW_VERDICT: &str = "review_verdict";
    /// An operator persisted a review decision. Authority-driven transitions
    /// intentionally do not emit this human-intervention metric.
    pub const REVIEW_DECISION: &str = "review_decision";
    /// This session continues the one that submitted a review still open or
    /// sent back for changes, and took it over (`review_id`, `state`,
    /// `from_session`, `to_session`): it resubmits it, and the decision comes
    /// back here.
    pub const REVIEW_TAKEN_OVER: &str = "review_taken_over";
    /// The channel reached its daily token ceiling; the gateway refused a
    /// model call. Recorded once per session.
    pub const CEILING: &str = "ceiling";
    /// A provider answered a model call with an error and the harness is
    /// retrying inside the turn (`provider`, `status`, `message`, `attempt`).
    /// Informational: the session stays running, because the harness has not
    /// given up. Recorded by the gateway, which sees the upstream answer, and
    /// by the supervisor when the harness says so itself.
    pub const PROVIDER_ERROR: &str = "provider_error";
    /// The provider is exhausted — a spent quota, usage window or balance,
    /// told apart from throttling, auth and outage in `cause` on
    /// `provider_error` — and the node decided what happens (`policy`,
    /// `outcome`, `provider`, `model`, `status`, `reason`, `reset_ms`,
    /// `next_wake_ms`, `fallback`, `note`). The session is fenced; its safe
    /// boundary follows as `exhaustion_boundary`.
    pub const PROVIDER_EXHAUSTED: &str = "provider_exhausted";
    /// The exhausted session's fenced turn has settled (`boundary_seq`):
    /// what it resumes or is continued from.
    pub const EXHAUSTION_BOUNDARY: &str = "exhaustion_boundary";
    /// The node acted on an exhaustion once it was due (`outcome`: resumed,
    /// continued, held, abandoned; `note`; `continued_by`).
    pub const EXHAUSTION_WAKE: &str = "exhaustion_wake";
    /// The provider refused the session's sign-in and it cannot be renewed,
    /// so the session waits for a new one (`outcome`: waiting, with
    /// `provider`, `credential`, `deadline_ms`), carries on once one is here
    /// (resumed), or waited past `[session] auth_wait_secs` (ended, `note`).
    pub const SIGN_IN_WAIT: &str = "sign_in_wait";
    /// The harness issued the same tool call, unchanged, several times in a
    /// row within one turn (`what`, `count`, `title`, `kind`). Recorded and
    /// surfaced, never acted on: repeating a command is also what a great
    /// deal of legitimate work looks like, so this is a signal for the
    /// operator to weigh, not a measure of progress. Only repeated *failure*
    /// pauses a session.
    pub const REPETITION: &str = "repetition";
    /// Something arrived for a session that had already ended (or been
    /// fenced) and was refused rather than applied: a harness event, a check
    /// result, a startup handoff, a state transition a writer still held.
    /// `what` names the writer and `state` the row it was refused against.
    /// Recorded, never silent: a refusal the operator cannot see is
    /// indistinguishable from a race that was never noticed.
    pub const LATE_REFUSED: &str = "late_refused";
    /// A deterministic check was stopped mid-execution because the session
    /// was paused or ended (`candidate_id`, `head_sha`, `reason`). Its
    /// evidence row is `cancelled`, which is never reusable and never a pass.
    pub const CHECK_CANCELLED: &str = "check_cancelled";
    /// A required check could not run in the check image at all: the shell
    /// could not find its command (`candidate_id`, `command`, `missing_tool`,
    /// `image`, `image_source`). Not a failing check — nothing about the
    /// candidate was established — and its evidence row is `not_runnable`,
    /// which is never reusable and never a pass.
    pub const CHECK_NOT_RUNNABLE: &str = "check_not_runnable";
    /// The candidate's dependencies were prepared for this run's checks
    /// (`ok`, `ms`): once, before the first check that actually executed.
    /// A failed preparation also carries `reason`, `command`, `exit`,
    /// `message`, `tail`, and the checks it kept from running (`not_run`),
    /// which get no `check_result` of their own: their evidence rows are
    /// `not_run`, never a pass and never reusable.
    pub const CHECK_PREPARED: &str = "check_prepared";
    /// A mediated mutation's outcome could not be determined — a prompt whose
    /// dispatch never reported, a node that restarted with one in flight — or
    /// has since been established (`reason`, `intent`, `refusing`, or
    /// `cleared`). While it stands, operations that depend on the unknown
    /// answer are refused: a second prompt would duplicate a turn that may
    /// already be running. Never presented as success or failure.
    pub const UNCERTAIN: &str = "uncertain";
    /// The gateway refused a model call before it reached the provider,
    /// because the method and path are not on the inference allowlist the
    /// credential is lent for (`provider`, `method`, `reason`, `attempt`).
    pub const GATEWAY_REFUSED: &str = "gateway_refused";
    /// The workspace fetched from its read-only `origin` through the gateway
    /// (`repository`, `protocol`, and `fetched`: each commit id asked for,
    /// with the refs the forge's listing named it by).
    pub const GIT_FETCH: &str = "git_fetch";
    /// The harness's own API changed the workspace tree behind tracon's back —
    /// a revert, an unrevert, a patch applied through the harness — with
    /// tracon's permission (`action`, `method`, `path`). It is recorded
    /// because a candidate review is bound to the tree that was captured
    /// (#188): a tree that moved under a verified candidate has to be visible
    /// to whatever decides whether that verification still holds.
    pub const WORKSPACE_CHANGED: &str = "workspace_changed";
    /// A catalogue service in the session's sandbox changed state (`name`,
    /// `sandbox`, `state` — `started`, `ready`, `failed` or `stopped` —
    /// and `detail` for a failure). The events are also how everything that
    /// removes a session's sandbox finds the services to stop first.
    pub const SERVICE: &str = "service";
    /// The change a review of this session publishes to was marked ready
    /// or turned back into a draft, about the review (`ref_id`): its
    /// `review_id`, the change's `number`, `ready`, `by` —
    /// `agent`, `reviewer`, `operator` or `node` — and the `reason` given
    /// for a draft). What the review page says a draft is waiting on.
    pub const CHANGE_READY: &str = "change_ready";
    /// The operator abandoned the work this session was the latest attempt
    /// at (`reason`, `summary`): its item closed, or its lineage put away.
    pub const ABANDONED: &str = "abandoned";
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guarded writes exclude states by their stored spelling, so the
    /// list has to say exactly what `is_terminal` says.
    #[test]
    fn the_terminal_list_matches_the_predicate() {
        for state in [
            SessionState::Starting,
            SessionState::Running,
            SessionState::Paused,
            SessionState::WaitingOnYou,
            SessionState::WaitingOnCheck,
            SessionState::QueuedForCheck,
            SessionState::Closed,
            SessionState::KilledBudget,
            SessionState::Failed,
        ] {
            assert_eq!(
                SessionState::TERMINAL.contains(&state.as_str()),
                state.is_terminal(),
                "{} is listed differently from what is_terminal says",
                state.as_str()
            );
        }
    }
}
