//! The binary in protocol mode, driven as the node drives it: JSON-RPC over
//! its stdio, answering its permission requests.

mod support;

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use acp::rpc::{Incoming, Peer};
use acp::types::{
    methods, ContentBlock, LoadSessionParams, NewSessionParams, NewSessionResult,
    PermissionOutcome, PromptParams, PromptResult, RequestPermissionParams,
    RequestPermissionResult, SessionIdParams,
};
use axum::http::StatusCode;
use serde_json::{json, Value};
use support::{answer, measured_call, serve, sse, tool_call, tool_calls, Reply};
use tracon_agent::compact::SUMMARY_HEADER;
use tracon_agent::hashline;
use tracon_agent::journal::OUTCOME_UNKNOWN;

/// What the node saw, in the order it arrived.
#[derive(Debug, Clone)]
enum Seen {
    Update(Value),
    Permission(Box<RequestPermissionParams>),
}

struct Node {
    peer: Peer,
    seen: Arc<Mutex<Vec<Seen>>>,
    child: tokio::process::Child,
    init: Value,
}

/// Starts the agent and answers its permission requests: edits are declined,
/// everything else allowed.
async fn start(base: &str, events: &std::path::Path) -> Node {
    start_with(base, events, &[]).await
}

async fn start_with(base: &str, events: &std::path::Path, extra: &[&str]) -> Node {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon-agent"))
        .args([
            "--base-url",
            base,
            "--model",
            "fake",
            "--api-key-env",
            "FAKE_KEY",
        ])
        .arg("--events")
        .arg(events)
        .args(extra)
        .env("FAKE_KEY", "sekrit")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (peer, mut incoming, read) = Peer::new(
        Box::new(child.stdin.take().unwrap()),
        Box::new(child.stdout.take().unwrap()),
    );
    tokio::spawn(read);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Some(m) = incoming.recv().await {
            match m {
                Incoming::Notification { method, params } => {
                    assert_eq!(method, methods::SESSION_UPDATE);
                    log.lock().unwrap().push(Seen::Update(params));
                }
                Incoming::Request {
                    method,
                    params,
                    reply,
                    ..
                } => {
                    assert_eq!(method, methods::SESSION_REQUEST_PERMISSION);
                    let p: RequestPermissionParams = serde_json::from_value(params).unwrap();
                    let option = if p.tool_call.kind.as_deref() == Some("edit") {
                        "reject_once"
                    } else {
                        "allow_once"
                    };
                    log.lock().unwrap().push(Seen::Permission(Box::new(p)));
                    // A refusal says why, as the node's policy does.
                    let message = (option == "reject_once")
                        .then(|| "the node's policy refused this (rule `no-edits`)".to_string());
                    let _ = reply.send(Ok(json!(RequestPermissionResult {
                        outcome: PermissionOutcome::Selected {
                            option_id: option.into()
                        },
                        message,
                    })));
                }
            }
        }
    });
    let init: Value = peer
        .request(methods::INITIALIZE, &acp::types::InitializeParams::node())
        .await
        .unwrap();
    assert_eq!(init["protocolVersion"], 1);
    assert_eq!(init["agentInfo"]["name"], "tracon-agent");
    Node {
        peer,
        seen,
        child,
        init,
    }
}

