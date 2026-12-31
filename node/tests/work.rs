//! The node keeps no tasks: Workboard does. The routes and tools that worked
//! the ledger are gone and say so, a session cannot be started on a task, and
//! what an older release stored is read by nothing but the export.

#[path = "support/mod.rs"]
mod support;
use support::harness::harness;
use support::http::call;
use support::state;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn mcp(app: &axum::Router, sid: &str, token: &str, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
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
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn the_task_routes_are_gone_and_only_the_export_is_left() {
    state::isolate();
    let h = harness().await;
    let task = support::rows::stored_task(&h.store, "personal", "Lay the schema", "");
    for (method, uri, body) in [
        ("GET", "/api/work?channel=personal".to_string(), None),
        ("GET", "/api/work/ready?channel=personal".into(), None),
        (
            "POST",
            "/api/work".into(),
            Some(json!({ "channel": "personal", "title": "x" })),
        ),
        ("GET", format!("/api/work/{}", task.id), None),
        ("DELETE", format!("/api/work/{}", task.id), None),
        ("POST", format!("/api/work/{}/close", task.id), None),
        ("GET", format!("/api/work/{}/links", task.id), None),
        (
            "POST",
            "/api/compose".into(),
            Some(json!({ "channel": "personal", "title": "x" })),
        ),
    ] {
        let (st, v) = call(&h.operator, method, &uri, body).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{method} {uri}: {v}");
    }
    let (st, v) = call(&h.operator, "GET", "/api/work/export", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["items"][0]["id"], task.id.as_str(), "{v}");
}

#[tokio::test]
async fn no_task_tool_is_listed_or_answered() {
    state::isolate();
    let h = harness().await;
    h.store
        .insert_session(&support::rows::session_row("s1", "n1", "personal"))
        .unwrap();
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;
    let v = mcp(&h.harness, "s1", &token, "tools/list", json!({})).await;
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"recall"), "{names:?}");
    for tool in [
        "work_ready",
        "work_discover",
        "work_list",
        "work_show",
        "work_update",
        "work_delete",
        "work_close",
        "work_create",
    ] {
        assert!(!names.contains(&tool), "{names:?}");
        let v = mcp(
            &h.harness,
            "s1",
            &token,
            "tools/call",
            json!({ "name": tool, "arguments": { "title": "x" } }),
        )
        .await;
        assert!(
            v["error"].is_object() || v["result"]["isError"] == true,
            "{tool}: {v}"
        );
    }
    let written: i64 = h
        .store
        .conn()
        .query_row("SELECT COUNT(*) FROM work_item", [], |r| r.get(0))
        .unwrap();
    assert_eq!(written, 0);
}

/// Naming a task is refused rather than dropped, so nobody believes a
/// session is on one.
#[tokio::test]
async fn a_session_started_on_a_task_is_refused_by_the_fields_name() {
    state::isolate();
    let h = harness().await;
    let (st, v) = call(
        &h.operator,
        "POST",
        "/api/sessions",
        Some(json!({
            "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a",
            "phase": "plan", "work_item_id": "it-1",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["error"]["fields"][0]["field"], "work_item_id", "{v}");
    assert!(h.store.list_sessions(None).unwrap().is_empty());
}

/// Work carried on from a session of an older release's task is told what
/// the task said, as often as it is carried on.
#[tokio::test]
async fn continuing_an_older_task_session_still_tells_the_task() {
    state::isolate();
    let h = harness().await;
    h.store
        .conn()
        .execute("UPDATE node SET state='ready' WHERE id='n1'", [])
        .unwrap();
    let task = support::rows::stored_task(
        &h.store,
        "personal",
        "Fix the invoices",
        "Totals are off by a cent.",
    );
    let mut old = support::rows::session_row("a", "n1", "personal");
    old.state = "closed".into();
    old.end_reason = Some("killed_user".into());
    old.work_item_id = Some(task.id.clone());
    h.store.insert_session(&old).unwrap();
    let mut next = support::rows::session_row("b", "n1", "personal");
    next.state = "closed".into();
    next.end_reason = Some("killed_user".into());
    next.continued_from = Some("a".into());
    h.store.insert_session(&next).unwrap();

    let (st, row) = call(&h.operator, "POST", "/api/sessions/b/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    let (note, _) = h
        .store
        .get_draft(row["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(note.contains("Fix the invoices"), "{note}");
    assert!(note.contains("> Totals are off by a cent."), "{note}");
}
