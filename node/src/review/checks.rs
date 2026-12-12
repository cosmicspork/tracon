//! Candidate-bound deterministic checks. Required commands originate only in
//! operator configuration, and every execution mounts a node-captured Git tree
//! read-only rather than the agent's mutable worktree.
//!
//! Which checks, and what they run *in*, is the repository's `[[repo]]` entry:
//! its own commands and toolchain image, or the harness image where the
//! operator has named none. A repository whose entry names no checks, or
//! that has no entry, runs none — and evidence is pinned
//! only on the identity the runtime confirmed for that image. A command the
//! image has no tool for is `not_runnable`: the environment's failing, never
//! the candidate's.
//!
//! A repository that names `prepare` commands has them run first, on the same
//! copy the check then runs against, with the repository's dependency cache
//! writable and its named hosts reachable. The check itself gets the cache
//! read-only and no egress: what it reads is what preparation fetched.

use std::{path::Path, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::output;
use crate::{
    boundary::Backend,
    config::Config,
    environment::{
        cache_env, check_env, environment_for, origin_repo, scoped_egress, PrepareSecrets,
        Refusals, RepoEnvironment,
    },
    runner::{Mount, RunKind, RunLabels, Runner, RunnerCommand, RunnerError},
    store::{now_ms, CandidateRow, CheckRunRow, Store},
    telemetry::{telemetry, Purpose},
};

/// How much of a check's combined output stays in its authoritative record.
const TAIL_BYTES: usize = 4096;

/// How often a running check asks whether it should still be running. A check
/// is a subprocess in another namespace, so there is nothing to await on the
/// cancellation itself; the session row is the authority and this is how
/// often it is consulted.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// Whether the work these checks were started for is still wanted.
///
/// Checks outlive the call that asked for them — they are minutes of
/// subprocess, and the operator can pause or stop the session, or decide the
/// review, at any point during them. The runner cannot be asked politely, so
/// the authority is consulted on a poll and the process is killed.
pub trait Cancel: Send + Sync {
    /// Why the run must stop now, or `None` to carry on.
    fn cancelled(&self) -> Option<String>;
}

/// Never cancelled: for callers with nothing that can withdraw the request.
pub struct RunToCompletion;

impl Cancel for RunToCompletion {
    fn cancelled(&self) -> Option<String> {
        None
    }
}

/// Whether a runner's refusal says its machine had no room for the run just
/// then: the scheduler found none, the kubelet refused the pod at admission
/// for a resource it ran out of, or evicted it under pressure. Its
/// classification when it is. A quota is not one: it refuses the same pod
/// however much room there is, until the operator changes its sizing.
pub fn no_room(error: &RunnerError) -> Option<&'static str> {
    use crate::provider::kubernetes::pod::{Refusal, EVICTED, UNSCHEDULABLE};
    let RunnerError::Refused { reason, .. } = error else {
        return None;
    };
    let short = [
        UNSCHEDULABLE,
        EVICTED,
        Refusal::OutOfCpu.as_str(),
        Refusal::OutOfMemory.as_str(),
        Refusal::OutOfPods.as_str(),
        Refusal::OutOfEphemeralStorage.as_str(),
        Refusal::OutOfOther.as_str(),
        crate::provider::room::HOST_SHORT,
    ];
    short.contains(reason).then_some(*reason)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckResult {
    pub command: String,
    pub ok: bool,
    pub exit: Option<i32>,
    /// `passed`, `failed`, `not_runnable`, `not_run`, `interrupted`,
    /// `cancelled`, or `reused`. `not_run` is a check that never started
    /// because the candidate's preparation failed: it says nothing about the
    /// check, and the run's [`Preparation`] says what failed.
    pub outcome: String,
    /// The last few KiB of the output, or the retained output of reused
    /// evidence.
    pub tail: String,
    /// For a `failed` outcome: the lines of the whole output that say what
    /// failed, which the tail alone often does not hold. Empty when none were
    /// recognised.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failures: String,
    pub ms: u64,
    pub reused_from: Option<String>,
    /// For a `not_runnable` outcome: the tool the shell said it could not find,
    /// as the shell reported it. Best effort and never a claim the node
    /// verified anything — a compound command can exit 127 on its second word,
    /// and a script can exit 127 for its own reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_tool: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub candidate_id: String,
    pub results: Vec<CheckResult>,
    pub required_count: usize,
    pub all_required_passed: bool,
    pub reused: bool,
    /// What the checks ran in — the identity the runtime confirmed where it
    /// could — and where that image came from. A check that could not run is a
    /// fact about this image, so a reader is never left guessing which one.
    pub image: String,
    pub image_source: &'static str,
    /// Why the run stopped early, when it did. A cancelled run has no verdict
    /// to give: it is neither a pass nor a failure of the candidate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<String>,
    /// The preparation this run made, when it made one: once, before the
    /// first check that actually executed. A run whose checks were all reused
    /// prepared nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepared: Option<Preparation>,
    /// Why the run stopped short for want of room, when it did: a check or
    /// the preparation its machine could not schedule, refused, or evicted
    /// ([`no_room`]). Nothing about the candidate was established, and the
    /// run is one to make again when there is room, not a verdict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_room: Option<String>,
    /// Whether [`Self::no_room`] was this node's own measure of its machine
    /// ([`crate::provider::room::HOST_SHORT`]): nothing was started, so the
    /// checks wait in line for room for as long as it takes rather than
    /// being held after a few tries, which is for a cluster that took a pod
    /// and put it out.
    #[serde(skip)]
    pub no_room_measured: bool,
    /// Where the checks ran when it was not the node's own runtime, and
    /// what that provider confirmed they ran in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elsewhere: Option<Elsewhere>,
    /// Why no required check ran because the repository has none
    /// ([`crate::environment::NoChecks::line`]); `None` when it has some, or
    /// when what ran was asked for rather than required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_checks: Option<String>,
}

/// Checks run off the node's own runtime: by which provider, and the image
/// identity it confirmed for the sandbox they were forked from.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Elsewhere {
    pub provider: crate::provider::ProviderKind,
    pub identity: crate::provider::ImageIdentity,
    /// The sandboxes forked from the prepared one, one per check that ran.
    pub forks: usize,
}

/// One preparation of a candidate: the repository's `prepare` commands, run
/// once on a copy every check of the run then starts from.
#[derive(Debug, Clone, Serialize)]
pub struct Preparation {
    pub ok: bool,
    pub ms: u64,
    /// What failed, when it did. Every check of the run is then `not_run`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<PrepareFailure>,
}

/// Why a preparation did not complete.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PrepareFailure {
    /// The `prepare` command that failed or could not be run; `None` when
    /// preparation stopped before or between its commands (staging, egress,
    /// its time limit).
    pub command: Option<String>,
    /// The command's exit status, when it ran and exited.
    pub exit: Option<i32>,
    /// What went wrong, in one sentence.
    pub message: String,
    /// What the command said: its failure lines and the end of its output.
    pub output: String,
    /// Hosts the preparation's egress refused while it ran: usually why it
    /// failed, and what the repository's `egress` should name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// Why a `prepare` command could not run, when it was for want of room
    /// ([`no_room`]): the machine's failing, not the preparation's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_room: Option<&'static str>,
}

impl PrepareFailure {
    pub(crate) fn said(message: impl Into<String>) -> Self {
        Self {
            command: None,
            exit: None,
            message: message.into(),
            output: String::new(),
            refused: Vec::new(),
            no_room: None,
        }
    }

    /// The one line a rejection or a not-run check carries: preparation, and
    /// the command and exit status where there are both.
    pub fn reason(&self) -> String {
        match (&self.command, self.exit) {
            (Some(command), Some(exit)) if self.refused.is_empty() => {
                format!("preparation failed: `{command}` (exit {exit})")
            }
            (Some(command), Some(exit)) => format!(
                "preparation failed: `{command}` (exit {exit}); egress refused {}",
                self.refused.join(", ")
            ),
            _ => format!("preparation failed: {}", self.message),
        }
    }
}

impl std::fmt::Display for PrepareFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.output.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}\n\n{}", self.message, self.output)
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CheckDefinition {
    pub command: String,
    pub timeout_secs: u64,
}

/// Run every configured required check against a pre-captured candidate. Exact
/// passed *and failed* evidence may be reused only when every identity in the
/// reuse key is immutable and unchanged; an explicit rerun always creates a
/// new execution record.
pub async fn run_required(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    candidate: &CandidateRow,
    snapshot: &Path,
    force_rerun: bool,
    cancel: &dyn Cancel,
) -> Result<CheckReport, String> {
    let repo = origin_repo(store, candidate.owner_session_id.as_deref())?;
    run_required_for(
        backend,
        cfg,
        store,
        candidate,
        candidate.owner_session_id.as_deref(),
        repo.as_deref(),
        snapshot,
        force_rerun,
        cancel,
        None,
    )
    .await
}

