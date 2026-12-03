//! A setup proposal a session raised can be allowed with a restart: the
//! entry is written, the repository's setup rebuilt, and the session carried
//! on in it on the same workspace and branch (`mcp::setup::restart`).

#[path = "support/mod.rs"]
mod support;
use support::harness::{harness_with, Harness};

use axum::http::StatusCode;
use serde_json::{json, Value};

async fn node(cfg: tracon::config::Config) -> Harness {
    let h = harness_with(cfg).await;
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
    h
}

async fn create(h: &Harness, own: &str, extra: Value) -> (StatusCode, Value) {
    let mut spec = json!({
        "channel": "personal",
        "repo_path": format!("github.com/{own}/repo"),
        "model": "m/a",
        "initial_prompt": "match the client to the server's new field",
    });
    for (k, v) in extra.as_object().unwrap() {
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

async fn propose(h: &Harness, session: &str, args: Value) -> Result<Value, String> {
    let ctx = tracon::mcp::CallContext::session(session, "personal", h.manager.node_id());
    h.tools.call(&ctx, "repo_setup_propose", &args).await
}

async fn settled(h: &Harness, id: &str) -> tracon::store::approvals::ApprovalRow {
    for _ in 0..400 {
        let row = h.store.get_approval(id).unwrap().unwrap();
        if row.is_settled() {
            return row;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the approval did not settle");
}

/// Answered at the node: allowing a setup proposal is an admin action,
/// which only a local caller makes without a passkey.
async fn answer(h: &Harness, id: &str, option: &str) -> (StatusCode, Value) {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/permissions/{id}/answer"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "option_id": option }).to_string(),
        ))
        .unwrap();
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5000,
        ))));
    let res = h.operator.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn allowing_with_a_restart_carries_the_session_on_in_the_new_setup() {
    let h = node(Default::default()).await;
    support::state::managed_clone("sr-own");
    let (status, v) = create(&h, "sr-own", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    until_running(&h, &id).await;
    // A file the agent left uncommitted, in the workspace its sandbox mounts
    // (the local runtime keeps that volume as a directory).
    let volume = tracon::config::Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::volume_name(&id));
    std::fs::write(volume.join("NOTES.md"), "half done\n").unwrap();

    // What blocks it is said with `blocked`, not alone.
    let refused = propose(
        &h,
        &id,
        json!({ "checks": ["true"], "blocked_on": "no libssl" }),
    )
    .await;
    assert!(refused.unwrap_err().contains("set `blocked`"));
    let asked = propose(
        &h,
        &id,
        json!({
            "checks": ["true"],
            "why": "the trial passed once libssl-dev was installed",
            "blocked": true,
            "blocked_on": "libssl-dev is missing, so the crate does not build",
        }),
    )
    .await
    .unwrap();
    let approval = asked["approval_id"].as_str().unwrap().to_string();
    let card = h.store.get_approval(&approval).unwrap().unwrap();
    assert!(
        card.title.contains("the session is blocked on it"),
        "{}",
        card.title
    );
    assert!(
        card.title.contains("libssl-dev is missing"),
        "{}",
        card.title
    );
    let options: Value = serde_json::from_str(tracon::store::approvals::options_of(&card)).unwrap();
    assert!(
        options
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["option_id"] == "allow_restart"),
        "{options}"
    );

    let (status, body) = answer(&h, &approval, "allow_restart").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = settled(&h, &approval).await;
    assert_eq!(done.state, "succeeded", "{:?}", done.reason);
    let result: Value = serde_json::from_str(done.result.as_deref().unwrap()).unwrap();
    let next = result["restarted_as"]
        .as_str()
        .expect("restarted")
        .to_string();
    assert!(tracon::repo_setup::rebuilding(&id).is_none());

    // The entry is written, and the old session ended, continued by the new.
    let repo = tracon::environment::origin_repo(&h.store, Some(&next))
        .unwrap()
        .unwrap();
    let repos = h.manager.cfg().repos();
    let entry = repos.iter().find(|e| e.matches(&repo)).unwrap();
    assert_eq!(entry.checks.as_deref(), Some(&["true".to_string()][..]));
    let old = h.store.get_session(&id).unwrap().unwrap();
    assert_eq!(old.end_reason.as_deref(), Some("continued"), "{old:?}");
    let new = h.store.get_session(&next).unwrap().unwrap();
    assert_eq!(new.continued_from.as_deref(), Some(id.as_str()));
    assert_eq!(new.branch, old.branch);
    until_running(&h, &next).await;
    let prompt = h
        .store
        .last_event_payload(&next, "user_prompt")
        .unwrap()
        .map(|p| p.to_string())
        .unwrap_or_default();
    assert!(prompt.contains("What changed in the setup"), "{prompt}");
    assert!(prompt.contains("`checks`"), "{prompt}");
    let kept = volume.join("NOTES.md");
    assert_eq!(new.repo_path, format!("workspace://{id}"));
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "half done\n");
}

#[tokio::test]
async fn a_plain_allow_leaves_the_session_in_its_old_sandbox() {
    let h = node(Default::default()).await;
    support::state::managed_clone("sr-plain");
    let (_, v) = create(&h, "sr-plain", json!({})).await;
    let id = v["id"].as_str().unwrap().to_string();
    until_running(&h, &id).await;
    let asked = propose(&h, &id, json!({ "checks": ["true"] }))
        .await
        .unwrap();
    let approval = asked["approval_id"].as_str().unwrap().to_string();
    let (status, body) = answer(&h, &approval, "allow_once").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = settled(&h, &approval).await;
    assert_eq!(done.state, "succeeded", "{:?}", done.reason);
    let result: Value = serde_json::from_str(done.result.as_deref().unwrap()).unwrap();
    assert!(
        result["note"]
            .as_str()
            .unwrap()
            .contains("keeps its old sandbox"),
        "{result}"
    );
    assert!(result.get("restarted_as").is_none());
    assert_eq!(h.store.get_session(&id).unwrap().unwrap().state, "running");
}
