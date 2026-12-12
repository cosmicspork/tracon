//! The Claude Code adapter against a fake harness speaking the same
//! stream-json and control protocol on real pipes.
//!
//! The cases mirror `adapter.rs` deliberately: both adapters feed the same
//! supervisor, the same policy layer and the same queue, so what matters is
//! that a permission round-trip, a turn result and a version mismatch behave
//! identically whichever harness produced them.

#[path = "support/mod.rs"]
mod support;
use support::events::{drain_until, next_permission};
use support::state;

use tracon::adapter::{
    claude::ClaudeAdapter, AdapterError, HarnessAdapter, HarnessEvent, LaunchSpec, PermissionReply,
};
use tracon::config::{Config, ModelDecl, Provider, SHAPE_ANTHROPIC};
use tracon::gateway::model::harness_wiring;
use tracon::runner::{local::LocalRunner, Runner, RunnerCommand};

struct FakeRunner;

#[async_trait::async_trait]
impl Runner for FakeRunner {
    async fn spawn(
        &self,
        mut cmd: RunnerCommand,
    ) -> Result<tracon::runner::Spawned, tracon::runner::RunnerError> {
        // Keep the flags: the argv the adapter built is part of what is under
        // test, and the fake reads --session-id and --model out of it.
        cmd.argv[0] = env!("CARGO_BIN_EXE_fake_claude").to_string();
        cmd.workdir = None;
        LocalRunner.spawn(cmd).await
    }

    async fn run_capture(
        &self,
        _cmd: RunnerCommand,
    ) -> Result<std::process::Output, tracon::runner::RunnerError> {
        Ok(std::process::Output {
            status: Default::default(),
            stdout: b"2.1.295 (Claude Code)\n".to_vec(),
            stderr: Vec::new(),
        })
    }

    async fn kill(&self, _name: &str) -> Result<(), tracon::runner::RunnerError> {
        Ok(())
    }
}

fn spec() -> LaunchSpec {
    spec_env(Vec::new())
}

/// Environment for the *child*, never the test process: these tests run in
/// parallel threads, and `set_var` in one would reach every launch in flight.
fn spec_env(env: Vec<(String, String)>) -> LaunchSpec {
    LaunchSpec {
        secret_env: Default::default(),
        cwd_in_runner: "/work".into(),
        model: "opus".into(),
        container_name: "tracon-h-test".into(),
        harness_home: "/root".into(),
        mcp_servers: vec![serde_json::json!({
            "type": "http",
            "name": "tracon",
            "url": "http://gw:7421/mcp/s1",
            "headers": [{ "name": "Authorization", "value": "Bearer tok" }],
        })],
        tools: Vec::new(),
        subagents: false,
        subagent_limits: Default::default(),
        env,
        system_prompt_file: None,
        resume: None,
        labels: Default::default(),
    }
}

/// Its version is the one the harness bundle's manifest names for `claude`.
#[test]
fn its_version_is_the_bundles_claude() {
    assert_eq!(
        ClaudeAdapter::new("2.1.295").bundle_component(),
        Some("claude")
    );
}

