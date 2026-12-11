//! Session tools: an agent starts, reads, messages and stops sessions on its
//! channel (`tracon::mcp::sessions`), under the channel's policy and limits.

#[path = "support/mod.rs"]
mod support;
use support::{
    harness::{harness, Harness},
    rows::session_row,
};

use serde_json::{json, Value};
use tracon::mcp::{Audience, CallContext};
use tracon::session::Phase;

fn allowing(names: &str) -> tracon::policy::Policy {
    toml::from_str(&format!(
        r#"
        version = 9
        [[rule]]
        id = "test-allow"
        verdict = "allow"
        reason = "Under test."
        kinds = ["tool"]
        matches = [{names}]
        "#
    ))
    .unwrap()
}

/// A node whose policy allows every session tool, with a session `s1` on
/// `personal` that calls them, and the node's model catalogue set.
async fn node(tag: &str) -> Harness {
    let h = harness().await;
    support::state::managed_clone(tag);
    REPO.with(|r| *r.borrow_mut() = format!("github.com/{tag}/repo"));
    let node = h.manager.node_id().to_string();
    let mut row = h.store.get_node(&node).unwrap().unwrap();
    row.models_json = Some(r#"[{"value":"m/a","name":"A"}]"#.into());
    row.harness_id = "fake".into();
    row.state = "ready".into();
    row.failed_check = None;
    row.failed_detail = None;
    row.harness_pinned = "1.0.0".into();
    row.harness_found = Some("1.0.0".into());
    row.reachable = 1;
    row.is_self = 1;
    h.store.put_node(&row).unwrap();
    h.store
        .insert_session(&session_row("s1", &node, "personal"))
        .unwrap();
    *h.tools.policy.write() =
        allowing(r#""session_start", "session_status", "session_message", "session_stop""#);
    h
}

fn coordinator(h: &Harness) -> CallContext {
    CallContext::session("s1", "personal", h.manager.node_id())
}

fn external(h: &Harness) -> CallContext {
    CallContext::external(Some("laptop".into()), "personal", h.manager.node_id())
}

thread_local! {
    /// The repository this test's starts name: its own managed clone.
    static REPO: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn start(prompt: &str) -> Value {
    let repository = REPO.with(|r| r.borrow().clone());
    json!({ "prompt": prompt, "repository": repository, "model": "m/a" })
}

fn started(out: &Value) -> Vec<String> {
    out["started"]
        .as_array()
        .unwrap_or_else(|| panic!("{out}"))
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_string())
        .collect()
}

fn offered(h: &Harness, audience: Audience) -> Vec<String> {
    h.tools
        .list_for("personal", h.manager.node_id(), audience)
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("session_"))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn an_external_harness_has_all_four_and_a_session_reads_and_writes_only() {
    let h = node("st-offered").await;
    let mut all = offered(&h, Audience::External);
    all.sort();
    assert_eq!(
        all,
        [
            "session_message",
            "session_start",
            "session_status",
            "session_stop"
        ]
    );
    for phase in [Phase::Plan, Phase::Execute] {
        let mut some = offered(&h, Audience::Session(phase));
        some.sort();
        assert_eq!(some, ["session_message", "session_status"], "{phase:?}");
    }
    assert!(offered(&h, Audience::Session(Phase::Review)).is_empty());
    let refused = h
        .tools
        .call(&coordinator(&h), "session_start", &start("look"))
        .await
        .unwrap_err();
    assert!(
        refused.contains("not offered in an execute session"),
        "{refused}"
    );
}

#[tokio::test]
async fn the_shipped_policy_asks_for_a_batch_of_starts_on_one_card() {
    let h = node("st-card").await;
    *h.tools.policy.write() = tracon::policy::Policy::shipped();
    let out = h
        .tools
        .call(
            &external(&h),
            "session_start",
            &json!({ "sessions": [start("audit the gateway"), start("audit the client")] }),
        )
        .await
        .unwrap();
    assert_eq!(out["state"], "awaiting_operator", "{out}");
    let approval = h
        .store
        .get_approval(out["approval_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(approval.tool, "session_start");
    assert!(
        approval.title.starts_with("start 2 sessions"),
        "one card for the batch: {}",
        approval.title
    );
    // Reading and writing are not asked.
    let status = h
        .tools
        .call(&external(&h), "session_status", &json!({}))
        .await
        .unwrap();
    assert_eq!(status["sessions"], json!([]), "{status}");
}

/// A repository the start would refuse is refused before the card, so the
/// operator's approval is not spent on it (#1511).
#[tokio::test]
async fn a_bare_owner_and_name_is_refused_before_the_card() {
    let h = node("st-bare").await;
    *h.tools.policy.write() = tracon::policy::Policy::shipped();
    let mut bare = start("audit the gateway");
    bare["repository"] = json!("st-bare/repo");
    let refused = h
        .tools
        .call(
            &external(&h),
            "session_start",
            &json!({ "sessions": [bare.clone(), bare] }),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not a forge identity"), "{refused}");
    assert!(
        refused.contains("has a clone of github.com/st-bare/repo"),
        "{refused}"
    );
    assert_eq!(
        refused.matches("not a forge identity").count(),
        1,
        "said once for both starts: {refused}"
    );
}

#[tokio::test]
async fn an_external_harness_starts_reads_and_stops_its_own_sessions() {
    let h = node("st-stop").await;
    let ctx = external(&h);
    let out = h
        .tools
        .call(
            &ctx,
            "session_start",
            &json!({ "sessions": [start("audit the gateway"), start("audit the client")] }),
        )
        .await
        .unwrap();
    let ids = started(&out);
    assert_eq!(ids.len(), 2, "{out}");
    for id in &ids {
        let row = h.store.get_session(id).unwrap().unwrap();
        assert_eq!(row.started_by.as_deref(), Some("session"));
        let starter = h.store.starter_of(id).unwrap().unwrap();
        assert_eq!(starter.caller, "external");
        assert_eq!(starter.label.as_deref(), Some("laptop"));
        assert!(h.store.has_event(id, "session_started_by_agent").unwrap());
    }

    let listed = h
        .tools
        .call(&ctx, "session_status", &json!({}))
        .await
        .unwrap();
    let listed = listed["sessions"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["started_by_you"], true);
    assert!(listed[0]["usage"]["tokens_used"].is_i64());
    assert_eq!(listed[0]["permissions_waiting"], 0);

    // A harness's own permission request leaves the state as it was, but
    // the caller is told the session waits on the operator (#1512).
    let waiting = &ids[0];
    h.store
        .insert_permission(&tracon::store::PermissionRow {
            id: "p1".into(),
            session_id: Some(waiting.clone()),
            node_id: h.manager.node_id().to_string(),
            rpc_id: 1,
            tool_call_id: None,
            title: "message parent".into(),
            kind: None,
            raw_input: None,
            options: "[]".into(),
            state: "new".into(),
            answer_option_id: None,
            created_ms: 1,
            created_mono_ms: 0,
            resolved_mono_ms: None,
            expires_ms: i64::MAX,
        })
        .unwrap();
    let one = h
        .tools
        .call(&ctx, "session_status", &json!({ "session_id": waiting }))
        .await
        .unwrap();
    assert_eq!(
        one["waiting_on"], "the operator: 1 permission request open",
        "{one}"
    );
    assert_eq!(one["permissions_waiting"], 1, "{one}");

    // Someone else's session is not the caller's to stop.
    let refused = h
        .tools
        .call(&ctx, "session_stop", &json!({ "session_id": "s1" }))
        .await
        .unwrap_err();
    assert!(refused.contains("was not started by you"), "{refused}");

    let stopped = h
        .tools
        .call(&ctx, "session_stop", &json!({ "session_id": ids[0] }))
        .await
        .unwrap();
    assert_eq!(stopped["stopped"], true, "{stopped}");
    let row = h.store.get_session(&ids[0]).unwrap().unwrap();
    assert_eq!(row.state, "closed");
}

#[tokio::test]
async fn a_start_past_the_callers_limits_is_refused_with_the_limit() {
    let h = node("st-limits").await;
    h.store
        .channel_put(
            "personal",
            b"k",
            r#"{"agents":{"max_running":1,"max_tokens":1000}}"#,
        )
        .unwrap();
    let ctx = external(&h);
    let refused = h
        .tools
        .call(
            &ctx,
            "session_start",
            &json!({ "sessions": [start("a"), start("b")] }),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("1 sessions running at once"), "{refused}");

    let mut big = start("a");
    big["budget_tokens"] = json!(5000);
    let refused = h.tools.call(&ctx, "session_start", &big).await.unwrap_err();
    assert!(refused.contains("may spend 1000 tokens"), "{refused}");

    let mut small = start("a");
    small["budget_tokens"] = json!(500);
    let out = h.tools.call(&ctx, "session_start", &small).await.unwrap();
    assert_eq!(started(&out).len(), 1);
    let refused = h
        .tools
        .call(&ctx, "session_start", &small)
        .await
        .unwrap_err();
    assert!(refused.contains("1 of yours run now"), "{refused}");
}

#[tokio::test]
async fn a_session_an_agent_started_cannot_start_more() {
    let h = node("st-nested").await;
    let out = h
        .tools
        .call(&external(&h), "session_start", &start("a"))
        .await
        .unwrap();
    let child = &started(&out)[0];
    // Offered to it or not, the node refuses it and says why.
    let ctx = CallContext::session(child.clone(), "personal", h.manager.node_id());
    let why = tracon::mcp::sessions::refusal(
        h.tools.session.get().unwrap(),
        &ctx,
        "session_start",
        &start("b"),
    )
    .unwrap();
    assert!(why.contains("cannot start sessions itself"), "{why}");
}

#[tokio::test]
async fn a_message_reaches_the_session_as_an_agents_and_a_mute_refuses_the_next() {
    let h = node("st-message").await;
    let out = h
        .tools
        .call(&external(&h), "session_start", &start("a"))
        .await
        .unwrap();
    let to = started(&out)[0].clone();
    for _ in 0..400 {
        if h.store.get_session(&to).unwrap().unwrap().state == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let sent = h
        .tools
        .call(
            &coordinator(&h),
            "session_message",
            &json!({ "session_id": to, "text": "check limits.rs" }),
        )
        .await
        .unwrap();
    assert_eq!(sent["session_id"], to.as_str(), "{sent}");

    let received = h
        .store
        .last_event_payload(&to, "session_message")
        .unwrap()
        .unwrap();
    assert_eq!(received["direction"], "in");
    assert_eq!(received["from"]["session_id"], "s1");
    assert_eq!(received["sender"], "session:s1");
    assert_eq!(received["text"], "check limits.rs");
    let said = h
        .store
        .last_event_payload("s1", "session_message")
        .unwrap()
        .unwrap();
    assert_eq!(said["direction"], "out");
    assert_eq!(said["to"]["session_id"], to.as_str());

    // What the session was told says whose words they are.
    let prompts: Vec<Value> = h
        .store
        .events_after(&to, 0, 500)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind.as_str(), "user_prompt" | "prompt_queued"))
        .map(|e| e.payload)
        .filter(|p| p["text"].as_str().unwrap_or("").contains("check limits.rs"))
        .collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert_eq!(prompts[0]["origin"], "agent");
    assert!(prompts[0]["text"]
        .as_str()
        .unwrap()
        .starts_with(tracon::mcp::sessions::AGENT_MARK));

    // The recipient's operator mutes the sender.
    let (status, v) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/sessions/{to}/mutes"),
        Some(json!({ "sender": "session:s1" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{v}");
    let refused = h
        .tools
        .call(
            &coordinator(&h),
            "session_message",
            &json!({ "session_id": to, "text": "again" }),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("muted messages from you"), "{refused}");

    // A session on another channel is not reachable.
    let node = h.manager.node_id().to_string();
    h.store
        .insert_session(&session_row("elsewhere", &node, "work"))
        .unwrap();
    let refused = h
        .tools
        .call(
            &coordinator(&h),
            "session_message",
            &json!({ "session_id": "elsewhere", "text": "hi" }),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not reachable from here"), "{refused}");
}

/// The operator starts a coordinator on `h`'s channel, with `body`'s fields
/// over a prompt and the node's model.
async fn coordinator_session(h: &Harness, body: Value) -> (axum::http::StatusCode, Value) {
    let mut spec = json!({
        "channel": "personal",
        "phase": "coordinator",
        "model": "m/a",
        "initial_prompt": "audit both halves of the gateway",
    });
    for (k, v) in body.as_object().unwrap() {
        spec[k] = v.clone();
    }
    support::http::call(&h.operator, "POST", "/api/sessions", Some(spec)).await
}

async fn until_running(h: &Harness, id: &str) {
    for _ in 0..400 {
        if h.store.get_session(id).unwrap().unwrap().state == "running" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{id} did not start: {:?}", h.store.get_session(id).unwrap());
}

#[tokio::test]
async fn a_coordinator_names_no_repository_and_needs_a_prompt() {
    let h = node("co-refused").await;
    let repo = REPO.with(|r| r.borrow().clone());
    let (status, v) = coordinator_session(&h, json!({ "repo_path": repo })).await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{v}");
    assert!(v.to_string().contains("is given no repository"), "{v}");
    let (status, v) = coordinator_session(&h, json!({ "initial_prompt": " " })).await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{v}");
    assert!(v.to_string().contains("needs a prompt"), "{v}");
    // The budget its sessions share is a coordinator's alone.
    let (status, v) = support::http::call(
        &h.operator,
        "POST",
        "/api/sessions",
        Some(json!({
            "channel": "personal", "repo_path": repo, "model": "m/a",
            "sessions_budget_tokens": 10,
        })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{v}");
    assert!(v.to_string().contains("only for a coordinator"), "{v}");
    // An agent does not start one.
    let mut start = start("direct them");
    start["phase"] = json!("coordinator");
    let refused = h
        .tools
        .call(&external(&h), "session_start", &start)
        .await
        .unwrap_err();
    assert!(refused.contains("the operator's to start"), "{refused}");
}

#[tokio::test]
async fn a_coordinator_starts_in_an_empty_scratch_workspace_with_its_own_tools() {
    let h = node("co-scratch").await;
    let (status, row) = coordinator_session(&h, json!({})).await;
    assert_eq!(status, axum::http::StatusCode::CREATED, "{row}");
    let id = row["id"].as_str().unwrap().to_string();
    assert_eq!(row["phase"], "coordinator");
    assert_eq!(row["branch"], "");
    until_running(&h, &id).await;
    let row = h.store.get_session(&id).unwrap().unwrap();
    let scratch = std::path::PathBuf::from(row.worktree_path.unwrap());
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0, "empty");
    // Its scratch files download as any workspace's do.
    h.manager.snapshot_workspace(&id).await.unwrap();
    let worktree = h
        .store
        .last_event_payload(&id, "worktree")
        .unwrap()
        .unwrap();
    assert_eq!(worktree["source"], "scratch", "{worktree}");
    let project = h
        .store
        .project_get(row.project_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(project.name, "coordinator");
    assert_eq!(project.remote_url, None);

    let offered: Vec<String> = h
        .tools
        .list_for(
            "personal",
            h.manager.node_id(),
            Audience::Session(Phase::Coordinator),
        )
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    for name in [
        "session_start",
        "session_stop",
        "ask_operator",
        "doc_write",
        "web_fetch",
    ] {
        assert!(offered.iter().any(|n| n == name), "{name} in {offered:?}");
    }
    for name in [
        "submit_review",
        "show_work",
        "check_run",
        "request_egress",
        "stash",
    ] {
        assert!(!offered.iter().any(|n| n == name), "{name} in {offered:?}");
    }
}

/// A session `coordinator` started, as a row: the fake harness runs one
/// session at a time, so the coordinator keeps it.
fn child_of(h: &Harness, coordinator: &str, id: &str) {
    let node = h.manager.node_id().to_string();
    let mut row = session_row(id, &node, "personal");
    row.started_by = Some("session".into());
    h.store.insert_session(&row).unwrap();
    h.store
        .record_starter(id, "personal", &format!("session:{coordinator}"), None)
        .unwrap();
}

#[tokio::test]
async fn a_coordinators_sessions_share_its_budget() {
    let h = node("co-budget").await;
    let (status, row) = coordinator_session(&h, json!({ "sessions_budget_tokens": 1000 })).await;
    assert_eq!(status, axum::http::StatusCode::CREATED, "{row}");
    let id = row["id"].as_str().unwrap().to_string();
    let ctx = CallContext::session(id.clone(), "personal", h.manager.node_id());

    let mut big = start("a");
    big["budget_tokens"] = json!(5000);
    let refused = h.tools.call(&ctx, "session_start", &big).await.unwrap_err();
    assert!(refused.contains("may spend 1000 tokens"), "{refused}");

    // What a running session may spend is held for it; what one that ended
    // spent stays spent.
    child_of(&h, &id, "c1");
    h.store
        .update_session(
            "c1",
            tracon::store::SessionPatch {
                budget_tokens: Some(600),
                ..Default::default()
            },
        )
        .unwrap();
    let mut small = start("a");
    small["budget_tokens"] = json!(600);
    let refused = h
        .tools
        .call(&ctx, "session_start", &small)
        .await
        .unwrap_err();
    assert!(refused.contains("budgeted 600 more"), "{refused}");
    h.store
        .update_session(
            "c1",
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                tokens_used: Some(300),
                ..Default::default()
            },
        )
        .unwrap();
    let mut fits = start("a");
    fits["budget_tokens"] = json!(700);
    let out = h.tools.call(&ctx, "session_start", &fits).await.unwrap();
    assert_eq!(started(&out).len(), 1, "{out}");
}

#[tokio::test]
async fn stopping_a_coordinator_stops_its_sessions_first() {
    let h = node("co-stop").await;
    let (_, row) = coordinator_session(&h, json!({})).await;
    let id = row["id"].as_str().unwrap().to_string();
    until_running(&h, &id).await;
    child_of(&h, &id, "c1");
    let (status, lane) = support::http::call(
        &h.operator,
        "GET",
        &format!("/api/sessions/{id}/started"),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{lane}");
    assert_eq!(lane["sessions"][0]["id"], "c1", "{lane}");
    let (_, starters) =
        support::http::call(&h.operator, "GET", "/api/session-starters", None).await;
    assert_eq!(
        starters["starters"][0]["caller"],
        format!("session:{id}"),
        "{starters}"
    );
    h.manager.stop(&id).await.unwrap();
    assert_eq!(h.store.get_session("c1").unwrap().unwrap().state, "closed");
    assert_eq!(h.store.get_session(&id).unwrap().unwrap().state, "closed");
    // s1 was not its to stop.
    assert_eq!(h.store.get_session("s1").unwrap().unwrap().state, "running");
}

#[tokio::test]
async fn a_coordinator_is_woken_once_when_a_session_it_started_ends() {
    let h = node("co-wake").await;
    let (_, row) = coordinator_session(&h, json!({})).await;
    let id = row["id"].as_str().unwrap().to_string();
    until_running(&h, &id).await;
    child_of(&h, &id, "c1");

    let idle = |h: &Harness| {
        let h_store = h.store.clone();
        let id = id.clone();
        async move {
            for _ in 0..200 {
                if h_store.get_session(&id).unwrap().unwrap().turn_active == 0 {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        }
    };
    let wakes = |h: &Harness| {
        h.store
            .events_after(&id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e.kind.as_str(), "user_prompt" | "prompt_queued"))
            .filter(|e| {
                e.payload["text"]
                    .as_str()
                    .unwrap_or("")
                    .starts_with(tracon::mcp::sessions::WAKE_MARK)
            })
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    // Running quietly: nothing to tell.
    idle(&h).await;
    h.manager.wake_coordinators().await;
    assert!(wakes(&h).is_empty());

    h.store
        .update_session(
            "c1",
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                ..Default::default()
            },
        )
        .unwrap();
    h.manager.wake_coordinators().await;
    let woken = wakes(&h);
    assert_eq!(woken.len(), 1, "{woken:?}");
    assert_eq!(woken[0]["origin"], "node");
    let text = woken[0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"c1\"") && text.contains("\"closed\""),
        "{text}"
    );

    // Told once.
    idle(&h).await;
    h.manager.wake_coordinators().await;
    assert_eq!(wakes(&h).len(), 1);
}
