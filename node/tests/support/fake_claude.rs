//! A stand-in for `claude --print --input-format stream-json`, speaking the
//! same stream-json and control protocol on stdio.
//!
//! It exists so the adapter is exercised against a real process over real
//! pipes rather than against a mock of itself. The frames it emits are the
//! shapes read out of the shipped 2.1.247 binary, confirmed against a live
//! run, and seen again from 2.1.295.

use std::io::{BufRead, Write};

fn emit(v: serde_json::Value) {
    let mut out = std::io::stdout();
    writeln!(out, "{v}").ok();
    out.flush().ok();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("2.1.295 (Claude Code)");
        return;
    }
    let session_id = args
        .windows(2)
        .find(|w| w[0] == "--session-id" || w[0] == "--resume")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "fake-session".into());
    // A `--resume` of a conversation it has no record of, which the real
    // one answers on the first user message with an error result and no
    // init frame (2.1.311), then exits.
    let resumed = args.iter().any(|a| a == "--resume");
    let no_record = resumed && std::env::var("FAKE_CLAUDE_NO_CONVERSATION").is_ok();
    let model = args
        .windows(2)
        .find(|w| w[0] == "--model")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "sonnet".into());
    // The version the adapter checks the pin against. `FAKE_CLAUDE_VERSION`
    // lets a test drive the mismatch path.
    let version = std::env::var("FAKE_CLAUDE_VERSION").unwrap_or_else(|_| "2.1.295".to_string());
    let mcp_status =
        std::env::var("FAKE_CLAUDE_MCP_STATUS").unwrap_or_else(|_| "connected".to_string());
    let has_mcp = args.iter().any(|a| a == "--mcp-config");
    // Dies in its first turn, as a harness the OOM killer takes does: it
    // starts a tool call and is SIGKILLed before any `result`.
    let die_mid_turn = std::env::var("FAKE_CLAUDE_DIE_MID_TURN").is_ok();

    // The stream-json revision this fake claims to speak. Absent by default,
    // which is what the shipped CLI's init frame looks like; a test sets it to
    // drive the adapter's protocol check.
    let protocol = std::env::var("FAKE_CLAUDE_PROTOCOL")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());

    let mut init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": session_id,
        "claude_code_version": version,
        "model": model,
        "permissionMode": "default",
        "tools": ["Bash", "Read", "Edit"],
        "mcp_servers": if has_mcp {
            serde_json::json!([{ "name": "tracon", "status": mcp_status }])
        } else {
            serde_json::json!([])
        },
        "capabilities": ["interrupt_receipt_v1"],
    });
    if let Some(protocol) = protocol {
        init["protocol_version"] = serde_json::json!(protocol);
    }
    // Like the pinned CLI (2.1.247, 2.1.295), the init frame is emitted only
    // once the first user message has arrived, never on its own.
    let mut init = Some(init);

    // One turn per user message on stdin, and the process stays alive between
    // them: that is what makes a session multi-turn rather than one shot.
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        match v["type"].as_str().unwrap_or_default() {
            "user" if no_record => {
                emit(serde_json::json!({
                    "type": "result",
                    "subtype": "error_during_execution",
                    "is_error": true,
                    "num_turns": 0,
                    "session_id": session_id,
                    "errors": [format!("No conversation found with session ID: {session_id}")],
                }));
                std::process::exit(1);
            }
            "user" if v["message"]["content"][0]["text"] == "/compact" => {
                if let Some(init) = init.take() {
                    emit(init);
                }
                compact(&session_id);
            }
            "user" if v["message"]["content"][0]["text"] == "delegate" => {
                if let Some(init) = init.take() {
                    emit(init);
                }
                delegate(&session_id);
            }
            "user" if die_mid_turn => {
                if let Some(init) = init.take() {
                    emit(init);
                }
                emit(serde_json::json!({
                    "type": "assistant",
                    "message": {
                        "id": "msg_0",
                        "role": "assistant",
                        "content": [
                            { "type": "tool_use", "id": "toolu_0", "name": "Bash",
                              "input": { "command": "cargo test --lib", "run_in_background": true } },
                        ],
                    },
                }));
                // SAFETY: signalling this process itself.
                unsafe {
                    libc::kill(libc::getpid(), libc::SIGKILL);
                }
            }
            "user" => {
                if let Some(init) = init.take() {
                    emit(init);
                }
                turn(&session_id)
            }
            // An interrupt is acknowledged and ends the turn.
            "control_request" => emit(serde_json::json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": v["request_id"] },
            })),
            "control_response" => {
                // The answer to our permission ask: allow runs the tool, deny
                // reports the failure back the way the real one does.
                let allowed = v["response"]["response"]["behavior"] == "allow";
                emit(serde_json::json!({
                    "type": "user",
                    "message": { "role": "user", "content": [{
                        "type": "tool_result",
                        "tool_use_id": "toolu_1",
                        "is_error": !allowed,
                        "content": if allowed { "ok" } else { "permission denied" },
                    }]},
                }));
                emit(serde_json::json!({
                    "type": "result",
                    "subtype": "success",
                    "session_id": session_id,
                    "total_cost_usd": 0.0123,
                    "usage": {
                        "input_tokens": 15019,
                        "output_tokens": 5,
                        "cache_read_input_tokens": 0,
                    },
                }));
            }
            _ => {}
        }
    }
}