#[tokio::test]
async fn launch_prompt_permission_and_turn_result() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    assert!(!handle.harness_session_id().is_empty());

    let turn = tokio::spawn(async move { handle.prompt("do the thing".into()).await });

    let mut seen = Vec::new();
    let ev = next_permission(&mut rx, &mut seen).await;
    assert!(
        seen.contains(&"chunk:working on it".to_string()),
        "{seen:?}"
    );
    assert!(
        seen.contains(&"thought:considering it".to_string()),
        "{seen:?}"
    );
    assert!(seen.iter().any(|s| s.starts_with("tool_call:")), "{seen:?}");
    // The read never asked, so the node is told it ran on the harness's say,
    // ahead of its result and normalized as an ask for it would have been.
    let read = seen.iter().position(|s| s == "decided:read");
    let result = seen.iter().position(|s| s == "tool_update:completed");
    assert!(read.is_some() && read < result, "{seen:?}");

    let HarnessEvent::Permission { request, reply } = ev else {
        unreachable!()
    };
    // The queue renders this, so it has to say what would actually happen.
    assert_eq!(request.title, "Bash: git status");
    assert_eq!(request.action, "bash");
    assert_eq!(request.kind.as_deref(), Some("execute"));
    assert_eq!(request.resource, None);
    assert_eq!(request.command.as_deref(), Some("git status"));
    // Exactly the two option ids the supervisor and the policy layer assume.
    let ids: Vec<&str> = request
        .options
        .iter()
        .map(|o| o.option_id.as_str())
        .collect();
    assert_eq!(ids, vec!["allow_once", "reject_once"]);

    reply
        .send(PermissionReply::Selected("allow_once".into()))
        .unwrap();

    let result = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
        .await
        .expect("the turn ended")
        .unwrap()
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    // The CLI reports no total; the budget must still be charged.
    assert_eq!(result.usage.charged(), 15024);

    let mut after = Vec::new();
    drain_until(&mut rx, &mut after, "tool_update:completed").await;
    assert!(
        after.contains(&"tool_update:completed".to_string()),
        "{after:?}"
    );
    // The call that asked is not reported again as one that did not.
    assert!(
        !after.iter().any(|s| s.starts_with("decided:")),
        "{after:?}"
    );
}

#[tokio::test]
async fn denying_a_permission_fails_the_tool_call() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let turn = tokio::spawn(async move { handle.prompt("do it".into()).await });

    let mut seen = Vec::new();
    let ev = next_permission(&mut rx, &mut seen).await;
    let HarnessEvent::Permission { reply, .. } = ev else {
        unreachable!()
    };
    reply
        .send(PermissionReply::Selected("reject_once".into()))
        .unwrap();

    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), turn).await;
    let mut after = Vec::new();
    drain_until(&mut rx, &mut after, "tool_update:failed").await;
    assert!(
        after.contains(&"tool_update:failed".to_string()),
        "{after:?}"
    );
}

/// A permission that expires is a deny, never a silent allow: the supervisor
/// drops the reply channel, and the harness must still be told.
#[tokio::test]
async fn an_expired_permission_denies_rather_than_hanging() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let turn = tokio::spawn(async move { handle.prompt("do it".into()).await });

    let mut seen = Vec::new();
    let ev = next_permission(&mut rx, &mut seen).await;
    let HarnessEvent::Permission { reply, .. } = ev else {
        unreachable!()
    };
    drop(reply);

    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), turn).await;
    let mut after = Vec::new();
    drain_until(&mut rx, &mut after, "tool_update:failed").await;
    assert!(
        after.contains(&"tool_update:failed".to_string()),
        "{after:?}"
    );
}

/// This layer is the one most likely to break silently, so it fails closed:
/// the pin is checked against the harness's own report, not only a
/// `--version` call that may have run against a different image.
///
/// The CLI reports itself only in the init frame, and the pinned CLI emits
/// that frame only after the first user message, so the refusal lands on the
/// first turn rather than on the launch.
#[tokio::test]
async fn a_version_the_node_did_not_pin_refuses_the_first_turn() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let spec = spec_env(vec![("FAKE_CLAUDE_VERSION".into(), "2.0.1".into())]);
    let (handle, _rx) = a.launch(&FakeRunner, spec).await.unwrap();
    let err = match handle.prompt("do the thing".into()).await {
        Ok(_) => panic!("an unpinned version must not run a turn"),
        Err(e) => e,
    };
    match err {
        AdapterError::VersionMismatch { found, pinned } => {
            assert_eq!(found, "2.0.1");
            assert_eq!(pinned, "2.1.295");
        }
        other => panic!("expected a version mismatch, got {other}"),
    }
}

