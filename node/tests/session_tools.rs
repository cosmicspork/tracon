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