/// A turn: a read the harness runs unasked, some text, a tool it wants to run, and then the wait for
/// the operator's answer. The result frame is emitted from the control
/// response above, so the turn genuinely blocks on the decision.
fn turn(session_id: &str) {
    // A read first, which Claude Code allows by its own rules: it runs and
    // answers without a `can_use_tool` ever reaching the node.
    emit(serde_json::json!({
        "type": "assistant",
        "message": {
            "id": "msg_0",
            "role": "assistant",
            "content": [
                { "type": "tool_use", "id": "toolu_0", "name": "Read",
                  "input": { "file_path": "/work/README.md" } },
            ],
        },
    }));
    emit(serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": [{
            "type": "tool_result",
            "tool_use_id": "toolu_0",
            "content": "# readme",
        }]},
    }));
    emit(serde_json::json!({
        "type": "assistant",
        "message": {
            "id": "msg_1",
            "role": "assistant",
            "content": [
                { "type": "thinking", "thinking": "considering it" },
                { "type": "text", "text": "working on it" },
                { "type": "tool_use", "id": "toolu_1", "name": "Bash",
                  "input": { "command": "git status" } },
            ],
        },
    }));
    emit(serde_json::json!({
        "type": "control_request",
        "request_id": "req_1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": "toolu_1",
            "input": { "command": "git status" },
        },
    }));
    let _ = session_id;
}

/// `/compact`, as the CLI runs it in stream-json mode (2.1.311): a status, the
/// boundary with its metadata, the summary as a synthetic user message, the
/// command's own echo, and a result of no turns.
fn compact(session_id: &str) {
    emit(serde_json::json!({
        "type": "system", "subtype": "status", "status": "compacting", "session_id": session_id,
    }));
    emit(serde_json::json!({
        "type": "system",
        "subtype": "compact_boundary",
        "session_id": session_id,
        "compact_metadata": { "trigger": "manual", "pre_tokens": 48000, "post_tokens": 3100 },
    }));
    emit(serde_json::json!({
        "type": "user",
        "isSynthetic": true,
        "message": { "role": "user", "content": "This session is being continued from a \
            previous conversation that ran out of context. The summary below covers the \
            earlier portion of the conversation.\n\n<system-reminder>\n</system-reminder>\n\
            The ledger table is written; the view is next.\n\nIf you need specific details \
            from before compaction, read the full transcript at: /root/.claude/projects/-work/\
            s.jsonl" },
    }));
    emit(serde_json::json!({
        "type": "user",
        "isReplay": true,
        "message": { "role": "user", "content": "<local-command-stdout>Compacted </local-command-stdout>" },
    }));
    emit(serde_json::json!({
        "type": "result", "subtype": "success", "num_turns": 0, "session_id": session_id,
        "usage": { "input_tokens": 0, "output_tokens": 0 },
    }));
}

/// A turn that hands work to a sub-agent, as 2.1.335 streams one: the
/// `Agent` call, the sub-agent's own messages naming it (one line per
/// content block, the message repeated), its call's result, and the
/// `Agent` call's result with the CLI's totals.
fn delegate(session_id: &str) {
    emit(serde_json::json!({
        "type": "assistant",
        "parent_tool_use_id": null,
        "message": { "id": "msg_p", "role": "assistant", "content": [
            { "type": "tool_use", "id": "toolu_a", "name": "Agent", "input": {
                "description": "Find the ledger", "prompt": "Where is the ledger written?",
                "subagent_type": "Explore" } },
        ]},
    }));
    let usage = serde_json::json!({ "input_tokens": 300, "output_tokens": 20,
        "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 0 });
    emit(serde_json::json!({
        "type": "user",
        "parent_tool_use_id": "toolu_a",
        "message": { "role": "user", "content": [{ "type": "text", "text": "Where is the ledger written?" }] },
    }));
    emit(serde_json::json!({
        "type": "assistant",
        "parent_tool_use_id": "toolu_a",
        "message": { "id": "msg_s1", "model": "claude-haiku-5-5", "role": "assistant",
            "usage": usage, "content": [{ "type": "text", "text": "Looking for it." }] },
    }));
    emit(serde_json::json!({
        "type": "assistant",
        "parent_tool_use_id": "toolu_a",
        "message": { "id": "msg_s1", "model": "claude-haiku-5-5", "role": "assistant",
            "usage": usage, "content": [
                { "type": "tool_use", "id": "toolu_s1", "name": "Grep", "input": { "pattern": "ledger" } },
            ] },
    }));
    emit(serde_json::json!({
        "type": "user",
        "parent_tool_use_id": "toolu_a",
        "message": { "role": "user", "content": [{
            "type": "tool_result", "tool_use_id": "toolu_s1", "content": "src/ledger.rs" }] },
    }));
    emit(serde_json::json!({
        "type": "assistant",
        "parent_tool_use_id": "toolu_a",
        "message": { "id": "msg_s2", "model": "claude-haiku-5-5", "role": "assistant",
            "usage": usage, "content": [{ "type": "text", "text": "In src/ledger.rs." }] },
    }));
    emit(serde_json::json!({
        "type": "user",
        "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{
            "type": "tool_result", "tool_use_id": "toolu_a",
            "content": [{ "type": "text", "text": "In src/ledger.rs." }] }] },
        "tool_use_result": { "status": "completed", "totalTokens": 2700, "totalToolUseCount": 1,
            "usage": { "input_tokens": 650, "output_tokens": 45,
                "cache_read_input_tokens": 2000, "cache_creation_input_tokens": 5 } },
    }));
    emit(serde_json::json!({
        "type": "result", "subtype": "success", "session_id": session_id,
        "usage": { "input_tokens": 100, "output_tokens": 10, "cache_read_input_tokens": 0 },
    }));
}