async fn new_session(node: &Node, cwd: &std::path::Path) -> String {
    let r: NewSessionResult = node
        .peer
        .request(
            methods::SESSION_NEW,
            &NewSessionParams {
                cwd: cwd.display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    r.session_id
}

fn prompt(session: &str, text: &str) -> PromptParams {
    PromptParams {
        session_id: session.into(),
        prompt: vec![ContentBlock::Text { text: text.into() }],
    }
}

#[tokio::test]
async fn every_tool_call_is_asked_and_a_declined_edit_never_lands() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("greet.py"), "print('hi')\n").unwrap();
    let edit = json!({"path": "greet.py", "edits": [
        {"op": "replace", "start": hashline::anchor(1, "print('hi')"), "text": "print('hello')"}
    ]});
    let (base, fake) = serve(vec![
        tool_call("c1", "read", json!({"path": "greet.py"})),
        tool_call("c2", "edit", edit),
        answer("I could not edit it."),
    ])
    .await;
    let events = dir.path().join(".events.jsonl");
    let node = start(&base, &events).await;
    let session = new_session(&node, dir.path()).await;

    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "fix greet.py"))
        .await
        .unwrap();

    assert_eq!(result.stop_reason, "end_turn");
    let usage = result.usage.unwrap();
    // 320 prompt tokens, 100 of them read from the cache.
    assert_eq!(usage.input_tokens, 220);
    assert_eq!(usage.cached_read_tokens, 100);
    assert_eq!(usage.output_tokens, 23);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("greet.py")).unwrap(),
        "print('hi')\n"
    );
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let declined = requests[2]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(declined["tool_call_id"], "c2");
    assert_eq!(
        declined["content"],
        "ERROR: the node's policy refused this (rule `no-edits`)"
    );

    let seen = node.seen.lock().unwrap().clone();
    // Each tool call is announced before it is asked about, and asked about
    // before anything says it ran.
    let position = |pred: &dyn Fn(&Seen) -> bool| seen.iter().position(pred).unwrap();
    for (id, final_status) in [("c1", "completed"), ("c2", "failed")] {
        let announced = position(&|s| {
            matches!(s, Seen::Update(u)
            if u["update"]["sessionUpdate"] == "tool_call" && u["update"]["toolCallId"] == id)
        });
        let asked =
            position(&|s| matches!(s, Seen::Permission(p) if p.tool_call.tool_call_id == id));
        let ended = position(&|s| {
            matches!(s, Seen::Update(u)
            if u["update"]["sessionUpdate"] == "tool_call_update"
                && u["update"]["toolCallId"] == id
                && u["update"]["status"] == final_status)
        });
        assert!(announced < asked && asked < ended, "{id}: {seen:#?}");
    }
    let asked: Vec<_> = seen
        .iter()
        .filter_map(|s| match s {
            Seen::Permission(p) => {
                Some((p.tool_call.kind.clone().unwrap(), p.tool_call.title.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("read".to_string(), "read greet.py".to_string()),
            ("edit".into(), "edit greet.py".into())
        ]
    );
    let seqs: Vec<u64> = seen
        .iter()
        .filter_map(|s| match s {
            Seen::Update(u) => u["seq"].as_u64(),
            _ => None,
        })
        .collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    assert!(seen.iter().any(|s| matches!(s, Seen::Update(u)
        if u["update"]["sessionUpdate"] == "agent_message_chunk"
            && u["update"]["content"]["text"] == "I could not edit it.")));

    // The events file mirrors every update with its seq.
    let mirrored: Vec<u64> = std::fs::read_to_string(&events)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|e| e["event"] == "update")
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(mirrored, seqs);
}

#[tokio::test]
async fn cancel_ends_the_turn_and_the_session_takes_the_next_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![
        answer("too late").after(Duration::from_secs(30)),
        answer("second"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let peer = node.peer.clone();
    let first_prompt = prompt(&session, "think hard");
    let first = tokio::spawn(async move {
        peer.request::<_, PromptResult>(methods::SESSION_PROMPT, &first_prompt)
            .await
    });
    let started = Instant::now();
    while fake.requests.lock().unwrap().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no request reached the model"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    node.peer
        .notify(
            methods::SESSION_CANCEL,
            &SessionIdParams {
                session_id: session.clone(),
            },
        )
        .await
        .unwrap();
    let first = first.await.unwrap().unwrap();
    assert_eq!(first.stop_reason, "cancelled");
    assert!(started.elapsed() < Duration::from_secs(10));

    let second: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "again"))
        .await
        .unwrap();
    assert_eq!(second.stop_reason, "end_turn");
    let requests = fake.requests.lock().unwrap();
    // The cancelled prompt stays in the conversation the model sees next.
    let users: Vec<_> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(users, ["think hard", "again"]);
}

#[tokio::test]
async fn under_the_node_a_turn_is_not_cut_at_the_standalone_limit() {
    // Twenty requests ended every turn of the first live session; under the
    // node a turn runs until the model answers.
    let dir = tempfile::tempdir().unwrap();
    let mut script: Vec<_> = (0..24)
        .map(|i| tool_call(&format!("c{i}"), "glob", json!({"pattern": "*"})))
        .collect();
    script.push(answer("done"));
    let (base, fake) = serve(script).await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "look around"))
        .await
        .unwrap();

    assert_eq!(result.stop_reason, "end_turn");
    assert_eq!(fake.requests.lock().unwrap().len(), 25);
}

fn updates(seen: &[Seen], kind: &str) -> Vec<Value> {
    seen.iter()
        .filter_map(|s| match s {
            Seen::Update(u) if u["update"]["sessionUpdate"] == kind => Some(u.clone()),
            _ => None,
        })
        .collect()
}

fn asked(seen: &[Seen]) -> usize {
    seen.iter()
        .filter(|s| matches!(s, Seen::Permission(_)))
        .count()
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "waited for {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_busy_upstream_is_asked_again_and_the_call_runs_once() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![
        Reply::error(StatusCode::SERVICE_UNAVAILABLE, "busy").header("retry-after", "1"),
        // Broken off before any answer text: nothing was shown, so it is asked again.
        Reply::cut_after(&[json!({"choices": [{"delta": {"reasoning_content": "hmm"}}]})]),
        tool_call("c1", "glob", json!({"pattern": "*"})),
        answer("done"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;
    let started = Instant::now();

    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "look"))
        .await
        .unwrap();

    assert_eq!(result.stop_reason, "end_turn");
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After was honoured"
    );
    assert_eq!(fake.requests.lock().unwrap().len(), 4);
    let seen = node.seen.lock().unwrap().clone();
    assert_eq!(asked(&seen), 1, "the call ran once");
    let retries = updates(&seen, "agent_retry");
    assert_eq!(retries.len(), 2, "{retries:#?}");
    assert_eq!(retries[0]["update"]["subtype"], "api_retry");
    assert_eq!(retries[0]["update"]["status"], 503);
    // Each model request reports its own usage, by the id the gateway sees.
    let requests: Vec<_> = updates(&seen, "usage_update")
        .iter()
        .map(|u| u["update"]["request"].clone())
        .collect();
    assert_eq!(requests[0]["requestId"], "req-c1");
    assert_eq!(requests[0]["inputTokens"], 100);
    assert_eq!(requests[1]["inputTokens"], 20);
    assert_eq!(requests[1]["cachedReadTokens"], 100);
}