/// [`run_required`] for the checks of `repo`, run for `session_id`, both
/// named by the caller rather than read from the session that owns the
/// candidate. A candidate is named by its commit, so its owner is whoever
/// captured that commit first; checks the node runs for a harness the
/// operator runs belong to no session (`None`), and its review names the
/// repository (`environment::review_repo`).
///
/// `asked` is what a harness the operator runs asked to have run instead
/// (`check_run`): those commands in place of the required ones, in the same
/// image, on the same prepared tree, with the same read-only cache and no
/// network, but kept as evidence of nothing. Their records name no
/// candidate, they reuse no earlier run, and no later run reuses them.
#[allow(clippy::too_many_arguments)]
pub async fn run_required_for(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    candidate: &CandidateRow,
    session_id: Option<&str>,
    repo: Option<&Path>,
    snapshot: &Path,
    force_rerun: bool,
    cancel: &dyn Cancel,
    asked: Option<&[String]>,
) -> Result<CheckReport, String> {
    // The one place a check run may build: the image for the default branch's
    // Dockerfile as it is now, so a check never runs in an image a merged
    // change has since replaced.
    let environment = crate::repo_image::environment(backend, cfg, store, repo).await?;
    let commands = match asked {
        Some(asked) => asked.to_vec(),
        None => environment.checks.clone(),
    };
    let evidence = asked.is_none();
    let raw_image = environment.image.clone();
    let runner = backend.runner(Vec::new());
    // The identity actually confirmed against the runtime for this backend and
    // *this image*, never the configured string alone: a backend that does not
    // (or cannot) run the configured image must never have its evidence pinned
    // as if it had (`LocalRunner` reports a local, never-pinnable identity;
    // Podman/Kubernetes resolve the real digest they ran).
    let resolved_image = runner.resolved_image(Some(&raw_image)).await;
    let recorded_image = resolved_image.clone().unwrap_or_else(|| raw_image.clone());
    let pinned_image = resolved_image.as_deref().and_then(immutable_image_identity);
    let inputs = check_inputs(cfg, &environment);
    let inputs_json = serde_json::to_string(&inputs).map_err(|error| error.to_string())?;
    let timeout = Duration::from_secs(environment.timeout_secs);
    let mut results = Vec::with_capacity(commands.len());
    let mut any_reused = false;
    let mut cancelled = None;
    // Made by the first check that actually executes and shared by the rest:
    // the candidate is prepared once, however many checks it has.
    let mut prepared: Option<(Result<Prepared, Stopped>, u64)> = None;
    let mut short_of_room = None;
    let mut measured = false;

    for (index, command) in commands.iter().enumerate() {
        // Nothing new is started for work that has been withdrawn.
        if let Some(reason) = cancel.cancelled() {
            results.push(cancelled_result(command, &reason, 0));
            cancelled = Some(reason);
            break;
        }
        let definition = CheckDefinition {
            command: command.clone(),
            timeout_secs: timeout.as_secs(),
        };
        let definition_json =
            serde_json::to_string(&definition).map_err(|error| error.to_string())?;
        let definition_hash = hash(&definition_json);
        let reuse_key = pinned_image
            .as_ref()
            .filter(|_| evidence)
            .map(|image| reuse_key(&candidate.head_sha, &definition_hash, image, &inputs_json));
        let rerun_of = if force_rerun && evidence {
            store
                .latest_check_for_identity(
                    &candidate.id,
                    &definition_hash,
                    Some(&recorded_image),
                    &inputs_json,
                )
                .map_err(|error| error.to_string())?
                .map(|run| run.id)
        } else {
            None
        };
        let prior = if force_rerun || !evidence {
            None
        } else if let Some(key) = reuse_key.as_deref() {
            store
                .latest_reusable_check(&candidate.id, key)
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        let run_id = uuid::Uuid::now_v7().to_string();
        let started_ms = now_ms();

        if let Some(source) = prior {
            results.push(record_reuse(
                store,
                candidate,
                session_id,
                Pending {
                    index,
                    command: command.clone(),
                    definition_json,
                    definition_hash,
                    reuse_key,
                    rerun_of: None,
                },
                (&recorded_image, &inputs_json),
                source,
                (backend.kind(), environment.repo.as_deref()),
            )?);
            any_reused = true;
            continue;
        }

        let run = CheckRunRow {
            id: run_id.clone(),
            candidate_id: evidence.then(|| candidate.id.clone()),
            session_id: session_id.map(str::to_string),
            command: Some(command.clone()),
            definition_json,
            definition_hash: Some(definition_hash),
            execution_image: Some(recorded_image.clone()),
            inputs_json: Some(inputs_json.clone()),
            reuse_key,
            outcome: "running".into(),
            source_outcome: None,
            exit_code: None,
            log: String::new(),
            duration_ms: None,
            started_ms,
            finished_ms: None,
            rerun_of,
            reused_from_id: None,
            metadata_json: json!({
                "reused": false,
                "explicit_rerun": force_rerun,
                "execution_backend": backend.kind(),
                "candidate_tree": candidate.tree_sha,
            })
            .to_string(),
        };
        store
            .insert_check_run(&run)
            .map_err(|error| error.to_string())?;

        // A runtime volume scoped to this one check execution, never a host
        // path handed to the runner: the immutable candidate snapshot, or a
        // copy of what preparation made of it. Each check gets its own
        // writable copy so its mutations are never visible to another check
        // and never reach the candidate's own read-only evidence.
        let scratch_volume = crate::config::resource_name(&format!("check-{run_id}"));
        let started = std::time::Instant::now();
        let mut env = Vec::new();
        let mut mounts = vec![Mount::volume(scratch_volume.clone(), "/work", false)];
        let mut unprepared = None;
        let staged = if environment.prepare.is_empty() {
            backend
                .import_writable(&scratch_volume, snapshot)
                .await
                .map_err(|error| error.to_string())
        } else {
            if prepared.is_none() {
                let preparing = std::time::Instant::now();
                let outcome = prepare_candidate(
                    backend,
                    runner.as_ref(),
                    &environment,
                    snapshot,
                    &run_id,
                    cancel,
                )
                .await;
                prepared = Some((outcome, preparing.elapsed().as_millis() as u64));
            }
            match prepared.as_ref().map(|(outcome, _)| outcome) {
                Some(Ok(ready)) => {
                    // The check reads what preparation fetched and can add
                    // nothing to it: candidate code runs here, and a cache it
                    // could write is one its own next check would be built on.
                    env = check_env();
                    mounts.push(Mount::volume(ready.cache.clone(), "/cache", true));
                    backend
                        .clone_volume(&ready.work, &scratch_volume)
                        .await
                        .map_err(|error| error.to_string())
                }
                Some(Err(stopped)) => {
                    unprepared = Some(stopped.clone());
                    Ok(())
                }
                None => unreachable!("preparation was just recorded"),
            }
        };
        if let Err(error) = staged {
            release_check_volume(backend, &scratch_volume).await;
            let message = format!("could not stage check workspace: {error}");
            store
                .finish_check_run(
                    &run_id,
                    "interrupted",
                    None,
                    None,
                    &message,
                    Some(0),
                    &with_candidate_tree(
                        candidate,
                        json!({ "execution_backend": backend.kind(), "workspace_error": error }),
                    ),
                )
                .map_err(|error| error.to_string())?;
            telemetry().check_finished(
                "review",
                environment.repo.as_deref(),
                "interrupted",
                Some(started.elapsed()),
            );
            results.push(CheckResult {
                command: command.clone(),
                ok: false,
                exit: None,
                outcome: "interrupted".into(),
                tail: message,
                ms: 0,
                reused_from: None,
                missing_tool: None,
                failures: String::new(),
            });
            continue;
        }
        let runner_name =
            crate::config::resource_name(&format!("c-{index}-{}", &hash(&run_id)[..12]));
        // What the runner will actually call this execution, not what it was
        // asked to: a kill has to name the same thing the runtime named, or
        // it stops nothing at all.
        let running_name = runner.capture_name(&runner_name);
        // The check's own budget. Preparation had its own, once, so a slow
        // install is not taken out of the first check's time and no other's.
        let deadline = tokio::time::Instant::now() + timeout;
        let cmd = RunnerCommand {
            argv: output::merged_shell(command),
            env,
            secret_env: Default::default(),
            mounts,
            workdir: Some("/work".into()),
            name: runner_name.clone(),
            image: Some(raw_image.clone()),
            labels: RunLabels {
                repo: environment.repo.clone(),
                memory: environment.memory,
                ..RunLabels::of(RunKind::Check)
            },
            deadline: None,
        };
        let finished = match unprepared {
            Some(stopped) => Err(stopped),
            None => until_stopped(
                runner.run_capture(cmd),
                deadline,
                cancel,
                Some((runner.as_ref(), &running_name)),
            )
            .await
            .map_err(|stop| match stop {
                Some(reason) => Stopped::Cancelled {
                    reason,
                    killed: running_name.clone(),
                },
                None => Stopped::TimedOut,
            }),
        };
        // Only the output is kept; the copy it ran against is nobody's now.
        release_check_volume(backend, &scratch_volume).await;
        // Cancelled: the runtime is stopped before anything is written down,
        // so the record is never ahead of what is actually running.
        if let Err(Stopped::Cancelled { reason, killed }) = finished {
            let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
            store
                .cancel_running_check(
                    &run_id,
                    &format!("cancelled: {reason}"),
                    &with_candidate_tree(
                        candidate,
                        json!({
                            "execution_backend": backend.kind(),
                            "cancelled": reason,
                            "killed": killed,
                        }),
                    ),
                )
                .map_err(|error| error.to_string())?;
            telemetry().check_finished(
                "review",
                environment.repo.as_deref(),
                "cancelled",
                Some(started.elapsed()),
            );
            results.push(cancelled_result(
                command,
                &reason,
                duration_ms.max(0) as u64,
            ));
            cancelled = Some(reason);
            break;
        }
        // How a killed check is said: for memory, when its sandbox reported
        // that; otherwise a SIGKILL whose cause is not guessed at.
        let killed = match &finished {
            Ok(Ok(output)) => killed_line(
                cfg,
                store,
                backend.kind(),
                environment.repo.as_deref(),
                output,
            ),
            _ => None,
        };
        let (outcome, exit, mut tail_text, mut metadata) = match finished {
            Ok(Ok(output)) => judge(&output, command, &environment, timeout, backend.kind()),
            // The cluster had no room for the check's pod past its grace,
            // refused it, or put it out under pressure: said in the
            // cluster's words, never waited on until the check's own
            // timeout, and never the candidate's failing.
            Ok(Err(error)) if no_room(&error).is_some() => {
                let reason = no_room(&error).unwrap_or_default();
                let message = error.to_string();
                short_of_room = Some(message.clone());
                measured = reason == crate::provider::room::HOST_SHORT;
                (
                    "interrupted",
                    None,
                    message.clone(),
                    json!({
                        "execution_backend": backend.kind(),
                        "runner_error": message,
                        "unschedulable": reason == crate::provider::kubernetes::pod::UNSCHEDULABLE,
                        "no_room": reason,
                    }),
                )
            }
            Ok(Err(error)) => (
                "interrupted",
                None,
                format!("could not run: {error}"),
                json!({ "execution_backend": backend.kind(), "runner_error": error.to_string() }),
            ),
            // Nothing about the check was established: it never started.
            // The preparation, reported once for the run, is what failed;
            // `not_run` is never a pass and never reusable.
            Err(Stopped::Unprepared(failure)) => (
                "not_run",
                None,
                format!("not run: {}", failure.reason()),
                json!({
                    "execution_backend": backend.kind(),
                    "not_run": "preparation",
                    "prepared_with": environment.prepare,
                    "preparation": failure,
                }),
            ),
            // The deadline arm already killed the runtime.
            Err(_) => (
                "interrupted",
                None,
                format!("timed out after {}s", timeout.as_secs()),
                json!({
                    "execution_backend": backend.kind(),
                    "timeout_secs": timeout.as_secs(),
                    "interrupted": "timeout",
                }),
            ),
        };
        if let Some(killed) = killed {
            tail_text = match tail_text.contains(crate::runner::OOM_NOTE) {
                true => tail_text.replace(crate::runner::OOM_NOTE, &killed.line),
                false => format!("{tail_text}\n{}", killed.line),
            };
            metadata["killed"] = json!(killed.line);
            if let Some(limit) = killed.limit {
                metadata["memory_limit"] = limit;
            }
        }
        // A check that never started took no time of its own; what preparation
        // took is the run's, reported once.
        let duration_ms = if outcome == "not_run" {
            0
        } else {
            i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
        };
        let missing_tool = metadata
            .get("missing_tool")
            .and_then(|tool| tool.as_str())
            .map(str::to_string);
        let failures = metadata
            .get("failures")
            .and_then(|failures| failures.as_str())
            .unwrap_or_default()
            .to_string();
        let recorded = store
            .finish_check_run(
                &run_id,
                outcome,
                None,
                exit.map(i64::from),
                &tail_text,
                Some(duration_ms),
                &with_candidate_tree(candidate, metadata),
            )
            .map_err(|error| error.to_string())?;
        if recorded {
            telemetry().check_finished(
                "review",
                environment.repo.as_deref(),
                outcome,
                Some(started.elapsed()),
            );
        }
        if !recorded {
            // The row left `running` while this execution was in flight —
            // cancelled by the controller between the process exiting and
            // this write. What was written down first stands; a late result
            // never becomes the outcome, and never a pass.
            let settled = store
                .check_run(&run_id)
                .map_err(|error| error.to_string())?
                .map(|run| run.outcome)
                .unwrap_or_else(|| "cancelled".into());
            tracing::warn!(
                run = %run_id, %outcome, %settled,
                "dropped a check result that arrived after the run was settled"
            );
            results.push(cancelled_result(
                command,
                &format!("result arrived after the run was recorded {settled}"),
                duration_ms.max(0) as u64,
            ));
            cancelled = Some(settled);
            break;
        }
        let ok = outcome == "passed";
        results.push(CheckResult {
            command: command.clone(),
            ok,
            exit,
            outcome: outcome.into(),
            tail: tail_text,
            ms: duration_ms.max(0) as u64,
            reused_from: None,
            missing_tool,
            failures,
        });
        // The machine that had no room for this check has none for the next
        // one either: the run is made again whole, when there is.
        if short_of_room.is_some() {
            break;
        }
    }
    if let Some((Err(Stopped::Unprepared(failure)), _)) = &prepared {
        if failure.no_room.is_some() {
            short_of_room = Some(failure.message.clone());
            measured = failure.no_room == Some(crate::provider::room::HOST_SHORT);
        }
    }
    // The checks are over; the tree they were copied from, and the cache
    // they read, are nobody's now.
    if let Some((Ok(ready), _)) = &prepared {
        release_check_volume(backend, &ready.work).await;
        release_check_volume(backend, &ready.cache).await;
    }

    Ok(CheckReport {
        candidate_id: candidate.id.clone(),
        // A cancelled run verifies nothing: it is neither the candidate's
        // pass nor its failure, and `results` is deliberately short of
        // `commands` so no later reader can mistake it for a complete one.
        all_required_passed: cancelled.is_none()
            && !commands.is_empty()
            && results.len() == commands.len()
            && results.iter().all(|result| result.ok),
        required_count: commands.len(),
        results,
        reused: any_reused,
        image: recorded_image,
        image_source: environment.image_source,
        cancelled,
        no_room_measured: measured && short_of_room.is_some(),
        no_room: short_of_room,
        elsewhere: None,
        no_checks: environment
            .no_checks
            .as_ref()
            .filter(|_| evidence && commands.is_empty())
            .map(crate::environment::NoChecks::line),
        prepared: prepared.map(|(outcome, ms)| Preparation {
            ok: outcome.is_ok(),
            ms,
            failure: match outcome {
                Err(Stopped::Unprepared(failure)) => Some(failure),
                _ => None,
            },
        }),
    })
}

/// A check that is to execute rather than be reused: its place among the
/// candidate's checks and the identity its record is kept under.
pub(crate) struct Pending {
    pub index: usize,
    pub command: String,
    pub definition_json: String,
    pub definition_hash: String,
    pub reuse_key: Option<String>,
    pub rerun_of: Option<String>,
}

/// Record `pending` as reusing `source`'s evidence, run in `image` with
/// `inputs_json`, by `backend` for `repo`: what it contributes.
pub(crate) fn record_reuse(
    store: &Store,
    candidate: &CandidateRow,
    session_id: Option<&str>,
    pending: Pending,
    (image, inputs_json): (&str, &str),
    source: CheckRunRow,
    (backend, repo): (&str, Option<&str>),
) -> Result<CheckResult, String> {
    let source_outcome = effective_outcome(&source).to_string();
    let ok = source_outcome == "passed";
    let started_ms = now_ms();
    store
        .insert_check_run(&CheckRunRow {
            id: uuid::Uuid::now_v7().to_string(),
            candidate_id: Some(candidate.id.clone()),
            session_id: session_id.map(str::to_string),
            command: Some(pending.command.clone()),
            definition_json: pending.definition_json,
            definition_hash: Some(pending.definition_hash),
            execution_image: Some(image.to_string()),
            inputs_json: Some(inputs_json.to_string()),
            reuse_key: pending.reuse_key,
            outcome: "reused".into(),
            source_outcome: Some(source_outcome),
            exit_code: source.exit_code,
            log: source.log.clone(),
            duration_ms: source.duration_ms,
            started_ms,
            finished_ms: Some(started_ms),
            rerun_of: None,
            reused_from_id: Some(source.id.clone()),
            metadata_json: json!({
                "reused": true,
                "source_run_id": source.id,
                "source_outcome": effective_outcome(&source),
                "execution_backend": backend,
                "candidate_tree": candidate.tree_sha,
            })
            .to_string(),
        })
        .map_err(|error| error.to_string())?;
    telemetry().check_finished("review", repo, "reused", None);
    Ok(CheckResult {
        command: pending.command,
        ok,
        exit: source.exit_code.and_then(|code| i32::try_from(code).ok()),
        outcome: "reused".into(),
        tail: source.log,
        ms: source.duration_ms.unwrap_or_default().max(0) as u64,
        reused_from: Some(source.id),
        missing_tool: None,
        failures: recorded_failures(&source.metadata_json),
    })
}

/// What a check's finished `output` says, as the outcome, exit, tail and
/// metadata its record settles with, run by `backend` in `environment`.
pub(crate) fn judge(
    output: &std::process::Output,
    command: &str,
    environment: &RepoEnvironment,
    timeout: Duration,
    backend: &str,
) -> (&'static str, Option<i32>, String, serde_json::Value) {
    let mut output_text = String::from_utf8_lossy(&output.stdout).into_owned();
    output_text.push_str(&String::from_utf8_lossy(&output.stderr));
    let code = output.status.code();
    // 127 is the shell saying it could not find the command. That is the
    // check environment's failing, not the candidate's, so it is neither a
    // pass nor a failure the agent is told to fix — and
    // `latest_reusable_check` does not accept the outcome, so it can never
    // become evidence either.
    let missing = (!output.status.success() && code == Some(127))
        .then(|| missing_tool(command, &output_text));
    let outcome = match (output.status.success(), &missing) {
        (true, _) => "passed",
        (false, Some(_)) => "not_runnable",
        (false, None) => "failed",
    };
    let mut metadata = json!({
        "execution_backend": backend,
        "timeout_secs": timeout.as_secs(),
    });
    if let Some(tool) = &missing {
        metadata["missing_tool"] = json!(tool);
        metadata["execution_image_source"] = json!(environment.image_source);
    }
    if !environment.prepare.is_empty() {
        metadata["prepared_with"] = json!(environment.prepare);
        metadata["cache_volume"] = json!(environment.cache_volume);
    }
    // Read from the whole output, before it is cut to a tail.
    if outcome == "failed" {
        let failures = output::failure_lines(&output_text);
        if !failures.is_empty() {
            metadata["failures"] = json!(failures);
        }
    }
    (outcome, code, tail(&output_text), metadata)
}

/// How a killed check is said, and the limit it hit when it was for memory.
struct Killed {
    line: String,
    limit: Option<serde_json::Value>,
}

/// A check killed for memory says the figure, the runtime and the key that
/// sets it, as a session's harness does; one killed by SIGKILL that its
/// sandbox did not report as out of memory says the cause is unknown. None
/// for a check that ended any other way.
fn killed_line(
    cfg: &crate::config::Config,
    store: &crate::store::Store,
    backend: &str,
    repo: Option<&str>,
    output: &std::process::Output,
) -> Option<Killed> {
    use crate::provider::memory;
    use std::os::unix::process::ExitStatusExt as _;
    if crate::runner::reported_oom(output) {
        let node = store
            .self_node_id()
            .ok()
            .flatten()
            .and_then(|id| store.get_node(&id).ok().flatten())
            .map(|n| n.name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "this node".into());
        let Some(runtime) = crate::provider::ProviderKind::of_backend(backend) else {
            return Some(Killed {
                line: "killed: out of memory".into(),
                limit: None,
            });
        };
        let figure = repo.and_then(|repo| memory::repo_figure_named(cfg, repo));
        let limit = memory::limit(cfg, runtime, figure, None, true);
        return Some(Killed {
            line: memory::out_of_memory(&limit, &node),
            limit: Some(json!({
                "runtime": limit.runtime,
                "bytes": limit.bytes,
                "key": limit.key,
                "node": node,
            })),
        });
    }
    let sigkill = output.status.signal() == Some(9) || output.status.code() == Some(137);
    sigkill.then(|| Killed {
        line: format!("killed by SIGKILL (exit 137); {}", memory::CAUSE_UNKNOWN),
        limit: None,
    })
}

/// The tool the shell said was missing, read out of the shell's own wording:
/// dash says `sh: 1: just: not found` and bash says
/// `bash: line 1: just: command not found`. Neither is a contract, so the
/// command's first word is the fallback — better a name that is merely likely
/// than a message that names nothing at all.
fn missing_tool(command: &str, output: &str) -> String {
    for line in output.lines().rev() {
        let line = line.trim_end();
        for suffix in [": command not found", ": not found"] {
            if let Some(head) = line.strip_suffix(suffix) {
                if let Some(name) = head.rsplit(": ").next() {
                    let name = name.trim();
                    if !name.is_empty() {
                        return name.to_string();
                    }
                }
            }
        }
    }
    command
        .split_whitespace()
        .next()
        .unwrap_or(command)
        .to_string()
}

/// How an execution ended without its command finishing.
#[derive(Clone)]
pub(crate) enum Stopped {
    Cancelled {
        reason: String,
        killed: String,
    },
    TimedOut,
    /// Preparation did not complete, so the check was never started.
    Unprepared(PrepareFailure),
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stopped::Cancelled { reason, .. } => write!(f, "cancelled: {reason}"),
            Stopped::TimedOut => write!(f, "timed out"),
            Stopped::Unprepared(why) => write!(f, "{why}"),
        }
    }
}