/// A session whose MCP server did not connect has no tools, and would fail in
/// a way that looks like the model being unhelpful rather than a broken node.
#[tokio::test]
async fn an_unreachable_mcp_server_refuses_the_first_turn() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let spec = spec_env(vec![("FAKE_CLAUDE_MCP_STATUS".into(), "failed".into())]);
    let (handle, mut rx) = a.launch(&FakeRunner, spec).await.unwrap();
    let err = match handle.prompt("do the thing".into()).await {
        Ok(_) => panic!("a session with no tools must not run a turn"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("MCP"), "{err}");
    // The harness is ended rather than driven: the stream closes.
    let exited = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(ev) = rx.recv().await {
            if matches!(ev, HarnessEvent::Exited { .. }) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(exited, "the refused harness was not ended");
}

/// The session id the node wrote on the row and the one the harness uses have
/// to be the same string, or a resumed session cannot be found again.
#[tokio::test]
async fn the_node_chooses_the_session_id() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, _rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let id = handle.harness_session_id();
    assert!(uuid::Uuid::parse_str(id).is_ok(), "{id} is not a uuid");
}

fn resumed(env: Vec<(String, String)>) -> LaunchSpec {
    let mut spec = spec_env(env);
    spec.resume = Some(tracon::adapter::Resume {
        harness_session_id: "0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".into(),
        last_seq: 0,
    });
    spec
}

/// A reopened session carries on under the conversation id it was recorded
/// under, not a new one the node would have to write on the row again.
#[tokio::test]
async fn a_reopened_session_carries_on_its_own_conversation() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    assert!(a.reopens() && a.compacts());
    let (handle, mut rx) = a.launch(&FakeRunner, resumed(Vec::new())).await.unwrap();
    assert_eq!(
        handle.harness_session_id(),
        "0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"
    );
    let turn = tokio::spawn(async move { handle.prompt("what did you change?".into()).await });
    let mut seen = Vec::new();
    let HarnessEvent::Permission { reply, .. } = next_permission(&mut rx, &mut seen).await else {
        unreachable!()
    };
    reply
        .send(PermissionReply::Selected("allow_once".into()))
        .unwrap();
    let r = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
        .await
        .expect("the turn finished")
        .unwrap()
        .unwrap();
    assert_eq!(r.stop_reason, "end_turn");
}

/// A conversation the CLI has no record of fails the first turn saying so,
/// rather than as a turn that merely ended in error.
#[tokio::test]
async fn a_conversation_the_harness_has_no_record_of_fails_as_gone() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let spec = resumed(vec![("FAKE_CLAUDE_NO_CONVERSATION".into(), "1".into())]);
    let (handle, _rx) = a.launch(&FakeRunner, spec).await.unwrap();
    match handle.prompt("hello again".into()).await {
        Err(AdapterError::ConversationGone(why)) => {
            assert!(why.contains("No conversation found"), "{why}")
        }
        Err(other) => panic!("expected the conversation to be gone, got {other}"),
        Ok(r) => panic!("expected the conversation to be gone, got a turn: {r:?}"),
    }
}

/// `/compact` is the CLI's own compaction: a turn of its own, whose start is
/// told as it begins and whose summary reaches the supervisor as the event
/// automatic compaction is recorded from.
#[tokio::test]
async fn compacting_runs_the_harnesss_own_compaction_and_tells_its_summary() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let r = tokio::time::timeout(std::time::Duration::from_secs(5), handle.compact())
        .await
        .expect("the compaction finished")
        .unwrap();
    assert_eq!(r.stop_reason, "end_turn");
    // Its result counts none of the summary requests: unreported, not zero.
    assert!(r.unreported, "{r:?}");
    let deadline = tokio::time::Instant::now() + support::events::DEADLINE;
    let mut started = Vec::new();
    let compacted = loop {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("a compaction event")
            .expect("the harness is still there");
        if let HarnessEvent::Other(v) = ev {
            if v["sessionUpdate"] == "context_compacting" {
                started.push(v);
            } else if v["sessionUpdate"] == "context_compacted" {
                break v;
            }
        }
    };
    assert_eq!(started.len(), 1, "told once, before it ended: {started:?}");
    // The CLI's status does not say why it compacts.
    assert!(started[0]["trigger"].is_null(), "{started:?}");
    assert_eq!(compacted["trigger"], "manual");
    assert_eq!(compacted["tokensBefore"], 48000);
    assert_eq!(compacted["tokensAfter"], 3100);
    assert_eq!(
        compacted["summary"],
        "The ledger table is written; the view is next."
    );
}