#[tokio::test]
async fn an_answer_broken_off_after_text_is_kept_and_not_asked_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![
        Reply::cut_after(&[json!({"choices": [{"delta": {"content": "Half an ans"}}]})]),
        answer("whole"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let failed = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &prompt(&session, "explain"))
        .await;
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(
        fake.requests.lock().unwrap().len(),
        1,
        "text was shown: no retry"
    );

    let next: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "go on"))
        .await
        .unwrap();
    assert_eq!(next.stop_reason, "end_turn");
    let requests = fake.requests.lock().unwrap();
    let assistant: Vec<_> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .map(|m| m["content"].clone())
        .collect();
    assert_eq!(assistant, [json!("Half an ans")]);
}

#[tokio::test]
async fn malformed_calls_are_answered_without_asking_and_a_second_ends_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let raw = |id: &str| {
        sse(&[
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id,
            "type": "function", "function": {"name": "read", "arguments": "{\"path\": "}}]},
            "finish_reason": "tool_calls"}]}),
        ])
    };
    let (base, fake) = serve(vec![
        tool_call("c1", "nope", json!({})),
        tool_call("c2", "glob", json!({"pattern": "*"})),
        raw("c3"),
        raw("c4"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let result = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &prompt(&session, "read it"))
        .await;

    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("two malformed responses in a row"),
        "{error}"
    );
    assert!(error.contains("not valid JSON"), "{error}");
    let seen = node.seen.lock().unwrap().clone();
    assert_eq!(asked(&seen), 1, "only the well-formed glob was asked about");
    let failed: Vec<_> = updates(&seen, "tool_call_update")
        .iter()
        .filter(|u| u["update"]["status"] == "failed")
        .map(|u| u["update"]["toolCallId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(failed, ["c1", "c3", "c4"]);
    let requests = fake.requests.lock().unwrap();
    let corrected = requests[1]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(corrected["tool_call_id"], "c1");
    assert!(corrected["content"]
        .as_str()
        .unwrap()
        .contains("there is no tool `nope`"));
}

#[tokio::test]
async fn a_tool_result_the_model_wrote_itself_stops_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (base, _fake) = serve(vec![answer(
        "Done.\n<tool_response>{\"exit\": 0}</tool_response>",
    )])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let error = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &prompt(&session, "run tests"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("wrote a tool's result itself"), "{error}");
}

#[tokio::test]
async fn a_replaced_process_carries_the_session_on_from_its_journal() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join(".events.jsonl");
    let (base, fake) = serve(vec![
        tool_call("c1", "shell", json!({"command": "sleep 30"})),
        answer("carried on"),
    ])
    .await;
    let mut first = start(&base, &events).await;
    assert_eq!(first.init["agentCapabilities"]["loadSession"], true);
    let session = new_session(&first, dir.path()).await;
    let peer = first.peer.clone();
    let p = prompt(&session, "run the slow thing");
    tokio::spawn(async move {
        let _ = peer
            .request::<_, PromptResult>(methods::SESSION_PROMPT, &p)
            .await;
    });
    // The call is allowed and running when the process dies.
    let seen = first.seen.clone();
    wait_for("the call to start", || {
        updates(&seen.lock().unwrap(), "tool_call_update")
            .iter()
            .any(|u| u["update"]["status"] == "in_progress")
    })
    .await;
    let last_seq = updates(&first.seen.lock().unwrap(), "tool_call_update")
        .last()
        .unwrap()["seq"]
        .as_u64()
        .unwrap();
    first.child.kill().await.unwrap();

    let second = start(&base, &events).await;
    let _: Value = second
        .peer
        .request(
            methods::SESSION_LOAD,
            &LoadSessionParams {
                session_id: session.clone(),
                cwd: dir.path().display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    let result: PromptResult = second
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "carry on"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");

    // The node hears how the call ended, numbered after what it already has.
    let seen = second.seen.lock().unwrap().clone();
    let closed = &updates(&seen, "tool_call_update")[0];
    assert_eq!(closed["update"]["toolCallId"], "c1");
    assert_eq!(closed["update"]["status"], "failed");
    assert_eq!(closed["seq"].as_u64().unwrap(), last_seq + 1);
    assert!(
        updates(&seen, "tool_call").is_empty(),
        "c1 was already shown"
    );
    // The model is told the call's outcome is unknown, and is not run again.
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(messages[3]["content"], format!("ERROR: {OUTCOME_UNKNOWN}"));
    assert_eq!(messages[4]["content"], "carry on");
}

/// A session whose last turn ended cleanly, and whose process the node then
/// stopped (a suspension, an end), loads in a new process and takes the next
/// turn with the whole conversation, with nothing closed or shown again.
#[tokio::test]
async fn a_session_stopped_after_a_finished_turn_loads_and_carries_on() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join(".events.jsonl");
    let (base, fake) = serve(vec![answer("first answer"), answer("second answer")]).await;
    let mut first = start(&base, &events).await;
    let session = new_session(&first, dir.path()).await;
    let result: PromptResult = first
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "first question"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    first.child.kill().await.unwrap();

    let second = start(&base, &events).await;
    let _: Value = second
        .peer
        .request(
            methods::SESSION_LOAD,
            &LoadSessionParams {
                session_id: session.clone(),
                cwd: dir.path().display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    let result: PromptResult = second
        .peer
        .request(
            methods::SESSION_PROMPT,
            &prompt(&session, "second question"),
        )
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    let seen = second.seen.lock().unwrap().clone();
    assert!(
        updates(&seen, "tool_call_update").is_empty() && updates(&seen, "tool_call").is_empty(),
        "nothing was open to close: {seen:?}"
    );
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert_eq!(messages[3]["content"], "second question");
}

#[tokio::test]
async fn a_process_that_died_waiting_on_the_model_loses_nothing_said() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join(".events.jsonl");
    let (base, fake) = serve(vec![
        tool_call("c1", "glob", json!({"pattern": "*"})),
        tool_call("c2", "glob", json!({"pattern": "*.py"})).after(Duration::from_secs(30)),
        answer("here"),
    ])
    .await;
    let mut first = start(&base, &events).await;
    let session = new_session(&first, dir.path()).await;
    let peer = first.peer.clone();
    let p = prompt(&session, "survey");
    tokio::spawn(async move {
        let _ = peer
            .request::<_, PromptResult>(methods::SESSION_PROMPT, &p)
            .await;
    });
    let requests = fake.requests.clone();
    wait_for("the second request", || requests.lock().unwrap().len() == 2).await;
    first.child.kill().await.unwrap();

    let second = start(&base, &events).await;
    let _: Value = second
        .peer
        .request(
            methods::SESSION_LOAD,
            &LoadSessionParams {
                session_id: session.clone(),
                cwd: dir.path().display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    assert!(
        updates(&second.seen.lock().unwrap(), "tool_call_update").is_empty(),
        "nothing was left open"
    );
    let _: PromptResult = second
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "again"))
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    let roles: Vec<_> = requests[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
}

#[tokio::test]
async fn a_call_written_as_text_is_pointed_out_and_twice_ends_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let written = r#"<tool_call>{"name": "glob", "arguments": {"pattern": "*"}}</tool_call>"#;
    let (base, fake) = serve(vec![answer(written), answer(written)]).await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let error = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &prompt(&session, "list"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("written into the text"), "{error}");
    let requests = fake.requests.lock().unwrap();
    let reminder = requests[1]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(reminder["role"], "user");
    assert!(reminder["content"]
        .as_str()
        .unwrap()
        .starts_with("[harness]"));
}

#[tokio::test]
async fn an_upstream_that_asks_for_a_long_wait_ends_the_turn_instead() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![
        Reply::error(StatusCode::TOO_MANY_REQUESTS, "slow down").header("retry-after", "600"),
        answer("never"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;

    let error = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &prompt(&session, "go"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("429"), "{error}");
    assert_eq!(fake.requests.lock().unwrap().len(), 1);
}

/// The node is told of a compaction as it starts and when it is done, and a
/// process that replaces this one carries on the compacted conversation, not
/// the one before it.
#[tokio::test]
async fn a_compaction_is_reported_and_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join(".events.jsonl");
    let big: String = (0..600)
        .map(|i| format!("line {i:04} {}\n", "x".repeat(90)))
        .collect();
    std::fs::write(dir.path().join("big.txt"), big).unwrap();
    let (base, fake) = serve(vec![
        measured_call("c1", "read", json!({"path": "big.txt"})),
        answer("big.txt is 600 numbered lines."),
        answer("read it"),
        answer("ok"),
    ])
    .await;
    let window = ["--context-window", "24000"];
    let mut first = start_with(&base, &events, &window).await;
    let session = new_session(&first, dir.path()).await;
    let result: PromptResult = first
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "read big.txt"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    let seen = first.seen.lock().unwrap().clone();
    let compacted = updates(&seen, "context_compacted");
    assert_eq!(compacted.len(), 1, "{seen:#?}");
    let c = &compacted[0]["update"];
    assert_eq!(c["trigger"], "threshold");
    let kinds: Vec<&Value> = seen
        .iter()
        .filter_map(|s| match s {
            Seen::Update(u) => Some(&u["update"]["sessionUpdate"]),
            _ => None,
        })
        .filter(|k| k.as_str().is_some_and(|k| k.starts_with("context_compact")))
        .collect();
    assert_eq!(
        kinds,
        [&json!("context_compacting"), &json!("context_compacted")]
    );
    assert_eq!(
        updates(&seen, "context_compacting")[0]["update"]["trigger"],
        "threshold"
    );
    assert_eq!(c["summarisedMessages"], 3);
    assert_eq!(c["summary"], "big.txt is 600 numbered lines.");
    assert_eq!(c["contextWindow"], 24000);
    assert!(
        c["tokensBefore"].as_u64() > c["tokensAfter"].as_u64(),
        "{c}"
    );
    // The summariser's request is reported like any other, by its id, and
    // the turn's own count holds it too, so the node's two counts agree.
    let usage = updates(&seen, "usage_update");
    assert_eq!(usage.len(), 3);
    let requested: u64 = usage
        .iter()
        .map(|u| &u["update"]["request"])
        .map(|r| {
            r["inputTokens"].as_u64().unwrap()
                + r["cachedReadTokens"].as_u64().unwrap()
                + r["outputTokens"].as_u64().unwrap()
        })
        .sum();
    let turn = result.usage.as_ref().unwrap();
    assert!(requested > 0);
    assert_eq!(turn.total_tokens, requested);
    first.child.kill().await.unwrap();

    let second = start_with(&base, &events, &window).await;
    let _: Value = second
        .peer
        .request(
            methods::SESSION_LOAD,
            &LoadSessionParams {
                session_id: session.clone(),
                cwd: dir.path().display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    let _: PromptResult = second
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "next"))
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    let messages = requests[3]["messages"].as_array().unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert!(messages[1]["content"]
        .as_str()
        .unwrap()
        .starts_with(SUMMARY_HEADER));
    assert_eq!(messages[2]["content"], "read it");
    assert_eq!(messages[3]["content"], "next");
}

/// The operator's compaction, between turns: the conversation is summarised
/// though it is nowhere near a window, the node is told of it as of any
/// other, the answer carries the summary request's usage, and a process that
/// replaces this one carries on the compacted conversation.
#[tokio::test]
async fn a_compaction_on_request_summarises_and_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join(".events.jsonl");
    std::fs::write(dir.path().join("notes.txt"), "hello\n").unwrap();
    let (base, fake) = serve(vec![
        tool_call("c1", "read", json!({"path": "notes.txt"})),
        answer("notes.txt says hello."),
        answer("nothing else"),
        answer("The notes say hello."),
        answer("ok"),
    ])
    .await;
    let mut first = start(&base, &events).await;
    let session = new_session(&first, dir.path()).await;
    for text in ["read notes.txt", "anything else?"] {
        let _: PromptResult = first
            .peer
            .request(methods::SESSION_PROMPT, &prompt(&session, text))
            .await
            .unwrap();
    }
    let result: PromptResult = first
        .peer
        .request(
            methods::TRACON_COMPACT,
            &SessionIdParams {
                session_id: session.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    assert_eq!(result.extra["compacted"], true);
    // The summary request's, and only that: `answer`'s 120 in and 3 out.
    assert_eq!(result.usage.unwrap().total_tokens, 123);
    let seen = first.seen.lock().unwrap().clone();
    let compacted = updates(&seen, "context_compacted");
    assert_eq!(compacted.len(), 1, "{seen:#?}");
    assert_eq!(compacted[0]["update"]["trigger"], "manual");
    assert_eq!(compacted[0]["update"]["summary"], "The notes say hello.");
    first.child.kill().await.unwrap();

    let second = start(&base, &events).await;
    let _: Value = second
        .peer
        .request(
            methods::SESSION_LOAD,
            &LoadSessionParams {
                session_id: session.clone(),
                cwd: dir.path().display().to_string(),
                mcp_servers: Vec::new(),
            },
        )
        .await
        .unwrap();
    let _: PromptResult = second
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "next"))
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    let messages = requests[4]["messages"].as_array().unwrap();
    assert!(
        messages[1]["content"]
            .as_str()
            .unwrap()
            .starts_with(SUMMARY_HEADER),
        "{messages:#?}"
    );
    assert_eq!(messages.last().unwrap()["content"], "next");
}

/// Compacting is between turns: refused while a prompt holds the
/// conversation, and a session with nothing to compact says so rather than
/// failing.
#[tokio::test]
async fn a_compaction_on_request_waits_for_no_prompt_and_may_find_nothing_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![answer("slowly").after(Duration::from_millis(800))]).await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;
    let params = SessionIdParams {
        session_id: session.clone(),
    };
    let compact = || {
        node.peer
            .request::<_, PromptResult>(methods::TRACON_COMPACT, &params)
    };
    let nothing = compact().await.unwrap();
    assert_eq!(nothing.stop_reason, "end_turn");
    assert_eq!(nothing.extra["compacted"], false);

    let go = prompt(&session, "go");
    let running = node
        .peer
        .request::<_, PromptResult>(methods::SESSION_PROMPT, &go);
    let refused = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        compact().await
    };
    let (ran, refused) = tokio::join!(running, refused);
    assert_eq!(ran.unwrap().stop_reason, "end_turn");
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("a prompt is running"), "{refused}");
    assert_eq!(fake.requests.lock().unwrap().len(), 1);
    let seen = node.seen.lock().unwrap().clone();
    assert!(updates(&seen, "context_compacted").is_empty());
}