/// Drive `work` until it finishes, the deadline passes (`Err(None)`), or the
/// work is no longer wanted (`Err(Some(reason))`). Both ways of stopping kill
/// the named runtime *while `work` is still held*: an identity released first
/// could be reused by the runtime before the kill names it.
pub(crate) async fn until_stopped<T>(
    work: impl std::future::Future<Output = T>,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    kill: Option<(&dyn Runner, &str)>,
) -> Result<T, Option<String>> {
    tokio::pin!(work);
    let mut poll = tokio::time::interval(CANCEL_POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let stopped = loop {
        tokio::select! {
            finished = &mut work => return Ok(finished),
            _ = tokio::time::sleep_until(deadline) => break None,
            _ = poll.tick() => {
                if let Some(reason) = cancel.cancelled() {
                    break Some(reason);
                }
            }
        }
    };
    if let Some((runner, name)) = kill {
        let _ = runner.kill(name).await;
    }
    Err(stopped)
}

/// A candidate as preparation left it: the tree every check of the run is
/// copied from, and the cache they read.
struct Prepared {
    work: String,
    cache: String,
}

/// Prepare a candidate once: its snapshot in a volume of its own, the
/// repository's `prepare` commands run on it in the check image, with a cache
/// writable and its own egress grant for exactly as long as they run. Each
/// check of the run then starts from a copy of the result.
///
/// The cache is this run's alone. It starts as a copy of the repository's
/// base cache — which only a preparation of the default branch ever writes —
/// or, where the run's prepared snapshot carries that cache in its image
/// (`Backend::seeds_cache`), empty and sent over the image's own `/cache`,
/// so it holds only what this preparation added. Either way it is removed
/// with the run, so nothing another candidate installed can be in it and
/// nothing this one installs outlives its own evidence.
///
/// The commands are the operator's; what they execute may not be — an install
/// runs the candidate's own lifecycle scripts unless the command says
/// otherwise — which is why this is the only step the cache is writable in and
/// why it holds no credential.
async fn prepare_candidate(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    snapshot: &Path,
    run_id: &str,
    cancel: &dyn Cancel,
) -> Result<Prepared, Stopped> {
    let ready = Prepared {
        work: crate::config::resource_name(&format!("prep-{run_id}")),
        cache: crate::config::resource_name(&format!("prep-cache-{run_id}")),
    };
    let from_snapshot = environment.image_source == crate::sandbox_images::SNAPSHOT_SOURCE;
    let staged = async {
        backend.import_writable(&ready.work, snapshot).await?;
        match backend
            .seeds_cache(&environment.cache_volume, from_snapshot)
            .await
        {
            true => {
                backend
                    .clone_volume(&environment.cache_volume, &ready.cache)
                    .await
            }
            false => Ok(()),
        }
    };
    let steps = async {
        staged.await.map_err(|error| {
            Stopped::Unprepared(PrepareFailure::said(format!(
                "could not stage preparation: {error}"
            )))
        })?;
        run_preparation(
            backend,
            runner,
            environment,
            (&ready.work, &ready.cache),
            &crate::config::resource_name(&format!("p-{}", &hash(run_id)[..12])),
            tokio::time::Instant::now() + Duration::from_secs(environment.timeout_secs),
            cancel,
            "no check was run",
            Purpose::Check,
        )
        .await
    };
    match steps.await {
        Ok(()) => Ok(ready),
        Err(stopped) => {
            release_check_volume(backend, &ready.work).await;
            release_check_volume(backend, &ready.cache).await;
            // Preparation's own time limit ran out: that is preparation
            // failing, not a check timing out.
            Err(match stopped {
                Stopped::TimedOut => Stopped::Unprepared(PrepareFailure::said(format!(
                    "timed out after {}s",
                    environment.timeout_secs
                ))),
                stopped => stopped,
            })
        }
    }
}

/// Run `prepare` on `work` with `cache` writable. Shared by a candidate's
/// preparation, by the default branch's, which is what fills the base cache
/// candidates start from, and by a session's workspace before its harness
/// starts. `unprepared` is what a failure means to the caller, said after it
/// ("no check was run").
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_preparation(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    volumes: (&str, &str),
    runner_name: &str,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    unprepared: &str,
    purpose: Purpose,
) -> Result<(), Stopped> {
    run_preparation_with(
        backend,
        runner,
        environment,
        volumes,
        runner_name,
        deadline,
        cancel,
        unprepared,
        &PrepareSecrets::default(),
        None,
        purpose,
    )
    .await
}

/// `run_preparation` with `secrets` in every command's environment and
/// taken out of what a failure says. Only the default branch's preparation,
/// which warms the base cache, is lent any: a candidate's or a session's runs
/// code an agent can change. `warming` names the repository when this is
/// that warm-up, so a host its egress refuses is put to the operator.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_preparation_with(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    volumes: (&str, &str),
    runner_name: &str,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    unprepared: &str,
    secrets: &PrepareSecrets,
    warming: Option<&std::path::Path>,
    purpose: Purpose,
) -> Result<(), Stopped> {
    let prepared = prepare_steps(
        backend,
        runner,
        environment,
        volumes,
        runner_name,
        deadline,
        cancel,
        unprepared,
        secrets,
        warming,
        None,
        purpose,
    )
    .await;
    match prepared {
        // Every part of the report is read by someone: its message and
        // output reach the node's log, a review's reason and an agent's tail.
        Err(Stopped::Unprepared(failure)) if !secrets.is_empty() => {
            Err(Stopped::Unprepared(PrepareFailure {
                command: failure.command.map(|command| secrets.redact(&command)),
                exit: failure.exit,
                message: secrets.redact(&failure.message),
                output: secrets.redact(&failure.output),
                refused: failure.refused,
                no_room: failure.no_room,
            }))
        }
        prepared => prepared,
    }
}

/// `run_preparation` for a repository setup trial, with what its grant
/// refuses readable from `watch` while it runs: a trial being refused will
/// not recover, and whoever started it can stop it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_preparation_watched(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    volumes: (&str, &str),
    runner_name: &str,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    unprepared: &str,
    watch: &std::sync::OnceLock<Refusals>,
) -> Result<(), Stopped> {
    prepare_steps(
        backend,
        runner,
        environment,
        volumes,
        runner_name,
        deadline,
        cancel,
        unprepared,
        &PrepareSecrets::default(),
        None,
        Some(watch),
        Purpose::Trial,
    )
    .await
}

/// `run_steps`, counted as a preparation for `purpose`
/// (`tracon_preparations_total`).
#[allow(clippy::too_many_arguments)]
async fn prepare_steps(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    volumes: (&str, &str),
    runner_name: &str,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    unprepared: &str,
    secrets: &PrepareSecrets,
    warming: Option<&std::path::Path>,
    watch: Option<&std::sync::OnceLock<Refusals>>,
    purpose: Purpose,
) -> Result<(), Stopped> {
    let begun = std::time::Instant::now();
    let prepared = run_steps(
        backend,
        runner,
        environment,
        volumes,
        runner_name,
        deadline,
        cancel,
        unprepared,
        secrets,
        warming,
        watch,
    )
    .await;
    let outcome = match &prepared {
        Ok(()) => "prepared",
        Err(Stopped::Unprepared(_)) => "failed",
        Err(Stopped::TimedOut) => "timed_out",
        Err(Stopped::Cancelled { .. }) => "cancelled",
    };
    telemetry().preparation_finished(
        purpose,
        environment.repo.as_deref(),
        outcome,
        begun.elapsed(),
    );
    prepared
}

