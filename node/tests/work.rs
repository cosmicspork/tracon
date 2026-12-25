//! The work ledger through its surfaces: the operator API the interface and
//! the CLI call, and the tools a session calls. Readiness is derived, ids
//! are hashes, discovered work links back to its origin, and events inherit
//! the session's item.

#[path = "support/mod.rs"]
mod support;
use support::harness::harness;
use support::http::call;
use support::state;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use tracon::store::{now_ms, NewEvent, SessionRow};

async fn mcp(app: &axum::Router, sid: &str, token: &str, name: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
    let req = Request::builder()
        .method("POST")
        .uri(format!("/mcp/{sid}"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(text).unwrap_or(json!({ "raw": text, "error": v["result"]["isError"] }))
}

fn session_row(id: &str, item: Option<&str>) -> SessionRow {
    SessionRow {
        id: id.into(),
        node_id: "n1".into(),
        channel: "personal".into(),
        work_item_id: item.map(str::to_string),
        repo_path: "/nonexistent/repo".into(),
        worktree_path: None,
        branch: "feat/x".into(),
        harness_id: "fake".into(),
        harness_version: "1.0.0".into(),
        harness_agent: None,
        harness_found: None,
        harness_protocol: None,
        harness_session_id: None,
        container_name: None,
        model: "m/a".into(),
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
    }
}

fn ids(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn readiness_is_derived_from_deps_and_sessions_and_the_order_is_stable() {
    state::isolate();
    let h = harness().await;
    let (st, a) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Design the schema", "priority": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let a = a["id"].as_str().unwrap().to_string();
    assert_eq!(a.len(), 64, "hash id");
    let (_, b) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Migrate", "deps": [a], "priority": 9})),
    )
    .await;
    let b = b["id"].as_str().unwrap().to_string();
    let (_, c) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Docs", "priority": 5})),
    )
    .await;
    let c = c["id"].as_str().unwrap().to_string();
    let (st, _) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "  "})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Ready: c (p5) before a (p1); b waits on a.
    let (_, ready) = call(&h.operator, "GET", "/api/work/ready?channel=personal", None).await;
    assert_eq!(ids(&ready), vec![c.clone(), a.clone()]);
    let (_, all) = call(&h.operator, "GET", "/api/work?channel=personal", None).await;
    let bv = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == b)
        .unwrap();
    assert_eq!(bv["readiness"]["state"], "blocked");
    assert_eq!(bv["readiness"]["by"][0]["id"], a);

    // A session holding c takes it off the ready list without changing readiness.
    h.store
        .insert_session(&session_row("s-c", Some(&c)))
        .unwrap();
    let (_, ready) = call(&h.operator, "GET", "/api/work/ready?channel=personal", None).await;
    assert_eq!(ids(&ready), vec![a.clone()]);
    let (_, one) = call(&h.operator, "GET", &format!("/api/work/{c}"), None).await;
    assert_eq!(one["item"]["session_id"], "s-c");
    assert_eq!(one["sessions"][0]["id"], "s-c");

    // Closing a frees b, with the highest priority first.
    let (st, closed) = call(
        &h.operator,
        "PUT",
        &format!("/api/work/{a}"),
        Some(json!({"state": "closed"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{closed}");
    assert_eq!(closed["state"], "closed");
    let (_, ready) = call(&h.operator, "GET", "/api/work/ready?channel=personal", None).await;
    assert_eq!(ids(&ready), vec![b.clone()]);
    let (_, closed_list) = call(
        &h.operator,
        "GET",
        "/api/work?channel=personal&state=closed",
        None,
    )
    .await;
    assert_eq!(ids(&closed_list), vec![a.clone()]);

    // Events on a session inherit its item without the caller saying so.
    h.store
        .append_event(&NewEvent {
            session_id: "s-c".into(),
            work_item_id: None,
            kind: "message".into(),
            ref_id: None,
            payload: json!({}),
            at_ms: now_ms(),
            mono_ms: 1,
        })
        .unwrap();
    let e = h.store.events_after("s-c", 0, 10).unwrap().pop().unwrap();
    assert_eq!(e.work_item_id.as_deref(), Some(c.as_str()));

    // Delete tombstones.
    let (st, _) = call(&h.operator, "DELETE", &format!("/api/work/{b}"), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = call(&h.operator, "GET", &format!("/api/work/{b}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_agent_sees_ready_work_and_discovered_work_links_to_its_item() {
    state::isolate();
    let h = harness().await;
    let (_, parent) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Parent"})),
    )
    .await;
    let parent = parent["id"].as_str().unwrap().to_string();
    let (_, other) = call(
        &h.operator,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Other", "priority": 3})),
    )
    .await;
    let other = other["id"].as_str().unwrap().to_string();
    h.store
        .insert_session(&session_row("s1", Some(&parent)))
        .unwrap();
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;

    let v = mcp(&h.harness, "s1", &token, "work_ready", json!({})).await;
    assert_eq!(ids(&v), vec![other.clone()], "{v}");

    let v = mcp(
        &h.harness,
        "s1",
        &token,
        "work_discover",
        json!({"title": "Found a flaky test", "body": "see log", "deps": [other]}),
    )
    .await;
    assert_eq!(v["discovered_from"], parent, "{v}");
    let found = v["id"].as_str().unwrap().to_string();
    let (_, one) = call(&h.operator, "GET", &format!("/api/work/{found}"), None).await;
    assert_eq!(one["item"]["discovered_by_session"], "s1");
    assert_eq!(one["item"]["discovered_by_lane"], Value::Null);
    // A session's items go to its own project; it does not name another.
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        "work_discover",
        json!({"title": "Elsewhere", "worktree": "/tmp"}),
    )
    .await;
    assert!(v["raw"].as_str().unwrap_or("").contains("worktree"), "{v}");
    assert_eq!(one["item"]["readiness"]["state"], "blocked");
    let (_, p) = call(&h.operator, "GET", &format!("/api/work/{parent}"), None).await;
    assert_eq!(p["discovered"][0]["id"], found);

    // A session never closes the item it holds: not with `work_close`,
    // which it is not offered, and not with `work_update` either, which is
    // refused before the operator is asked. Closing is the operator's.
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        "work_close",
        json!({"summary": "done"}),
    )
    .await;
    assert_eq!(v["error"], true, "{v}");
    assert!(v.to_string().contains("the operator closes"), "{v}");
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        "work_update",
        json!({"id": parent, "state": "closed", "summary": "done"}),
    )
    .await;
    assert_eq!(v["error"], true, "{v}");
    assert!(v.to_string().contains("the operator closes it"), "{v}");
    assert!(h.store.approvals_of_session("s1").unwrap().is_empty());
    let item = h.store.work_get(&parent).unwrap().unwrap();
    assert_eq!(item.state, "open");
    let kinds: Vec<String> = h
        .store
        .events_after("s1", 0, 50)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(!kinds.contains(&"work_closed".to_string()), "{kinds:?}");

    // A session with no item cannot close anything.
    h.store.insert_session(&session_row("s2", None)).unwrap();
    let t2 = h
        .manager
        .register_tool_token_for_test("s2", "personal")
        .await;
    let v = mcp(&h.harness, "s2", &t2, "work_close", json!({})).await;
    assert_eq!(v["error"], true, "{v}");
}