/// A sub-agent is shown as what it is: its calls under the call that
/// started it, its words kept out of the session's, and its standing told
/// as it works and as it ends.
#[tokio::test]
async fn a_sub_agents_calls_nest_under_its_agent_call() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        handle.prompt("delegate".into()),
    )
    .await
    .expect("the turn ended")
    .unwrap();
    assert_eq!(r.stop_reason, "end_turn");
    let mut calls = Vec::new();
    let mut chunks = Vec::new();
    let mut standing = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            HarnessEvent::ToolCall(c) => calls.push(c),
            HarnessEvent::MessageChunk { text, .. } => chunks.push(text),
            HarnessEvent::Other(v) if v["sessionUpdate"] == "subagent" => standing.push(v),
            _ => {}
        }
    }
    let grep = calls.iter().find(|c| c.title == "Grep").expect("its call");
    assert_eq!(grep.parent_tool_call_id.as_deref(), Some("toolu_a"));
    let agent = calls.iter().find(|c| c.title == "Agent").expect("the call");
    assert_eq!(agent.parent_tool_call_id, None);
    assert!(chunks.is_empty(), "its words are its own: {chunks:?}");

    let first = &standing[0];
    assert_eq!(first["subagentId"], "toolu_a");
    assert_eq!(first["name"], "Find the ledger");
    assert_eq!(first["agentType"], "Explore");
    assert_eq!(first["status"], "working");
    let working = &standing[standing.len() - 2];
    assert_eq!(working["model"], "claude-haiku-5-5");
    assert_eq!(working["lastActivity"], "Grep");
    // One request per message, however many lines carried it.
    assert_eq!(working["usage"]["requests"], 2);
    assert_eq!(working["usage"]["inputTokens"], 600);
    let last = standing.last().unwrap();
    assert_eq!(last["status"], "done");
    // The CLI's own totals at the end.
    assert_eq!(last["usage"]["inputTokens"], 655);
    assert_eq!(last["usage"]["outputTokens"], 45);
    assert_eq!(last["usage"]["cachedReadTokens"], 2000);
}

#[tokio::test]
async fn a_session_takes_more_than_one_turn() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, mut rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let handle = std::sync::Arc::new(handle);

    for round in 0..2 {
        let h = handle.clone();
        let turn = tokio::spawn(async move { h.prompt(format!("round {round}")).await });
        let mut seen = Vec::new();
        let ev = next_permission(&mut rx, &mut seen).await;
        let HarnessEvent::Permission { reply, .. } = ev else {
            unreachable!()
        };
        reply
            .send(PermissionReply::Selected("allow_once".into()))
            .unwrap();
        let r = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
            .await
            .unwrap_or_else(|_| panic!("round {round} never finished"))
            .unwrap()
            .unwrap();
        assert_eq!(r.stop_reason, "end_turn");
    }
}

/// Claude Code's stream-json carries no version field today, so absence means
/// the revision these shapes were read from. A CLI that starts naming another
/// one is refused with both sides in the reason rather than decoded on the
/// chance that nothing moved.
#[tokio::test]
async fn a_stream_json_revision_the_node_does_not_speak_refuses_the_first_turn() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let spec = spec_env(vec![("FAKE_CLAUDE_PROTOCOL".into(), "4".into())]);
    let (handle, _rx) = a.launch(&FakeRunner, spec).await.unwrap();
    let err = match handle.prompt("do the thing".into()).await {
        Ok(_) => panic!("an unsupported protocol must not run a turn"),
        Err(e) => e,
    };
    assert!(
        matches!(err, AdapterError::IncompatibleProtocol { .. }),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        "harness claude reports claude-stream-json protocol 4; this node supports 1"
    );
}