#[allow(clippy::too_many_arguments)]
async fn run_steps(
    backend: &dyn Backend,
    runner: &dyn Runner,
    environment: &RepoEnvironment,
    (work, cache): (&str, &str),
    runner_name: &str,
    deadline: tokio::time::Instant,
    cancel: &dyn Cancel,
    unprepared: &str,
    secrets: &PrepareSecrets,
    warming: Option<&std::path::Path>,
    watch: Option<&std::sync::OnceLock<Refusals>>,
) -> Result<(), Stopped> {
    // This preparation's own grant: nothing to wait for, and nothing another
    // run's hosts can widen.
    let egress = scoped_egress(backend, &environment.egress, warming, secrets.upstreams())
        .map_err(|error| Stopped::Unprepared(PrepareFailure::said(error)))?;
    let refusals = egress.refusals();
    if let Some(watch) = watch {
        let _ = watch.set(refusals.clone());
    }
    let prepare = &environment.prepare;
    if prepare.is_empty() {
        return Ok(());
    }
    // Every step in one sandbox, so `/work` and `/cache` are sent in once and
    // taken back once: a sandbox per step copied them both ways per step.
    let marker = output::step_marker();
    let steps = output::StepWatch::new(marker.clone());
    // The step running, as far as can be told: a runner that does not
    // stream says nothing until the run ends, and then only one step is
    // certain.
    let running_step = || {
        steps
            .current()
            .or((prepare.len() == 1).then_some(0))
            .and_then(|step| prepare.get(step))
    };
    let name = format!("{runner_name}-p");
    let running = runner.capture_name(&name);
    let stopped = |stop: Option<String>| match stop {
        Some(reason) => Stopped::Cancelled {
            reason,
            killed: running.clone(),
        },
        // Its steps ran; what was left of its time went on taking the trees
        // back, which only the repository's own time limit bounds.
        None if steps.done() => Stopped::Unprepared(PrepareFailure::said(format!(
            "its steps finished, but its trees did not come back before its {}s ran out; \
             {unprepared}.",
            environment.timeout_secs
        ))),
        // A package manager refused a host retries it until the time runs
        // out, printing nothing to say why: the refusal is the reason.
        None => match refusals.hosts() {
            refused if refused.is_empty() => Stopped::TimedOut,
            refused => {
                let command = running_step();
                let what = match command {
                    Some(command) => format!("preparation `{command}`"),
                    None => "preparation".into(),
                };
                Stopped::Unprepared(PrepareFailure {
                    command: command.cloned(),
                    exit: None,
                    message: format!(
                        "{what} timed out after {}s; egress refused {}, which the \
                         repository's egress does not name; {unprepared}.",
                        environment.timeout_secs,
                        refused.join(", ")
                    ),
                    output: String::new(),
                    refused,
                    no_room: None,
                })
            }
        },
    };
    // The grant's proxy URL and anything lent are secret environment: on
    // Kubernetes they reach the pod through a Secret of its own, and nowhere
    // are they on an argv or in a pod spec.
    let mut secret_env = egress.secret_env.clone();
    secret_env.extend(secrets.env().iter().cloned());
    let cmd = RunnerCommand {
        argv: output::steps_shell(&marker, prepare),
        env: cache_env(),
        secret_env,
        mounts: vec![
            Mount::volume(work.to_string(), "/work", false),
            Mount::volume(cache.to_string(), "/cache", false),
        ],
        workdir: Some("/work".into()),
        name,
        image: Some(environment.image.clone()),
        labels: RunLabels {
            repo: environment.repo.clone(),
            memory: environment.memory,
            ..RunLabels::of(RunKind::Prepare)
        },
        deadline: Some(deadline),
    };
    let watch = |chunk: &[u8]| steps.feed(chunk);
    let finished: Result<std::process::Output, RunnerError> = until_stopped(
        runner.run_capture_watched(cmd, &watch),
        deadline,
        cancel,
        Some((runner, &running)),
    )
    .await
    .map_err(stopped)?;
    let output = finished.map_err(|error| {
        let no_room = no_room(&error);
        if steps.done() {
            return Stopped::Unprepared(PrepareFailure {
                no_room,
                ..PrepareFailure::said(format!(
                    "its steps finished, but the preparation failed: {error}"
                ))
            });
        }
        let command = running_step();
        let what = match command {
            Some(command) => format!("preparation `{command}`"),
            None => "the preparation".into(),
        };
        Stopped::Unprepared(PrepareFailure {
            command: command.cloned(),
            no_room,
            ..PrepareFailure::said(format!("could not run {what}: {error}"))
        })
    })?;
    if output.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let split = output::split_steps(&text, &marker);
    // What the failing step printed, not the steps before it. A run that
    // printed no marker at all failed before its first step, or ran where
    // nothing marks one; its first step is the one it was running.
    let (step, said) = split.last().unwrap_or((0, text.as_str()));
    let command = prepare.get(step).unwrap_or(&prepare[0]);
    let code = output.status.code();
    // A package manager reports a refused host as a download error, so the
    // refusal is said here, where the fix (the entry's egress) is.
    let refused = egress.refused();
    let blocked = match refused.is_empty() {
        true => String::new(),
        false => format!(
            ", and egress refused {}, which the repository's egress does not name",
            refused.join(", ")
        ),
    };
    Err(Stopped::Unprepared(PrepareFailure {
        command: Some(command.clone()),
        exit: code,
        message: format!(
            "preparation `{command}` failed (exit {}) in {} ({}){blocked}; {unprepared}.",
            code.map(|code| code.to_string())
                .unwrap_or_else(|| "none".into()),
            environment.image,
            environment.image_source,
        ),
        output: output::with_failures(&output::failure_lines(said), &tail(said)),
        refused,
        no_room: None,
    }))
}

/// The repository a candidate's checks belong to: the one its owning
/// session's work came from, if that is known.
pub fn candidate_origin(store: &Store, candidate: &CandidateRow) -> Option<std::path::PathBuf> {
    origin_repo(store, candidate.owner_session_id.as_deref())
        .ok()
        .flatten()
}

/// What this candidate answers to: the `[[repo]]` entry for the repository its
/// session was working in, over the node-wide defaults (which name no
/// checks). Resolved once per report, from the candidate, so the run path and
/// the approval path cannot disagree about which checks ran or what they ran
/// in.
pub fn candidate_environment(
    store: &Store,
    cfg: &Config,
    candidate: &CandidateRow,
) -> Result<RepoEnvironment, String> {
    let repo = origin_repo(store, candidate.owner_session_id.as_deref())?;
    Ok(environment_for(cfg, store, repo.as_deref()))
}

/// Every record a check settles as names the tree it ran against. The row a
/// check finishes as replaces the one it started as, so the candidate's tree is
/// written again here: an outcome that does not say which bytes produced it
/// cannot be audited against the candidate it is offered as evidence for.
pub(crate) fn with_candidate_tree(
    candidate: &CandidateRow,
    mut metadata: serde_json::Value,
) -> serde_json::Value {
    metadata["candidate_tree"] = json!(candidate.tree_sha);
    metadata
}

/// The result a cancelled execution contributes: never ok, never reusable,
/// and carrying the reason the operator will read.
/// Best effort: a runtime still releasing a killed execution's mount refuses
/// the removal, and `tracon gc` takes the volume later.
async fn release_check_volume(backend: &dyn crate::boundary::Backend, volume: &str) {
    if let Err(error) = backend.remove_volume(volume).await {
        tracing::debug!(%volume, %error, "check volume left for a later sweep");
    }
}

pub(crate) fn cancelled_result(command: &str, reason: &str, ms: u64) -> CheckResult {
    CheckResult {
        command: command.to_string(),
        ok: false,
        exit: None,
        outcome: "cancelled".into(),
        tail: format!("cancelled: {reason}"),
        ms,
        reused_from: None,
        missing_tool: None,
        failures: String::new(),
    }
}

/// Revalidate a review immediately before a consequential dispatch. It is the
/// same identity calculation used at execution time, so a changed operator
/// command, dependency input, runtime kind, or immutable image cannot borrow
/// a previous pass. Mutable tags are never selected as reusable evidence.
/// `backend` is asked for the same confirmed image identity `run_required`
/// pinned on, never a string reconstructed from configuration alone.
pub async fn review_required_checks_current(
    store: &Store,
    backend: &dyn Backend,
    review_id: &str,
    cfg: &Config,
) -> Result<(), String> {
    let Some(revision) = store
        .latest_review_revision(review_id)
        .map_err(|error| error.to_string())?
    else {
        // Rows written by the pre-evidence schema cannot be given made-up
        // image/input provenance. New submissions always create a revision.
        return Ok(());
    };
    let candidate = store
        .candidate(&revision.candidate_id)
        .map_err(|error| error.to_string())?;
    // The candidate names the repository, and the repository names the checks.
    // One the store no longer has is tied to no repository, so it has none.
    let environment = match &candidate {
        Some(candidate) => candidate_environment(store, cfg, candidate)?,
        None => environment_for(cfg, store, None),
    };
    if environment.checks.is_empty() {
        return Ok(());
    }
    let review = store
        .get_review(review_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "review is missing".to_string())?;
    if revision.head_sha != review.head_sha {
        return Err(
            "review's current source is not the immutable revision that was checked".into(),
        );
    }
    let candidate = candidate.ok_or_else(|| "review candidate is missing".to_string())?;
    if candidate.head_sha != review.head_sha {
        return Err("review candidate does not match the review's current source".into());
    }
    let resolved_image = backend
        .runner(Vec::new())
        .resolved_image(Some(&environment.image))
        .await;
    let pinned_image = resolved_image.as_deref().and_then(immutable_image_identity);
    let inputs_json = serde_json::to_string(&check_inputs(cfg, &environment))
        .map_err(|error| error.to_string())?;
    for command in &environment.checks {
        let definition_json = serde_json::to_string(&CheckDefinition {
            command: command.clone(),
            timeout_secs: environment.timeout_secs,
        })
        .map_err(|error| error.to_string())?;
        let definition_hash = hash(&definition_json);
        // Evidence of either kind answers for the review, each under its own
        // key: exact, from the node's own runtime and the image it confirms
        // now; or derived from this same image by a provider elsewhere
        // (`forked`), keyed on the digest the image names. Neither is ever
        // looked up under the other's.
        let derived_from = immutable_image_identity(&environment.image);
        let keys: Vec<String> = pinned_image
            .iter()
            .cloned()
            .chain(
                derived_from
                    .iter()
                    .chain(pinned_image.iter())
                    .map(|from| derived_key(from)),
            )
            .collect();
        if keys.is_empty() {
            return Err(format!(
                "required check `{command}` has no execution image confirmed against the runtime \
                 (reported: {}); configure and verify an image digest before approval",
                resolved_image.as_deref().unwrap_or("none")
            ));
        }
        let mut valid = false;
        for image_key in keys {
            let key = reuse_key(
                &candidate.head_sha,
                &definition_hash,
                &image_key,
                &inputs_json,
            );
            valid = store
                .latest_reusable_check(&candidate.id, &key)
                .map_err(|error| error.to_string())?
                .is_some_and(|run| effective_outcome(&run) == "passed");
            if valid {
                break;
            }
        }
        if !valid {
            return Err(format!(
                "required check `{command}` has no current passing evidence for candidate {}",
                candidate.head_sha
            ));
        }
    }
    Ok(())
}

/// The key a check's evidence is kept under: the candidate, the check's
/// definition, the image it ran in as `image_key` says, and every other
/// input.
pub(crate) fn reuse_key(
    head_sha: &str,
    definition_hash: &str,
    image_key: &str,
    inputs_json: &str,
) -> String {
    hash(&format!(
        "{head_sha}\n{definition_hash}\n{image_key}\n{inputs_json}"
    ))
}

/// The image part of the key of evidence a provider elsewhere recorded from
/// a sandbox derived from the image whose digest is `from`
/// (`ImageIdentity::Derived`): never the same as that digest's exact key, so
/// derived evidence is never taken for exact, nor exact for derived.
pub(crate) fn derived_key(from: &str) -> String {
    format!("derived:{from}")
}

pub(crate) fn immutable_image_identity(image: &str) -> Option<String> {
    let (_, digest) = image.split_once("@sha256:")?;
    (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| format!("sha256:{digest}"))
}

/// Everything besides the command and the image that decides what a check
/// established. Preparation is part of it only where a repository names some:
/// a node with none keeps the identity its existing evidence was keyed on.
pub(crate) fn check_inputs(cfg: &Config, environment: &RepoEnvironment) -> serde_json::Value {
    let mut inputs = json!({
        "runtime": cfg.runtime.kind.as_str(),
        "timeout_secs": environment.timeout_secs,
        "dependency_inputs": cfg.live().supervision.dependency_inputs,
    });
    if !environment.prepare.is_empty() {
        inputs["prepare"] = json!(environment.prepare);
        inputs["egress"] = json!(environment.egress);
        // A prepared check runs with `check_env()`, so what it says is only
        // true of that environment: evidence recorded under a different one
        // (a uv check that failed before `UV_NO_CACHE`) is not reused.
        inputs["env"] = json!(check_env());
    }
    inputs
}

/// What a run says about the candidate. A `reused` row is a pointer at the run
/// that actually executed, so its source's outcome is the truth it carries.
pub fn effective_outcome(run: &CheckRunRow) -> &str {
    if run.outcome == "reused" {
        run.source_outcome.as_deref().unwrap_or("interrupted")
    } else {
        &run.outcome
    }
}