/// A long command's output reaches the node while it runs, as the call's
/// running updates, before its result.
#[tokio::test]
async fn a_running_commands_output_reaches_the_node_before_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let (base, _) = serve(vec![
        tool_call(
            "c1",
            "shell",
            json!({"command": "echo building; sleep 1.5; echo testing; sleep 1.5"}),
        ),
        answer("done"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;
    let _: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "build"))
        .await
        .unwrap();
    let seen = node.seen.lock().unwrap().clone();
    let updates: Vec<_> = updates(&seen, "tool_call_update")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    let running: Vec<_> = updates
        .iter()
        .filter_map(|u| u["rawOutput"].as_str())
        .collect();
    assert!(running.contains(&"building\n"), "{updates:#?}");
    assert!(running.contains(&"building\ntesting\n"), "{updates:#?}");
    let last = updates.last().unwrap();
    assert_eq!(last["status"], "completed");
}

/// A subagent's calls reach the node under the spawning call, with ids of
/// their own, and are asked about like the parent's; its requests count.
#[tokio::test]
async fn a_subagents_calls_reach_the_node_under_its_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let (base, _) = serve(vec![
        tool_call(
            "c1",
            "spawn",
            json!({"task": "list the files\nand say how many"}),
        ),
        tool_call("c2", "glob", json!({"pattern": "*"})),
        tool_call("c3", "finish", json!({"summary": "no files"})),
        answer("it found none"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;
    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "delegate"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    // The turn's usage holds the child's request too.
    assert_eq!(result.usage.unwrap().total_tokens, 110 * 3 + 123);

    let seen = node.seen.lock().unwrap().clone();
    let calls: Vec<_> = updates(&seen, "tool_call")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    assert_eq!(calls[0]["toolCallId"], "c1");
    assert_eq!(calls[0]["kind"], "think");
    assert_eq!(calls[0]["title"], "subagent: list the files");
    assert!(calls[0].get("parentToolCallId").is_none());
    assert_eq!(calls[1]["toolCallId"], "c1/c2");
    assert_eq!(calls[1]["parentToolCallId"], "c1");
    assert_eq!(calls[1]["title"], "[list the files] glob *");
    // Both asked, the child's under its parent.
    let asks: Vec<_> = seen
        .iter()
        .filter_map(|s| match s {
            Seen::Permission(p) => Some(p.tool_call.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(asks.len(), 2);
    assert_eq!(asks[1].tool_call_id, "c1/c2");
    assert_eq!(asks[1].parent_tool_call_id.as_deref(), Some("c1"));
    let results: Vec<_> = updates(&seen, "tool_call_update")
        .into_iter()
        .map(|u| u["update"].clone())
        .filter(|u| u["status"] == "completed")
        .collect();
    assert_eq!(results[0]["toolCallId"], "c1/c2");
    assert_eq!(results[1]["toolCallId"], "c1");
    assert_eq!(
        results[1]["rawOutput"]["output"],
        "{\"summary\":\"no files\"}"
    );
    // Each request reported by its id; the child's say nothing of the
    // parent's context.
    let usage: Vec<_> = updates(&seen, "usage_update")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    assert_eq!(usage.len(), 4);
    let child: Vec<_> = usage.iter().filter(|u| u["used"].is_null()).collect();
    assert_eq!(child.len(), 2);
    assert_eq!(child[0]["request"]["requestId"], "req-c2");
    // The sub-agent as it stands: working from its spawn, its last call and
    // its requests counted, and done when it returns.
    let standing: Vec<_> = updates(&seen, "subagent")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    let first = &standing[0];
    assert_eq!(first["subagentId"], "c1");
    assert_eq!(first["parentToolCallId"], "c1");
    assert_eq!(first["name"], "list the files");
    assert_eq!(first["status"], "working");
    assert!(standing.iter().any(|s| s["lastActivity"] == "glob"));
    let last = standing.last().unwrap();
    assert_eq!(last["status"], "done");
    assert_eq!(last["usage"]["requests"], 2);
    assert_eq!(last["lastActivity"], "glob");
}

/// The text of every message of a request the fake upstream received, in
/// order: what that agent's model was shown.
fn shown(request: &Value) -> String {
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A batch's sub-agent is named, works, returns, stays idle, and answers a
/// follow-up message with its result again; `wait` hands that result back.
#[tokio::test]
async fn a_batch_sub_agent_stays_and_answers_a_follow_up() {
    let dir = tempfile::tempdir().unwrap();
    let (base, fake) = serve(vec![
        tool_call(
            "c1",
            "spawn",
            json!({"context": "The repository is empty.", "tasks": [
                {"name": "Look", "agent_type": "explore", "task": "list the files", "blocking": true}
            ]}),
        ),
        tool_call("c2", "glob", json!({"pattern": "*"})),
        tool_call("c3", "finish", json!({"summary": "no files"})),
        tool_calls(&[
            ("c4", "message", json!({"to": "look", "text": "and the hidden ones?"})),
            ("c5", "wait", json!({"names": ["look"]})),
        ]),
        tool_call("c6", "finish", json!({"summary": "none hidden either"})),
        answer("nothing there"),
        // The operator's own follow-up, between turns.
        tool_call("c7", "finish", json!({"summary": "still nothing"})),
        answer("noted"),
    ])
    .await;
    let node = start(&base, &dir.path().join(".events.jsonl")).await;
    let session = new_session(&node, dir.path()).await;
    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "survey"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    // Every request is the turn's: the root's three and the sub-agent's three.
    assert_eq!(result.usage.unwrap().total_tokens, 110 * 5 + 123);

    let requests = fake.requests.lock().unwrap().clone();
    // The sub-agent starts from the shared context and its task.
    assert!(
        shown(&requests[1]).contains("The repository is empty.\n\n# Your task\n\nlist the files")
    );
    // The follow-up starts it again, in its own conversation.
    let again = shown(&requests[4]);
    assert!(again.contains("list the files"), "{again}");
    assert!(
        again.contains("[message from the agent that started you] and the hidden ones?"),
        "{again}"
    );

    let seen = node.seen.lock().unwrap().clone();
    let results: Vec<_> = updates(&seen, "tool_call_update")
        .into_iter()
        .map(|u| u["update"].clone())
        .filter(|u| u["status"] == "completed")
        .collect();
    let spawned = results.iter().find(|u| u["toolCallId"] == "c1").unwrap();
    let out: Value =
        serde_json::from_str(spawned["rawOutput"]["output"].as_str().unwrap()).unwrap();
    assert_eq!(out["results"][0]["name"], "look");
    assert_eq!(out["results"][0]["result"]["summary"], "no files");
    let waited = results.iter().find(|u| u["toolCallId"] == "c5").unwrap();
    assert!(waited["rawOutput"]["output"]
        .as_str()
        .unwrap()
        .contains("none hidden either"));
    // Its call nests under it, by its own key.
    let calls: Vec<_> = updates(&seen, "tool_call")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    let glob = calls
        .iter()
        .find(|c| c["toolCallId"] == "c1/look/c2")
        .unwrap();
    assert_eq!(glob["parentToolCallId"], "c1/look");

    let standing: Vec<_> = updates(&seen, "subagent")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    assert!(standing
        .iter()
        .all(|s| s["subagentId"] == "c1/look" && s["parentToolCallId"] == "c1"));
    assert_eq!(standing[0]["agentType"], "explore");
    let statuses: Vec<&str> = standing
        .iter()
        .map(|s| s["status"].as_str().unwrap())
        .collect();
    let mut changes = statuses.clone();
    changes.dedup();
    assert_eq!(
        changes,
        ["working", "idle", "working", "idle"],
        "{statuses:?}"
    );
    assert_eq!(standing.last().unwrap()["usage"]["requests"], 3);
    let messages: Vec<_> = updates(&seen, "subagent_message")
        .into_iter()
        .map(|u| u["update"].clone())
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["from"], Value::Null);
    assert_eq!(messages[0]["to"], "look");
    assert_eq!(messages[0]["toId"], "c1/look");

    // The operator writes to it between turns: it starts again on its own,
    // and its result reaches the session with the next prompt.
    let sent: Value = node
        .peer
        .request(
            methods::TRACON_SUBAGENT_MESSAGE,
            &acp::types::SubagentMessageParams {
                session_id: session.clone(),
                subagent_id: "c1/look".into(),
                text: "check once more".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(sent["to"], "look");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let idle = updates(&node.seen.lock().unwrap(), "subagent")
            .iter()
            .filter(|u| u["update"]["status"] == "idle")
            .count();
        if idle == 3 {
            break;
        }
        assert!(Instant::now() < deadline, "it never answered");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let requests = fake.requests.lock().unwrap().clone();
    assert!(shown(&requests[6]).contains("[message from the operator] check once more"));
    let _: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "anything new?"))
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap().clone();
    assert!(
        shown(&requests[7]).contains("[result from `look`] {\"summary\":\"still nothing\"}"),
        "{}",
        shown(&requests[7])
    );
    // A name it does not have is refused, and stopping it ends only it.
    let refused = node
        .peer
        .request::<_, Value>(
            methods::TRACON_SUBAGENT_STOP,
            &acp::types::SubagentStopParams {
                session_id: session.clone(),
                subagent_id: "nobody".into(),
            },
        )
        .await;
    assert!(refused.is_err());
}

/// A sub-agent is told to wrap up at its request budget and stopped at half
/// as many again, with what it last said passed on.
#[tokio::test]
async fn a_sub_agent_wraps_up_at_its_budget_and_is_stopped_past_it() {
    let dir = tempfile::tempdir().unwrap();
    let said = |id: &str| {
        let mut r = tool_call(id, "glob", json!({"pattern": "*"}));
        r.body = r.body.replacen(
            "{\"delta\":{\"tool_calls\"",
            "{\"delta\":{\"content\":\"still looking\",\"tool_calls\"",
            1,
        );
        r
    };
    let (base, fake) = serve(vec![
        tool_call(
            "c1",
            "spawn",
            json!({"context": "c", "tasks": [{"name": "slow", "task": "look", "blocking": true}]}),
        ),
        said("c2"),
        said("c3"),
        said("c4"),
        answer("it ran out"),
    ])
    .await;
    let node = start_with(
        &base,
        &dir.path().join(".events.jsonl"),
        &["--subagent-requests", "2"],
    )
    .await;
    let session = new_session(&node, dir.path()).await;
    let result: PromptResult = node
        .peer
        .request(methods::SESSION_PROMPT, &prompt(&session, "go"))
        .await
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    let requests = fake.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 5);
    assert!(!shown(&requests[2]).contains("this task's budget"));
    assert!(shown(&requests[3]).contains("You have made 2 model requests, this task's budget"));
    let seen = node.seen.lock().unwrap().clone();
    let spawned = updates(&seen, "tool_call_update")
        .into_iter()
        .map(|u| u["update"].clone())
        .find(|u| u["toolCallId"] == "c1" && u["status"] == "completed")
        .unwrap();
    let output = spawned["rawOutput"]["output"].as_str().unwrap();
    assert!(
        output.contains("stopped at one and a half times its request budget"),
        "{output}"
    );
    assert!(output.contains("still looking"), "{output}");
    let last = updates(&seen, "subagent").last().unwrap()["update"].clone();
    assert_eq!(last["status"], "stopped");
}

/// A continued session's first prompt names its delivered brief by an
/// absolute path outside its workspace. Launched by the node in a sandbox
/// (`--sandbox-files`), `read`, `glob` and `grep` open it as named; without
/// the flag the same read stays refused (#1569).
#[tokio::test]
async fn in_a_sandbox_a_delivered_brief_outside_the_workspace_is_read_as_named() {
    let work = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let bundle = home.path().join("handoff/predecessor");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(
        bundle.join("brief.md"),
        "# Brief\nCarry on with the parser.\n",
    )
    .unwrap();
    let brief = bundle.join("brief.md").display().to_string();
    let bundle_s = bundle.display().to_string();
    let calls = || {
        vec![
            tool_calls(&[
                ("c1", "read", json!({"path": brief})),
                ("c2", "glob", json!({"pattern": "*.md", "path": bundle_s})),
                ("c3", "grep", json!({"pattern": "parser", "path": bundle_s})),
            ]),
            answer("Read it."),
        ]
    };
    let result_of = |requests: &[Value], id: &str| -> String {
        let messages = requests.last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .clone();
        let found = messages.iter().find(|m| m["tool_call_id"] == id).unwrap();
        found["content"].as_str().unwrap().to_string()
    };

    let (base, fake) = serve(calls()).await;
    let node = start_with(
        &base,
        &work.path().join(".events.jsonl"),
        &["--sandbox-files"],
    )
    .await;
    let session = new_session(&node, work.path()).await;
    let _: PromptResult = node
        .peer
        .request(
            methods::SESSION_PROMPT,
            &prompt(&session, "start with the brief"),
        )
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap().clone();
    assert!(
        result_of(&requests, "c1").contains("Carry on with the parser."),
        "{requests:?}"
    );
    assert!(result_of(&requests, "c2").contains("brief.md"));
    assert!(result_of(&requests, "c3").contains("brief.md"));

    let (base, fake) = serve(calls()).await;
    let node = start(&base, &work.path().join(".events2.jsonl")).await;
    let session = new_session(&node, work.path()).await;
    let _: PromptResult = node
        .peer
        .request(
            methods::SESSION_PROMPT,
            &prompt(&session, "start with the brief"),
        )
        .await
        .unwrap();
    let requests = fake.requests.lock().unwrap().clone();
    assert!(result_of(&requests, "c1").contains("outside the working directory"));
}