/// What a compatible handshake leaves behind for the session row.
#[tokio::test]
async fn a_compatible_handshake_reports_what_it_ran() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    let (handle, _rx) = a.launch(&FakeRunner, spec()).await.unwrap();
    let compat = handle.compat();
    assert_eq!(compat.agent, "claude");
    assert_eq!(compat.version, "2.1.295");
    assert_eq!(compat.protocol, "claude-stream-json/1");
}

/// A `probe_models` no longer ignores its wiring: an anthropic-shaped
/// provider's declared models come back as-is, bare ids rather than
/// `provider/id` — Claude Code's `--model` forwards `spec.model` verbatim, so
/// there is no addressing prefix to add.
#[tokio::test]
async fn probe_models_reflects_declared_anthropic_models() {
    state::isolate();
    let mut cfg = Config::default();
    cfg.providers.clear();
    cfg.providers.insert(
        "anthropic".into(),
        Provider {
            credential: "anthropic".into(),
            upstream: "https://api.anthropic.com".into(),
            shape: SHAPE_ANTHROPIC.into(),
            models: vec![ModelDecl {
                id: "claude-x".into(),
                name: "Claude X".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    let wiring = harness_wiring(
        &cfg,
        "gw",
        "tok",
        |_, _| true,
        tracon::catalogue::merged_union,
    );

    let a = ClaudeAdapter::new("2.1.295");
    let models = a.probe_models(&FakeRunner, &wiring).await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].value, "claude-x");
    assert_eq!(models[0].name, "Claude X");
}

/// No anthropic-shaped provider with declared models: the fixed alias list
/// comes back unchanged, exactly as it did before this adapter read its
/// wiring at all.
#[tokio::test]
async fn probe_models_offers_no_claude_model_without_an_anthropic_list() {
    state::isolate();
    // No fixed alias list stands in for what the account can use (#1318).
    let empty = tracon::gateway::model::Wiring::default();
    let a = ClaudeAdapter::new("2.1.295");
    let models = a.probe_models(&FakeRunner, &empty).await.unwrap();
    assert!(models.is_empty(), "{models:?}");
}

/// A harness killed in the middle of a turn (as the OOM killer does) fails
/// that turn as a death, says how it died, and takes no other turn: a prompt
/// after it fails at once instead of waiting for a `result` nothing will send.
#[tokio::test]
async fn a_harness_killed_mid_turn_fails_its_turn_as_dead_and_takes_no_other() {
    state::isolate();
    let a = ClaudeAdapter::new("2.1.295");
    assert!(a.restorable());
    let (handle, mut rx) = a
        .launch(
            &FakeRunner,
            spec_env(vec![("FAKE_CLAUDE_DIE_MID_TURN".into(), "1".into())]),
        )
        .await
        .unwrap();
    let first = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        handle.prompt("run the tests".into()),
    )
    .await
    .expect("the turn ended with the process");
    assert!(
        matches!(first, Err(AdapterError::HarnessDied(_))),
        "{first:?}"
    );

    let mut called = None;
    let exited = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(ev) = rx.recv().await {
            match ev {
                HarnessEvent::ToolCall(call) => called = Some(call.title),
                HarnessEvent::Exited { code, cause } => return Some((code, cause)),
                _ => {}
            }
        }
        None
    })
    .await
    .expect("the exit came")
    .expect("the stream said it exited");
    assert_eq!(called.as_deref(), Some("Bash"));
    let (code, cause) = exited;
    assert_eq!(code, Some(137));
    assert_eq!(cause.signal, Some(9));
    assert_eq!(
        cause.describe(code),
        "killed by SIGKILL (exit 137); the runtime did not report it as out of memory, so the cause is unknown"
    );

    let second = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        handle.prompt("are you there?".into()),
    )
    .await
    .expect("a prompt on a dead harness fails at once");
    assert!(
        matches!(second, Err(AdapterError::HarnessDied(_))),
        "{second:?}"
    );
    // Its conversation can be carried on by a new process.
    assert_eq!(
        handle.resume_point().map(|r| r.harness_session_id),
        Some(handle.harness_session_id().to_string())
    );
}