pub(crate) fn hash(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

/// The failure lines a run recorded in its metadata, if it recorded any.
pub(crate) fn recorded_failures(metadata_json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(metadata_json)
        .ok()
        .and_then(|metadata| metadata.get("failures")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub(crate) fn tail(text: &str) -> String {
    tail_of(text, TAIL_BYTES)
}

/// The last `bytes` of `text`, marked as cut when it is.
pub(crate) fn tail_of(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_string();
    }
    let mut at = text.len() - bytes;
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    format!("…{}", &text[at..])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::RuntimeKind;

    #[test]
    fn only_digest_images_can_form_a_reuse_identity() {
        assert!(immutable_image_identity("registry/image@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_some());
        assert!(immutable_image_identity("registry/image:latest").is_none());
    }

    /// Evidence is reused only under the environment it was recorded in, so a
    /// change to what a prepared check runs with reruns it.
    #[test]
    fn a_prepared_check_is_identified_by_the_environment_it_runs_with() {
        let cfg = Config::pod_hosted();
        let mut environment = RepoEnvironment {
            image: "local".into(),
            image_source: "harness image",
            checks: Vec::new(),
            timeout_secs: 60,
            prepare: Vec::new(),
            egress: Vec::new(),
            session_egress: Vec::new(),
            cache_volume: "tracon-cache-base-unused".into(),
            repo: None,
            no_checks: None,
            memory: None,
        };
        assert!(check_inputs(&cfg, &environment).get("env").is_none());

        environment.prepare = vec!["uv sync --locked".into()];
        let inputs = check_inputs(&cfg, &environment);
        assert_eq!(inputs["env"], json!(check_env()));
        assert!(
            inputs["env"]
                .as_array()
                .unwrap()
                .contains(&json!(["UV_NO_CACHE", "1"])),
            "{inputs}"
        );
    }

    /// The missing tool is read out of the shell's own report, because that is
    /// the only place it exists — and the command's first word when the shell
    /// worded it some third way, so the message always names something.
    #[test]
    fn the_missing_tool_comes_from_whichever_shell_reported_it() {
        assert_eq!(
            missing_tool("just check", "sh: 1: just: not found\n"),
            "just"
        );
        assert_eq!(
            missing_tool("just check", "bash: line 1: just: command not found\n"),
            "just"
        );
        // A compound command 127s on a later word; the shell names that word,
        // not the first one.
        assert_eq!(
            missing_tool("cd spa && bun run check", "sh: 1: bun: not found\n"),
            "bun"
        );
        // An exit 127 the shell said nothing about: the command's own first
        // word, which is a guess and is worded as the shell's report, never as
        // something the node established.
        assert_eq!(missing_tool("just check", "boom\n"), "just");
        assert_eq!(missing_tool("just check", ""), "just");
    }

    pub(crate) fn session_row(id: &str, repo: &str) -> crate::store::SessionRow {
        crate::store::SessionRow {
            id: id.into(),
            node_id: "n".into(),
            channel: "ch".into(),
            work_item_id: None,
            repo_path: repo.into(),
            worktree_path: None,
            branch: "b".into(),
            harness_id: "claude".into(),
            harness_version: "1".into(),
            harness_agent: None,
            harness_found: None,
            harness_protocol: None,
            harness_session_id: None,
            container_name: None,
            model: "m".into(),
            project_id: None,
            phase: "execute".into(),
            policy_version: None,
            manifest_digest: None,
            open_turn_tokens: 0,
            runs_on: None,
            runs_on_tier: None,
            started_by: None,
            held_on: None,
            request_id: None,
            review_id: None,
            budget_tokens: 0,
            tokens_used: 0,
            cost_usd: None,
            context_used: None,
            context_size: None,
            state: "closed".into(),
            end_reason: None,
            last_error: None,
            turn_active: 0,
            draft: None,
            draft_updated_ms: None,
            created_ms: 0,
            started_mono_ms: None,
            ended_mono_ms: None,
            updated_ms: 0,
            archived_ms: None,
            legacy_ms: None,
            parent_session: None,
            continued_from: None,
            forked_from: None,
        }
    }

    #[test]
    fn a_killed_check_names_the_limit_or_says_the_cause_is_unknown() {
        use std::os::unix::process::ExitStatusExt as _;
        let store = Store::open_in_memory().unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.runtime.kubernetes.resources.command.memory_limit = Some("2Gi".into());
        let output = |code: i32, stderr: &str| std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        };
        let oom = output(137, &format!("building\n{}\n", crate::runner::OOM_NOTE));
        let killed = killed_line(&cfg, &store, "kubernetes", None, &oom).expect("said");
        assert_eq!(
            killed.line,
            "killed: out of memory at 2 GB on this node's Kubernetes runtime \
             (`runtime.kubernetes.resources.command.memory_limit`)"
        );
        assert_eq!(killed.limit.unwrap()["bytes"], json!(2u64 << 30));
        let unknown =
            killed_line(&cfg, &store, "kubernetes", None, &output(137, "")).expect("said");
        assert_eq!(
            unknown.line,
            "killed by SIGKILL (exit 137); the runtime did not report it as out of memory, \
             so the cause is unknown"
        );
        assert!(killed_line(&cfg, &store, "kubernetes", None, &output(1, "")).is_none());
    }

    /// A store with the one node every test session belongs to.
    pub(crate) fn store_with_node() -> Store {
        let store = Store::open_in_memory().unwrap();
        store
            .put_node(
                &crate::store::NodeRow::from_json(
                    &json!({ "id": "n", "harness": { "id": "claude" } }),
                )
                .unwrap(),
            )
            .unwrap();
        store
    }

    /// A session resumed on a workspace names it, not a repository; its checks
    /// still belong to the repository the workspace was imported from, or a
    /// resumed session would lose its toolchain image and run checks in the
    /// harness image.
    #[test]
    fn a_resumed_session_is_traced_back_to_its_repository() {
        let store = store_with_node();
        store
            .insert_session(&session_row("first", "/src/app"))
            .unwrap();
        store
            .insert_session(&session_row("resumed", "workspace://first"))
            .unwrap();
        store
            .insert_session(&session_row("again", "workspace://resumed"))
            .unwrap();
        store
            .insert_session(&session_row("loop", "workspace://loop"))
            .unwrap();
        store.insert_session(&session_row("external", "")).unwrap();
        let origin = |id: &str| origin_repo(&store, Some(id)).unwrap();
        assert_eq!(origin("first"), Some("/src/app".into()));
        assert_eq!(origin("resumed"), Some("/src/app".into()));
        assert_eq!(origin("again"), Some("/src/app".into()));
        assert_eq!(origin("loop"), None);
        assert_eq!(origin("external"), None);
        assert_eq!(origin("gone"), None);
    }

    /// `not_runnable` must never become reusable evidence: nothing about the
    /// candidate was established, so there is nothing for a later submission to
    /// borrow. It holds by construction — `latest_reusable_check` accepts three
    /// outcomes and this is not one — and this test is what keeps it true if
    /// that query is ever widened.
    #[test]
    fn a_check_that_could_not_run_is_never_reusable_evidence() {
        let store = Store::open_in_memory().unwrap();
        let candidate = CandidateRow {
            id: "cand3".into(),
            head_sha: "sha3".into(),
            tree_sha: Some("tree3".into()),
            channel: "ch".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        };
        store.insert_candidate(&candidate).unwrap();
        let run = |id: &str| CheckRunRow {
            id: id.into(),
            candidate_id: Some(candidate.id.clone()),
            session_id: candidate.owner_session_id.clone(),
            command: Some("just check".into()),
            definition_json: "{}".into(),
            definition_hash: Some("def".into()),
            execution_image: Some("registry/example@sha256:aaaa".into()),
            inputs_json: Some("{}".into()),
            reuse_key: Some("key".into()),
            outcome: "running".into(),
            source_outcome: None,
            exit_code: None,
            log: String::new(),
            duration_ms: None,
            started_ms: now_ms(),
            finished_ms: None,
            rerun_of: None,
            reused_from_id: None,
            metadata_json: "{}".into(),
        };

        store.insert_check_run(&run("r1")).unwrap();
        store
            .finish_check_run(
                "r1",
                "not_runnable",
                None,
                Some(127),
                "sh: 1: just: not found",
                Some(1),
                &json!({ "missing_tool": "just" }),
            )
            .unwrap();
        assert!(
            store
                .latest_reusable_check(&candidate.id, "key")
                .unwrap()
                .is_none(),
            "a check that could not run must never be offered as evidence"
        );

        // The same row settled as a real failure *is* reusable, so the
        // assertion above is about the outcome and not about the query.
        store.insert_check_run(&run("r2")).unwrap();
        store
            .finish_check_run("r2", "failed", None, Some(1), "nope", Some(1), &json!({}))
            .unwrap();
        assert!(store
            .latest_reusable_check(&candidate.id, "key")
            .unwrap()
            .is_some());
    }

    /// The container/pod name `run_required` builds for a check
    /// (`tracon-c-{index}-{hash}`) becomes, unmodified apart from
    /// `ProtocolRunner::capture_name`'s `-{pid}` suffix, both the Kubernetes pod
    /// name and the `tracon.dev/session` label value of a sandbox pod
    /// (29c4086). Both are capped at 63 characters; confirm the bound holds
    /// even at the largest realistic index and process id.
    #[test]
    fn kube_check_pod_name_fits_the_63_char_label_bound() {
        for index in [0usize, 1, 9, 42, 999] {
            let run_id = uuid::Uuid::now_v7().to_string();
            let runner_name =
                crate::config::resource_name(&format!("c-{index}-{}", &hash(&run_id)[..12]));
            let worst_case = format!("{runner_name}-{}", u32::MAX);
            assert!(
                worst_case.len() <= 63,
                "{worst_case:?} is {} characters, over the Kubernetes label/name limit",
                worst_case.len()
            );
        }
    }

    /// A backend that confirms a real, content-addressed image identity
    /// grants reuse even when the operator's configured string is a mutable
    /// tag; the configured text is never the source of truth.
    #[tokio::test]
    async fn reuse_is_keyed_on_what_the_backend_confirmed_not_a_config_string() {
        use crate::boundary::{Backend, BoundaryError, BoundaryReport};
        use crate::runner::{Mount, Runner, RunnerCommand, RunnerError, Spawned};
        use async_trait::async_trait;
        use std::sync::Arc;

        struct FakeRunner;
        #[async_trait]
        impl Runner for FakeRunner {
            async fn spawn(&self, _cmd: RunnerCommand) -> Result<Spawned, RunnerError> {
                Err(RunnerError::Other("not used by this test".into()))
            }
            async fn run_capture(
                &self,
                _cmd: RunnerCommand,
            ) -> Result<std::process::Output, RunnerError> {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    Ok(std::process::Output {
                        status: std::process::ExitStatus::from_raw(0),
                        stdout: b"ok".to_vec(),
                        stderr: Vec::new(),
                    })
                }
            }
            async fn kill(&self, _name: &str) -> Result<(), RunnerError> {
                Ok(())
            }
            async fn resolved_image(&self, _image: Option<&str>) -> Option<String> {
                Some(
                    "registry/example@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                        .to_string(),
                )
            }
        }

        #[derive(Default)]
        struct FakeBackend {
            removed: std::sync::Mutex<Vec<String>>,
        }
        #[async_trait]
        impl Backend for FakeBackend {
            fn kind(&self) -> &'static str {
                "fake"
            }
            async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
                self.removed.lock().unwrap().push(volume.to_string());
                Ok(())
            }
            async fn setup(&self, _cfg: &Config, _rebuild: bool) -> Result<(), BoundaryError> {
                Ok(())
            }
            async fn check_all(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
                BoundaryReport { checks: Vec::new() }
            }
            fn runner(&self, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
                Arc::new(FakeRunner)
            }
            fn runner_for(&self, _harness_id: &str, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
                Arc::new(FakeRunner)
            }
            fn harness_host(&self) -> String {
                "fake".into()
            }
            async fn import_volume(
                &self,
                _volume: &str,
                _source: &std::path::Path,
            ) -> Result<(), BoundaryError> {
                Ok(())
            }
            async fn export_volume(
                &self,
                _volume: &str,
                _destination: &std::path::Path,
            ) -> Result<(), BoundaryError> {
                Ok(())
            }
            fn harness_home(&self) -> String {
                "/home/harness".into()
            }
            async fn reconcile(&self, _names: &[String]) {}
        }

        let store = store_with_node();
        store
            .insert_session(&session_row("s1", "/src/app"))
            .unwrap();
        let candidate = CandidateRow {
            id: "cand1".into(),
            head_sha: "sha1".into(),
            tree_sha: Some("tree1".into()),
            channel: "ch".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        };
        store.insert_candidate(&candidate).unwrap();
        let snapshot = std::env::temp_dir().join(format!(
            "tracon-checks-reuse-{}-{}",
            std::process::id(),
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&snapshot).unwrap();

        let mut cfg = Config::pod_hosted();
        cfg.runtime.kind = RuntimeKind::Podman;
        // Deliberately a mutable tag, never pinnable on its own: the backend's
        // confirmed identity is what must grant reuse, not this string.
        cfg.sandbox.base_image = Some("registry/example:latest".into());
        cfg.repo = vec![crate::config::Repo {
            path: "/src/app".into(),
            checks: Some(vec!["true".into()]),
            ..Default::default()
        }];
        let backend = FakeBackend::default();

        let first = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(first.all_required_passed);
        assert!(
            !first.reused,
            "the first run has no prior evidence to reuse"
        );
        {
            let removed = backend.removed.lock().unwrap();
            assert_eq!(
                removed.len(),
                1,
                "an executed check releases its volume: {removed:?}"
            );
            assert!(removed[0].starts_with("tracon-check-"));
        }

        let second = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(
            second.reused,
            "the backend confirmed the same pinned identity across both runs"
        );
        assert_eq!(second.results[0].outcome, "reused");

        let runs = store.check_runs_for_candidate(&candidate.id).unwrap();
        assert!(
            runs.iter().any(|run| run.execution_image.as_deref()
                == Some("registry/example@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
            "the recorded identity is what the backend reported, never the raw config string: {runs:?}"
        );

        // Before a dispatch, the review's evidence may be exact (run here)
        // or derived from the same image elsewhere (DigitalOcean), each
        // found under its own key only.
        let pinned = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let environment = environment_for(&cfg, &store, None);
        let inputs_json = serde_json::to_string(&check_inputs(&cfg, &environment)).unwrap();
        let definition_hash = hash(
            &serde_json::to_string(&CheckDefinition {
                command: "true".into(),
                timeout_secs: environment.timeout_secs,
            })
            .unwrap(),
        );
        let reviewed = |id: &str, head: &str| {
            let candidate = CandidateRow {
                id: format!("cand-{id}"),
                head_sha: head.into(),
                ..candidate.clone()
            };
            store.insert_candidate(&candidate).unwrap();
            store
                .insert_review_with_revision(
                    &crate::store::ReviewRow {
                        id: id.into(),
                        session_id: None,
                        node_id: "n".into(),
                        channel: "ch".into(),
                        kind: "pr".into(),
                        title: "fix: it".into(),
                        body: "b".into(),
                        edited_title: None,
                        edited_body: None,
                        provider: "github".into(),
                        target: "{}".into(),
                        diff: "+x".into(),
                        files: "[]".into(),
                        head_sha: head.into(),
                        base_ref: "main".into(),
                        added: 1,
                        removed: 0,
                        state: "new".into(),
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
                    },
                    &crate::store::ReviewRevisionRow {
                        id: format!("rev-{id}"),
                        review_id: id.into(),
                        candidate_id: candidate.id.clone(),
                        title: "fix: it".into(),
                        body: "b".into(),
                        diff: "+x".into(),
                        files: "[]".into(),
                        head_sha: head.into(),
                        context_json: "[]".into(),
                        requirements_work_item_id: None,
                        requirements_title: None,
                        requirements_body: None,
                        requirements_hash: None,
                        created_ms: 1,
                        intent_json: None,
                    },
                )
                .unwrap();
            candidate
        };
        let passed = |candidate: &CandidateRow, image_key: &str| {
            let id = uuid::Uuid::now_v7().to_string();
            store
                .insert_check_run(&CheckRunRow {
                    id: id.clone(),
                    candidate_id: Some(candidate.id.clone()),
                    session_id: None,
                    command: Some("true".into()),
                    definition_json: "{}".into(),
                    definition_hash: Some(definition_hash.clone()),
                    execution_image: None,
                    inputs_json: Some(inputs_json.clone()),
                    reuse_key: Some(reuse_key(
                        &candidate.head_sha,
                        &definition_hash,
                        image_key,
                        &inputs_json,
                    )),
                    outcome: "running".into(),
                    source_outcome: None,
                    exit_code: None,
                    log: String::new(),
                    duration_ms: None,
                    started_ms: now_ms(),
                    finished_ms: None,
                    rerun_of: None,
                    reused_from_id: None,
                    metadata_json: "{}".into(),
                })
                .unwrap();
            store
                .finish_check_run(&id, "passed", None, Some(0), "ok", Some(1), &json!({}))
                .unwrap();
        };
        let derived_only = reviewed("r-derived", "sha-derived");
        assert!(
            review_required_checks_current(&store, &backend, "r-derived", &cfg)
                .await
                .is_err(),
            "no evidence yet"
        );
        passed(&derived_only, &derived_key(pinned));
        review_required_checks_current(&store, &backend, "r-derived", &cfg)
            .await
            .unwrap();
        // Derived evidence is never what an exact lookup finds.
        let exact = reuse_key("sha-derived", &definition_hash, pinned, &inputs_json);
        assert!(store
            .latest_reusable_check(&derived_only.id, &exact)
            .unwrap()
            .is_none());
        let exact_only = reviewed("r-exact", "sha-exact");
        passed(&exact_only, pinned);
        review_required_checks_current(&store, &backend, "r-exact", &cfg)
            .await
            .unwrap();
        let derived = reuse_key(
            "sha-exact",
            &definition_hash,
            &derived_key(pinned),
            &inputs_json,
        );
        assert!(store
            .latest_reusable_check(&exact_only.id, &derived)
            .unwrap()
            .is_none());
        // Evidence derived from another image answers for nothing.
        let elsewhere = reviewed("r-other", "sha-other");
        passed(
            &elsewhere,
            &derived_key("sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        );
        assert!(
            review_required_checks_current(&store, &backend, "r-other", &cfg)
                .await
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&snapshot);
    }

    /// `LocalRunner` (and any backend that cannot confirm an image) must
    /// never grant reuse, even when the operator's configuration happens to
    /// contain a digest-shaped string for an image that backend never runs.
    #[tokio::test]
    async fn a_backend_with_no_confirmed_image_is_never_treated_as_pinned() {
        let store = store_with_node();
        store
            .insert_session(&session_row("s1", "/src/app"))
            .unwrap();
        let candidate = CandidateRow {
            id: "cand2".into(),
            head_sha: "sha2".into(),
            tree_sha: Some("tree2".into()),
            channel: "ch".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        };
        store.insert_candidate(&candidate).unwrap();
        let snapshot = std::env::temp_dir().join(format!(
            "tracon-checks-local-{}-{}",
            std::process::id(),
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&snapshot).unwrap();

        let mut cfg = Config::pod_hosted();
        cfg.runtime.kind = RuntimeKind::Podman;
        // A digest-shaped string in config, but this backend never runs any
        // image at all — it must not borrow that string's pinning.
        cfg.sandbox.base_image = Some(
            "registry/example@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        );
        cfg.repo = vec![crate::config::Repo {
            path: "/src/app".into(),
            checks: Some(vec!["true".into()]),
            ..Default::default()
        }];
        let backend = crate::runner::local::LocalBackend;

        let first = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(first.all_required_passed);
        let second = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(
            !second.reused,
            "a backend with no confirmed image identity must never be treated as pinned"
        );
        let runs = store.check_runs_for_candidate(&candidate.id).unwrap();
        assert!(
            runs.iter().all(|run| run.execution_image.as_deref() == Some("local:direct-execution")),
            "the recorded identity is LocalRunner's own, never the unrelated config string: {runs:?}"
        );

        let _ = std::fs::remove_dir_all(&snapshot);
    }

    /// What a recording backend saw, in the order it saw it.
    #[derive(Default)]
    struct Recorded {
        log: std::sync::Mutex<Vec<String>>,
        commands: std::sync::Mutex<Vec<RunnerCommand>>,
        /// Exit status handed to a preparation command.
        prepare_exit: i32,
        /// What a failing preparation says, in place of a registry's 403.
        prepare_output: String,
        /// Exit status and output handed to a check.
        check_exit: i32,
        check_output: String,
        /// A refusal handed to a preparation command, or to a check, in
        /// place of running it: the cluster with no room for its pod.
        prepare_refused: Option<&'static str>,
        check_refused: Option<&'static str>,
        /// A runtime whose snapshot carries the cache in its image, as a
        /// pod's or an Apple VM's does: a run from it copies no base cache.
        snapshot_carries_cache: bool,
    }

    /// A run's volume by what it is for, without the id that names the run.
    fn volume_kind(name: &str) -> &'static str {
        [
            ("tracon-prep-cache-", "run cache"),
            ("tracon-prep-", "prepared tree"),
            ("tracon-check-", "check copy"),
            ("tracon-cache-base-", "base cache"),
        ]
        .into_iter()
        .find(|(prefix, _)| name.starts_with(prefix))
        .map_or("unknown", |(_, kind)| kind)
    }

    struct RecordingRunner(std::sync::Arc<Recorded>);

    #[async_trait::async_trait]
    impl Runner for RecordingRunner {
        async fn spawn(&self, _cmd: RunnerCommand) -> Result<crate::runner::Spawned, RunnerError> {
            Err(RunnerError::Other("not used by these tests".into()))
        }
        async fn run_capture(
            &self,
            cmd: RunnerCommand,
        ) -> Result<std::process::Output, RunnerError> {
            use std::os::unix::process::ExitStatusExt;
            let preparing = cmd
                .mounts
                .iter()
                .any(|m| m.target == "/cache" && !m.read_only);
            let exit = if preparing {
                self.0.prepare_exit
            } else {
                self.0.check_exit
            };
            self.0
                .log
                .lock()
                .unwrap()
                .push(format!("run {}", cmd.argv.last().unwrap()));
            self.0.commands.lock().unwrap().push(cmd);
            let refused = match preparing {
                true => self.0.prepare_refused,
                false => self.0.check_refused,
            };
            if let Some(reason) = refused {
                return Err(RunnerError::Refused {
                    reason,
                    message: format!("{reason}: The node was low on resource: memory."),
                });
            }
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(exit << 8),
                stdout: if preparing {
                    Vec::new()
                } else {
                    self.0.check_output.as_bytes().to_vec()
                },
                stderr: if preparing && exit != 0 && !self.0.prepare_output.is_empty() {
                    self.0.prepare_output.as_bytes().to_vec()
                } else if preparing && exit != 0 {
                    b"error: 403 Forbidden".to_vec()
                } else {
                    Vec::new()
                },
            })
        }
        async fn kill(&self, _name: &str) -> Result<(), RunnerError> {
            Ok(())
        }
        async fn resolved_image(&self, image: Option<&str>) -> Option<String> {
            image.map(str::to_string)
        }
    }

    struct RecordingBackend(std::sync::Arc<Recorded>);

    #[async_trait::async_trait]
    impl Backend for RecordingBackend {
        fn kind(&self) -> &'static str {
            "recording"
        }
        async fn setup(
            &self,
            _cfg: &Config,
            _rebuild: bool,
        ) -> Result<(), crate::boundary::BoundaryError> {
            Ok(())
        }
        async fn check_all(&self, _cfg: &Config, _deep: bool) -> crate::boundary::BoundaryReport {
            crate::boundary::BoundaryReport { checks: Vec::new() }
        }
        fn runner(&self, _extra_mounts: Vec<Mount>) -> std::sync::Arc<dyn Runner> {
            std::sync::Arc::new(RecordingRunner(self.0.clone()))
        }
        fn runner_for(
            &self,
            _harness_id: &str,
            _extra_mounts: Vec<Mount>,
        ) -> std::sync::Arc<dyn Runner> {
            std::sync::Arc::new(RecordingRunner(self.0.clone()))
        }
        fn harness_host(&self) -> String {
            "gw".into()
        }
        async fn import_volume(
            &self,
            _volume: &str,
            _source: &Path,
        ) -> Result<(), crate::boundary::BoundaryError> {
            Ok(())
        }
        async fn export_volume(
            &self,
            _volume: &str,
            _destination: &Path,
        ) -> Result<(), crate::boundary::BoundaryError> {
            Ok(())
        }
        fn harness_home(&self) -> String {
            "/home/harness".into()
        }
        async fn reconcile(&self, _names: &[String]) {}
        async fn seeds_cache(&self, _base: &str, from_snapshot: bool) -> bool {
            !(from_snapshot && self.0.snapshot_carries_cache)
        }
        async fn clone_volume(
            &self,
            source: &str,
            destination: &str,
        ) -> Result<(), crate::boundary::BoundaryError> {
            self.0.log.lock().unwrap().push(format!(
                "clone {} > {}",
                volume_kind(source),
                volume_kind(destination)
            ));
            Ok(())
        }
        fn egress_grant(
            &self,
            spec: crate::gateway::proxy::GrantSpec,
        ) -> Result<crate::boundary::EgressGrant, crate::boundary::BoundaryError> {
            let recorded = self.0.clone();
            let attaching = match spec.upstreams.is_empty() {
                true => String::new(),
                false => format!(
                    " attaching {}",
                    spec.upstreams
                        .iter()
                        .map(|attached| attached.host())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            };
            recorded
                .log
                .lock()
                .unwrap()
                .push(format!("open {}{attaching}", spec.hosts.join(",")));
            Ok(crate::boundary::EgressGrant::new(
                "http://gw:8890".into(),
                spec.client,
                "token".into(),
                move || recorded.log.lock().unwrap().push("close".into()),
            ))
        }
    }

    /// The one line a not-run check carries names the refused hosts, which
    /// are what the repository's egress should name.
    #[test]
    fn a_preparation_failure_names_the_hosts_egress_refused() {
        let mut failure = PrepareFailure {
            command: Some("composer install".into()),
            exit: Some(100),
            ..PrepareFailure::said("failed")
        };
        assert_eq!(
            failure.reason(),
            "preparation failed: `composer install` (exit 100)"
        );
        failure.refused = vec!["files.example".into(), "cdn.example".into()];
        assert_eq!(
            failure.reason(),
            "preparation failed: `composer install` (exit 100); egress refused files.example, cdn.example"
        );
    }

    const TOOLCHAIN: &str =
        "localhost/tc@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    /// A candidate from a session in `/src/app`, on a node whose `[[repo]]`
    /// entry for it has build steps (whose image the node built), its own
    /// check, a preparation and the registry that preparation needs.
    fn prepared_repo(id: &str) -> (Store, Config, CandidateRow) {
        let store = store_with_node();
        let build = store
            .start_repo_image(&crate::store::RepoImageStart {
                repo_path: "/src/app",
                kind: crate::repo_image::BASE,
                recipe_hash: "r1",
                source_ref: "origin/main",
                source_commit: "c1",
                parent_image: "",
            })
            .unwrap();
        store
            .finish_repo_image(&build, Ok(TOOLCHAIN), "", &[])
            .unwrap();
        store
            .insert_session(&session_row("s-app", "/src/app"))
            .unwrap();
        let candidate = CandidateRow {
            id: id.into(),
            head_sha: format!("sha-{id}"),
            tree_sha: Some(format!("tree-{id}")),
            channel: "ch".into(),
            owner_session_id: Some("s-app".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        };
        store.insert_candidate(&candidate).unwrap();
        let mut cfg = Config::pod_hosted();
        cfg.repo = vec![crate::config::Repo {
            path: "/src/app".into(),
            build: vec!["apt-get install -y bun".into()],
            checks: Some(vec!["just check".into()]),
            timeout_secs: Some(1800),
            prepare: vec!["bun install --frozen-lockfile".into()],
            egress: vec!["npm".into()],
            ..Default::default()
        }];
        (store, cfg, candidate)
    }

    /// A repository's entry decides which checks run and what happens before
    /// them. Preparation gets the run's own cache writable — a copy of the
    /// repository's base cache, never the base itself — and an egress grant
    /// for exactly the repository's hosts; the grant is revoked before the
    /// check starts, and the check runs on a copy of the prepared tree with
    /// the same cache read-only and nothing pointing it at the proxy.
    #[tokio::test]
    async fn preparation_fetches_with_egress_and_the_check_runs_without_it() {
        let (store, cfg, candidate) = prepared_repo("prep1");
        let recorded = std::sync::Arc::new(Recorded::default());
        let backend = RecordingBackend(recorded.clone());
        let snapshot = std::env::temp_dir();

        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(report.all_required_passed, "{:?}", report.results);
        assert_eq!(report.results.len(), 1);
        assert_eq!(
            report.results[0].command, "just check",
            "the repository's own check"
        );
        assert_eq!(report.image, TOOLCHAIN);
        assert_eq!(report.image_source, crate::environment::REPOSITORY_BUILD);

        assert_eq!(
            *recorded.log.lock().unwrap(),
            [
                "clone base cache > run cache",
                "open registry.npmjs.org",
                "run bun install --frozen-lockfile",
                "close",
                "clone prepared tree > check copy",
                "run just check",
            ]
        );
        assert!(report.prepared.as_ref().is_some_and(|prepared| prepared.ok));
        {
            let commands = recorded.commands.lock().unwrap();
            let (prepare, check) = (&commands[0], &commands[1]);
            let var = |cmd: &RunnerCommand, name: &str| {
                cmd.env
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            };
            let secret = |cmd: &RunnerCommand, name: &str| {
                cmd.secret_env
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
            };
            for cmd in [prepare, check] {
                assert_eq!(cmd.image.as_deref(), Some(TOOLCHAIN));
                assert_eq!(
                    var(cmd, "BUN_INSTALL_CACHE_DIR").as_deref(),
                    Some("/cache/bun")
                );
            }
            assert_eq!(volume_kind(&prepare.mounts[0].volume), "prepared tree");
            assert_eq!(volume_kind(&check.mounts[0].volume), "check copy");
            assert!(!prepare.mounts[1].read_only && check.mounts[1].read_only);
            assert_eq!(prepare.mounts[1].volume, check.mounts[1].volume);
            assert_eq!(volume_kind(&prepare.mounts[1].volume), "run cache");
            // Its own credentials, in both spellings of the variable, and
            // only as secret environment: the URL carries the password.
            assert_eq!(
                secret(prepare, "HTTPS_PROXY").as_deref(),
                Some("http://prepare:token@gw:8890")
            );
            assert_eq!(
                secret(prepare, "https_proxy").as_deref(),
                Some("http://prepare:token@gw:8890")
            );
            assert_eq!(var(prepare, "HTTPS_PROXY"), None);
            assert_eq!(var(check, "HTTPS_PROXY"), None);
            assert_eq!(secret(check, "HTTPS_PROXY"), None);
            assert_eq!(var(check, "CARGO_NET_OFFLINE").as_deref(), Some("true"));
            // uv cannot open a read-only cache, so a check's is its own.
            assert_eq!(var(check, "UV_NO_CACHE").as_deref(), Some("1"));
            assert_eq!(var(prepare, "UV_NO_CACHE"), None);
        }

        // The same candidate again borrows the evidence: nothing is prepared
        // for a check that does not run.
        let again = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(again.reused);
        assert!(again.prepared.is_none());
        assert_eq!(recorded.commands.lock().unwrap().len(), 2);

        // A changed preparation is a changed check: the pass is not borrowed.
        let mut changed = cfg.clone();
        changed.repo[0].prepare = vec!["bun install".into()];
        let rerun = run_required(
            &backend,
            &changed,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(!rerun.reused);
    }

    /// From a snapshot whose image carries the repository's cache, a
    /// candidate's preparation copies no base cache: its run cache starts
    /// empty, to be sent over the image's own `/cache`, and is still the
    /// run's own, writable only while preparation holds its egress grant.
    /// Where the runtime seeds caches (Podman), it is copied as before.
    #[tokio::test]
    async fn a_snapshots_cache_is_the_base_a_preparation_adds_to() {
        let environment = RepoEnvironment {
            image: format!(
                "{}-app-0123456789ab@sha256:{}",
                crate::sandbox_images::snapshot_repo(),
                "a".repeat(64)
            ),
            image_source: crate::sandbox_images::SNAPSHOT_SOURCE,
            checks: vec!["cargo test".into()],
            timeout_secs: 60,
            prepare: vec!["cargo fetch --locked".into()],
            egress: vec!["crates".into()],
            session_egress: Vec::new(),
            cache_volume: "tracon-cache-base-app".into(),
            repo: None,
            no_checks: None,
            memory: None,
        };
        for carries in [true, false] {
            let recorded = std::sync::Arc::new(Recorded {
                snapshot_carries_cache: carries,
                ..Recorded::default()
            });
            let backend = RecordingBackend(recorded.clone());
            let runner = backend.runner(Vec::new());
            let ready = prepare_candidate(
                &backend,
                runner.as_ref(),
                &environment,
                &std::env::temp_dir(),
                "snap1",
                &RunToCompletion,
            )
            .await
            .unwrap_or_else(|stopped| panic!("{stopped}"));
            assert_eq!(volume_kind(&ready.cache), "run cache");
            let log = recorded.log.lock().unwrap().clone();
            assert_eq!(
                log.contains(&"clone base cache > run cache".to_string()),
                !carries,
                "{log:?}"
            );
            assert_eq!(log.last().map(String::as_str), Some("close"), "{log:?}");
            let commands = recorded.commands.lock().unwrap();
            let prepare = &commands[0];
            assert_eq!(prepare.image.as_deref(), Some(environment.image.as_str()));
            let cache = prepare
                .mounts
                .iter()
                .find(|m| m.target == "/cache")
                .unwrap();
            assert_eq!(cache.volume, ready.cache);
            assert!(!cache.read_only);
        }
    }

    /// A preparation that fails stops the execution there. The check is never
    /// started and is recorded as not run, the preparation says what failed
    /// and where, the gateway is closed, and nothing about it is evidence a
    /// later submission could borrow.
    #[tokio::test]
    async fn a_failed_preparation_never_runs_the_check_or_becomes_evidence() {
        let (store, cfg, candidate) = prepared_repo("prep2");
        let recorded = std::sync::Arc::new(Recorded {
            prepare_exit: 1,
            ..Default::default()
        });
        let backend = RecordingBackend(recorded.clone());
        let snapshot = std::env::temp_dir();

        for _ in 0..2 {
            let report = run_required(
                &backend,
                &cfg,
                &store,
                &candidate,
                &snapshot,
                false,
                &RunToCompletion,
            )
            .await
            .unwrap();
            assert!(!report.all_required_passed);
            assert!(!report.reused);
            let result = &report.results[0];
            assert_eq!(result.outcome, "not_run");
            assert_eq!(result.exit, None);
            assert_eq!(
                result.tail,
                "not run: preparation failed: `bun install --frozen-lockfile` (exit 1)"
            );
            let failure = report
                .prepared
                .as_ref()
                .and_then(|prepared| prepared.failure.as_ref())
                .expect("the preparation says what failed");
            assert_eq!(
                failure.command.as_deref(),
                Some("bun install --frozen-lockfile")
            );
            assert_eq!(failure.exit, Some(1));
            assert!(
                failure
                    .message
                    .contains("preparation `bun install --frozen-lockfile` failed (exit 1)"),
                "{}",
                failure.message
            );
            assert!(
                failure.message.contains("no check was run"),
                "{}",
                failure.message
            );
            assert!(
                failure.output.contains("403 Forbidden"),
                "{}",
                failure.output
            );
            for row in store.check_runs_for_session("s-app").unwrap() {
                assert_eq!(row.outcome, "not_run");
                assert_eq!(row.duration_ms, Some(0));
            }
        }
        assert_eq!(
            *recorded.log.lock().unwrap(),
            [
                "clone base cache > run cache",
                "open registry.npmjs.org",
                "run bun install --frozen-lockfile",
                "close",
                "clone base cache > run cache",
                "open registry.npmjs.org",
                "run bun install --frozen-lockfile",
                "close",
            ]
        );
    }

    /// A check or a preparation this node's own machine had no room for
    /// (Apple, Podman) is the same as a cluster's: no verdict, the check
    /// `interrupted`, and a preparation refused that way says no_room.
    #[tokio::test]
    async fn a_run_the_nodes_own_machine_had_no_room_for_says_so() {
        use crate::provider::room::HOST_SHORT;
        let snapshot = std::env::temp_dir();
        let (store, cfg, candidate) = prepared_repo("host-room1");
        let backend = RecordingBackend(std::sync::Arc::new(Recorded {
            check_refused: Some(HOST_SHORT),
            ..Default::default()
        }));
        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert_eq!(report.results[0].outcome, "interrupted");
        assert!(report.no_room.is_some(), "{report:?}");
        let row = store
            .check_runs_for_session("s-app")
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            row.metadata_json
                .contains("\"no_room\":\"host_short_of_memory\""),
            "{}",
            row.metadata_json
        );

        let (store, cfg, candidate) = prepared_repo("host-room2");
        let backend = RecordingBackend(std::sync::Arc::new(Recorded {
            prepare_refused: Some(HOST_SHORT),
            ..Default::default()
        }));
        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        let failure = report.prepared.as_ref().unwrap().failure.as_ref().unwrap();
        assert_eq!(failure.no_room, Some(HOST_SHORT));
        assert_eq!(
            no_room(&RunnerError::Refused {
                reason: HOST_SHORT,
                message: String::new()
            }),
            Some(HOST_SHORT)
        );
    }

    /// A check or a preparation the cluster had no room for, or put out for
    /// want of it, is no verdict: the report says the run stopped short of
    /// room and why, the check is `interrupted` and never evidence, and a
    /// refusal that is not about room (a quota) is not counted as one.
    #[tokio::test]
    async fn a_run_the_machine_had_no_room_for_says_so() {
        use crate::provider::kubernetes::pod::{EVICTED, UNSCHEDULABLE};
        let snapshot = std::env::temp_dir();
        let (store, cfg, candidate) = prepared_repo("room1");
        let backend = RecordingBackend(std::sync::Arc::new(Recorded {
            check_refused: Some(EVICTED),
            ..Default::default()
        }));
        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(!report.all_required_passed);
        assert_eq!(report.results[0].outcome, "interrupted");
        let said = report.no_room.as_deref().expect("short of room");
        assert!(said.contains("low on resource: memory"), "{said}");
        let row = store
            .check_runs_for_session("s-app")
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(row.outcome, "interrupted");
        assert!(
            row.metadata_json.contains("\"no_room\":\"evicted\""),
            "{}",
            row.metadata_json
        );

        let (store, cfg, candidate) = prepared_repo("room2");
        let backend = RecordingBackend(std::sync::Arc::new(Recorded {
            prepare_refused: Some(UNSCHEDULABLE),
            ..Default::default()
        }));
        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        let failure = report.prepared.as_ref().unwrap().failure.as_ref().unwrap();
        assert_eq!(failure.no_room, Some(UNSCHEDULABLE));
        assert!(report.no_room.is_some(), "{report:?}");

        assert_eq!(
            no_room(&RunnerError::Refused {
                reason: "quota",
                message: "exceeded quota".into()
            }),
            None
        );
        assert_eq!(no_room(&RunnerError::Other("boom".into())), None);
        assert_eq!(
            no_room(&RunnerError::Refused {
                reason: "out_of_memory",
                message: String::new()
            }),
            Some("out_of_memory")
        );
    }

    /// Attached rather than lent, a credential is nowhere in the preparation's
    /// container: not in its environment, not in its secret environment, not
    /// on its command line. The grant it runs under carries it, for its host.
    #[tokio::test]
    async fn an_attached_credential_never_enters_the_preparation() {
        let (store, cfg, _) = prepared_repo("prep-attached");
        let recorded = std::sync::Arc::new(Recorded::default());
        let backend = RecordingBackend(recorded.clone());
        let environment = environment_for(&cfg, &store, Some(Path::new("/src/app")));
        let licence = "Basic b3BzQGV4YW1wbGUuY29tOm5vdmEtbGljZW5jZS1rZXk=";
        let secrets = PrepareSecrets::attached(vec![crate::broker::Attachment::for_test(
            "nova.laravel.com",
            "authorization",
            licence,
        )]);
        let runner = backend.runner(Vec::new());
        run_preparation_with(
            &backend,
            runner.as_ref(),
            &environment,
            ("tracon-warm-x", &environment.cache_volume),
            "tracon-w-x",
            tokio::time::Instant::now() + Duration::from_secs(60),
            &RunToCompletion,
            "the base cache stays as it was",
            &secrets,
            None,
            Purpose::Warm,
        )
        .await
        .unwrap_or_else(|stopped| panic!("{stopped}"));
        assert!(recorded
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.ends_with(" attaching nova.laravel.com")));
        let commands = recorded.commands.lock().unwrap();
        assert!(!commands.is_empty());
        for command in commands.iter() {
            let everything = command
                .env
                .iter()
                .chain(command.secret_env.iter())
                .map(|(name, value)| format!("{name}={value}"))
                .chain(command.argv.iter().cloned())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!everything.contains(licence), "{everything}");
            assert!(!everything.contains("nova-licence-key"), "{everything}");
        }
    }

    /// Lent credentials are in every command of the preparation they are lent
    /// to, and out of what its failure says. A candidate's preparation of the
    /// same entry, which runs code an agent can change, is lent nothing: the
    /// entry naming them does not reach it.
    #[tokio::test]
    async fn lent_credentials_reach_only_the_preparation_they_are_lent_to() {
        let (store, mut cfg, candidate) = prepared_repo("prep-lent");
        cfg.repo[0].prepare_credentials = vec!["npm-private".into()];
        let recorded = std::sync::Arc::new(Recorded {
            prepare_exit: 1,
            prepare_output:
                "npm ERR! 401 Unauthorized with //npm.pkg.github.com/:_authToken=npm_0123456789"
                    .into(),
            ..Default::default()
        });
        let backend = RecordingBackend(recorded.clone());
        let mut environment = environment_for(&cfg, &store, Some(Path::new("/src/app")));
        // A command that names the value itself, so the failure's command and
        // message carry it as well as its output.
        environment.prepare =
            vec!["npm ci --//npm.pkg.github.com/:_authToken=npm_0123456789".into()];
        let secrets = PrepareSecrets::new(vec![("NPM_TOKEN".into(), "npm_0123456789".into())]);
        let runner = backend.runner(Vec::new());
        let stopped = run_preparation_with(
            &backend,
            runner.as_ref(),
            &environment,
            ("tracon-warm-x", &environment.cache_volume),
            "tracon-w-x",
            tokio::time::Instant::now() + Duration::from_secs(60),
            &RunToCompletion,
            "the base cache stays as it was",
            &secrets,
            None,
            Purpose::Warm,
        )
        .await
        .unwrap_err();
        let said = stopped.to_string();
        assert!(said.contains("401 Unauthorized"), "{said}");
        assert!(
            said.contains("[redacted]") && !said.contains("npm_0123456789"),
            "{said}"
        );
        // Each part of the failure report, not only what it prints as.
        let Stopped::Unprepared(failure) = stopped else {
            panic!("preparation failed, so it is reported as unprepared");
        };
        assert_eq!(failure.exit, Some(1));
        for (part, text) in [
            ("command", failure.command.clone().unwrap_or_default()),
            ("message", failure.message.clone()),
            ("output", failure.output.clone()),
            ("reason", failure.reason()),
        ] {
            assert!(
                text.contains("[redacted]") && !text.contains("npm_0123456789"),
                "{part}: {text}"
            );
        }
        {
            let commands = recorded.commands.lock().unwrap();
            assert_eq!(commands.len(), 1);
            // Lent as secret environment, so no runner renders it where
            // anyone else can read it, and never as plain environment too.
            assert!(commands[0]
                .secret_env
                .contains("NPM_TOKEN", "npm_0123456789"));
            assert!(!commands[0]
                .env
                .iter()
                .any(|(_, value)| value.contains("npm_0123456789")));
        }

        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &std::env::temp_dir(),
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(!report.all_required_passed);
        let commands = recorded.commands.lock().unwrap();
        assert_eq!(commands.len(), 2, "the candidate was prepared once");
        assert!(!commands[1].env.iter().any(|(name, _)| name == "NPM_TOKEN"));
        // Nothing was lent, so there was nothing to take out.
        assert!(!report.results[0].tail.contains("[redacted]"));
    }

    /// A failed check says what failed even when the end of its output does
    /// not: the failure lines are read from the whole output, recorded with
    /// the run, and carried by a later submission that reuses it. The check
    /// runs with its stderr merged into stdout, in the order it was printed.
    #[tokio::test]
    async fn a_failed_check_carries_what_failed_beyond_its_tail() {
        let (store, cfg, candidate) = prepared_repo("fail1");
        let mut output = String::from(
            "running 2 tests\n\
             test limiter::tests::refills_to_capacity ... FAILED\n\
             thread 'limiter::tests::refills_to_capacity' panicked at src/limiter.rs:88:9:\n\
             assertion failed: bucket <= capacity\n\
             test result: FAILED. 1 passed; 1 failed; 0 ignored\n",
        );
        while output.len() < 3 * TAIL_BYTES {
            output.push_str("   Compiling some-crate v1.0.0\n");
        }
        output.push_str("error: recipe `check` failed on line 3 with exit code 101\n");
        let recorded = std::sync::Arc::new(Recorded {
            check_exit: 101,
            check_output: output,
            ..Default::default()
        });
        let backend = RecordingBackend(recorded.clone());
        let snapshot = std::env::temp_dir();

        let first = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        let result = &first.results[0];
        assert_eq!(result.outcome, "failed");
        assert!(
            !result.tail.contains("refills_to_capacity"),
            "{}",
            result.tail
        );
        assert_eq!(
            result.failures,
            "test limiter::tests::refills_to_capacity ... FAILED\n\
             thread 'limiter::tests::refills_to_capacity' panicked at src/limiter.rs:88:9:\n\
             assertion failed: bucket <= capacity\n\
             test result: FAILED. 1 passed; 1 failed; 0 ignored\n\
             error: recipe `check` failed on line 3 with exit code 101"
        );
        let argv = recorded
            .commands
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .argv
            .clone();
        assert_eq!(argv, output::merged_shell("just check"));

        let second = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert_eq!(second.results[0].outcome, "reused");
        assert_eq!(second.results[0].failures, result.failures);
    }

    /// A candidate is prepared once however many checks it has: each check
    /// starts from its own copy of the prepared tree, so one check's mess is
    /// never another's input, and none of them prepares again. A preparation
    /// that fails stops every check of the run, and is not repeated for each.
    #[tokio::test]
    async fn one_preparation_serves_every_check_of_the_run() {
        let (store, mut cfg, candidate) = prepared_repo("prep3");
        cfg.repo[0].checks = Some(vec!["just check".into(), "just test".into()]);
        let recorded = std::sync::Arc::new(Recorded::default());
        let backend = RecordingBackend(recorded.clone());
        let snapshot = std::env::temp_dir();
        let report = run_required(
            &backend,
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(report.all_required_passed, "{:?}", report.results);
        assert_eq!(
            *recorded.log.lock().unwrap(),
            [
                "clone base cache > run cache",
                "open registry.npmjs.org",
                "run bun install --frozen-lockfile",
                "close",
                "clone prepared tree > check copy",
                "run just check",
                "clone prepared tree > check copy",
                "run just test",
            ]
        );
        {
            let commands = recorded.commands.lock().unwrap();
            assert_ne!(
                commands[1].mounts[0].volume, commands[2].mounts[0].volume,
                "each check has its own copy of the prepared tree"
            );
            assert_eq!(commands[1].mounts[1].volume, commands[2].mounts[1].volume);
        }

        let failing = std::sync::Arc::new(Recorded {
            prepare_exit: 1,
            ..Default::default()
        });
        let (store, mut cfg, candidate) = prepared_repo("prep4");
        cfg.repo[0].checks = Some(vec!["just check".into(), "just test".into()]);
        let report = run_required(
            &RecordingBackend(failing.clone()),
            &cfg,
            &store,
            &candidate,
            &snapshot,
            false,
            &RunToCompletion,
        )
        .await
        .unwrap();
        assert!(report
            .prepared
            .as_ref()
            .is_some_and(|prepared| !prepared.ok && prepared.failure.is_some()));
        assert_eq!(report.results.len(), 2);
        assert!(report
            .results
            .iter()
            .all(|result| result.outcome == "not_run"
                && result.tail.starts_with("not run: preparation failed")));
        assert_eq!(failing.commands.lock().unwrap().len(), 1);
    }

    /// What one candidate installs never reaches another's evidence. Each
    /// run's cache is its own copy of the repository's base cache, and the
    /// base itself is never mounted where a candidate could write it.
    #[tokio::test]
    async fn no_candidate_writes_a_cache_another_candidate_reads() {
        let recorded = std::sync::Arc::new(Recorded::default());
        let backend = RecordingBackend(recorded.clone());
        let snapshot = std::env::temp_dir();
        for id in ["iso1", "iso2"] {
            let (store, cfg, candidate) = prepared_repo(id);
            run_required(
                &backend,
                &cfg,
                &store,
                &candidate,
                &snapshot,
                false,
                &RunToCompletion,
            )
            .await
            .unwrap();
        }
        let commands = recorded.commands.lock().unwrap();
        let caches: Vec<&crate::runner::Mount> = commands
            .iter()
            .flat_map(|cmd| cmd.mounts.iter().filter(|mount| mount.target == "/cache"))
            .collect();
        assert_eq!(caches.len(), 4, "two runs: a preparation and a check each");
        assert!(caches
            .iter()
            .all(|mount| volume_kind(&mount.volume) == "run cache"));
        assert_eq!(caches[0].volume, caches[1].volume);
        assert_eq!(caches[2].volume, caches[3].volume);
        assert_ne!(caches[0].volume, caches[2].volume);
    }

    /// Runs a preparation's argv with the host's `sh`, its stdout streamed
    /// in small pieces as a sandbox's would be. `hang_after` never returns
    /// once the command has exited, as a take-back that does not finish;
    /// `fail_after` fails the run once it has.
    #[derive(Default)]
    struct ShellRunner {
        names: std::sync::Mutex<Vec<String>>,
        deadlines: std::sync::Mutex<Vec<Option<tokio::time::Instant>>>,
        hang_after: bool,
        fail_after: Option<&'static str>,
    }

    #[async_trait::async_trait]
    impl Runner for ShellRunner {
        async fn spawn(&self, _cmd: RunnerCommand) -> Result<crate::runner::Spawned, RunnerError> {
            Err(RunnerError::Other("not used by these tests".into()))
        }
        async fn run_capture(
            &self,
            cmd: RunnerCommand,
        ) -> Result<std::process::Output, RunnerError> {
            self.run_capture_watched(cmd, &|_| {}).await
        }
        async fn run_capture_watched(
            &self,
            cmd: RunnerCommand,
            watch: &crate::runner::OutputWatch<'_>,
        ) -> Result<std::process::Output, RunnerError> {
            use tokio::io::AsyncReadExt as _;
            self.names.lock().unwrap().push(cmd.name.clone());
            self.deadlines.lock().unwrap().push(cmd.deadline);
            let mut child = tokio::process::Command::new(&cmd.argv[0])
                .args(&cmd.argv[1..])
                .stdout(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut stdout = child.stdout.take().unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0u8; 7];
            loop {
                let n = stdout.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                watch(&buf[..n]);
                bytes.extend_from_slice(&buf[..n]);
            }
            let status = child.wait().await.unwrap();
            if self.hang_after {
                std::future::pending::<()>().await;
            }
            if let Some(error) = self.fail_after {
                return Err(RunnerError::Other(error.into()));
            }
            Ok(std::process::Output {
                status,
                stdout: bytes,
                stderr: Vec::new(),
            })
        }
        async fn kill(&self, _name: &str) -> Result<(), RunnerError> {
            Ok(())
        }
    }

    async fn prepare_in_shell(
        runner: &ShellRunner,
        prepare: &[&str],
        within: Duration,
    ) -> Result<(), Stopped> {
        let (store, cfg, _) = prepared_repo("prep-shell");
        let backend = RecordingBackend(std::sync::Arc::new(Recorded::default()));
        let mut environment = environment_for(&cfg, &store, Some(Path::new("/src/app")));
        environment.prepare = prepare.iter().map(|step| step.to_string()).collect();
        run_preparation(
            &backend,
            runner,
            &environment,
            ("tracon-prep-x", "tracon-prep-cache-x"),
            "tracon-p-x",
            tokio::time::Instant::now() + within,
            &RunToCompletion,
            "no check was run",
            Purpose::Check,
        )
        .await
    }

    /// A preparation's steps run in one sandbox, so its trees are sent in
    /// and taken back once, and its own time bounds that take-back.
    #[tokio::test]
    async fn every_step_runs_in_one_sandbox() {
        let runner = ShellRunner::default();
        prepare_in_shell(
            &runner,
            &["printf 'no newline'", "echo two >&2", "test -n \"$HOME\""],
            Duration::from_secs(30),
        )
        .await
        .unwrap_or_else(|stopped| panic!("{stopped}"));
        assert_eq!(*runner.names.lock().unwrap(), vec!["tracon-p-x-p"]);
        let deadlines = runner.deadlines.lock().unwrap();
        assert!(deadlines[0].is_some(), "the run carries its deadline");
    }

    /// The failing step is named, with its own exit status and only what it
    /// printed; the steps after it never run.
    #[tokio::test]
    async fn a_failing_step_is_named_with_its_own_output() {
        let runner = ShellRunner::default();
        let stopped = prepare_in_shell(
            &runner,
            &[
                "echo first-step",
                "echo second-step; echo 'error: it broke' >&2; exit 3",
                "echo third-step",
            ],
            Duration::from_secs(30),
        )
        .await
        .unwrap_err();
        let Stopped::Unprepared(failure) = stopped else {
            panic!("a failed step leaves the candidate unprepared");
        };
        assert_eq!(
            failure.command.as_deref(),
            Some("echo second-step; echo 'error: it broke' >&2; exit 3")
        );
        assert_eq!(failure.exit, Some(3));
        assert!(failure.output.contains("second-step"), "{failure:?}");
        assert!(failure.output.contains("error: it broke"), "{failure:?}");
        assert!(!failure.output.contains("first-step"), "{failure:?}");
        assert!(!failure.output.contains("third-step"), "{failure:?}");
        assert!(!failure.output.contains("::prepare-step:"), "{failure:?}");
        assert_eq!(runner.names.lock().unwrap().len(), 1);
    }

    /// A run that fails once it has started a step names that step; one
    /// that fails once every step finished says so instead.
    #[tokio::test]
    async fn a_run_that_fails_names_how_far_it_got() {
        let runner = ShellRunner {
            fail_after: Some("the sandbox is gone"),
            ..Default::default()
        };
        let stopped =
            prepare_in_shell(&runner, &["true", "false", "true"], Duration::from_secs(30))
                .await
                .unwrap_err();
        let Stopped::Unprepared(failure) = stopped else {
            panic!("unprepared");
        };
        assert_eq!(failure.command.as_deref(), Some("false"));
        assert!(
            failure.message.contains("the sandbox is gone"),
            "{failure:?}"
        );

        let stopped = prepare_in_shell(&runner, &["true", "true"], Duration::from_secs(30))
            .await
            .unwrap_err();
        let Stopped::Unprepared(failure) = stopped else {
            panic!("unprepared");
        };
        assert_eq!(failure.command, None);
        assert!(
            failure.message.starts_with("its steps finished, but"),
            "{failure:?}"
        );
    }

    /// Time that runs out while the trees come back is said to have; time
    /// that runs out in a step is the preparation's time limit, as before.
    #[tokio::test]
    async fn running_out_of_time_says_where() {
        let runner = ShellRunner {
            hang_after: true,
            ..Default::default()
        };
        let stopped = prepare_in_shell(&runner, &["true"], Duration::from_millis(500))
            .await
            .unwrap_err();
        let Stopped::Unprepared(failure) = stopped else {
            panic!("unprepared: {stopped}");
        };
        assert!(
            failure
                .message
                .contains("its steps finished, but its trees did not come back"),
            "{failure:?}"
        );

        let runner = ShellRunner::default();
        let stopped = prepare_in_shell(&runner, &["true", "sleep 2"], Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(stopped, Stopped::TimedOut), "{stopped}");
    }
}
