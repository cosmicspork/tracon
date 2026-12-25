//! Session lifecycle over the real HTTP API, with a fake harness in place of a
//! containerised omp. Covers what the operator actually does: start a session,
//! prompt it, answer a permission request, and kill it.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex};
use tower::ServiceExt;

use tracon::{
    adapter::{
        AdapterError, HarnessAdapter, HarnessEvent, HarnessHandle, PermissionReply, TurnResult,
    },
    config::Config,
    http::api::AppState,
    runner::Runner,
    session::Manager,
    store::{now_ms, NodeRow, Store},
    stream::Bus,
};

use support::fake::{FakeAdapter, FakeHandle};

struct Harness {
    app: axum::Router,
    store: Arc<Store>,
    manager: Manager,
    state: AppState,
}

impl Harness {
    async fn new(budget: i64) -> Self {
        Self::new_as(budget, "n1").await
    }

    /// A harness whose node is `node_id`.
    async fn new_as(budget: i64, node_id: &str) -> Self {
        let store = Arc::new(Store::open_in_memory().unwrap());
        store
            .put_node(&NodeRow {
                id: node_id.into(),
                name: "test".into(),
                state: "ready".into(),
                failed_check: None,
                failed_detail: None,
                harness_id: "fake".into(),
                harness_pinned: "1.0.0".into(),
                harness_found: Some("1.0.0".into()),
                models_json: Some(r#"[{"value":"m/a","name":"A"}]"#.into()),
                checked_at_ms: Some(now_ms()),
                is_self: 1,
                x25519_pub: None,
                last_seen_ms: None,
                reachable: 1,
                providers_json: None,
                app_version: None,
                wire_contract: None,
                policy_identity: None,
                policy_sha256: None,
                policy_receipt_v1: None,
                harnesses_json: None,
                runtimes_json: None,
                holds_operator_key: None,
                transfer_version: None,
            })
            .unwrap();
        let events = Arc::new(Mutex::new(None));
        let tokens = Arc::new(Mutex::new(100));
        let adapter = Arc::new(FakeAdapter {
            tx: events.clone(),
            tokens: tokens.clone(),
        });
        let mut cfg = Config::default();
        cfg.session.budget_tokens = budget;
        cfg.session.permission_timeout_secs = 1;
        let cfg = Arc::new(cfg);
        let tools = Arc::new(tracon::mcp::Tools {
            broker: Arc::new(Default::default()),
            cfg: cfg.clone(),
            policy: tracon::policy::Policy::shipped_shared(),
            http: reqwest::Client::new(),
            session: Default::default(),
            upstream: Default::default(),
        });
        let manager = Manager::new(
            store.clone(),
            Bus::new(),
            cfg.clone(),
            node_id.into(),
            tools.clone(),
            Default::default(),
            Arc::new(tracon::runner::local::LocalBackend),
        );
        let state = AppState {
            manager: manager.clone(),
            cfg,
            adapter,
            node_id: node_id.into(),
            tools,
            mesh: None,
            auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
            enroll: Default::default(),
        };
        let app = tracon::http::router(state.clone());
        Self {
            app,
            store,
            manager,
            state,
        }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder().method(method).uri(uri);
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }
}

#[tokio::test]
async fn a_plain_session_uses_the_node_model_default_without_a_work_item() {
    state::isolate();
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "forge.invalid/o/r",
                "initial_prompt": "inspect this repository",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "m/a");
    assert_eq!(body["phase"], "execute");
    assert!(body["work_item_id"].is_null());
    assert_eq!(body["budget_tokens"], 0);
}

/// A channel binds a model per phase, so the operator names one once. The
/// session gets past the model check on the binding alone; it is refused later
/// for want of a work item, which is how we know the model resolved.
#[tokio::test]
async fn a_channel_binds_a_model_to_each_phase() {
    state::isolate();
    let h = Harness::new(1000).await;
    h.store
        .channel_put(
            "personal",
            b"k",
            r#"{"phases":{"plan":{"model":"m/plan"},"execute":{"model":"m/build"}}}"#,
        )
        .unwrap();
    let bus = Bus::new();
    // A session holds its item, so each start below needs its own.
    let mk = |title: &str| {
        tracon::corpus::work::create(
            &h.store,
            &bus,
            "n1",
            tracon::corpus::work::NewWork {
                channel: "personal".into(),
                project_id: None,
                title: title.into(),
                body: String::new(),
                deps: vec![],
                priority: 0,
                discovered_from: None,
                discovered_by_session: None,
                discovered_by_lane: None,
                origin_plugin: None,
                origin_ref: None,
            },
        )
        .unwrap()
    };
    let start = |item: String, model: Value| {
        let h = &h;
        async move {
            h.call(
                "POST",
                "/api/sessions",
                Some(json!({
                    "channel": "personal",
                    "repo_path": "forge.invalid/o/r",
                    "work_item_id": item,
                    "phase": "plan",
                    "model": model,
                })),
            )
            .await
        }
    };
    // Empty model: the phase's binding supplies it.
    let (st, body) = start(mk("bound").id, json!("")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "m/plan");
    // An explicit model still wins over the binding.
    let (st, body) = start(mk("named").id, json!("m/a")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "m/a");
}

/// Naming a model is a request, not an exemption. `create` puts an explicit
/// model through the same provider check `preflight` runs, so a session never
/// starts on a model the channel cannot authenticate.
#[tokio::test]
async fn an_explicit_model_the_channel_cannot_authenticate_is_refused_by_create_too() {
    state::isolate();
    let h = Harness::new(1000).await;
    // `anthropic` is a configured provider and this broker holds no
    // credential for it, so nothing can be injected for this channel.
    let refused = h
        .manager
        .preflight(&tracon::session::NewSession {
            origin: None,
            channel: "personal".into(),
            repo_path: "/nonexistent/repo".into(),
            branch: None,
            base: None,
            work_item_id: None,
            model: "anthropic/claude-x".into(),
            budget_tokens: None,
            initial_prompt: None,
            node_id: None,
            phase: tracon::session::Phase::Execute,
            review_id: None,
            base_sha: None,
            workspace_id: None,
            parent_session: None,
            continued_from: None,
            forked_from: None,
            harness: None,
            on_exhaustion: None,
            told_reviews: Vec::new(),
            execute_on: None,
            started_by: Default::default(),
            sessions_budget_tokens: None,
            also_read: None,
            request_id: None,
            project_id: None,
        })
        .expect_err("preflight refuses an unauthenticatable model")
        .to_string();

    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "forge.invalid/o/r",
                "model": "anthropic/claude-x",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["error"]["message"], refused,
        "create must refuse it exactly as preflight does"
    );
    assert!(
        h.store.list_sessions(None).unwrap().is_empty(),
        "nothing should have been recorded"
    );

    // The check refuses what cannot be authenticated, not every explicit
    // model: an adapter-owned name from the node's catalogue still runs.
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "forge.invalid/o/r",
                "model": "m/a",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "m/a");
}

#[tokio::test]
async fn a_session_needs_a_ready_item_and_execute_needs_its_plan() {
    state::isolate();
    let h = Harness::new(1000).await;
    let bus = Bus::new();
    let mk = |title: &str, deps: Vec<String>| {
        tracon::corpus::work::create(
            &h.store,
            &bus,
            "n1",
            tracon::corpus::work::NewWork {
                channel: "personal".into(),
                project_id: None,
                title: title.into(),
                body: String::new(),
                deps,
                priority: 0,
                discovered_from: None,
                discovered_by_session: None,
                discovered_by_lane: None,
                origin_plugin: None,
                origin_ref: None,
            },
        )
        .unwrap()
    };
    let a = mk("A", vec![]);
    let b = mk("B", vec![a.id.clone()]);
    let base = json!({ "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a" });
    let spec = |extra: Value| {
        let mut v = base.clone();
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        v
    };
    // Plain execute sessions are unstructured by default.
    let (st, body) = h.call("POST", "/api/sessions", Some(spec(json!({})))).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert!(body["work_item_id"].is_null());
    // Blocked.
    let (st, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(spec(json!({"work_item_id": b.id, "phase": "plan"}))),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("blocked by open task"));
    // Ready, but execute has no plan yet.
    let (st, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(spec(json!({"work_item_id": a.id, "phase": "execute"}))),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("needs a plan"));
    // Unknown item.
    let (st, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(spec(json!({"work_item_id": "nope", "phase": "plan"}))),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no task"));
    // A plan session needs no task: it starts from its prompt.
    let (st, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(spec(json!({"phase": "plan"}))),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["phase"], "plan");
    assert!(body["work_item_id"].is_null());
}

#[tokio::test]
async fn an_unknown_field_is_refused_by_name_rather_than_dropped() {
    state::isolate();
    let h = Harness::new(1000).await;
    // `work_item` is what readiness takes; a session reads `work_item_id`.
    let (st, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a",
                "phase": "plan", "work_item": "w1",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["kind"], "unknown_field", "{body}");
    assert_eq!(
        body["error"]["message"],
        "unknown field \"work_item\"; did you mean \"work_item_id\"?"
    );
    assert_eq!(body["error"]["fields"][0]["field"], "work_item");
    assert!(h.store.list_sessions(None).unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_node_refuses_sessions_and_says_which_check_failed() {
    state::isolate();
    let h = Harness::new(1000).await;
    h.store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "test".into(),
            state: "refused".into(),
            failed_check: Some("network_isolated".into()),
            failed_detail: Some("tracon-int is not internal".into()),
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(
                json!({ "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a" }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not internal"));

    let (_, node) = h.call("GET", "/api/node", None).await;
    assert_eq!(node["state"], "refused");
    assert_eq!(node["failed_check"], "network_isolated");
}

#[tokio::test]
async fn a_version_mismatch_blocks_new_sessions() {
    state::isolate();
    let h = Harness::new(1000).await;
    h.store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "test".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.1.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(
                json!({ "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a" }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let msg = body["error"]["message"].as_str().unwrap();
    assert!(msg.contains("1.1.0") && msg.contains("1.0.0"), "{msg}");

    let (_, node) = h.call("GET", "/api/node", None).await;
    assert_eq!(node["harness"]["mismatch"], true);
}

#[tokio::test]
async fn drafts_survive_a_lost_client() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/sessions/{id}/draft"),
            Some(json!({ "text": "half a thought" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = h.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(body["session"]["draft"], "half a thought");

    // And on its own route, which is what a reconnecting client asks for: it
    // needs the one thing it cannot rebuild, not the whole session.
    let (status, draft) = h
        .call("GET", &format!("/api/sessions/{id}/draft"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(draft["text"], "half a thought");
    assert!(draft["updated_ms"].as_i64().unwrap() > 0);

    // Emptying the box on the node is how a client says "nothing typed".
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/sessions/{id}/draft"),
            Some(json!({ "text": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, draft) = h
        .call("GET", &format!("/api/sessions/{id}/draft"), None)
        .await;
    assert_eq!(draft["text"], "");
    assert_eq!(draft["updated_ms"], Value::Null);
}

/// A draft is the operator's, not a message: it lives in the node's database,
/// so it outlives the tab that typed it *and* the process that received it.
#[tokio::test]
async fn a_draft_survives_the_node_restarting() {
    state::isolate();
    let path = state::scratch("draft-restart").join("node.db");
    let id = {
        let store = Arc::new(Store::open(&path).unwrap());
        store
            .put_node(&NodeRow {
                id: "n1".into(),
                name: "t".into(),
                state: "ready".into(),
                failed_check: None,
                failed_detail: None,
                harness_id: "fake".into(),
                harness_pinned: "1.0.0".into(),
                harness_found: Some("1.0.0".into()),
                models_json: None,
                checked_at_ms: Some(now_ms()),
                is_self: 1,
                x25519_pub: None,
                last_seen_ms: None,
                reachable: 1,
                providers_json: None,
                app_version: None,
                wire_contract: None,
                policy_identity: None,
                policy_sha256: None,
                policy_receipt_v1: None,
                harnesses_json: None,
                runtimes_json: None,
                holds_operator_key: None,
                transfer_version: None,
            })
            .unwrap();
        let id = insert_running_session(&store, 1000);
        store
            .set_draft(&id, Some("the thought I had not finished"))
            .unwrap();
        id
    };
    // A new process, the same database.
    let store = Arc::new(Store::open(&path).unwrap());
    let (text, at) = store
        .get_draft(&id)
        .unwrap()
        .expect("the draft is still there");
    assert_eq!(text, "the thought I had not finished");
    assert!(at > 0);

    // And sending is what clears it — nothing else does.
    store.set_draft(&id, None).unwrap();
    assert_eq!(store.get_draft(&id).unwrap(), None);
}

/// A draft on a session that does not exist is a 404 rather than a silent
/// write nobody can read back.
#[tokio::test]
async fn a_draft_needs_a_session_to_belong_to() {
    state::isolate();
    let h = Harness::new(1000).await;
    let (status, _) = h
        .call(
            "PUT",
            "/api/sessions/nope/draft",
            Some(json!({ "text": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h.call("GET", "/api/sessions/nope/draft", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_queue_orders_waiting_before_running() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    h.store
        .insert_permission(&tracon::store::PermissionRow {
            id: "p1".into(),
            session_id: Some(id.clone()),
            node_id: "n1".into(),
            rpc_id: 0,
            tool_call_id: None,
            title: "run just test".into(),
            kind: Some("execute".into()),
            raw_input: None,
            options: "[]".into(),
            state: "new".into(),
            answer_option_id: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            expires_ms: now_ms() + 60_000,
        })
        .unwrap();
    let (status, body) = h.call("GET", "/api/queue", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["waiting"].as_array().unwrap().len(), 1);
    assert_eq!(body["waiting"][0]["title"], "run just test");
    assert_eq!(body["running"].as_array().unwrap().len(), 1);
}

/// A request arrives as "may I run this" and nothing else. Answering it used
/// to mean opening the session to find out what it was for, which is most of
/// the cost of the interruption: the queue carries that intent instead.
#[tokio::test]
async fn a_waiting_request_carries_the_intent_of_the_session_that_asked() {
    state::isolate();
    let h = Harness::new(1000).await;
    let item = tracon::corpus::work::create(
        &h.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Make the attention count mean something".into(),
            body: String::new(),
            deps: Vec::new(),
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    let id = insert_session_for_item(&h.store, 1000, Some(&item.id));
    h.store
        .insert_permission(&permission_row("p1", &id))
        .unwrap();

    let (status, body) = h.call("GET", "/api/queue", None).await;
    assert_eq!(status, StatusCode::OK);
    let waiting = &body["waiting"][0];
    // The request itself is unchanged; the intent sits beside it.
    assert_eq!(waiting["title"], "run just test");
    assert_eq!(waiting["session_id"], id.as_str());
    assert_eq!(
        waiting["intent"]["work_item_title"],
        "Make the attention count mean something"
    );
    assert_eq!(waiting["intent"]["work_item_id"], item.id.as_str());
    assert_eq!(waiting["intent"]["channel"], "personal");
    assert_eq!(waiting["intent"]["phase"], "execute");
    assert_eq!(waiting["intent"]["branch"], "feat/x");
    assert_eq!(waiting["intent"]["session_state"], "running");
    // The same intent reaches the session screen, where the card is inline.
    let (_, session) = h.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(
        session["waiting"][0]["intent"]["work_item_title"],
        "Make the attention count mean something"
    );
}

/// A session with no item still explains itself as far as it can, and a
/// request that arrives before its session does is still listed.
#[tokio::test]
async fn intent_is_partial_rather_than_absent_when_the_ledger_is_not_involved() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    h.store
        .insert_permission(&permission_row("p1", &id))
        .unwrap();
    let (_, body) = h.call("GET", "/api/queue", None).await;
    let intent = &body["waiting"][0]["intent"];
    assert_eq!(intent["work_item_id"], Value::Null);
    assert_eq!(intent["work_item_title"], Value::Null);
    assert_eq!(intent["channel"], "personal");
}

/// Deny-by-default is the contract for an unanswered request. A supervisor
/// that went down with the process never got to apply it, and the row it left
/// behind is not a decision anyone can make: no answer reaches a harness that
/// is gone. The sweep the node runs finds exactly those.
#[tokio::test]
async fn requests_outliving_their_session_are_denied_rather_than_left_waiting() {
    state::isolate();
    let h = Harness::new(1000).await;
    let live = insert_running_session(&h.store, 1000);
    let ended = insert_running_session(&h.store, 1000);
    h.store
        .insert_permission(&permission_row("live", &live))
        .unwrap();
    h.store
        .insert_permission(&permission_row("orphan", &ended))
        .unwrap();
    h.store
        .update_session(
            &ended,
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                ..Default::default()
            },
        )
        .unwrap();

    let orphaned = h.store.orphaned_permissions("n1").unwrap();
    assert_eq!(
        orphaned.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        vec!["orphan"]
    );
    // Another node's row is that node's to close, however its session looks.
    assert!(h.store.orphaned_permissions("n2").unwrap().is_empty());

    for p in &orphaned {
        assert!(h
            .store
            .resolve_permission(&p.id, "expired", None, p.created_mono_ms)
            .unwrap());
    }
    let (_, body) = h.call("GET", "/api/queue", None).await;
    let waiting = body["waiting"].as_array().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["id"], "live");
}

fn permission_row(id: &str, session_id: &str) -> tracon::store::PermissionRow {
    tracon::store::PermissionRow {
        id: id.into(),
        session_id: Some(session_id.into()),
        node_id: "n1".into(),
        rpc_id: 0,
        tool_call_id: None,
        title: "run just test".into(),
        kind: Some("execute".into()),
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now_ms() + 60_000,
    }
}

#[tokio::test]
async fn prompting_a_session_that_is_not_running_is_refused() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    // Not registered with the manager, so it is not live on this node.
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/sessions/{id}/prompt"),
            Some(json!({ "text": "hello" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not running"));
}

#[tokio::test]
async fn events_are_readable_after_a_given_seq() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    for i in 0..3 {
        h.store
            .append_event(&tracon::store::NewEvent {
                session_id: id.clone(),
                work_item_id: None,
                kind: "message".into(),
                ref_id: None,
                payload: json!({ "i": i }),
                at_ms: now_ms(),
                mono_ms: i,
            })
            .unwrap();
    }
    let (_, all) = h
        .call("GET", &format!("/api/sessions/{id}/events"), None)
        .await;
    assert_eq!(all.as_array().unwrap().len(), 3);
    let first_seq = all[0]["seq"].as_i64().unwrap();
    let (_, rest) = h
        .call(
            "GET",
            &format!("/api/sessions/{id}/events?after={first_seq}"),
            None,
        )
        .await;
    assert_eq!(rest.as_array().unwrap().len(), 2);
}

/// A budget is the owning node's to change, and an ended session has none
/// left to change.
#[tokio::test]
async fn a_budget_is_not_changed_for_another_nodes_session_or_an_ended_one() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    let mut away = h.store.get_session(&id).unwrap().unwrap();
    away.id = format!("{id}-away");
    away.node_id = "n2".into();
    h.store
        .put_node(&NodeRow {
            id: "n2".into(),
            name: "peer".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 0,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    h.store.insert_session(&away).unwrap();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/sessions/{}/budget", away.id),
            Some(json!({ "budget_tokens": 5_000 })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("on the node that runs it"));

    h.store
        .update_session(&id, tracon::store::SessionPatch::state("closed"))
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/sessions/{id}/budget"),
            Some(json!({ "budget_tokens": 5_000 })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        h.store.get_session(&id).unwrap().unwrap().budget_tokens,
        1000
    );
    assert!(h
        .store
        .last_event_payload(&id, "budget_changed")
        .unwrap()
        .is_none());
}

/// A take-back the node could not do becomes one `workspace_sync` event on
/// the session whose sandbox it was, however many follow it, and the session
/// API says how current the node's copy is from it once the sandbox is gone.
#[tokio::test]
async fn a_failed_take_back_is_one_event_on_its_session_and_in_its_api() {
    use tracon::runner::sandbox_files::{SyncOutcome, SyncReport};
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    let other = insert_running_session(&h.store, 1000);
    for (session, container) in [(&id, "tracon-h-sync1"), (&other, "tracon-h-sync2")] {
        h.store
            .update_session(
                session,
                tracon::store::SessionPatch {
                    container_name: Some(container.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let report = |failures: u32, why: &str, record: bool| SyncReport {
        sandbox: "tracon-h-sync1".into(),
        outcome: SyncOutcome::Failed,
        why: why.into(),
        files: 0,
        bytes: 0,
        ms: 40,
        error: Some("the tree is over the checkout limits".into()),
        failures,
        recovered: 0,
        last_ok_ms: Some(1_000),
        record,
    };
    let syncs = |session: &str| {
        h.store
            .events_after(session, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "workspace_sync")
            .collect::<Vec<_>>()
    };
    // Nothing yet: a session nothing was taken back from says nothing.
    let (_, body) = h.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(body["files_sync"], Value::Null);

    h.manager
        .workspace_synced(&report(1, "during a turn", true));
    h.manager.workspace_synced(&report(2, "turn end", false));
    let recorded = syncs(&id);
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    let payload = &recorded[0].payload;
    assert_eq!(payload["outcome"], "failed");
    assert_eq!(payload["why"], "during a turn");
    assert_eq!(payload["failures"], 1);
    assert_eq!(payload["last_ok_ms"], 1_000);
    assert_eq!(payload["error"], "the tree is over the checkout limits");
    assert!(syncs(&other).is_empty(), "only the sandbox's own session");
    let (_, body) = h.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(body["files_sync"]["failures"], 1);
    assert_eq!(body["files_sync"]["live"], false);
    assert_eq!(body["files_sync"]["last_ok_ms"], 1_000);

    // The last take-back is always recorded, and the count it carries is
    // the API's.
    h.manager.workspace_synced(&report(3, "exit", true));
    assert_eq!(syncs(&id).len(), 2);
    let (_, body) = h.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(body["files_sync"]["failures"], 3);
    assert_eq!(body["files_sync"]["why"], "exit");
    assert_eq!(
        body["files_sync"]["last_error"],
        "the tree is over the checkout limits"
    );

    // A sandbox that is no session's (a preparation's) records nothing.
    let mut stray = report(1, "exit", true);
    stray.sandbox = "tracon-prep-x".into();
    h.manager.workspace_synced(&stray);
    assert_eq!(syncs(&id).len(), 2);
}

fn insert_running_session(store: &Arc<Store>, budget: i64) -> String {
    insert_session_for_item(store, budget, None)
}

fn insert_session_for_item(store: &Arc<Store>, budget: i64, item: Option<&str>) -> String {
    let id = uuid::Uuid::now_v7().to_string();
    store
        .insert_session(&tracon::store::SessionRow {
            id: id.clone(),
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
            budget_tokens: budget,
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
        })
        .unwrap();
    id
}

// ---- supervisor behaviour -------------------------------------------------
//
// Driven directly, so the states that matter are tested without a container or
// a git repo in the way.

use std::time::{Duration, Instant};
use tracon::session::supervisor::{Command, Prompted, Supervisor};

/// The supervisor tears down its container on exit; these tests have none.
struct NoRunner;

#[async_trait]
impl Runner for NoRunner {
    async fn spawn(
        &self,
        _cmd: tracon::runner::RunnerCommand,
    ) -> Result<tracon::runner::Spawned, tracon::runner::RunnerError> {
        unreachable!("the fake adapter never spawns")
    }
    async fn run_capture(
        &self,
        _cmd: tracon::runner::RunnerCommand,
    ) -> Result<std::process::Output, tracon::runner::RunnerError> {
        unreachable!("the fake adapter never spawns")
    }
    async fn kill(&self, _name: &str) -> Result<(), tracon::runner::RunnerError> {
        Ok(())
    }
}

struct Rig {
    store: Arc<Store>,
    session_id: String,
    events: mpsc::Sender<HarnessEvent>,
    commands: mpsc::Sender<Command>,
}

impl Rig {
    async fn start(budget: i64, permission_timeout: Duration) -> Self {
        Self::start_with_handle(
            budget,
            permission_timeout,
            Arc::new(FakeHandle {
                prompts: Arc::new(Mutex::new(Vec::new())),
                tokens: Arc::new(Mutex::new(1500)),
                killed: Arc::new(Mutex::new(false)),
            }),
        )
        .await
    }

    /// Same as `start`, but with the harness handle a test wants to control
    /// directly (e.g. one whose turns never resolve on their own).
    async fn start_with_handle(
        budget: i64,
        permission_timeout: Duration,
        handle: Arc<dyn HarnessHandle>,
    ) -> Self {
        Self::start_full(
            budget,
            permission_timeout,
            handle,
            Vec::new(),
            Default::default(),
        )
        .await
    }

    /// A rig whose operator requires `checks` at review.
    async fn start_with_checks(checks: &[&str]) -> Self {
        Self::start_full(
            10_000,
            Duration::from_secs(60),
            Arc::new(FakeHandle {
                prompts: Arc::new(Mutex::new(Vec::new())),
                tokens: Arc::new(Mutex::new(1500)),
                killed: Arc::new(Mutex::new(false)),
            }),
            checks.iter().map(|c| c.to_string()).collect(),
            Default::default(),
        )
        .await
    }

    /// A rig deciding against the policy the node ships.
    async fn start_with_shipped_policy() -> Self {
        Self::start_full(
            10_000,
            Duration::from_secs(60),
            Arc::new(FakeHandle {
                prompts: Arc::new(Mutex::new(Vec::new())),
                tokens: Arc::new(Mutex::new(1500)),
                killed: Arc::new(Mutex::new(false)),
            }),
            Vec::new(),
            tracon::policy::Policy::shipped_shared(),
        )
        .await
    }

    async fn start_full(
        budget: i64,
        permission_timeout: Duration,
        handle: Arc<dyn HarnessHandle>,
        checks: Vec<String>,
        policy: Arc<parking_lot::RwLock<tracon::policy::Policy>>,
    ) -> Self {
        let store = Arc::new(Store::open_in_memory().unwrap());
        store
            .put_node(&NodeRow {
                id: "n1".into(),
                name: "t".into(),
                state: "ready".into(),
                failed_check: None,
                failed_detail: None,
                harness_id: "fake".into(),
                harness_pinned: "1.0.0".into(),
                harness_found: Some("1.0.0".into()),
                models_json: None,
                checked_at_ms: Some(now_ms()),
                is_self: 1,
                x25519_pub: None,
                last_seen_ms: None,
                reachable: 1,
                providers_json: None,
                app_version: None,
                wire_contract: None,
                policy_identity: None,
                policy_sha256: None,
                policy_receipt_v1: None,
                harnesses_json: None,
                runtimes_json: None,
                holds_operator_key: None,
                transfer_version: None,
            })
            .unwrap();
        let session_id = insert_running_session(&store, budget);
        // `Supervisor::run` only claims a row still `starting`, matching the
        // real startup handoff; a `Rig` drives the supervisor directly,
        // without going through `Manager::start`.
        store
            .update_session(
                &session_id,
                tracon::store::SessionPatch {
                    state: Some("starting".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let (ev_tx, ev_rx) = mpsc::channel(64);
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let sup = Supervisor::new(
            session_id.clone(),
            "n1".into(),
            store.clone(),
            Bus::new(),
            handle,
            Instant::now(),
            permission_timeout,
            cmd_tx.clone(),
            Arc::new(NoRunner),
            "tracon-h-test".into(),
            policy,
            "personal".into(),
        )
        .with_checks(checks);
        tokio::spawn(sup.run(ev_rx, cmd_rx));
        let rig = Self {
            store,
            session_id,
            events: ev_tx,
            commands: cmd_tx,
        };
        assert!(
            rig.await_state("running").await,
            "the session never started: {:?}",
            rig.store.get_session(&rig.session_id).unwrap()
        );
        rig
    }

    async fn await_state(&self, want: &str) -> bool {
        for _ in 0..200 {
            if let Ok(Some(s)) = self.store.get_session(&self.session_id) {
                if s.state == want {
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// Wait until the log carries at least `n` events of `kind`.
    async fn await_events(&self, kind: &str, n: usize) -> bool {
        for _ in 0..200 {
            if self.kinds().iter().filter(|k| *k == kind).count() >= n {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    fn kinds(&self) -> Vec<String> {
        self.store
            .events_after(&self.session_id, 0, 500)
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }

    async fn request_permission(&self) -> oneshot::Receiver<PermissionReply> {
        self.request_command("just test").await
    }

    async fn request_command(&self, command: &str) -> oneshot::Receiver<PermissionReply> {
        let (reply, wait) = oneshot::channel();
        self.events
            .send(HarnessEvent::Permission {
                request: tracon::adapter::PermissionRequest {
                    tool_call_id: Some("call|fc".into()),
                    title: format!("run {command}"),
                    action: "bash".into(),
                    kind: Some("execute".into()),
                    resource: None,
                    command: Some(command.into()),
                    raw_input: None,
                    options: vec![],
                    parent_tool_call_id: None,
                },
                reply,
            })
            .await
            .unwrap();
        wait
    }

    async fn answer(&self, permission_id: &str, option_id: &str) -> Result<(), String> {
        let (ack, done) = oneshot::channel();
        self.commands
            .send(Command::Answer {
                permission_id: permission_id.into(),
                option_id: option_id.into(),
                arguments: None,
                ack,
            })
            .await
            .unwrap();
        done.await.unwrap()
    }
}

/// "Allow for this session" answers the harness once, and the node remembers
/// it: the next call in the same scope runs without asking, a call outside it
/// is still asked, and the log says which rule let each one through.
#[tokio::test]
async fn a_session_grant_answers_once_and_spares_the_next_ask_in_its_scope() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let first = rig.request_command("cargo test -p tracon").await;
    assert!(rig.await_state("waiting_on_you").await);
    let open = rig.store.open_permissions().unwrap();
    let offered: Vec<serde_json::Value> = serde_json::from_str(&open[0].options).unwrap();
    let grant = offered
        .iter()
        .find(|o| o["kind"] == "allow_session")
        .expect("the node offers a session grant");
    assert_eq!(grant["name"], "Allow `cargo test …` for this session");

    rig.answer(&open[0].id, "allow_session").await.unwrap();
    match first.await.unwrap() {
        PermissionReply::Selected(o) => assert_eq!(o, "allow_once", "the harness is answered once"),
        other => panic!("expected a selection, got {other:?}"),
    }

    let second = rig.request_command("cargo test --no-fail-fast").await;
    match second.await.unwrap() {
        PermissionReply::Selected(o) => assert_eq!(o, "allow_once"),
        other => panic!("expected a selection, got {other:?}"),
    }
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let answer = events
        .iter()
        .find(|e| e.kind == "permission_answer")
        .unwrap();
    assert_eq!(answer.payload["grant"], "command:cargo test");
    assert!(events
        .iter()
        .any(|e| e.kind == "policy_allowed" && e.payload["rule"] == "session-grant"));

    // Outside the grant's scope it is asked again.
    let _third = rig.request_command("cargo build").await;
    assert!(rig.await_state("waiting_on_you").await);
}

/// Claude Code runs reads and searches on its own rules and never asks, so
/// the node records the decision its policy makes for each such call: the
/// same `policy_allowed` an asking harness leaves, naming the same rule. A
/// call the policy would not have allowed is still recorded, as the harness's
/// doing, and the node's own tools are recorded as they are when asked.
#[tokio::test]
async fn a_tool_call_the_harness_ran_unasked_is_recorded_against_the_policy() {
    state::isolate();
    let rig = Rig::start_with_shipped_policy().await;
    let unasked = |id: &str, action: &str, resource: Option<&str>, command: Option<&str>| {
        HarnessEvent::Decided(tracon::adapter::PermissionRequest::managed(
            Some(id.into()),
            format!("{action}: …"),
            action,
            resource.map(str::to_string),
            command.map(str::to_string),
            None,
            Vec::new(),
        ))
    };
    for ev in [
        unasked("t1", "Read", Some("/work/src/lib.rs"), None),
        unasked("t2", "Bash", None, Some("git push origin main")),
        unasked("t3", "mcp__tracon__work_get", None, None),
    ] {
        rig.events.send(ev).await.unwrap();
    }
    assert!(
        rig.await_events("policy_allowed", 3).await,
        "{:?}",
        rig.kinds()
    );
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let allowed: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "policy_allowed")
        .map(|e| &e.payload)
        .collect();
    assert_eq!(allowed[0]["tool_call_id"], "t1");
    assert_eq!(allowed[0]["kind"], "read");
    assert_eq!(allowed[0]["rule"], "reads-and-thoughts");
    assert_eq!(allowed[0]["policy"], "allow");
    assert_eq!(allowed[0]["decided_by"], "harness");
    assert_eq!(allowed[1]["policy"], "deny");
    assert_eq!(allowed[1]["rule"], "harness");
    assert_eq!(allowed[2]["rule"], "node-tool");
    assert_eq!(allowed[2]["policy"], "allow");
    // Nothing is asked: the calls have already run.
    assert!(rig.store.open_permissions().unwrap().is_empty());
    assert!(!rig.kinds().iter().any(|k| k == "policy_denied"));
}

/// Claude Code loads a deferred tool's definition with `ToolSearch` and never
/// asks. The node records it as the read it is, allowed by the policy's own
/// rule, rather than as a call its policy would have asked about.
#[tokio::test]
async fn a_tool_search_claude_code_ran_unasked_is_an_allowed_read() {
    state::isolate();
    let rig = Rig::start_with_shipped_policy().await;
    rig.events
        .send(HarnessEvent::Decided(tracon::adapter::claude::decided(
            "toolu_9",
            "ToolSearch",
            json!({ "query": "select:mcp__tracon__work_get", "max_results": 5 }),
        )))
        .await
        .unwrap();
    assert!(
        rig.await_events("policy_allowed", 1).await,
        "{:?}",
        rig.kinds()
    );
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let allowed = &events
        .iter()
        .find(|e| e.kind == "policy_allowed")
        .unwrap()
        .payload;
    assert_eq!(allowed["tool_call_id"], "toolu_9");
    assert_eq!(allowed["action"], "toolsearch");
    assert_eq!(allowed["kind"], "read");
    assert_eq!(allowed["policy"], "allow");
    // `harness` is the rule a call the policy would not have allowed is
    // recorded under, alongside the warning.
    assert_eq!(allowed["rule"], "reads-and-thoughts");
    assert_eq!(allowed["decided_by"], "harness");
    assert!(rig.store.open_permissions().unwrap().is_empty());
}

/// The operator's own required checks run without asking when the session
/// runs them exactly as configured; anything else on the same tool is asked.
#[tokio::test]
async fn the_operators_required_checks_run_without_asking() {
    state::isolate();
    let rig = Rig::start_with_checks(&["just check"]).await;
    match rig.request_command(" just check ").await.await.unwrap() {
        PermissionReply::Selected(o) => assert_eq!(o, "allow_once"),
        other => panic!("expected a selection, got {other:?}"),
    }
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "policy_allowed" && e.payload["rule"] == "operator-checks"));

    let _other = rig.request_command("just check && just deploy").await;
    assert!(rig.await_state("waiting_on_you").await);
}

#[tokio::test]
async fn a_permission_request_moves_the_session_to_waiting_and_back() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);

    let open = rig.store.open_permissions().unwrap();
    assert_eq!(open.len(), 1);
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Answer {
            permission_id: open[0].id.clone(),
            option_id: "allow_once".into(),
            arguments: None,
            ack,
        })
        .await
        .unwrap();
    done.await.unwrap().unwrap();

    // The harness gets the operator's answer, verbatim.
    match answer.await.unwrap() {
        PermissionReply::Selected(o) => assert_eq!(o, "allow_once"),
        other => panic!("expected a selection, got {other:?}"),
    }
    assert!(rig.await_state("running").await);
    assert!(rig.kinds().contains(&"permission_answer".to_string()));
    assert!(rig.store.open_permissions().unwrap().is_empty());
}

#[tokio::test]
async fn a_brokered_tool_call_the_policy_does_not_cover_waits_on_the_operator() {
    state::isolate();
    // The node's own tools are gated by the same queue as the harness's: a
    // call the bundle does not name lands on the session as a request of kind
    // `tool`, and the operator's answer reaches the caller verbatim.
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let (reply, wait) = oneshot::channel();
    rig.commands
        .send(Command::Permission {
            request: tracon::adapter::PermissionRequest {
                tool_call_id: None,
                title: "issue_comment {\"key\":\"WRK-1\"}".into(),
                action: "issue_comment".into(),
                kind: Some(tracon::mcp::TOOL_KIND.into()),
                resource: None,
                command: None,
                raw_input: Some(json!({ "tool": "issue_comment" })),
                options: vec![],
                parent_tool_call_id: None,
            },
            reply,
        })
        .await
        .unwrap();
    assert!(rig.await_state("waiting_on_you").await);
    let open = rig.store.open_permissions().unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].kind.as_deref(), Some("tool"));
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Answer {
            permission_id: open[0].id.clone(),
            option_id: "reject_once".into(),
            arguments: None,
            ack,
        })
        .await
        .unwrap();
    done.await.unwrap().unwrap();
    match wait.await.unwrap() {
        PermissionReply::Selected(o) => assert_eq!(o, "reject_once"),
        other => panic!("expected a selection, got {other:?}"),
    }
    assert!(rig.await_state("running").await);
}

#[tokio::test]
async fn a_brokered_tool_call_can_be_allowed_with_the_operators_edits() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let (reply, wait) = oneshot::channel();
    rig.commands
        .send(Command::Permission {
            request: tracon::adapter::PermissionRequest {
                tool_call_id: None,
                title: "issue_comment {\"key\":\"WRK-1\"}".into(),
                action: "issue_comment".into(),
                kind: Some(tracon::mcp::TOOL_KIND.into()),
                resource: None,
                command: None,
                raw_input: Some(json!({ "tool": "issue_comment" })),
                options: vec![],
                parent_tool_call_id: None,
            },
            reply,
        })
        .await
        .unwrap();
    assert!(rig.await_state("waiting_on_you").await);
    let open = rig.store.open_permissions().unwrap();
    let edited = json!({ "key": "WRK-1", "body": "the operator's words" });
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Answer {
            permission_id: open[0].id.clone(),
            option_id: "allow_once".into(),
            arguments: Some(edited.clone()),
            ack,
        })
        .await
        .unwrap();
    done.await.unwrap().unwrap();
    match wait.await.unwrap() {
        PermissionReply::Edited {
            option_id,
            arguments,
        } => {
            assert_eq!(option_id, "allow_once");
            assert_eq!(arguments, edited);
        }
        other => panic!("expected an edited allow, got {other:?}"),
    }
}

#[tokio::test]
async fn a_harness_request_cannot_be_answered_with_edited_arguments() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let _answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);
    let open = rig.store.open_permissions().unwrap();
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Answer {
            permission_id: open[0].id.clone(),
            option_id: "allow_once".into(),
            arguments: Some(json!({ "command": "something else" })),
            ack,
        })
        .await
        .unwrap();
    let err = done.await.unwrap().unwrap_err();
    assert!(err.contains("brokered tool call"), "{err}");
    // Still the operator's to decide.
    assert_eq!(rig.store.open_permissions().unwrap().len(), 1);
}

/// A call the node's policy refuses is answered as the policy's refusal, with
/// the rule and its reason, so the harness does not tell the agent the
/// operator declined it.
#[tokio::test]
async fn a_policy_refusal_reaches_the_harness_as_the_policys() {
    state::isolate();
    let rig = Rig::start_with_shipped_policy().await;
    let answer = rig.request_command("cat /root/.claude/settings.json").await;
    match tokio::time::timeout(Duration::from_secs(15), answer).await {
        Ok(Ok(PermissionReply::Refused { rule, reason })) => {
            assert_eq!(rule.as_deref(), Some("harness-settings"));
            assert!(
                reason.as_deref().is_some_and(|r| r.contains("settings")),
                "{reason:?}"
            );
        }
        other => panic!("expected the policy's refusal, got {other:?}"),
    }
    assert!(rig.kinds().iter().any(|k| k == "policy_denied"));
    assert!(rig.store.open_permissions().unwrap().is_empty());
}

#[tokio::test]
async fn an_unanswered_request_is_denied_by_default() {
    state::isolate();
    // Deny-on-expiry is the whole point of the gate: silence is a refusal.
    let rig = Rig::start(10_000, Duration::from_millis(50)).await;
    let answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);

    // Withdrawn, which every adapter answers as a deny, and which Claude Code
    // tells the agent as an expiry rather than as the operator declining.
    match tokio::time::timeout(Duration::from_secs(15), answer).await {
        Ok(Ok(PermissionReply::Cancelled)) => {}
        other => panic!("expected a withdrawn request on expiry, got {other:?}"),
    }
    assert!(rig.await_state("running").await);
    let kinds = rig.kinds();
    assert!(
        kinds.contains(&"permission_expired".to_string()),
        "{kinds:?}"
    );
    assert!(rig.store.open_permissions().unwrap().is_empty());
}
/// A card's deadline counts only time the node was awake. The wall clock
/// running past it, as it does across a suspend, does not deny it: the
/// supervisor judges on its monotonic clock.
#[tokio::test]
async fn a_request_is_not_denied_because_the_wall_clock_ran_past_its_deadline() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let _answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);
    assert_eq!(rig.store.open_permissions().unwrap().len(), 1);
    // The wall-clock deadline is now behind us, as after a long suspend.
    rig.store.extend_open_permissions("n1", -120_000).unwrap();
    assert!(rig.store.open_permissions().unwrap()[0].expires_ms < now_ms());
    // Past the supervisor's expiry tick.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(
        rig.store.open_permissions().unwrap().len(),
        1,
        "only awake time counts towards a card's deadline"
    );
}

/// A suspend the node notices is recorded on the sessions it caught, and the
/// cards that were waiting keep the time they had left.
#[tokio::test]
async fn a_noticed_suspend_is_recorded_and_moves_waiting_deadlines_on() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    let mut row = permission_row("p-asleep", &id);
    row.node_id = "n1".into();
    let before = row.expires_ms;
    h.store.insert_permission(&row).unwrap();

    let awake = tracon::awake::Awake::new(h.manager.clone());
    awake.suspended(Duration::from_secs(19 * 60)).await;

    let after = h
        .store
        .open_permissions()
        .unwrap()
        .into_iter()
        .find(|p| p.id == "p-asleep")
        .unwrap();
    assert_eq!(after.expires_ms, before + 19 * 60 * 1000);
    let events = h.store.events_after(&id, 0, 100).unwrap();
    let suspended = events
        .iter()
        .find(|e| e.kind == "host_suspended")
        .expect("the interruption is on the session");
    assert_eq!(suspended.payload["asleep_ms"], 19 * 60 * 1000);
    let status = awake.status();
    assert_eq!(
        status.last_suspend.map(|s| s.asleep_ms),
        Some(19 * 60 * 1000)
    );
}

#[tokio::test]
async fn pause_fences_prompts_and_pending_permissions_until_resume() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let permission = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);

    let (ack, wait) = oneshot::channel();
    rig.commands
        .send(Command::Pause {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "operator review".into(),
            ack,
        })
        .await
        .unwrap();
    assert!(wait.await.unwrap().is_ok());
    assert!(rig.await_state("paused").await);
    assert!(matches!(
        permission.await.unwrap(),
        PermissionReply::Cancelled
    ));

    let (prompt_ack, prompt_wait) = oneshot::channel();
    rig.commands
        .send(Command::Prompt {
            text: "do not start".into(),
            ack: prompt_ack,
        })
        .await
        .unwrap();
    assert_eq!(prompt_wait.await.unwrap(), Err("session is paused".into()));

    let (ack, wait) = oneshot::channel();
    rig.commands
        .send(Command::Resume {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "review complete".into(),
            ack,
        })
        .await
        .unwrap();
    assert!(wait.await.unwrap().is_ok());
    assert!(rig.await_state("running").await);
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "session_paused"
            && event.payload["source"] == "operator"
            && event.payload["reason"] == "operator review"
    }));
    assert!(events.iter().any(|event| {
        event.kind == "session_resumed"
            && event.payload["source"] == "operator"
            && event.payload["reason"] == "review complete"
    }));
}

/// Blocks forever in `prompt`, so a test can hold a turn open across several
/// commands without racing the harness's own completion.
struct BlockingHandle;

#[async_trait]
impl HarnessHandle for BlockingHandle {
    fn harness_session_id(&self) -> &str {
        "blocking"
    }
    fn compat(&self) -> tracon::adapter::HarnessCompat {
        tracon::adapter::HarnessCompat {
            agent: "blocking".into(),
            version: "1.0.0".into(),
            protocol: "fake/1".into(),
        }
    }
    async fn prompt(&self, _text: String) -> Result<TurnResult, AdapterError> {
        std::future::pending().await
    }
    async fn cancel(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    async fn close(&self) -> Result<(), AdapterError> {
        Ok(())
    }
}

/// The regression `pause_fences_prompts_and_pending_permissions_until_resume`
/// does not cover: the adapter's event barrier (639f77f) flushes every
/// harness event from a cancelled turn onto the queue before `TurnDone` is
/// even sent, so a stale permission from that turn is always already sitting
/// there by the time the supervisor sees the completion. Draining it
/// synchronously, while still fenced, is what keeps it from surviving to be
/// treated as live once the operator resumes.
#[tokio::test]
async fn a_stale_permission_behind_a_paused_turns_completion_is_drained_before_resume() {
    state::isolate();
    let rig =
        Rig::start_with_handle(10_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;

    let (prompt_ack, prompt_wait) = oneshot::channel();
    rig.commands
        .send(Command::Prompt {
            text: "do the thing".into(),
            ack: prompt_ack,
        })
        .await
        .unwrap();
    // The prompt call itself never resolves (`BlockingHandle`); registering
    // the turn does, so no background completion can race what follows.
    assert_eq!(prompt_wait.await.unwrap(), Ok(Prompted::Sent));

    let (pause_ack, pause_wait) = oneshot::channel();
    rig.commands
        .send(Command::Pause {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "operator review".into(),
            ack: pause_ack,
        })
        .await
        .unwrap();
    assert!(pause_wait.await.unwrap().is_ok());
    assert!(rig.await_state("paused").await);

    // A permission request the cancelled turn's own harness left queued,
    // exactly as the adapter's barrier would: ahead of the `TurnDone` that
    // reports the turn over.
    let permission = rig.request_permission().await;
    rig.commands
        .send(Command::TurnDone {
            turn_id: 1,
            kind: "turn_end",
            payload: json!({}),
            tokens: 0,
        })
        .await
        .unwrap();
    let (resume_ack, resume_wait) = oneshot::channel();
    rig.commands
        .send(Command::Resume {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "review complete".into(),
            ack: resume_ack,
        })
        .await
        .unwrap();

    assert!(
        resume_wait.await.unwrap().is_ok(),
        "resume should succeed once the paused turn's completion lands"
    );
    assert!(rig.await_state("running").await);
    match permission.await.unwrap() {
        PermissionReply::Cancelled => {}
        other => panic!(
            "a permission queued behind a paused turn's completion must be cancelled, not left to reach policy live: {other:?}"
        ),
    }
    assert!(
        rig.store.open_permissions().unwrap().is_empty(),
        "the drained permission must not still be waiting on the operator after resume"
    );
}

/// The startup handoff's final `startable` check happens before this task is
/// registered in `live` or spawned; a Stop landing in that gap closes the
/// row directly (`Manager::stop`'s stale-row fallback). `Supervisor::run`
/// must never resurrect what Stop already made terminal.
#[tokio::test]
async fn a_stop_that_lands_before_the_startup_handoff_is_never_resurrected() {
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "t".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let session_id = insert_running_session(&store, 10_000);
    // Stop won the race: the row is terminal before this task is ever
    // registered in `live` or spawned, exactly as `Manager::stop`'s
    // stale-row fallback leaves it.
    store
        .update_session(
            &session_id,
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                end_reason: Some("killed_user".into()),
                turn_active: Some(false),
                ..Default::default()
            },
        )
        .unwrap();

    let (_ev_tx, ev_rx) = mpsc::channel(64);
    let (cmd_tx, cmd_rx) = mpsc::channel(16);
    let handle = Arc::new(FakeHandle {
        prompts: Arc::new(Mutex::new(Vec::new())),
        tokens: Arc::new(Mutex::new(1500)),
        killed: Arc::new(Mutex::new(false)),
    });
    let sup = Supervisor::new(
        session_id.clone(),
        "n1".into(),
        store.clone(),
        Bus::new(),
        handle,
        Instant::now(),
        Duration::from_secs(60),
        cmd_tx.clone(),
        Arc::new(NoRunner),
        "tracon-h-test".into(),
        Default::default(),
        "personal".into(),
    );
    tokio::spawn(sup.run(ev_rx, cmd_rx));

    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let row = store.get_session(&session_id).unwrap().unwrap();
        assert_ne!(
            row.state, "running",
            "a row Stop already closed must never be resurrected to running"
        );
    }
    let row = store.get_session(&session_id).unwrap().unwrap();
    assert_eq!(row.state, "closed");
    assert_eq!(row.end_reason.as_deref(), Some("killed_user"));

    // The task never claimed the row, so it never entered the live loop: a
    // command sent afterward is never acknowledged.
    let (ack, wait) = oneshot::channel();
    let _ = cmd_tx
        .send(Command::Prompt {
            text: "should never run".into(),
            ack,
        })
        .await;
    assert!(
        wait.await.is_err(),
        "a supervisor that lost the startup claim must not process commands"
    );
}

/// A row a previous process left paused, with no live supervisor: exactly
/// what `reconcile_after_restart` leaves a managed session in before this
/// slice closes it. Stop must still close it cleanly, not report a conflict
/// for a teardown it already performed.
#[tokio::test]
async fn stopping_a_stale_paused_row_reports_success_not_conflict() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    h.store
        .update_session(&id, tracon::store::SessionPatch::state("paused"))
        .unwrap();

    let (status, _) = h
        .call("POST", &format!("/api/sessions/{id}/stop"), None)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a stale paused row's Stop must report success, not a conflict"
    );
    let row = h.store.get_session(&id).unwrap().unwrap();
    assert_eq!(row.state, "closed");
    assert_eq!(row.end_reason.as_deref(), Some("killed_user"));
}

/// A managed session has no process to hand its pause back to after a
/// restart, so it closes honestly instead of offering an impossible Resume.
/// An external attachment an older node left paused closes too, since
/// external harnesses no longer attach, and its fence becomes the channel's
/// Stop so broker access stays refused until the operator starts it.
#[tokio::test]
async fn reconcile_after_restart_closes_paused_sessions_and_keeps_an_external_fence() {
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "t".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let managed_id = insert_running_session(&store, 10_000);
    store
        .update_session(&managed_id, tracon::store::SessionPatch::state("paused"))
        .unwrap();

    let external_id = uuid::Uuid::now_v7().to_string();
    store
        .insert_session(&tracon::store::SessionRow {
            id: external_id.clone(),
            node_id: "n1".into(),
            channel: "work".into(),
            work_item_id: None,
            repo_path: String::new(),
            worktree_path: None,
            branch: String::new(),
            harness_id: "external".into(),
            harness_version: String::new(),
            harness_agent: None,
            harness_found: None,
            harness_protocol: None,
            harness_session_id: None,
            container_name: None,
            model: String::new(),
            project_id: None,
            phase: "execute".into(),
            policy_version: None,
            review_id: None,
            budget_tokens: 0,
            tokens_used: 0,
            cost_usd: None,
            context_used: None,
            context_size: None,
            state: "paused".into(),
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
        })
        .unwrap();

    let cleaned = tracon::session::reconcile_after_restart(
        &store,
        "n1",
        &tracon::runner::local::LocalBackend,
    )
    .await;
    assert!(cleaned.contains(&managed_id), "{cleaned:?}");
    assert!(cleaned.contains(&external_id), "{cleaned:?}");

    let managed_row = store.get_session(&managed_id).unwrap().unwrap();
    assert_eq!(
        managed_row.state, "closed",
        "a managed session has no process to hand its pause back to"
    );
    assert_eq!(
        managed_row.end_reason.as_deref(),
        Some("node_restart"),
        "the restart ended it, not the operator and not the harness"
    );
    assert_eq!(managed_row.last_error, None);

    let external_row = store.get_session(&external_id).unwrap().unwrap();
    assert_eq!(external_row.state, "closed");
    assert_eq!(external_row.end_reason.as_deref(), Some("detached"));
    let work = store
        .channel_get("work")
        .unwrap()
        .expect("the fence materializes the channel");
    let bindings: serde_json::Value = serde_json::from_str(&work.bindings_json).unwrap();
    assert_eq!(bindings["external_stopped"], true, "{bindings}");
}

#[tokio::test]
async fn repeated_harness_failures_pause_the_session_before_more_work() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for _ in 0..3 {
        rig.events
            .send(HarnessEvent::Other(
                json!({ "type": "system", "subtype": "api_retry", "provider": "anthropic", "status": 429 }),
            ))
            .await
            .unwrap();
    }
    assert!(rig.await_state("paused").await);
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    // Each retry is surfaced as it happens, numbered, rather than only when
    // the watchdog finally gives up.
    let retries: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "provider_error")
        .collect();
    assert_eq!(retries.len(), 3);
    assert_eq!(retries[0].payload["provider"], "anthropic");
    assert_eq!(retries[0].payload["status"], 429);
    assert_eq!(retries[2].payload["attempt"], 3);
    // The reason reads as a signal the operator is owed — what repeated, and
    // that the repetition is why it stopped — rather than as a progress score.
    assert!(events.iter().any(|event| {
        event.kind == "session_paused"
            && event.payload["source"] == "watchdog"
            && event.payload["reason"].as_str().is_some_and(|reason| {
                reason.contains("repeated 3 times in a row") && reason.contains("signal")
            })
    }));
}

/// A sub-agent is recorded as the node says it: every change of status,
/// and its busy updates no more than every few seconds.
#[tokio::test]
async fn a_sub_agent_is_recorded_on_each_change_of_status() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let standing = |status: &str, requests: u64| {
        HarnessEvent::Other(json!({
            "sessionUpdate": "subagent", "subagentId": "toolu_a", "name": "Find the ledger",
            "agentType": "Explore", "model": "claude-haiku-5-5", "parentToolCallId": "toolu_a",
            "status": status, "lastActivity": "Grep",
            "usage": { "inputTokens": 600, "outputTokens": 40, "cachedReadTokens": 2000,
                "requests": requests, "costUsd": null },
        }))
    };
    for (status, requests) in [("working", 0), ("working", 1), ("working", 2), ("done", 2)] {
        rig.events.send(standing(status, requests)).await.unwrap();
    }
    assert!(rig.await_events("subagent", 2).await);
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    let recorded: Vec<_> = events.iter().filter(|e| e.kind == "subagent").collect();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert_eq!(recorded[0].payload["status"], "working");
    let done = &recorded[1].payload;
    assert_eq!(done["status"], "done");
    assert_eq!(done["id"], "toolu_a");
    assert_eq!(done["agent_type"], "Explore");
    assert_eq!(done["parent_tool_call_id"], "toolu_a");
    assert_eq!(done["last_activity"], "Grep");
    assert_eq!(done["usage"]["requests"], 2);
    assert_eq!(done["usage"]["input_tokens"], 600);
}

/// A message between a session's agents is recorded as its own event; the
/// operator's word to a sub-agent goes to the harness, and one that keeps its
/// sub-agents to itself says so.
#[tokio::test]
async fn messages_between_agents_are_recorded_and_a_closed_harness_refuses_the_operators() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    rig.events
        .send(HarnessEvent::Other(json!({
            "sessionUpdate": "subagent_message", "from": null, "fromId": null,
            "to": "look", "toId": "c1/look", "text": "and the hidden ones?",
        })))
        .await
        .unwrap();
    assert!(rig.await_events("subagent_message", 1).await);
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    let sent = events
        .iter()
        .find(|e| e.kind == "subagent_message")
        .unwrap();
    assert_eq!(sent.payload["to_id"], "c1/look");
    assert_eq!(sent.payload["from"], serde_json::Value::Null);
    assert_eq!(sent.payload["text"], "and the hidden ones?");

    let (ack, wait) = tokio::sync::oneshot::channel();
    rig.commands
        .send(Command::Subagent {
            id: "c1/look".into(),
            message: None,
            ack,
        })
        .await
        .unwrap();
    let refused = wait.await.unwrap().unwrap_err();
    assert!(refused.contains("inside its own process"), "{refused}");
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    assert!(!events.iter().any(|e| e.kind == "subagent_stopped"));
}

/// A harness that states its own retry bound is recovering, not stuck: its
/// retries are surfaced, and pausing waits for it to give up and end the turn
/// in error. Claude Code sends ten attempts a second or two apart, so pausing
/// on the third cut a turn short on a network blip it was about to ride out.
#[tokio::test]
async fn retries_the_harness_bounds_itself_are_surfaced_without_pausing() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for attempt in 1..=5 {
        rig.events
            .send(HarnessEvent::Other(json!({
                "type": "system", "subtype": "api_retry", "attempt": attempt,
                "max_retries": 10, "error_status": 502, "error": "server_error"
            })))
            .await
            .unwrap();
    }
    assert!(rig.await_events("provider_error", 5).await);
    let events = rig.store.events_after(&rig.session_id, 0, 100).unwrap();
    let retries: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "provider_error")
        .collect();
    assert_eq!(retries[4].payload["status"], 502);
    assert_eq!(retries[4].payload["max_retries"], 10);
    assert!(!events.iter().any(|event| event.kind == "session_paused"));
    let row = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(row.state, "running");
}

/// Repetition is recorded and surfaced; it is never acted on. A harness that
/// issues the same call over and over is worth the operator's attention, but
/// repeating a command is also how a great deal of legitimate work gets done,
/// so nothing about the session changes.
#[tokio::test]
async fn identical_tool_calls_in_a_row_are_recorded_without_pausing() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for i in 0..6 {
        rig.events
            .send(HarnessEvent::ToolCall(tracon::adapter::types::ToolCall {
                tool_call_id: format!("call-{i}"),
                title: "run just test".into(),
                kind: Some("execute".into()),
                status: Some("pending".into()),
                raw_input: Some(json!({ "command": "just test" })),
                content: vec![],
                locations: vec![],
                parent_tool_call_id: None,
            }))
            .await
            .unwrap();
    }
    assert!(
        rig.await_events("repetition", 2).await,
        "a run of identical tool calls must reach the transcript"
    );
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let signals: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "repetition")
        .collect();
    // Said once at the threshold and once per further run of that length, not
    // once per repeated call: fifty identical calls are one situation.
    assert_eq!(signals.len(), 2, "{signals:?}");
    assert_eq!(signals[0].payload["count"], 3);
    assert_eq!(signals[0].payload["what"], "tool_call");
    assert_eq!(signals[0].payload["title"], "run just test");
    assert_eq!(signals[0].payload["paused"], false);
    assert_eq!(signals[1].payload["count"], 6);
    assert!(
        !events.iter().any(|event| event.kind == "session_paused"),
        "repetition on its own must not fence the session: {events:?}"
    );
    // The only state written is the startup claim; repetition writes none.
    let states: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "state")
        .map(|event| event.payload["state"].clone())
        .collect();
    assert_eq!(states, vec![json!("running")], "{states:?}");
    assert_eq!(
        rig.store
            .get_session(&rig.session_id)
            .unwrap()
            .unwrap()
            .state,
        "running"
    );
}

/// The same tool with different arguments, and the same command with other
/// work between the runs, are both ordinary. Only an unchanged call repeated
/// back to back counts, so a fix-then-test loop stays quiet.
#[tokio::test]
async fn varied_and_interleaved_tool_calls_are_not_repetition() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for i in 0..6 {
        // test, edit, test, edit, ... — the same command five times over, but
        // never twice without a change between.
        let call = if i % 2 == 0 {
            tracon::adapter::types::ToolCall {
                tool_call_id: format!("call-{i}"),
                title: "run just test".into(),
                kind: Some("execute".into()),
                status: Some("pending".into()),
                raw_input: Some(json!({ "command": "just test" })),
                content: vec![],
                locations: vec![],
                parent_tool_call_id: None,
            }
        } else {
            tracon::adapter::types::ToolCall {
                tool_call_id: format!("call-{i}"),
                title: "edit src/lib.rs".into(),
                kind: Some("edit".into()),
                status: Some("pending".into()),
                raw_input: Some(json!({ "path": "src/lib.rs", "attempt": i })),
                content: vec![],
                locations: vec![],
                parent_tool_call_id: None,
            }
        };
        rig.events.send(HarnessEvent::ToolCall(call)).await.unwrap();
    }
    assert!(
        rig.await_events("tool_call", 6).await,
        "the calls themselves are still logged"
    );
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "tool_call")
            .count(),
        6
    );
    assert!(
        !events.iter().any(|event| event.kind == "repetition"),
        "repetitive work is not a runaway: {events:?}"
    );
}

fn named_call(i: usize, title: &str, input: serde_json::Value) -> HarnessEvent {
    HarnessEvent::ToolCall(tracon::adapter::types::ToolCall {
        tool_call_id: format!("call-{i}"),
        title: title.into(),
        kind: Some("other".into()),
        status: Some("pending".into()),
        raw_input: Some(input),
        content: vec![],
        locations: vec![],
        parent_tool_call_id: None,
    })
}

/// Waiting on a review is calling `review_status` again and again with the
/// same id, as its description says; the same goes for the node's other
/// status waits. None of that is a loop, and
/// a wait between two runs of a command is something happening between them.
#[tokio::test]
async fn polling_the_node_s_own_waits_is_not_repetition() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let review = json!({ "review_id": "r-1" });
    let mut calls = Vec::new();
    for _ in 0..6 {
        calls.push(("mcp__tracon__review_status", review.clone()));
    }
    for _ in 0..6 {
        calls.push((
            "mcp__tracon__question_status",
            json!({ "question_id": "q-1" }),
        ));
    }
    for i in 0..5 {
        calls.push(if i % 2 == 0 {
            ("Bash", json!({ "command": "just test" }))
        } else {
            ("mcp__tracon__review_status", review.clone())
        });
    }
    let total = calls.len();
    for (i, (title, input)) in calls.into_iter().enumerate() {
        rig.events.send(named_call(i, title, input)).await.unwrap();
    }
    assert!(rig.await_events("tool_call", total).await);
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    assert!(
        !events.iter().any(|event| event.kind == "repetition"),
        "a documented wait is not a runaway: {events:?}"
    );
}

/// Only the node's own server is exempt: a tool of the same name on another
/// MCP server repeated back to back is still worth saying out loud.
#[tokio::test]
async fn a_same_named_tool_on_another_server_is_still_repetition() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for i in 0..3 {
        rig.events
            .send(named_call(
                i,
                "mcp__other__review_status",
                json!({ "review_id": "r-1" }),
            ))
            .await
            .unwrap();
    }
    assert!(
        rig.await_events("repetition", 1).await,
        "another server's tool is an ordinary call"
    );
}

/// A session that spends its budget is held at the end of the turn that
/// spent it, not ended: its harness stays up, and nothing starts another turn
/// or resumes it until the budget is raised.
#[tokio::test]
async fn a_session_over_budget_is_held_at_turn_end() {
    state::isolate();
    // The fake handle reports 1500 tokens for the turn, over the 1000 budget.
    let killed = Arc::new(Mutex::new(false));
    let rig = Rig::start_with_handle(
        1000,
        Duration::from_secs(60),
        Arc::new(FakeHandle {
            prompts: Arc::new(Mutex::new(Vec::new())),
            tokens: Arc::new(Mutex::new(1500)),
            killed: killed.clone(),
        }),
    )
    .await;
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Prompt {
            text: "do the thing".into(),
            ack,
        })
        .await
        .unwrap();
    done.await.unwrap().unwrap();

    assert!(rig.await_state("paused").await, "{:?}", rig.kinds());
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.tokens_used, 1500);
    assert_eq!(s.end_reason, None);
    assert_eq!(s.turn_active, 0);
    assert!(
        s.last_error.as_deref().unwrap().contains("1500 of 1000"),
        "{:?}",
        s.last_error
    );
    let paused = rig
        .store
        .last_event_payload(&rig.session_id, "session_paused")
        .unwrap()
        .unwrap();
    assert_eq!(paused["source"], "budget");
    // #1656: the row says what it waits on, for the home queue and the push.
    let waits = s
        .paused_for
        .as_ref()
        .expect("a budget pause waits on the operator");
    assert_eq!(waits["source"], "budget");
    assert!(waits["at_ms"].as_i64().is_some(), "{waits}");
    assert!(!*killed.lock().await, "the harness is kept");

    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Prompt {
            text: "and another".into(),
            ack,
        })
        .await
        .unwrap();
    assert_eq!(done.await.unwrap(), Err("session is over budget".into()));

    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Resume {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "carry on".into(),
            ack,
        })
        .await
        .unwrap();
    let refused = done.await.unwrap().unwrap_err();
    assert!(refused.contains("raise the budget first"), "{refused}");
    assert_eq!(
        rig.store
            .get_session(&rig.session_id)
            .unwrap()
            .unwrap()
            .state,
        "paused"
    );
}

// ---- two usage sources, reconciled at turn end ----------------------------
//
// The gateway counts on the wire; the harness reports its own numbers. Driven
// through the supervisor here, with the gateway's counts written straight into
// the ledger the way a model call through `/model/...` writes them (the
// end-to-end path is `node/tests/usage.rs`).

impl Rig {
    /// One model call as the gateway counted it, attributed to the turn the
    /// session currently has open.
    fn gateway_counted(&self, input: i64, output: i64) {
        self.store
            .record_usage(&tracon::store::UsageRow {
                channel: "personal".into(),
                node_id: "n1".into(),
                session_id: Some(self.session_id.clone()),
                provider: "stub".into(),
                model: None,
                at_ms: now_ms(),
                input_tokens: input,
                output_tokens: output,
                requests: 1,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                request_id: None,
            })
            .unwrap();
    }

    /// Dispatch a prompt to a handle whose turn never resolves on its own, so
    /// the test owns the whole turn.
    async fn open_turn(&self) {
        let (ack, done) = oneshot::channel();
        self.commands
            .send(Command::Prompt {
                text: "do the thing".into(),
                ack,
            })
            .await
            .unwrap();
        assert_eq!(done.await.unwrap(), Ok(Prompted::Sent));
    }

    /// Close the open turn with what the harness says it spent.
    async fn close_turn(&self, harness_tokens: i64) {
        self.commands
            .send(Command::TurnDone {
                turn_id: 1,
                kind: "turn_end",
                payload: json!({ "stop_reason": "end_turn" }),
                tokens: harness_tokens,
            })
            .await
            .unwrap();
    }

    fn ledger(&self) -> Vec<tracon::store::TurnUsageRow> {
        self.store.turn_ledger(&self.session_id, 10).unwrap()
    }
}

/// Stopping a session mid-turn used to leave the turn's ledger row open and
/// charge nothing: the harness's report never came and nothing else settled
/// it. The gateway saw every call, so that is what the stopped turn costs, and
/// the row says it was interrupted rather than that the sources disagreed.
#[tokio::test]
async fn a_turn_the_session_is_stopped_under_is_charged_what_the_gateway_saw() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(4_000, 700);
    rig.commands.send(Command::Kill).await.unwrap();

    assert!(rig.await_state("closed").await);
    assert!(rig.await_events("turn_end", 1).await, "{:?}", rig.kinds());
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.tokens_used, 4_700);
    assert_eq!(s.turn_active, 0);
    let ledger = rig.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].state, "interrupted");
    assert_eq!(ledger[0].charged_tokens, 4_700);
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let end = events
        .iter()
        .find(|e| e.kind == "turn_end")
        .expect("a turn_end");
    assert_eq!(end.payload["stop_reason"], "interrupted");
    assert!(!events.iter().any(|e| e.kind == "usage_mismatch"));
}

#[tokio::test]
async fn a_turn_whose_two_sources_agree_is_recorded_reconciled_and_says_nothing() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(900, 100);
    rig.close_turn(1000).await;

    assert!(rig.await_events("turn_end", 1).await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.tokens_used, 1000);
    let ledger = rig.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].state, "reconciled");
    assert_eq!(ledger[0].gateway_tokens(), 1000);
    assert_eq!(ledger[0].harness_tokens, Some(1000));
    let kinds = rig.kinds();
    assert!(
        !kinds.iter().any(|k| k.starts_with("usage_")),
        "agreement is the ordinary case and is not worth an event: {kinds:?}"
    );
}

/// Claude Code's `/compact` counts none of its summary requests. Its turn
/// is charged what the gateway saw and shows it, and is not told on as a
/// harness that said it spent nothing.
#[tokio::test]
async fn a_compaction_the_harness_counts_nothing_of_is_charged_the_wire_without_a_mismatch() {
    state::isolate();
    let rig =
        Rig::start_with_handle(1_000_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(160_638, 6_295);
    rig.commands
        .send(Command::TurnDone {
            turn_id: 1,
            kind: "turn_end",
            payload: json!({ "stop_reason": "end_turn", "usage_unreported": true, "compact": true }),
            tokens: 0,
        })
        .await
        .unwrap();

    assert!(rig.await_events("turn_end", 1).await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.tokens_used, 166_933);
    let ledger = rig.ledger();
    assert_eq!(ledger[0].state, "unreported");
    assert_eq!(ledger[0].harness_tokens, None);
    assert_eq!(ledger[0].charged_tokens, 166_933);
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let end = events.iter().find(|e| e.kind == "turn_end").unwrap();
    assert_eq!(end.payload["charged_tokens"], 166_933);
    assert!(
        !events.iter().any(|e| e.kind.starts_with("usage_")),
        "{:?}",
        rig.kinds()
    );
}

#[tokio::test]
async fn a_harness_under_reporting_a_turn_is_told_on_and_charged_the_wire() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(8_000, 2_000);
    rig.close_turn(12).await;

    assert!(
        rig.await_events("usage_mismatch", 1).await,
        "{:?}",
        rig.kinds()
    );
    let event = rig
        .store
        .events_after(&rig.session_id, 0, 200)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "usage_mismatch")
        .unwrap();
    assert_eq!(event.payload["gateway"]["tokens"], 10_000);
    assert_eq!(event.payload["harness"]["tokens"], 12);
    assert_eq!(event.payload["charged_tokens"], 10_000);

    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(
        s.tokens_used, 10_000,
        "the harness's number never lowers what the budget is charged"
    );
    assert_eq!(rig.ledger()[0].state, "mismatch");
}

#[tokio::test]
async fn a_ceiling_bites_from_the_gateway_count_even_when_the_harness_says_nothing_was_spent() {
    state::isolate();
    // A budget the harness's own number would never reach, and a wire count
    // that clears it in one turn.
    let rig =
        Rig::start_with_handle(5_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(6_000, 500);
    rig.close_turn(3).await;

    assert!(rig.await_state("paused").await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.tokens_used, 6_500);
    let paused = rig
        .store
        .last_event_payload(&rig.session_id, "session_paused")
        .unwrap()
        .unwrap();
    assert_eq!(paused["source"], "budget");
}

#[tokio::test]
async fn a_turn_the_gateway_could_not_count_is_flagged_rather_than_charged_zero() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    // Calls went out; the provider returned no usage, so neither source has a
    // number. Zero would be a lie the budget would happily believe.
    rig.gateway_counted(0, 0);
    rig.gateway_counted(0, 0);
    rig.close_turn(0).await;

    assert!(
        rig.await_events("usage_unmetered", 1).await,
        "{:?}",
        rig.kinds()
    );
    let event = rig
        .store
        .events_after(&rig.session_id, 0, 200)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "usage_unmetered")
        .unwrap();
    assert_eq!(event.payload["gateway"]["requests"], 2);
    assert_eq!(event.payload["gateway"]["tokens"], 0);
    assert_eq!(rig.ledger()[0].state, "unmetered");
    assert_eq!(
        rig.store.unmetered_turns_since("personal", 0).unwrap(),
        1,
        "the channel's day knows it stopped measuring"
    );
}

/// A turn that failed is not a turn that spent nothing: the harness never got
/// to say, which is a different thing from saying zero.
#[tokio::test]
async fn a_failed_turn_reports_no_harness_usage_rather_than_zero() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.open_turn().await;
    rig.gateway_counted(400, 100);
    rig.commands
        .send(Command::TurnDone {
            turn_id: 1,
            kind: "error",
            payload: json!({ "error": "the harness stopped" }),
            tokens: 0,
        })
        .await
        .unwrap();

    assert!(
        rig.await_events("usage_mismatch", 1).await,
        "{:?}",
        rig.kinds()
    );
    let ledger = rig.ledger();
    assert_eq!(ledger[0].harness_tokens, None, "nothing was reported");
    assert_eq!(
        ledger[0].charged_tokens, 500,
        "what went over the wire still cost"
    );
}

/// Sending is the only thing that clears the box, and it clears it on the node
/// before the harness is even asked — so a client that dies mid-prompt does
/// not come back to the text it already sent.
#[tokio::test]
async fn dispatching_a_prompt_clears_the_draft_on_the_node() {
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.store
        .set_draft(&rig.session_id, Some("half a thought"))
        .unwrap();
    rig.open_turn().await;
    assert_eq!(rig.store.get_draft(&rig.session_id).unwrap(), None);
}

#[tokio::test]
async fn killing_a_session_closes_it_and_expires_open_requests() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);

    rig.commands.send(Command::Kill).await.unwrap();
    assert!(rig.await_state("closed").await);

    // A request left open when the session ends is withdrawn, not left hanging.
    assert!(matches!(answer.await.unwrap(), PermissionReply::Cancelled));
    assert!(rig.store.open_permissions().unwrap().is_empty());
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason.as_deref(), Some("killed_user"));
}

/// A node shutting down ends its sessions for its own reason: the operator
/// stopped the node, not the work, and `killed_user` would say otherwise.
#[tokio::test]
async fn a_node_shutdown_ends_a_session_as_node_restart_not_killed_user() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);

    rig.commands
        .send(Command::End(tracon::session::state::EndReason::NodeRestart))
        .await
        .unwrap();
    assert!(rig.await_state("closed").await);
    assert!(matches!(answer.await.unwrap(), PermissionReply::Cancelled));
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason.as_deref(), Some("node_restart"));
}

/// What a restart interrupted is offered back once: a new session on the
/// same workspace and branch that says what it continues and what it lost.
/// A live session, or a second continuation, is refused.
#[tokio::test]
async fn a_session_a_restart_ended_can_be_continued_once() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    let (status, _) = h
        .call("POST", &format!("/api/sessions/{id}/continue"), None)
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a live session is not continued"
    );

    h.store
        .update_session(
            &id,
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                end_reason: Some("node_restart".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let old = h.store.get_session(&id).unwrap().unwrap();
    let (status, row) = h
        .call("POST", &format!("/api/sessions/{id}/continue"), None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    assert_ne!(row["id"], id.as_str());
    assert_eq!(row["continued_from"], id.as_str());
    assert_eq!(row["parent_session"], id.as_str());
    assert_eq!(row["branch"], old.branch.as_str());
    assert_eq!(
        row["repo_path"],
        format!("workspace://{id}"),
        "the interrupted session's own workspace, not a fresh import"
    );
    let new_id = row["id"].as_str().unwrap();
    let note = h
        .store
        .get_session(new_id)
        .unwrap()
        .unwrap()
        .draft
        .unwrap_or_default();
    assert!(note.contains(&id), "{note}");
    assert!(note.contains("restarted"), "{note}");
    assert!(note.contains("handed you what that session left"), "{note}");

    let (status, answer) = h
        .call("POST", &format!("/api/sessions/{id}/continue"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(
        answer.to_string().contains(&tracon::names::session(new_id)),
        "{answer}"
    );
}

/// A session whose harness died and was not started again is carried on
/// the same way, and its successor is told the harness died, how, and what
/// went with it.
#[tokio::test]
async fn a_session_whose_harness_died_can_be_continued() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    h.store
        .update_session(
            &id,
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                end_reason: Some("harness_died".into()),
                last_error: Some(
                    "the harness process died mid-turn: killed by SIGKILL (exit 137)".into(),
                ),
                ..Default::default()
            },
        )
        .unwrap();
    let (status, row) = h
        .call("POST", &format!("/api/sessions/{id}/continue"), None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    assert_eq!(row["continued_from"], id.as_str());
    assert_eq!(row["repo_path"], format!("workspace://{id}"));
    let note = h
        .store
        .get_session(row["id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .draft
        .unwrap_or_default();
    assert!(note.contains(&id), "{note}");
    assert!(note.contains("harness process died"), "{note}");
    assert!(note.contains("killed by SIGKILL (exit 137)"), "{note}");
    assert!(note.contains("background"), "{note}");
    assert!(note.contains("handed you what that session left"), "{note}");
}

fn published_review(id: &str, session: &str) -> tracon::store::ReviewRow {
    tracon::store::ReviewRow {
        id: id.into(),
        session_id: Some(session.into()),
        node_id: "n1".into(),
        channel: "personal".into(),
        kind: "pr".into(),
        title: format!("feat: {id}"),
        body: String::new(),
        edited_title: None,
        edited_body: None,
        provider: "github".into(),
        target: "{}".into(),
        diff: "+x".into(),
        files: "[]".into(),
        head_sha: "abc1234567890".into(),
        base_ref: "main".into(),
        added: 1,
        removed: 0,
        state: "approved".into(),
        verdict_reason: None,
        publish_result: Some(format!("https://github.test/me/repo/pull/{id}")),
        claimed_ms: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        updated_ms: now_ms(),
        checks_json: None,
        review_session_id: None,
        ai_verdict_json: None,
        revision_patch: None,
        lane: None,
        publication_failed: None,
        after: Vec::new(),
    }
}

/// An idle, published session is put away rather than left holding its
/// container: the row says `suspended`, which is not an end, and the harness
/// is closed.
#[tokio::test]
async fn an_idle_published_session_is_suspended_not_ended() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    assert!(rig.await_state("running").await);
    rig.commands
        .send(Command::Suspend {
            idle_ms: 1_800_000,
            paused: Duration::from_secs(3600),
        })
        .await
        .unwrap();
    assert!(rig.await_state("suspended").await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason, None, "suspending is not ending");
    assert_eq!(s.turn_active, 0);
    assert!(rig.kinds().contains(&"session_suspended".to_string()));
}

/// A suspend that arrives while a turn is running is ignored: the session is
/// not idle any more.
#[tokio::test]
async fn a_busy_session_is_not_suspended() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let _answer = rig.request_permission().await;
    assert!(rig.await_state("waiting_on_you").await);
    rig.commands
        .send(Command::Suspend {
            idle_ms: 1_800_000,
            paused: Duration::from_secs(3600),
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.state, "waiting_on_you");
}

/// A suspended session is carried on as a new one, told where its work was
/// published; the suspended one then ends, naming why. A restart leaves it be.
#[tokio::test]
async fn a_suspended_session_is_continued_with_its_publications() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    h.store
        .insert_review(&published_review("rv-1", &id))
        .unwrap();
    assert_eq!(
        h.store.session_publications(&id).unwrap(),
        vec![(
            "rv-1".to_string(),
            "https://github.test/me/repo/pull/rv-1".to_string()
        )]
    );
    h.store
        .update_session(&id, tracon::store::SessionPatch::state("suspended"))
        .unwrap();

    let cleaned = tracon::session::reconcile_after_restart(
        &h.store,
        "n1",
        &tracon::runner::local::LocalBackend,
    )
    .await;
    assert!(
        !cleaned.contains(&id),
        "a restart leaves a suspended session be"
    );

    let (status, row) = h
        .call("POST", &format!("/api/sessions/{id}/continue"), None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let new_id = row["id"].as_str().unwrap();
    let note = h
        .store
        .get_session(new_id)
        .unwrap()
        .unwrap()
        .draft
        .unwrap_or_default();
    assert!(
        note.contains("https://github.test/me/repo/pull/rv-1"),
        "{note}"
    );
    let old = h.store.get_session(&id).unwrap().unwrap();
    assert_eq!(old.state, "closed");
    assert_eq!(old.end_reason.as_deref(), Some("continued"));
}

#[tokio::test]
async fn closing_the_work_item_ends_the_session_after_its_turn() {
    state::isolate();
    // Idle: the end is immediate.
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    rig.commands
        .send(Command::EndAfterTurn(
            tracon::session::state::EndReason::ItemClose,
        ))
        .await
        .unwrap();
    assert!(rig.await_state("closed").await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason.as_deref(), Some("item_close"));

    // Mid-turn: the turn finishes first, then the session ends.
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Prompt {
            text: "close it".into(),
            ack,
        })
        .await
        .unwrap();
    done.await.unwrap().unwrap();
    rig.commands
        .send(Command::EndAfterTurn(
            tracon::session::state::EndReason::ItemClose,
        ))
        .await
        .unwrap();
    assert!(rig.await_state("closed").await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason.as_deref(), Some("item_close"));
    assert_eq!(s.turn_active, 0);
    let kinds: Vec<String> = rig
        .store
        .events_after(&rig.session_id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    let turn = kinds.iter().position(|k| k == "turn_end").unwrap();
    let closed = kinds.iter().rposition(|k| k == "state").unwrap();
    assert!(turn < closed, "{kinds:?}");
}

#[tokio::test]
async fn streamed_chunks_are_coalesced_into_one_logged_message() {
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    for part in ["Read", "ing the", " file"] {
        rig.events
            .send(HarnessEvent::MessageChunk {
                message_id: Some("m1".into()),
                text: part.into(),
            })
            .await
            .unwrap();
    }
    // A tool call closes the open message.
    rig.events
        .send(HarnessEvent::ToolCall(tracon::adapter::types::ToolCall {
            tool_call_id: "call|fc".into(),
            title: "read file".into(),
            kind: Some("read".into()),
            status: Some("pending".into()),
            raw_input: None,
            content: vec![],
            locations: vec![],
            parent_tool_call_id: None,
        }))
        .await
        .unwrap();

    for _ in 0..200 {
        let events = rig.store.events_after(&rig.session_id, 0, 500).unwrap();
        if let Some(m) = events.iter().find(|e| e.kind == "message") {
            assert_eq!(m.payload["text"], "Reading the file");
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no coalesced message event: {:?}", rig.kinds());
}

// ---- brokered tools -------------------------------------------------------

use axum::http::Request as HttpRequest;
use tracon::broker::Broker;
use tracon::mcp::Tools;
use tracon::session::Phase;

/// The MCP surface over its real HTTP route, with the token check in place.
async fn mcp_harness(store_toml: &str) -> (axum::Router, Arc<Store>, Manager) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "test".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: None,
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let cfg = Arc::new(Config::default());
    let broker: Broker = toml::from_str(store_toml).unwrap();
    let tools = Arc::new(Tools {
        broker: broker.shared(),
        cfg: cfg.clone(),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let manager = Manager::new(
        store.clone(),
        Bus::new(),
        cfg.clone(),
        "n1".into(),
        tools.clone(),
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let app = tracon::http::harness_router(AppState {
        manager: manager.clone(),
        cfg,
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(Mutex::new(None)),
            tokens: Arc::new(Mutex::new(0)),
        }),
        node_id: "n1".into(),
        tools,
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    (app, store, manager)
}

const BROKER_STORE: &str = r#"
    [credentials.gh]
    channels = ["work"]
    [credentials.gh.env]
    GH_TOKEN = "brokered"
"#;

async fn mcp_call(app: &axum::Router, sid: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let req = HttpRequest::builder()
        .method("POST")
        .uri(format!("/mcp/{sid}"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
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
async fn a_tool_call_without_a_live_session_is_unauthorized() {
    state::isolate();
    let (app, _store, _m) = mcp_harness(BROKER_STORE).await;
    let (status, _) = mcp_call(
        &app,
        "01a0-not-a-session",
        "anything",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_registered_session_can_list_tools_and_a_wrong_token_cannot() {
    state::isolate();
    let (app, store, manager) = mcp_harness(BROKER_STORE).await;
    let sid = insert_running_session(&store, 0);
    let token = manager.register_tool_token_for_test(&sid, "work").await;

    let (status, body) = mcp_call(
        &app,
        &sid,
        &token,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"pr_status"));

    // The same session, one character off: refused.
    let mut wrong = token.clone();
    let last = wrong.pop().unwrap();
    wrong.push(if last == '0' { '1' } else { '0' });
    let (status, _) = mcp_call(
        &app,
        &sid,
        &wrong,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// A notification is accepted with `202` and no body, as Streamable HTTP
/// asks: a client that reads `200 {}` as a broken transport closes it.
#[tokio::test]
async fn a_notification_from_a_session_is_accepted_with_no_body() {
    state::isolate();
    let (app, store, manager) = mcp_harness(BROKER_STORE).await;
    let sid = insert_running_session(&store, 0);
    let token = manager.register_tool_token_for_test(&sid, "work").await;
    let (status, body) = mcp_call(
        &app,
        &sid,
        &token,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body, Value::Null);
}

/// Claude Code 2.1.341 inside a session goes modern once `server/discover`
/// is answered: the session door serves 2026-07-28 as the external one does.
#[tokio::test]
async fn a_session_lists_its_tools_in_the_modern_revision() {
    state::isolate();
    let (app, store, manager) = mcp_harness(BROKER_STORE).await;
    let sid = insert_running_session(&store, 0);
    let token = manager.register_tool_token_for_test(&sid, "work").await;
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    for method in ["server/discover", "tools/list"] {
        let req = HttpRequest::builder()
            .method("POST")
            .uri(format!("/mcp/{sid}"))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .header("mcp-protocol-version", "2026-07-28")
            .header("mcp-method", method)
            .body(Body::from(
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"_meta":meta}}).to_string(),
            ))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{method}");
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["result"]["resultType"], "complete", "{method}: {body}");
        assert_eq!(body["result"]["cacheScope"], "private", "{method}: {body}");
    }
}

#[tokio::test]
async fn a_session_on_an_unbound_channel_is_offered_no_tools() {
    state::isolate();
    let (app, store, manager) = mcp_harness(BROKER_STORE).await;
    let sid = insert_running_session(&store, 0);
    let token = manager.register_tool_token_for_test(&sid, "personal").await;
    let (_, body) = mcp_call(
        &app,
        &sid,
        &token,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert!(body["result"]["tools"].as_array().unwrap().is_empty());
}

// ---- orientation --------------------------------------------------------

/// Everything a planning session needs to be oriented: a repository with a
/// remote, a directive on the channel, a work item to plan, and the session
/// itself, created but not yet asserted on.
struct Orientation {
    repo: std::path::PathBuf,
    origin_url: String,
    store: Arc<Store>,
    manager: Manager,
    cfg: Arc<Config>,
    adapter: Arc<FakeAdapter>,
    tools: Arc<tracon::mcp::Tools>,
    item: tracon_sync::work::WorkItem,
    row: tracon::store::SessionRow,
}

async fn orientation(tag: &str) -> Orientation {
    orientation_with(tag, None, 0).await
}

/// Same, but with the adapter the session is started against — for the cases
/// where what is under test is a launch that must not succeed — and with
/// `pinned_docs` oversized pinned documents on the channel, for the cases
/// where what is under test is that pinned content reaches the session in
/// full, uncapped.
async fn orientation_with(
    tag: &str,
    launch_with: Option<Arc<dyn HarnessAdapter>>,
    pinned_docs: usize,
) -> Orientation {
    orientation_setup(tag, launch_with, pinned_docs, &[], Phase::Plan).await
}

/// The whole setup. The session runs in `phase`.
async fn orientation_setup(
    tag: &str,
    launch_with: Option<Arc<dyn HarnessAdapter>>,
    pinned_docs: usize,
    prepare: &[&str],
    phase: Phase,
) -> Orientation {
    orientation_on(
        tag,
        launch_with,
        pinned_docs,
        prepare,
        phase,
        Arc::new(tracon::runner::local::LocalBackend),
    )
    .await
}

/// [`orientation_setup`] on `backend`.
async fn orientation_on(
    tag: &str,
    launch_with: Option<Arc<dyn HarnessAdapter>>,
    pinned_docs: usize,
    prepare: &[&str],
    phase: Phase,
    backend: Arc<dyn tracon::boundary::Backend>,
) -> Orientation {
    state::isolate();
    let dir = state::scratch(&format!("orientation-{tag}"));
    let repo = state::managed_clone(&format!("orientation-{tag}"));
    // A remote spelled as a URL, so the project is named by it.
    let upstream = sh(&repo, "git config --get remote.origin.url");
    let origin_url = format!("file://{upstream}");
    sh(&repo, &format!("git remote set-url origin {origin_url}"));

    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "orient".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: Some(r#"[{"value":"m/a","name":"A"}]"#.into()),
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    // Something to be told: a directive on the channel.
    tracon::corpus::write(
        &store,
        &Bus::new(),
        "n1",
        "personal",
        "memory",
        tracon_sync::ChangeOp::Upsert,
        "m1",
        json!({"channel": "personal", "scope": "global", "scope_ref": null, "kind": "directive",
               "body": "run just test before every commit", "source_session": null, "source_node": null,
               "confidence": 1.0, "state": "active", "created_ms": now_ms(), "updated_ms": now_ms()}),
    )
    .unwrap();
    // Pinned documents that alone are several times the whole orientation cap.
    for i in 0..pinned_docs {
        tracon::corpus::write(
            &store,
            &Bus::new(),
            "n1",
            "personal",
            "document",
            tracon_sync::ChangeOp::Upsert,
            &format!("guide{i}"),
            json!({"channel": "personal", "slug": format!("guide-{i}"), "kind": "guide",
                   "title": format!("Guide {i}"), "body": "y".repeat(16_000), "pinned": true,
                   "hash": format!("h{i}"), "created_ms": now_ms(), "updated_ms": now_ms()}),
        )
        .unwrap();
    }
    let adapter = Arc::new(FakeAdapter {
        tx: Arc::new(Mutex::new(None)),
        tokens: Arc::new(Mutex::new(100)),
    });
    let mut cfg = Config::default();
    cfg.session.worktree_root = dir.join("worktrees");
    if !prepare.is_empty() {
        cfg.repo.push(tracon::config::Repo {
            path: repo.clone(),
            prepare: prepare.iter().map(|command| command.to_string()).collect(),
            ..Default::default()
        });
    }
    let cfg = Arc::new(cfg);
    let tools = Arc::new(tracon::mcp::Tools {
        broker: Arc::new(Default::default()),
        cfg: cfg.clone(),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let manager = Manager::new(
        store.clone(),
        Bus::new(),
        cfg.clone(),
        "n1".into(),
        tools.clone(),
        tracon::policy::Policy::shipped_shared(),
        backend,
    );
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    // The item this session plans, and one more so ready work is listed.
    let item = tracon::corpus::work::create(
        &store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Add the ledger".into(),
            body: "Items, deps, ready-work.".into(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    // An execute session carries out the item's plan, so there is one.
    if phase == Phase::Execute {
        plan_by_an_earlier_session(&store, &item.id);
    }
    let row = manager
        .create_with(
            tracon::session::NewSession {
                origin: None,
                channel: "personal".into(),
                repo_path: repo.to_string_lossy().into_owned(),
                branch: None,
                base: None,
                work_item_id: Some(item.id.clone()),
                model: "m/a".into(),
                budget_tokens: Some(1000),
                initial_prompt: None,
                node_id: None,
                phase,
                review_id: None,
                base_sha: None,
                workspace_id: None,
                parent_session: None,
                continued_from: None,
                forked_from: None,
                harness: None,
                on_exhaustion: None,
                told_reviews: Vec::new(),
                execute_on: None,
                started_by: Default::default(),
                sessions_budget_tokens: None,
                also_read: None,
                request_id: None,
                project_id: None,
            },
            launch_with.unwrap_or_else(|| adapter.clone()),
        )
        .await
        .unwrap();
    Orientation {
        repo,
        origin_url,
        store,
        manager,
        cfg,
        adapter,
        tools,
        item,
        row,
    }
}

/// The first prompt of a session, once it reaches the harness.
async fn first_prompt(store: &Store, session_id: &str) -> String {
    for _ in 0..300 {
        if let Some(e) = store
            .events_after(session_id, 0, 500)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "user_prompt")
        {
            return e.payload["text"].as_str().unwrap().to_string();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = store.get_session(session_id).unwrap().unwrap();
    let kinds: Vec<String> = store
        .events_after(session_id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    panic!(
        "no first prompt; state={} end={:?} error={:?} events={kinds:?}",
        s.state, s.end_reason, s.last_error
    )
}

/// Starting work on an item is one action: a plan session is sent its item as
/// the first prompt and starts on it, rather than sitting silent until the
/// operator types. The kickoff is the node's, so it never lands in the
/// operator's composer as a draft.
#[tokio::test]
async fn a_plan_session_starts_on_its_item_without_a_nudge() {
    // Held for the test: dropping the fake's sender reads as the harness exiting.
    let Orientation {
        store,
        row,
        adapter: _adapter,
        ..
    } = orientation("kickoff-plan").await;
    let text = first_prompt(&store, &row.id).await;
    assert!(
        text.starts_with("Plan work item **Add the ledger**"),
        "{text}"
    );
    assert!(text.contains("`plan_write`"), "{text}");
    // Said to be the node's, so the transcript does not show it as typed.
    let prompt = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "user_prompt")
        .unwrap();
    assert_eq!(prompt.payload["origin"], "kickoff", "{}", prompt.payload);
    assert!(store.get_session(&row.id).unwrap().unwrap().draft.is_none());
    tracon::session::materialize::remove(&row.id);
}

/// A plan an earlier plan session of the item wrote.
fn plan_by_an_earlier_session(store: &Store, item: &str) {
    let mut planner = support::rows::session_row(&format!("planner-{item}"), "n1", "personal");
    planner.phase = "plan".into();
    planner.state = "closed".into();
    planner.work_item_id = Some(item.into());
    store.insert_session(&planner).unwrap();
    store
        .put_session_plan(&tracon::store::session_plan::SessionPlanRow::new(
            &planner.id,
            "Add the table, then the view.",
            now_ms(),
        ))
        .unwrap();
}

/// How many execute sessions there are: all but the planner before them.
fn execute_sessions(store: &Store) -> usize {
    let sessions = store.list_sessions(None).unwrap();
    sessions.iter().filter(|s| s.phase == "execute").count()
}

/// An execute session's kickoff says how to read the plan it follows.
#[tokio::test]
async fn an_execute_session_starts_on_its_plan_without_a_nudge() {
    let Orientation {
        repo,
        store,
        manager,
        row: planning,
        ..
    } = orientation("kickoff-execute").await;
    // Its own harness: the fake keeps only the sender of the session it
    // launched last, and the planning session's launch is spawned, so on a
    // shared fake it can land after this one's and drop its channel — the
    // harness reads as exited before the first prompt (7983cd17 on CI).
    let adapter = Arc::new(FakeAdapter {
        tx: Arc::new(Mutex::new(None)),
        tokens: Arc::new(Mutex::new(100)),
    });
    let bus = Bus::new();
    let item = tracon::corpus::work::create(
        &store,
        &bus,
        "n1",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Ship the ledger".into(),
            body: String::new(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    plan_by_an_earlier_session(&store, &item.id);
    let row = manager
        .create_with(
            tracon::session::NewSession {
                origin: None,
                channel: "personal".into(),
                repo_path: repo.to_string_lossy().into_owned(),
                branch: None,
                base: None,
                work_item_id: Some(item.id.clone()),
                model: "m/a".into(),
                budget_tokens: Some(1000),
                initial_prompt: None,
                node_id: None,
                phase: tracon::session::Phase::Execute,
                review_id: None,
                base_sha: None,
                workspace_id: None,
                parent_session: None,
                continued_from: None,
                forked_from: None,
                harness: None,
                on_exhaustion: None,
                told_reviews: Vec::new(),
                execute_on: None,
                started_by: Default::default(),
                sessions_budget_tokens: None,
                also_read: None,
                request_id: None,
                project_id: None,
            },
            adapter.clone(),
        )
        .await
        .unwrap();
    let text = first_prompt(&store, &row.id).await;
    assert!(
        text.starts_with("Carry out work item **Ship the ledger**"),
        "{text}"
    );
    assert!(text.contains("`plan_read`"), "{text}");
    assert!(text.contains("`submit_review`"), "{text}");
    tracon::session::materialize::remove(&planning.id);
    tracon::session::materialize::remove(&row.id);
}

/// A repository that prepares its dependencies has that preparation run on a
/// session's workspace before the harness starts, and the session is told how
/// it went, in the log and in its orientation, before its first turn: here
/// the command fails on the stock base, and the session starts anyway.
#[tokio::test]
async fn a_session_is_told_whether_its_workspace_was_prepared() {
    state::isolate();
    let Orientation { store, row, .. } =
        orientation_setup("prepared", None, 0, &["make deps"], Phase::Plan).await;
    let mut events = Vec::new();
    for _ in 0..300 {
        events = store.events_after(&row.id, 0, 500).unwrap();
        if events.iter().any(|e| e.kind == "orientation") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let at = |kind: &str| {
        events
            .iter()
            .position(|e| e.kind == kind)
            .unwrap_or_else(|| panic!("no {kind}: {events:#?}"))
    };
    let prepared = &events[at("workspace_prepared")];
    assert_eq!(
        prepared.payload["outcome"], "failed",
        "{}",
        prepared.payload
    );
    assert_eq!(prepared.payload["commands"], json!(["make deps"]));
    assert!(prepared.payload["detail"]
        .as_str()
        .unwrap()
        .contains("preparation `make deps` failed"));
    assert!(prepared.payload["ms"].is_u64());
    // Recorded before the agent is told anything, so the log reads in the
    // order the session met it.
    assert!(at("workspace_prepared") < at("orientation"));
    let text = events[at("orientation")].payload["text"].as_str().unwrap();
    assert!(
        text.contains("- Dependencies: this repository prepares with `make deps`; they ran in `/work` before you started and failed"),
        "{text}"
    );
    tracon::session::materialize::remove(&row.id);
}

/// A repository whose entry prepares nothing gets no preparation line at all.
#[tokio::test]
async fn a_repository_that_prepares_nothing_records_no_preparation() {
    state::isolate();
    let Orientation { store, row, .. } = orientation("unprepared").await;
    let mut events = Vec::new();
    for _ in 0..300 {
        events = store.events_after(&row.id, 0, 500).unwrap();
        if events.iter().any(|e| e.kind == "orientation") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let orientation = events
        .iter()
        .find(|e| e.kind == "orientation")
        .expect("an orientation");
    assert!(events.iter().all(|e| e.kind != "workspace_prepared"));
    assert!(!orientation.payload["text"]
        .as_str()
        .unwrap()
        .contains("Dependencies:"));
    tracon::session::materialize::remove(&row.id);
}

/// A session is told where it is before its first prompt: the orientation
/// is assembled on the node, recorded as an event, and handed to the harness
/// as a system-prompt file rather than anything in the worktree.
#[tokio::test]
async fn a_session_starts_with_its_orientation_recorded() {
    state::isolate();
    let Orientation {
        repo,
        origin_url,
        store,
        row,
        ..
    } = orientation("recorded").await;
    assert_eq!(row.phase, "plan");
    // Bank identity from the remote, not the path.
    let canonical = tracon::corpus::project::canonical_remote(&origin_url).unwrap();
    assert_eq!(
        row.project_id.as_deref(),
        Some(tracon::corpus::project::project_id("personal", &canonical).as_str())
    );

    let mut orientation = None;
    for _ in 0..300 {
        if let Some(e) = store
            .events_after(&row.id, 0, 500)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "orientation")
        {
            orientation = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let e = orientation.unwrap_or_else(|| {
        let s = store.get_session(&row.id).unwrap().unwrap();
        let kinds: Vec<String> = store
            .events_after(&row.id, 0, 500)
            .unwrap()
            .into_iter()
            .map(|e| format!("{}:{}", e.kind, e.payload))
            .collect();
        panic!(
            "no orientation event; state={} error={:?} events={kinds:#?}",
            s.state, s.last_error
        )
    });
    let text = e.payload["text"].as_str().unwrap();
    assert!(text.contains("## Environment"), "{text}");
    assert!(text.contains("Node `orient`"));
    assert!(text.contains("project `repo`"), "{text}");
    assert!(
        text.contains("review-before-publish"),
        "the working agreements are named"
    );
    assert!(text.contains("(directive) run just test before every commit"));
    assert!(
        text.contains("`recall`"),
        "the tools offered are named: {text}"
    );
    assert_eq!(e.payload["trimmed"], false);
    assert!(text.contains("## Work\n"), "{text}");
    assert!(text.contains("**Add the ledger**"), "{text}");
    assert!(text.contains("plan session"), "{text}");
    assert!(text.contains("`plan_write`"), "{text}");
    // Never in the worktree: the harness gets it as a mounted system-prompt
    // file (see `materialize`), and the scratch directory is cleaned with the
    // session, so only the repository is asserted here.
    assert!(!repo.join("orientation.md").exists());

    tracon::session::materialize::remove(&row.id);
}

/// A pinned document is reserved and uncapped: the operator's own curation
/// is the limit, not a byte cap. A channel whose pinned documents are
/// several times the whole orientation cap does not cost a session its
/// task, its phase, its working agreements, or its operator directive — and
/// none of the pinned content itself is trimmed or left out either.
#[tokio::test]
async fn pinned_documents_do_not_cost_a_session_its_task_or_its_directives() {
    state::isolate();
    let Orientation { store, row, .. } = orientation_with("crowded", None, 4).await;

    let mut found = None;
    for _ in 0..300 {
        if let Some(e) = store
            .events_after(&row.id, 0, 500)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "orientation")
        {
            found = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let e = found.expect("no orientation event");
    let text = e.payload["text"].as_str().unwrap();

    // Sixty-four thousand characters of pinned document, and the session
    // still knows what it is doing, under whose rules, and what the
    // operator told it.
    assert!(text.contains("## Work\n"), "{text}");
    assert!(text.contains("**Add the ledger**"), "{text}");
    assert!(text.contains("plan session"), "{text}");
    assert!(text.contains("`plan_write`"), "{text}");
    assert!(text.contains("review-before-publish"), "{text}");
    assert!(
        text.contains("(directive) run just test before every commit"),
        "{text}"
    );
    assert!(text.contains("Your worktree is"), "{text}");

    // None of the pinned documents were trimmed or left out: the operator's
    // own curation is the limit, not a byte cap, so nothing here is named
    // as missing.
    assert!(text.contains("## Pinned documents"), "{text}");
    for i in 0..4 {
        assert!(text.contains(&format!("Guide {i}")), "{text}");
    }
    assert!(
        text.contains(&"y".repeat(16_000)),
        "a pinned document was cut short"
    );
    assert!(!text.contains("[cut here"), "{text}");
    let missing = e.payload["missing"].as_array().cloned().unwrap_or_default();
    assert!(
        missing
            .iter()
            .all(|m| !m["what"].as_str().unwrap_or("").contains("guide-")),
        "{missing:#?}"
    );

    tracon::session::materialize::remove(&row.id);
}

/// Writing the plan keeps it on the session that wrote it and ends the phase,
/// and nothing is written on the item or among the documents.
#[tokio::test]
async fn writing_the_plan_ends_the_plan_phase() {
    let (store, item, session) =
        plan_written_with("plan", |_| ("plan_write", json!({"body": PLAN}))).await;
    assert_eq!(item.phase_plan_slug, None);
    let slug = tracon::corpus::work::plan_slug(&item.id);
    assert!(store.doc_get("personal", &slug).unwrap().is_none());
    let latest = store.item_plan(&item.id).unwrap().unwrap();
    assert_eq!(latest.session_id, session);
}

/// An agent that still writes the plan as the item's document, as an older
/// release told it to, has written its plan too.
#[tokio::test]
async fn writing_the_plan_as_the_items_document_still_ends_the_plan_phase() {
    let (store, item, _) = plan_written_with("plan-document", |item| {
        let slug = tracon::corpus::work::plan_slug(item);
        ("doc_write", json!({"slug": slug, "body": PLAN}))
    })
    .await;
    assert_eq!(item.phase_plan_slug, None);
    let slug = tracon::corpus::work::plan_slug(&item.id);
    assert_eq!(
        store.doc_get("personal", &slug).unwrap().unwrap().body,
        PLAN
    );
}

const PLAN: &str = "# Plan\n\n1. Do it.";

/// Run a plan session until the tool call `write` gives (from the item's id)
/// has ended it, and check the plan is kept on it.
async fn plan_written_with(
    tag: &str,
    write: impl FnOnce(&str) -> (&'static str, Value),
) -> (Arc<Store>, tracon_sync::work::WorkItem, String) {
    state::isolate();
    let Orientation {
        store,
        manager,
        cfg,
        adapter,
        tools,
        item,
        row,
        ..
    } = orientation(tag).await;
    let (tool, arguments) = write(&item.id);
    for _ in 0..300 {
        if store.get_session(&row.id).unwrap().unwrap().state == "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let state = tracon::http::api::AppState {
        manager: manager.clone(),
        cfg: cfg.clone(),
        adapter: adapter.clone(),
        node_id: "n1".into(),
        tools: tools.clone(),
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    let harness_app = tracon::http::harness_router(state);
    let token = manager
        .register_tool_token_for_test(&row.id, "personal")
        .await;
    let (st, v) = mcp_call(
        &harness_app,
        &row.id,
        &token,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name": tool, "arguments": arguments}}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_ne!(v["result"]["isError"], true, "{v}");
    let kept = store
        .session_plan(&row.id)
        .unwrap()
        .expect("a plan is kept");
    assert_eq!(kept.body, PLAN);
    let mut ended = None;
    for _ in 0..300 {
        let s = store.get_session(&row.id).unwrap().unwrap();
        if s.state == "closed" {
            ended = s.end_reason;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(ended.as_deref(), Some("phase_done"));
    let said = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "plan_artifact")
        .expect("the plan is in the session's log");
    assert_eq!(said.payload["hash"], kept.hash);
    assert_eq!(said.payload["body"], PLAN);
    tracon::session::materialize::remove(&row.id);
    let item = store.work_get(&item.id).unwrap().unwrap();
    (store, item, row.id)
}

// ---- a session's turn ends on an open wait ------------------------------

/// A plan session (or, with `Held::in_phase`, one in another phase), its
/// harness's MCP route, and the operator's API.
struct Held {
    o: Orientation,
    harness: axum::Router,
    operator: axum::Router,
    token: String,
}

impl Held {
    async fn new(tag: &str) -> Self {
        Self::in_phase(tag, Phase::Plan).await
    }

    async fn in_phase(tag: &str, phase: Phase) -> Self {
        Self::on(tag, phase, Arc::new(tracon::runner::local::LocalBackend)).await
    }

    /// [`Held::in_phase`] on `backend`.
    async fn on(tag: &str, phase: Phase, backend: Arc<dyn tracon::boundary::Backend>) -> Self {
        Self::launched(tag, phase, backend, None).await
    }

    /// [`Held::new`] on a harness that reopens its own conversation.
    async fn reopening(tag: &str) -> (Self, Arc<Reopening>) {
        let adapter = Reopening::new();
        let held = Self::launched(
            tag,
            Phase::Plan,
            Arc::new(tracon::runner::local::LocalBackend),
            Some(adapter.clone()),
        )
        .await;
        (held, adapter)
    }

    async fn launched(
        tag: &str,
        phase: Phase,
        backend: Arc<dyn tracon::boundary::Backend>,
        reopening: Option<Arc<Reopening>>,
    ) -> Self {
        let launch_with = reopening
            .clone()
            .map(|adapter| adapter as Arc<dyn HarnessAdapter>);
        let o = orientation_on(tag, launch_with, 0, &[], phase, backend).await;
        let adapter: Arc<dyn HarnessAdapter> = match reopening {
            Some(adapter) => {
                o.manager.set_adapter(adapter.clone());
                adapter
            }
            None => {
                o.manager.set_default_adapter(o.adapter.clone());
                o.adapter.clone()
            }
        };
        // The kickoff turn has run and the session is idle, its own tool
        // token registered before the test's replaces it.
        for _ in 0..1200 {
            let s = o.store.get_session(&o.row.id).unwrap().unwrap();
            if s.state == "running"
                && s.turn_active == 0
                && o.store.has_event(&o.row.id, "turn_end").unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let state = AppState {
            manager: o.manager.clone(),
            cfg: o.cfg.clone(),
            adapter,
            node_id: "n1".into(),
            tools: o.tools.clone(),
            mesh: None,
            auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
            enroll: Default::default(),
        };
        let harness = tracon::http::harness_router(state.clone());
        let operator = tracon::http::router(state);
        let token = o
            .manager
            .register_tool_token_for_test(&o.row.id, "personal")
            .await;
        Self {
            o,
            harness,
            operator,
            token,
        }
    }

    /// Call one of the node's tools as the session's harness would.
    async fn tool(&self, name: &str, arguments: Value) -> Value {
        let (st, v) = mcp_call(
            &self.harness,
            &self.o.row.id,
            &self.token,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                   "params":{"name": name, "arguments": arguments}}),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_ne!(v["result"]["isError"], true, "{name}: {v}");
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("null");
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    fn session(&self) -> tracon::store::SessionRow {
        self.o.store.get_session(&self.o.row.id).unwrap().unwrap()
    }

    /// Wait, past the supervisor's own tick, for the session to satisfy `ok`.
    async fn until(
        &self,
        ok: impl Fn(&tracon::store::SessionRow) -> bool,
        what: &str,
    ) -> tracon::store::SessionRow {
        for _ in 0..1200 {
            let s = self.session();
            if ok(&s) {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("session never {what}: {:?}", self.session());
    }

    fn prompts(&self) -> Vec<String> {
        self.o
            .store
            .events_after(&self.o.row.id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt")
            .map(|e| e.payload["text"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// The prompt the node brought back with a decision, once it has.
    async fn delivered(&self, containing: &str) -> String {
        for _ in 0..1200 {
            if let Some(p) = self
                .prompts()
                .into_iter()
                .find(|p| p.contains("The operator has decided") && p.contains(containing))
            {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no decision was brought back: {:?}", self.prompts());
    }

    fn write_plan(&self) -> impl std::future::Future<Output = Value> + '_ {
        self.tool("plan_write", json!({"body": "# Plan\n\n1. Do it."}))
    }

    /// A review (or, with `kind` "report", a report) this session submitted,
    /// waiting on the operator, with one revision for a reviewer's verdict
    /// to be on.
    fn submit(&self, kind: &str) -> String {
        let id = uuid::Uuid::now_v7().to_string();
        let mut row = published_review(&id, &self.o.row.id);
        row.kind = kind.into();
        row.state = "new".into();
        row.publish_result = None;
        // Earlier than anything recorded on it, so each change reads as one.
        row.updated_ms = now_ms() - 1000;
        self.o.store.insert_review(&row).unwrap();
        self.o
            .store
            .conn()
            .execute_batch(&format!(
                "PRAGMA foreign_keys=OFF;
                 INSERT INTO review_revision (id, review_id, candidate_id, title, body, diff,
                     files, head_sha, context_json, created_ms)
                 VALUES ('rev-{id}', '{id}', 'cand-{id}', 't', '', '+x', '[]', 'abc', '[]', {});
                 PRAGMA foreign_keys=ON;",
                now_ms() - 1000
            ))
            .unwrap();
        id
    }

    /// The operator approved `review` and the node published it, as the
    /// approve path records it once the forge took it (which needs a forge).
    async fn approve_published(&self, review: &str) -> String {
        let url = format!("https://github.test/me/repo/pull/{review}");
        self.o
            .store
            .conn()
            .execute(
                &format!(
                    "UPDATE review SET state='approved', publish_result='{url}', updated_ms={} \
                     WHERE id='{review}'",
                    now_ms()
                ),
                [],
            )
            .unwrap();
        self.o.manager.wait_moved(&self.o.row.id).await;
        url
    }

    /// A reviewer's verdict on `review`'s revision, as `review_verdict`
    /// records it, and the submitter told the wait moved.
    async fn verdict(&self, review: &str, verdict: &str, findings: Value, at_ms: i64) {
        let revision = format!("rev-{review}");
        let v = json!({
            "verdict": verdict, "summary": format!("the reviewer says {verdict}"),
            "findings": findings, "model": "m/reviewer", "at_ms": at_ms,
            "revision_id": revision,
        });
        assert_eq!(
            self.o
                .store
                .set_ai_verdict(review, &v.to_string(), Some(&revision))
                .unwrap(),
            tracon::store::VerdictRecorded::Recorded
        );
        self.o.manager.wait_moved(&self.o.row.id).await;
    }

    fn count(&self, kind: &str) -> usize {
        self.o
            .store
            .events_after(&self.o.row.id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .count()
    }

    /// The prompts that contain `containing`, once there are `n`.
    async fn prompted(&self, containing: &str, n: usize) -> Vec<String> {
        for _ in 0..1200 {
            let found: Vec<_> = self
                .prompts()
                .into_iter()
                .filter(|p| p.contains(containing))
                .collect();
            if found.len() >= n {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {n} prompts with {containing:?}: {:?}", self.prompts());
    }
}

/// The live case on 0.31.1: a plan session asks the operator, polls, writes
/// its plan and ends its turn. It used to close `phase_done` at once and the
/// question with it. Now it is held waiting on the operator, a further turn
/// that ends with the question still open holds it again, and the answer
/// comes back to it as its next prompt. Only then does the phase end.
#[tokio::test]
async fn a_plan_session_that_ends_its_turn_on_a_question_is_held_and_given_the_answer() {
    state::isolate();
    let h = Held::new("held-question").await;
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "which-way", "question": "Which way?",
                    "choices": ["left", "right", "neither"], "wait_secs": 0 }),
        )
        .await;
    assert_eq!(asked["still_waiting"], true, "{asked}");
    let message = asked["message"].as_str().unwrap();
    assert!(message.contains("question_status"), "{message}");
    assert!(message.contains("end your turn"), "{message}");
    assert!(!message.contains("is kept"), "{message}");
    let question = asked["question_id"].as_str().unwrap().to_string();

    h.write_plan().await;
    let s = h
        .until(|s| s.state == "waiting_on_you", "held on its question")
        .await;
    assert_eq!(s.end_reason, None);
    let held =
        h.o.store
            .last_event_payload(&h.o.row.id, "state")
            .unwrap()
            .unwrap();
    assert_eq!(held["waiting_on"][0]["id"], question.as_str(), "{held}");
    // Past the supervisor's tick: still held, not ended.
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert_eq!(h.session().state, "waiting_on_you");

    // The operator can still talk to it, and a turn that ends with the
    // question open holds it again rather than ending the phase.
    h.o.manager
        .prompt(&h.o.row.id, "while you wait: anything else?".into())
        .await
        .unwrap();
    h.until(
        |s| s.state == "waiting_on_you" && s.turn_active == 0,
        "held again after its turn",
    )
    .await;
    assert!(h.prompts().iter().any(|p| p.contains("anything else")));

    // The answer is accepted for the held session and comes back to it.
    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "choice": "right", "text": "left is flooded" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt = h.delivered(&question).await;
    assert!(prompt.contains("\"choice\": \"right\""), "{prompt}");
    assert!(prompt.contains("\"text\": \"left is flooded\""), "{prompt}");
    assert!(prompt.contains("Which way?"), "{prompt}");
    assert!(prompt.contains("Nothing else is waiting"), "{prompt}");
    // Recorded as the node's words, the operator's own prompt as theirs.
    let prompts: Vec<_> =
        h.o.store
            .events_after(&h.o.row.id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt")
            .collect();
    let told = prompts
        .iter()
        .find(|e| {
            e.payload["text"]
                .as_str()
                .is_some_and(|t| t.contains("Which way?"))
        })
        .expect("the decision's prompt is recorded");
    assert_eq!(told.payload["origin"], "node", "{}", told.payload);
    let typed = prompts
        .iter()
        .find(|e| {
            e.payload["text"]
                .as_str()
                .is_some_and(|t| t.contains("anything else"))
        })
        .expect("the operator's prompt is recorded");
    assert!(typed.payload.get("origin").is_none(), "{}", typed.payload);

    // With nothing left open, the turn that took the answer ends the phase.
    let s = h.until(|s| s.state == "closed", "closed").await;
    assert_eq!(s.end_reason.as_deref(), Some("phase_done"));
    assert_eq!(
        h.prompts()
            .iter()
            .filter(|p| p.contains("The operator has decided"))
            .count(),
        1,
        "the answer is brought back once"
    );
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A decision the agent already read from its status call is not brought
/// back again: the phase ends as soon as nothing is open.
#[tokio::test]
async fn an_answer_the_agent_already_read_is_not_brought_back() {
    state::isolate();
    let h = Held::new("held-read").await;
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "read-it", "question": "Go?", "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    let (status, _) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "go" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let read = h
        .tool(
            "question_status",
            json!({ "question_id": question, "wait_secs": 0 }),
        )
        .await;
    assert_eq!(read["answer"]["text"], "go", "{read}");

    h.write_plan().await;
    let s = h.until(|s| s.state == "closed", "closed").await;
    assert_eq!(s.end_reason.as_deref(), Some("phase_done"));
    assert!(
        !h.prompts()
            .iter()
            .any(|p| p.contains("The operator has decided")),
        "{:?}",
        h.prompts()
    );
    tracon::session::materialize::remove(&h.o.row.id);
}

/// The live case on 0.43.0: an executing session asks for a host with
/// `request_egress` and `wait_secs: 0`, and ends its turn. Nothing held it,
/// and the operator's "Allow once" never reached it. Now it is held on the
/// ask, and the answer comes back as its next prompt.
#[tokio::test]
async fn a_session_that_ends_its_turn_on_request_egress_is_given_the_answer() {
    use tracon::gateway::proxy::{GrantSpec, Grants};
    state::isolate();
    // `request_egress` is offered to a session executing its plan.
    let h = Held::in_phase("held-egress", Phase::Execute).await;
    let grants = Grants::default();
    h.o.manager.watch_egress(&grants);
    grants
        .issue(GrantSpec {
            client: "session".into(),
            session_id: Some(h.o.row.id.clone()),
            ..Default::default()
        })
        .unwrap();
    let asked = h
        .tool(
            "request_egress",
            json!({ "host": "registry.example.test", "why": "npm install", "wait_secs": 0 }),
        )
        .await;
    assert_eq!(asked["state"], "still_waiting", "{asked}");
    let approval = asked["approval_id"].as_str().unwrap().to_string();

    h.until(|s| s.state == "waiting_on_you", "held on its egress ask")
        .await;
    let held =
        h.o.store
            .last_event_payload(&h.o.row.id, "state")
            .unwrap()
            .unwrap();
    assert_eq!(held["waiting_on"][0]["id"], approval.as_str(), "{held}");

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/permissions/{approval}/answer"),
        Some(json!({ "option_id": "allow_once" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt = h.delivered(&approval).await;
    assert!(prompt.contains("registry.example.test"), "{prompt}");
    assert!(prompt.contains("\"state\": \"succeeded\""), "{prompt}");
    assert!(prompt.contains("Nothing else is waiting"), "{prompt}");
    assert!(grants.session_allows(&h.o.row.id, "registry.example.test"));
    h.until(
        |s| s.state == "running" && s.turn_active == 0,
        "carried on from the answer",
    )
    .await;
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A review the session submitted holds it the same way, and the verdict —
/// here a rejection with its reason — is what comes back.
#[tokio::test]
async fn a_session_held_on_its_review_is_given_the_verdict() {
    state::isolate();
    let h = Held::new("held-review").await;
    let review = uuid::Uuid::now_v7().to_string();
    h.o.store
        .insert_review(&tracon::store::ReviewRow {
            id: review.clone(),
            session_id: Some(h.o.row.id.clone()),
            node_id: "n1".into(),
            channel: "personal".into(),
            kind: "pr".into(),
            title: "feat: the ledger".into(),
            body: String::new(),
            edited_title: None,
            edited_body: None,
            provider: "github".into(),
            target: "{}".into(),
            diff: "+x".into(),
            files: "[]".into(),
            head_sha: "abc".into(),
            base_ref: "main".into(),
            added: 1,
            removed: 0,
            state: "new".into(),
            verdict_reason: None,
            publish_result: None,
            claimed_ms: None,
            created_ms: now_ms(),
            created_mono_ms: 0,
            resolved_mono_ms: None,
            updated_ms: now_ms(),
            checks_json: None,
            review_session_id: None,
            ai_verdict_json: None,
            revision_patch: None,
            lane: None,
            publication_failed: None,
            after: Vec::new(),
        })
        .unwrap();

    // An idle session holding an undecided review is held by the next tick.
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    h.write_plan().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.session().state, "waiting_on_you", "the phase waits too");

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/reviews/{review}/verdict"),
        Some(json!({ "verdict": "reject", "reason": "not this way" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt = h.delivered(&review).await;
    assert!(prompt.contains("review_status"), "{prompt}");
    assert!(prompt.contains("\"state\": \"rejected\""), "{prompt}");
    assert!(prompt.contains("not this way"), "{prompt}");
    let s = h.until(|s| s.state == "closed", "closed").await;
    assert_eq!(s.end_reason.as_deref(), Some("phase_done"));
    tracon::session::materialize::remove(&h.o.row.id);
}

// ---- news with nothing to act on starts no turn ---------------------------

/// The live case on 0.54.0: the operator approved a review and the node
/// published it, and the session was woken for a turn that had nothing to do
/// but say so, a full cache write. Now it is recorded as told and the
/// session carries on as that turn would have left it: running, to be put
/// away once idle.
#[tokio::test]
async fn an_approval_the_node_published_starts_no_turn() {
    state::isolate();
    let h = Held::in_phase("quiet-approved", Phase::Execute).await;
    let review = h.submit("pr");
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    let turns = h.count("turn_end");

    h.approve_published(&review).await;
    h.until(|s| s.state == "running", "running again").await;
    // Past the supervisor's own tick, which would bring it back too.
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert!(
        !h.prompts().iter().any(|p| p.contains(&review)),
        "{:?}",
        h.prompts()
    );
    assert_eq!(h.count("turn_end"), turns, "no turn ran");
    assert_eq!(h.session().state, "running");
    let row = h.o.store.get_review(&review).unwrap().unwrap();
    assert!(h
        .o
        .manager
        .waits()
        .was_told(&h.o.row.id, &tracon::session::waits::review_key(&row)));
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A finished phase waiting only on that approval ends without a prompt.
#[tokio::test]
async fn a_finished_phase_waiting_on_an_approval_the_node_published_ends_without_a_turn() {
    state::isolate();
    let h = Held::new("quiet-phase-done").await;
    let review = h.submit("pr");
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    h.write_plan().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.session().state, "waiting_on_you", "the phase waits too");
    let turns = h.count("turn_end");

    h.approve_published(&review).await;
    let s = h.until(|s| s.state == "closed", "closed").await;
    assert_eq!(s.end_reason.as_deref(), Some("phase_done"));
    assert!(
        !h.prompts().iter().any(|p| p.contains(&review)),
        "{:?}",
        h.prompts()
    );
    assert_eq!(h.count("turn_end"), turns, "no turn ran");
    tracon::session::materialize::remove(&h.o.row.id);
}

/// With something else still open, the session stays held on it; the
/// approval is said in a line at the start of the prompt that brings the
/// other back, once.
#[tokio::test]
async fn an_approval_the_node_published_is_noted_with_the_next_decision() {
    state::isolate();
    let h = Held::in_phase("quiet-noted", Phase::Execute).await;
    let review = h.submit("pr");
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "after-approval", "question": "Tag a release?",
                    "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    h.until(|s| s.state == "waiting_on_you", "held").await;

    let url = h.approve_published(&review).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !h.prompts().iter().any(|p| p.contains(&review)),
        "{:?}",
        h.prompts()
    );
    assert_eq!(h.session().state, "waiting_on_you");

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes, v2" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt = h.delivered(&question).await;
    assert!(prompt.contains("\"text\": \"yes, v2\""), "{prompt}");
    assert!(
        prompt.starts_with(&format!(
            "Since your last turn: review `{review}` was approved and published at {url}"
        )),
        "{prompt}"
    );
    h.until(|s| s.state == "running" && s.turn_active == 0, "idle")
        .await;
    let noted: usize = h
        .prompts()
        .iter()
        .map(|p| p.matches("approved and published").count())
        .sum();
    assert_eq!(noted, 1, "{:?}", h.prompts());
    tracon::session::materialize::remove(&h.o.row.id);
}

/// An AI reviewer's approval with no findings leaves the submitter held,
/// unwoken, with nothing recorded; its summary is still review_status's to
/// carry.
#[tokio::test]
async fn an_ai_approval_with_no_findings_starts_no_turn() {
    state::isolate();
    let h = Held::in_phase("quiet-ai-approve", Phase::Execute).await;
    let review = h.submit("pr");
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    let states = h.count("state");

    h.verdict(&review, "approve", json!([]), now_ms()).await;
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert!(
        !h.prompts()
            .iter()
            .any(|p| p.contains("has given its verdict")),
        "{:?}",
        h.prompts()
    );
    assert_eq!(h.count("state"), states, "no state moved");
    assert_eq!(h.session().state, "waiting_on_you");
    let s = h
        .tool(
            "review_status",
            json!({ "review_id": review, "wait_secs": 0 }),
        )
        .await;
    assert_eq!(s["reviewer"]["verdict"], "approve", "{s}");
    assert_eq!(s["reviewer"]["summary"], "the reviewer says approve", "{s}");
    tracon::session::materialize::remove(&h.o.row.id);
}

/// What still gives the agent something to do still wakes it, once each:
/// an AI approval with a finding, an AI request for changes, and the
/// operator's own request for changes.
#[tokio::test]
async fn verdicts_with_something_to_act_on_still_wake_the_session() {
    state::isolate();
    let h = Held::in_phase("loud-verdicts", Phase::Execute).await;
    let review = h.submit("pr");
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;

    h.verdict(
        &review,
        "approve",
        json!([{ "path": "a.txt", "line": 1, "note": "name it better" }]),
        now_ms(),
    )
    .await;
    let found = h.prompted("has given its verdict", 1).await;
    assert!(found[0].contains("name it better"), "{found:?}");
    h.until(
        |s| s.state == "waiting_on_you" && s.turn_active == 0,
        "held again",
    )
    .await;

    h.verdict(&review, "request_changes", json!([]), now_ms() + 1)
        .await;
    let found = h.prompted("has given its verdict", 2).await;
    assert!(found[1].contains("request_changes"), "{found:?}");
    h.until(
        |s| s.state == "waiting_on_you" && s.turn_active == 0,
        "held again",
    )
    .await;

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/reviews/{review}/verdict"),
        Some(json!({ "verdict": "revise", "reason": "split the ledger out" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt = h.delivered(&review).await;
    assert!(prompt.contains("split the ledger out"), "{prompt}");
    assert_eq!(h.prompted("has given its verdict", 2).await.len(), 2);
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A report acknowledged without a note records receipt only, and starts no
/// turn; one acknowledged with a note brings the note back.
#[tokio::test]
async fn a_report_acknowledged_without_a_note_starts_no_turn() {
    state::isolate();
    let h = Held::in_phase("quiet-report", Phase::Execute).await;
    let acknowledge = |id: String, note: Option<&'static str>| {
        let operator = h.operator.clone();
        async move {
            let mut body = json!({ "verdict": "acknowledge", "head_sha": "abc1234567890" });
            if let Some(note) = note {
                body["reason"] = json!(note);
            }
            let (status, body) = support::http::call(
                &operator,
                "POST",
                &format!("/api/reviews/{id}/verdict"),
                Some(body),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    };
    let report = h.submit("report");
    h.until(|s| s.state == "waiting_on_you", "held on its report")
        .await;
    let turns = h.count("turn_end");
    acknowledge(report.clone(), None).await;
    h.until(|s| s.state == "running", "running again").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !h.prompts().iter().any(|p| p.contains(&report)),
        "{:?}",
        h.prompts()
    );
    assert_eq!(h.count("turn_end"), turns, "no turn ran");
    let row = h.o.store.get_review(&report).unwrap().unwrap();
    assert!(h
        .o
        .manager
        .waits()
        .was_told(&h.o.row.id, &tracon::session::waits::review_key(&row)));

    let noted = h.submit("report");
    h.until(|s| s.state == "waiting_on_you", "held on the next report")
        .await;
    acknowledge(noted.clone(), Some("Filed upstream as #12.")).await;
    let prompt = h.delivered(&noted).await;
    assert!(prompt.contains("Filed upstream as #12."), "{prompt}");
    assert!(
        prompt.starts_with(&format!(
            "Since your last turn: the operator acknowledged report `{report}` without a note."
        )),
        "{prompt}"
    );
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A session the node stopped under while it waited on its review, whose
/// review is then approved and published, is not carried on as a new
/// session: there is nothing to carry. It stays suspended as an idle
/// published session, no longer held, for the operator to continue.
#[tokio::test]
async fn a_held_session_whose_review_was_published_is_not_carried_on() {
    state::isolate();
    let h = Held::in_phase("quiet-held", Phase::Execute).await;
    let review = h.submit("pr");
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    h.o.manager.shutdown_all().await;
    h.until(|s| s.state == "suspended", "put away").await;

    h.approve_published(&review).await;
    let unheld = || {
        h.o.store
            .last_event_payload(&h.o.row.id, "state")
            .unwrap()
            .unwrap()
    };
    for _ in 0..1200 {
        if unheld()["waiting_on"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let state = unheld();
    assert_eq!(state["state"], "suspended", "{state}");
    assert!(state["waiting_on"].is_null(), "{state}");
    h.o.manager.continue_held().await;
    h.o.manager.continue_held().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.session().state, "suspended");
    assert!(
        !h.o.store
            .list_sessions(None)
            .unwrap()
            .iter()
            .any(|s| s.continued_from.as_deref() == Some(h.o.row.id.as_str())),
        "nothing carried it on"
    );
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A node that stops under a held session puts it away with what it waits
/// on, rather than ending it: the question stays answerable, and once it is
/// answered the work carries on as a new session told the answer.
#[tokio::test]
async fn a_node_stopping_under_a_held_session_carries_it_on_once_answered() {
    state::isolate();
    let h = Held::new("held-restart").await;
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "after-restart", "question": "Keep the ledger?",
                    "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    h.write_plan().await;
    h.until(|s| s.state == "waiting_on_you", "held").await;

    h.o.manager.shutdown_all().await;
    let s = h.until(|s| s.state == "suspended", "put away").await;
    assert_eq!(s.end_reason, None);
    // Nothing to carry on yet: the question is still open.
    h.o.manager.continue_held().await;
    assert_eq!(h.session().state, "suspended");

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = h.until(|s| s.state == "closed", "carried on").await;
    assert_eq!(s.end_reason.as_deref(), Some("continued"));
    let next =
        h.o.store
            .list_sessions(None)
            .unwrap()
            .into_iter()
            .find(|s| s.continued_from.as_deref() == Some(h.o.row.id.as_str()))
            .expect("a continuation");
    let first = first_prompt(&h.o.store, &next.id).await;
    assert!(first.contains(&h.o.row.id), "{first}");
    assert!(first.contains("Keep the ledger?"), "{first}");
    assert!(first.contains("\"text\": \"yes\""), "{first}");
    h.o.manager.kill(&next.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
    tracon::session::materialize::remove(&next.id);
}

/// A session the operator did not start by hand gives its sandbox back once
/// it has sat waiting on them: its harness is stopped and its sandbox removed,
/// the row says
/// `suspended` with what it waits on, and the answer carries it on as a new
/// session on its workspace, told the answer and still the schedule's. One
/// the operator started, or one on a channel bound to keep its sandbox, is
/// held as before.
#[tokio::test]
async fn a_scheduled_session_waiting_on_the_operator_gives_its_sandbox_back() {
    state::isolate();
    let killed: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let h = Held::on(
        "unattended",
        Phase::Plan,
        Arc::new(RecordingBackend {
            inner: tracon::runner::local::LocalBackend,
            killed: killed.clone(),
            pauses: None,
        }),
    )
    .await;
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "unattended", "question": "Keep the ledger?",
                    "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    h.write_plan().await;
    h.until(|s| s.state == "waiting_on_you", "held").await;
    let still_held = || async {
        h.o.manager.suspend_unattended(Duration::ZERO).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(h.session().state, "waiting_on_you");
    };

    // The operator started it: it keeps its sandbox.
    assert_eq!(h.session().started_by.as_deref(), Some("operator"));
    still_held().await;

    // A schedule's run on a channel bound to keep it: kept too.
    h.o.store
        .conn()
        .execute(
            "UPDATE session SET started_by = 'schedule' WHERE id = ?1",
            [h.o.row.id.as_str()],
        )
        .unwrap();
    let channel = h.o.store.channel_get("personal").unwrap();
    let keyring = channel
        .as_ref()
        .map(|c| c.keyring.clone())
        .unwrap_or_default();
    let bindings = channel
        .as_ref()
        .map(|c| c.bindings_json.clone())
        .unwrap_or_else(|| "{}".into());
    h.o.store
        .channel_put("personal", &keyring, r#"{"keep_sandbox":true}"#)
        .unwrap();
    still_held().await;
    h.o.store
        .channel_put("personal", &keyring, &bindings)
        .unwrap();

    let container = h.session().container_name.expect("a container");
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    let s = h.until(|s| s.state == "suspended", "put away").await;
    assert_eq!(s.end_reason, None);
    let held = s.held_on.expect("what it waits on");
    assert_eq!(held[0]["about"], "Keep the ledger?", "{held}");
    assert!(
        killed.lock().unwrap().contains(&container),
        "its sandbox is released: {:?}",
        killed.lock().unwrap()
    );
    let released =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_released")
            .unwrap()
            .expect("why it was released");
    assert_eq!(released["reason"], "cannot_pause", "{released}");
    let state =
        h.o.store
            .last_event_payload(&h.o.row.id, "state")
            .unwrap()
            .unwrap();
    assert_eq!(state["waiting_on"][0]["id"], question.as_str(), "{state}");
    assert!(state["reason"].is_string(), "{state}");

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = h.until(|s| s.state == "closed", "carried on").await;
    assert_eq!(s.end_reason.as_deref(), Some("continued"));
    let next =
        h.o.store
            .list_sessions(None)
            .unwrap()
            .into_iter()
            .find(|s| s.continued_from.as_deref() == Some(h.o.row.id.as_str()))
            .expect("a continuation");
    assert_eq!(next.started_by.as_deref(), Some("schedule"));
    let first = first_prompt(&h.o.store, &next.id).await;
    assert!(first.contains("Keep the ledger?"), "{first}");
    assert!(first.contains("\"text\": \"yes\""), "{first}");
    h.o.manager.kill(&next.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
    tracon::session::materialize::remove(&next.id);
}

/// A scheduled session held on the operator, on a runtime that can put a
/// sandbox away, waiting there to be put away.
async fn held_to_put_away(
    tag: &str,
) -> (
    Held,
    Arc<Pauses>,
    Arc<std::sync::Mutex<Vec<String>>>,
    String,
) {
    let killed: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let pauses = Arc::new(Pauses::default());
    let h = Held::on(
        tag,
        Phase::Plan,
        Arc::new(RecordingBackend {
            inner: tracon::runner::local::LocalBackend,
            killed: killed.clone(),
            pauses: Some(pauses.clone()),
        }),
    )
    .await;
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": tag, "question": "Keep the ledger?", "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    h.write_plan().await;
    h.until(|s| s.state == "waiting_on_you", "held").await;
    h.o.store
        .conn()
        .execute(
            "UPDATE session SET started_by = 'schedule' WHERE id = ?1",
            [h.o.row.id.as_str()],
        )
        .unwrap();
    (h, pauses, killed, question)
}

/// Where the runtime can put a sandbox away, a session that sits waiting
/// keeps it, paused: its harness is not stopped, it stays live and waiting,
/// and the answer brings the sandbox back and goes to the same harness, not
/// to a new session.
#[tokio::test]
async fn a_waiting_session_s_sandbox_is_paused_and_the_answer_brings_it_back_to_the_same_harness() {
    state::isolate();
    let (h, pauses, killed, question) = held_to_put_away("pause-answer").await;
    let container = h.session().container_name.expect("a container");
    let started = events_of(&h.o.store, &h.o.row.id, "session_started").len();

    h.o.manager.suspend_unattended(Duration::ZERO).await;
    let s = h
        .until(|s| s.sandbox_paused_ms.is_some(), "its sandbox put away")
        .await;
    assert_eq!(s.state, "waiting_on_you", "still live and waiting");
    let since = s.sandbox_paused_ms.unwrap();
    assert_eq!(
        pauses.put_away.lock().unwrap().clone(),
        vec![(container.clone(), since)]
    );
    assert!(!killed.lock().unwrap().contains(&container), "not released");
    let paused =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_paused")
            .unwrap()
            .expect("the log says so");
    assert_eq!(paused["frees"], "cpu", "{paused}");
    assert_eq!(paused["waiting_on"][0]["id"], question.as_str(), "{paused}");
    // Put away once: the next sweep passes it by.
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pauses.put_away.lock().unwrap().len(), 1);

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.until(
        |s| {
            s.sandbox_paused_ms.is_none()
                && events_of(&h.o.store, &s.id, "user_prompt").iter().any(|p| {
                    p["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("\"text\": \"yes\""))
                })
        },
        "brought back and told the answer",
    )
    .await;
    assert_eq!(
        pauses.brought_back.lock().unwrap().clone(),
        vec![container.clone()]
    );
    let back =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_brought_back")
            .unwrap()
            .expect("the log says so");
    assert!(back["paused_ms"].as_i64().is_some(), "{back}");
    assert_eq!(
        events_of(&h.o.store, &h.o.row.id, "session_started").len(),
        started,
        "the same harness took it"
    );
    assert!(
        h.o.store
            .list_sessions(None)
            .unwrap()
            .iter()
            .all(|s| s.continued_from.as_deref() != Some(h.o.row.id.as_str())),
        "not carried on as a new session"
    );
    h.o.manager.kill(&h.o.row.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A sandbox the runtime fails to put away is released as one it cannot
/// put away is, the log saying why.
#[tokio::test]
async fn a_sandbox_that_will_not_pause_is_released() {
    state::isolate();
    let (h, pauses, killed, _) = held_to_put_away("pause-fails").await;
    pauses
        .fail_put_away
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let container = h.session().container_name.expect("a container");
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    let s = h.until(|s| s.state == "suspended", "released").await;
    assert_eq!(s.sandbox_paused_ms, None);
    assert!(killed.lock().unwrap().contains(&container));
    let released =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_released")
            .unwrap()
            .expect("why");
    assert_eq!(released["reason"], "pause_failed", "{released}");
    assert!(
        released["why"]
            .as_str()
            .is_some_and(|w| w.contains("the runtime would not pause it")),
        "{released}"
    );
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A sandbox put away for `[sandbox] paused_secs` is released: brought back
/// first, for an orderly stop, then removed, and the session suspended with
/// what it waits on, as one never put away is.
#[tokio::test]
async fn a_sandbox_put_away_past_its_cap_is_released() {
    state::isolate();
    let (h, pauses, killed, question) = held_to_put_away("pause-cap").await;
    let container = h.session().container_name.expect("a container");
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    h.until(|s| s.sandbox_paused_ms.is_some(), "put away").await;

    h.o.manager
        .release_put_away(Duration::from_secs(3600))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        h.session().sandbox_paused_ms.is_some(),
        "not yet at its cap"
    );

    h.o.manager.release_put_away(Duration::ZERO).await;
    let s = h.until(|s| s.state == "suspended", "released").await;
    assert_eq!(s.sandbox_paused_ms, None);
    assert_eq!(
        s.held_on.expect("what it waits on")[0]["id"],
        question.as_str()
    );
    assert_eq!(
        pauses.brought_back.lock().unwrap().clone(),
        vec![container.clone()]
    );
    assert!(killed.lock().unwrap().contains(&container));
    let released =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_released")
            .unwrap()
            .expect("why");
    assert_eq!(released["reason"], "cap", "{released}");
    assert!(released["paused_ms"].as_i64().is_some(), "{released}");
    tracon::session::materialize::remove(&h.o.row.id);
}

/// A sandbox that cannot be brought back when the answer comes is released,
/// and the session carried on from there as a released one is.
#[tokio::test]
async fn a_sandbox_that_will_not_come_back_is_released_and_carried_on() {
    state::isolate();
    let (h, pauses, killed, question) = held_to_put_away("pause-no-return").await;
    let container = h.session().container_name.expect("a container");
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    h.until(|s| s.sandbox_paused_ms.is_some(), "put away").await;
    pauses
        .fail_bring_back
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.until(|s| s.state == "suspended", "released").await;
    // Its decision is in, so the node's tick carries it on.
    h.o.manager.continue_held().await;
    let s = h.until(|s| s.state == "closed", "carried on").await;
    assert_eq!(s.end_reason.as_deref(), Some("continued"));
    assert!(killed.lock().unwrap().contains(&container));
    let released =
        h.o.store
            .last_event_payload(&h.o.row.id, "sandbox_released")
            .unwrap()
            .expect("why");
    assert_eq!(released["reason"], "bring_back_failed", "{released}");
    let next =
        h.o.store
            .list_sessions(None)
            .unwrap()
            .into_iter()
            .find(|s| s.continued_from.as_deref() == Some(h.o.row.id.as_str()))
            .expect("a continuation");
    let first = first_prompt(&h.o.store, &next.id).await;
    assert!(first.contains("\"text\": \"yes\""), "{first}");
    h.o.manager.kill(&next.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
    tracon::session::materialize::remove(&next.id);
}

/// A node that restarts while a session's sandbox is put away finds it
/// again: the session is suspended, its sandbox is not removed, and the
/// time it was put away is kept, on its row and its record, for the cap.
#[tokio::test]
async fn a_restart_keeps_a_sandbox_put_away_with_its_pause_time() {
    use tracon::runner::reattach::{self, Record};
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node("n1").unwrap();
    let id = insert_running_session(&store, 10_000);
    let since = now_ms() - 600_000;
    store
        .update_session(
            &id,
            tracon::store::SessionPatch {
                container_name: Some("tracon-h-away".into()),
                state: Some("waiting_on_you".into()),
                sandbox_paused_ms: Some(Some(since)),
                ..Default::default()
            },
        )
        .unwrap();
    reattach::keep(&Record {
        name: "tracon-h-away".into(),
        run: "tracon-h-away:run".into(),
        handle: "tracon-h-away".into(),
        digest: "ab".repeat(32),
        harness: Some(1),
        in_turn: false,
        image: None,
        paused_ms: Some(since),
    })
    .unwrap();
    let killed: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let backend = RecordingBackend {
        inner: tracon::runner::local::LocalBackend,
        killed: killed.clone(),
        pauses: None,
    };
    tracon::session::reconcile_after_restart(&store, "n1", &backend).await;
    let row = store.get_session(&id).unwrap().unwrap();
    assert_eq!(row.state, "suspended");
    assert_eq!(row.sandbox_paused_ms, Some(since));
    assert!(
        killed.lock().unwrap().is_empty(),
        "{:?}",
        killed.lock().unwrap()
    );
    assert_eq!(reattach::paused_ms("tracon-h-away"), Some(since));
    reattach::forget("tracon-h-away");
}

/// A held session whose review the operator sends back for changes after
/// the node stopped under it is carried on, and the continuation takes the
/// review over: its first prompt carries the notes and says a patch came
/// with them, the decision is not brought back a second time, and the new
/// session can read the review. A session that does not continue the one
/// that submitted it is still refused.
#[tokio::test]
async fn a_held_sessions_continuation_takes_over_its_review_sent_back_for_changes() {
    state::isolate();
    // A session that submits a review is executing its plan.
    let h = Held::in_phase("held-revise", Phase::Execute).await;
    let review = uuid::Uuid::now_v7().to_string();
    let mut submitted = published_review(&review, &h.o.row.id);
    submitted.state = "new".into();
    submitted.publish_result = None;
    h.o.store.insert_review(&submitted).unwrap();
    h.until(|s| s.state == "waiting_on_you", "held on its review")
        .await;
    h.o.manager.shutdown_all().await;
    h.until(|s| s.state == "suspended", "put away").await;

    let notes = "Keep the ledger append-only.";
    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/reviews/{review}/verdict"),
        Some(json!({ "verdict": "revise", "reason": notes,
                     "patch": "diff --git a/x b/x\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = h.until(|s| s.state == "closed", "carried on").await;
    assert_eq!(s.end_reason.as_deref(), Some("continued"));
    let next =
        h.o.store
            .list_sessions(None)
            .unwrap()
            .into_iter()
            .find(|s| s.continued_from.as_deref() == Some(h.o.row.id.as_str()))
            .expect("a continuation");
    let first = first_prompt(&h.o.store, &next.id).await;
    assert_eq!(first.matches(notes).count(), 1, "{first}");
    assert!(first.contains(&format!("`{review}`")), "{first}");
    assert!(first.contains("An edited diff is attached"), "{first}");
    assert!(!first.contains("not yours to poll"), "{first}");
    let row = h.o.store.get_review(&review).unwrap().unwrap();
    assert_eq!(row.session_id.as_deref(), Some(next.id.as_str()));

    // Its first turn ends without the decision being brought back again.
    for _ in 0..1200 {
        if h.o.store.has_event(&next.id, "turn_end").unwrap() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let told: usize =
        h.o.store
            .events_after(&next.id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt")
            .map(|e| {
                e.payload["text"]
                    .as_str()
                    .unwrap_or_default()
                    .matches(notes)
                    .count()
            })
            .sum();
    assert_eq!(told, 1, "the notes arrive exactly once");

    let status_of = |sid: String| {
        let harness = h.harness.clone();
        let manager = h.o.manager.clone();
        let review = review.clone();
        async move {
            let token = manager.register_tool_token_for_test(&sid, "personal").await;
            let (st, v) = mcp_call(
                &harness,
                &sid,
                &token,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                       "params":{"name": "review_status",
                                 "arguments": {"review_id": review, "wait_secs": 0}}}),
            )
            .await;
            assert_eq!(st, StatusCode::OK);
            v
        }
    };
    let v = status_of(next.id.clone()).await;
    assert_ne!(v["result"]["isError"], true, "{v}");
    let text = v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("changes_requested"), "{text}");
    assert!(text.contains(notes), "{text}");
    let v = status_of("not-a-continuation".to_string()).await;
    assert_eq!(v["result"]["isError"], true, "{v}");
    assert!(
        v.to_string()
            .contains("that review belongs to another session"),
        "{v}"
    );
    h.o.manager.kill(&next.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
    tracon::session::materialize::remove(&next.id);
}

/// A review that is sent back for changes after a continuation's first
/// prompt was written, but before the continuation takes it over, is not
/// lost: that prompt said it was still waiting, so the takeover does not
/// record it as told, and the operator's notes reach the new session exactly
/// once, as the decision.
#[tokio::test]
async fn a_review_sent_back_while_its_continuation_is_made_is_told_once() {
    state::isolate();
    let h = Held::new("revise-race").await;
    let review = uuid::Uuid::now_v7().to_string();
    let mut submitted = published_review(&review, &h.o.row.id);
    submitted.state = "new".into();
    submitted.publish_result = None;
    h.o.store.insert_review(&submitted).unwrap();
    h.o.manager.kill(&h.o.row.id).await.unwrap();
    let old = h.session();

    // The handoff is written from the review as it stands: still waiting.
    let carried = h.o.store.carried_reviews(&old.id).unwrap();
    assert_eq!(carried.len(), 1);
    assert_eq!(carried[0].state, "new");
    let spec = tracon::session::NewSession {
        origin: None,
        channel: old.channel.clone(),
        repo_path: old.repo_path.clone(),
        branch: Some(old.branch.clone()),
        base: None,
        work_item_id: old.work_item_id.clone(),
        model: old.model.clone(),
        budget_tokens: Some(old.budget_tokens),
        initial_prompt: Some(format!("This session continues session {}.", old.id)),
        node_id: Some(old.node_id.clone()),
        phase: tracon::session::Phase::Plan,
        review_id: None,
        base_sha: None,
        workspace_id: Some(old.id.clone()),
        parent_session: Some(old.id.clone()),
        continued_from: Some(old.id.clone()),
        forked_from: None,
        harness: None,
        on_exhaustion: None,
        told_reviews: tracon::session::told_reviews(&carried),
        execute_on: None,
        started_by: Default::default(),
        sessions_budget_tokens: None,
        also_read: None,
        request_id: None,
        project_id: None,
    };

    // Then, before the continuation exists, the operator sends it back.
    let notes = "Keep the ledger append-only.";
    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/reviews/{review}/verdict"),
        Some(json!({ "verdict": "revise", "reason": notes })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let next = h.o.manager.create(spec).await.unwrap();
    let row = h.o.store.get_review(&review).unwrap().unwrap();
    assert_eq!(row.session_id.as_deref(), Some(next.id.as_str()));
    assert_eq!(row.state, "revising");

    let prompts = || {
        h.o.store
            .events_after(&next.id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt")
            .map(|e| e.payload["text"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    let mut delivered = false;
    for _ in 0..1200 {
        if prompts()
            .iter()
            .any(|p| p.contains("The operator has decided") && p.contains(notes))
        {
            delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        delivered,
        "the decision was never brought back: {:?}",
        prompts()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let told: usize = prompts().iter().map(|p| p.matches(notes).count()).sum();
    assert_eq!(told, 1, "the notes arrive exactly once: {:?}", prompts());
    h.o.manager.kill(&next.id).await.ok();
    tracon::session::materialize::remove(&h.o.row.id);
    tracon::session::materialize::remove(&next.id);
}

/// A restart that finds a session held between turns on an open question
/// puts it away with what it waits on; one cut off mid-turn still ends as
/// `node_restart`.
#[tokio::test]
async fn a_restart_puts_a_held_session_away_rather_than_ending_it() {
    state::isolate();
    let store = Harness::new(0).await.store;
    let ask = |session: &str| tracon::store::OperatorQuestionRow {
        id: uuid::Uuid::now_v7().to_string(),
        session_id: Some(session.to_string()),
        channel: "personal".into(),
        node_id: "n1".into(),
        request_key: Some("q".into()),
        prompt: "Which way?".into(),
        choices_json: "[]".into(),
        state: "unanswered".into(),
        answer_json: None,
        created_ms: now_ms(),
        answered_ms: None,
    };
    let held = insert_running_session(&store, 0);
    store
        .update_session(&held, tracon::store::SessionPatch::state("waiting_on_you"))
        .unwrap();
    let question = store.insert_operator_question(&ask(&held)).unwrap();
    let mid_turn = insert_running_session(&store, 0);
    store
        .update_session(
            &mid_turn,
            tracon::store::SessionPatch {
                turn_active: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    store.insert_operator_question(&ask(&mid_turn)).unwrap();

    tracon::session::reconcile_after_restart(&store, "n1", &tracon::runner::local::LocalBackend)
        .await;

    let row = store.get_session(&held).unwrap().unwrap();
    assert_eq!(row.state, "suspended");
    assert_eq!(row.end_reason, None);
    let state = store.last_event_payload(&held, "state").unwrap().unwrap();
    assert_eq!(
        state["waiting_on"][0]["id"],
        question.id.as_str(),
        "{state}"
    );
    assert_eq!(state["waiting_on"][0]["tool"], "question_status", "{state}");
    let row = store.get_session(&mid_turn).unwrap().unwrap();
    assert_eq!(row.state, "closed");
    assert_eq!(row.end_reason.as_deref(), Some("node_restart"));
}

/// A harness that starts and then never finishes its handshake, so what the
/// test watches is the node's own startup bound and cleanup rather than an
/// adapter's.
struct StallingAdapter;

#[async_trait]
impl tracon::adapter::HarnessAdapter for StallingAdapter {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn pinned_version(&self) -> &str {
        "1.0.0"
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        tracon::adapter::ProtocolSupport {
            name: "fake",
            min: 1,
            max: 1,
        }
    }
    async fn probe_models(
        &self,
        _r: &dyn Runner,
        _wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        Ok(Vec::new())
    }
    async fn launch(
        &self,
        _runner: &dyn Runner,
        _spec: tracon::adapter::LaunchSpec,
    ) -> Result<
        (
            Box<dyn HarnessHandle>,
            mpsc::Receiver<tracon::adapter::HarnessEvent>,
        ),
        AdapterError,
    > {
        // Started, and then silent: the handshake never completes.
        std::future::pending::<()>().await;
        unreachable!("a stalled startup is never handed a session")
    }
}

/// `LocalBackend`, with every `kill` the node asks for written down. The
/// harness the node started is what has to be removed, and by the name the
/// node recorded on the row.
struct RecordingBackend {
    inner: tracon::runner::local::LocalBackend,
    killed: Arc<std::sync::Mutex<Vec<String>>>,
    /// A runtime that can put a sandbox away, recording when it does.
    pauses: Option<Arc<Pauses>>,
}

struct RecordingRunner {
    inner: Arc<dyn Runner>,
    killed: Arc<std::sync::Mutex<Vec<String>>>,
    pauses: Option<Arc<Pauses>>,
}

/// What a runner that can put a sandbox away was asked, and whether it
/// fails to.
#[derive(Default)]
struct Pauses {
    put_away: std::sync::Mutex<Vec<(String, i64)>>,
    brought_back: std::sync::Mutex<Vec<String>>,
    fail_put_away: std::sync::atomic::AtomicBool,
    fail_bring_back: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl Runner for RecordingRunner {
    async fn spawn(
        &self,
        cmd: tracon::runner::RunnerCommand,
    ) -> Result<tracon::runner::Spawned, tracon::runner::RunnerError> {
        self.inner.spawn(cmd).await
    }
    async fn run_capture(
        &self,
        cmd: tracon::runner::RunnerCommand,
    ) -> Result<std::process::Output, tracon::runner::RunnerError> {
        self.inner.run_capture(cmd).await
    }
    async fn kill(&self, name: &str) -> Result<(), tracon::runner::RunnerError> {
        self.killed.lock().unwrap().push(name.to_string());
        self.inner.kill(name).await
    }
    fn keeps_put_away(&self) -> Option<tracon::driver::Kept> {
        self.pauses
            .as_ref()
            .map(|_| tracon::driver::Kept::Everything {
                frees: tracon::driver::Frees::Cpu,
            })
    }
    async fn put_away(
        &self,
        name: &str,
        paused_ms: i64,
    ) -> Result<(), tracon::runner::RunnerError> {
        let pauses = self
            .pauses
            .as_ref()
            .expect("asked only of a runner that can");
        if pauses
            .fail_put_away
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(tracon::runner::RunnerError::Other(
                "the runtime would not pause it".into(),
            ));
        }
        pauses
            .put_away
            .lock()
            .unwrap()
            .push((name.to_string(), paused_ms));
        Ok(())
    }
    async fn bring_back(&self, name: &str) -> Result<(), tracon::runner::RunnerError> {
        let pauses = self
            .pauses
            .as_ref()
            .expect("asked only of a runner that can");
        pauses.brought_back.lock().unwrap().push(name.to_string());
        if pauses
            .fail_bring_back
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(tracon::runner::RunnerError::Other(
                "the runtime would not unpause it".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl tracon::boundary::Backend for RecordingBackend {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        self.inner.describe()
    }
    async fn setup(
        &self,
        cfg: &Config,
        rebuild: bool,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> tracon::boundary::BoundaryReport {
        self.inner.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<tracon::runner::Mount>) -> Arc<dyn Runner> {
        Arc::new(RecordingRunner {
            inner: self.inner.runner(extra),
            killed: self.killed.clone(),
            pauses: self.pauses.clone(),
        })
    }
    fn runner_for(&self, harness_id: &str, extra: Vec<tracon::runner::Mount>) -> Arc<dyn Runner> {
        Arc::new(RecordingRunner {
            inner: self.inner.runner_for(harness_id, extra),
            killed: self.killed.clone(),
            pauses: self.pauses.clone(),
        })
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.export_volume(volume, destination).await
    }
    fn harness_host(&self) -> String {
        self.inner.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        self.killed.lock().unwrap().extend(names.iter().cloned());
        self.inner.reconcile(names).await
    }
}

/// A node that restarts under a session removes its sandbox, and with it
/// the services running inside: there is nothing beside it to remove.
#[tokio::test]
async fn a_restart_removes_a_sessions_sandbox_with_its_services() {
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node("n1").unwrap();
    let id = insert_running_session(&store, 10_000);
    store
        .update_session(
            &id,
            tracon::store::SessionPatch {
                container_name: Some("tracon-h-x".into()),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .append_event(&tracon::store::NewEvent {
            session_id: id.clone(),
            work_item_id: None,
            kind: tracon::session::state::event_kind::SERVICE.into(),
            ref_id: None,
            payload: json!({
                "name": "browser", "in_sandbox": true, "sandbox": "tracon-h-x", "state": "ready",
            }),
            at_ms: now_ms(),
            mono_ms: 0,
        })
        .unwrap();
    let killed: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let backend = RecordingBackend {
        inner: tracon::runner::local::LocalBackend,
        killed: killed.clone(),
        pauses: None,
    };
    tracon::session::reconcile_after_restart(&store, "n1", &backend).await;
    assert_eq!(
        killed.lock().unwrap().clone(),
        vec!["tracon-h-x".to_string()]
    );
}

/// Poll until `f` holds, bounded by *real* time. This test pauses the clock so
/// the node's own 90-second startup bound fires without waiting for it, which
/// means a virtual sleep is no bound at all — while the setting up around it
/// (git, an imported workspace) takes real milliseconds.
async fn until_really(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f()
}

/// A harness that starts but never completes its handshake.
///
/// Startup is bounded rather than leaving a half-live session: the row ends
/// `failed` with a reason the operator can read on the session, and the
/// runtime is told to remove the harness the node started rather than leaving
/// it holding the worktree and the credential mounts. The clock is paused, so
/// the wait is the node's bound rather than the test's patience.
#[tokio::test(start_paused = true)]
async fn a_harness_that_never_starts_fails_the_session_visibly_and_removes_the_harness() {
    state::isolate();
    let dir = state::scratch("stalled-startup");
    let repo = state::managed_clone("stalled-startup");

    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&NodeRow {
            id: "n1".into(),
            name: "t".into(),
            state: "ready".into(),
            failed_check: None,
            failed_detail: None,
            harness_id: "fake".into(),
            harness_pinned: "1.0.0".into(),
            harness_found: Some("1.0.0".into()),
            models_json: Some(r#"[{"value":"m/a","name":"A"}]"#.into()),
            checked_at_ms: Some(now_ms()),
            is_self: 1,
            x25519_pub: None,
            last_seen_ms: None,
            reachable: 1,
            providers_json: None,
            app_version: None,
            wire_contract: None,
            policy_identity: None,
            policy_sha256: None,
            policy_receipt_v1: None,
            harnesses_json: None,
            runtimes_json: None,
            holds_operator_key: None,
            transfer_version: None,
        })
        .unwrap();
    let mut cfg = Config::default();
    cfg.session.worktree_root = dir.join("worktrees");
    let cfg = Arc::new(cfg);
    let tools = Arc::new(tracon::mcp::Tools {
        broker: Arc::new(Default::default()),
        cfg: cfg.clone(),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let killed: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let manager = Manager::new(
        store.clone(),
        Bus::new(),
        cfg.clone(),
        "n1".into(),
        tools.clone(),
        tracon::policy::Policy::shipped_shared(),
        Arc::new(RecordingBackend {
            inner: tracon::runner::local::LocalBackend,
            killed: killed.clone(),
            pauses: None,
        }),
    );
    let row = manager
        .create_with(
            tracon::session::NewSession {
                origin: None,
                channel: "personal".into(),
                repo_path: repo.to_string_lossy().into_owned(),
                branch: None,
                base: None,
                work_item_id: None,
                model: "m/a".into(),
                budget_tokens: Some(1000),
                initial_prompt: None,
                node_id: None,
                phase: tracon::session::Phase::Execute,
                review_id: None,
                base_sha: None,
                workspace_id: None,
                parent_session: None,
                continued_from: None,
                forked_from: None,
                harness: None,
                on_exhaustion: None,
                told_reviews: Vec::new(),
                execute_on: None,
                started_by: Default::default(),
                sessions_budget_tokens: None,
                also_read: None,
                request_id: None,
                project_id: None,
            },
            Arc::new(StallingAdapter),
        )
        .await
        .unwrap();

    // Startup is bounded, and what it leaves behind says why.
    assert!(
        until_really(60, || store.get_session(&row.id).unwrap().unwrap().state
            == "failed")
        .await,
        "a stalled startup must not leave the row {:?} forever",
        store.get_session(&row.id).unwrap().unwrap().state
    );
    let ended = store.get_session(&row.id).unwrap().unwrap();
    assert_eq!(ended.end_reason.as_deref(), Some("error"));
    let reason = ended.last_error.unwrap_or_default();
    assert!(
        reason.contains("startup timed out"),
        "the operator can read why: {reason:?}"
    );
    let kinds: Vec<String> = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"error".to_string()),
        "and sees it on the session: {kinds:?}"
    );

    // The harness the node started is removed, by the name the row carries —
    // a launch the node has given up on must not leave a process behind.
    let container = ended
        .container_name
        .expect("the container name is recorded before the harness starts");
    assert!(
        killed.lock().unwrap().contains(&container),
        "the stalled harness was never removed: {:?}",
        killed.lock().unwrap()
    );

    // And a handshake that finally arrives finds nothing to resurrect: the
    // row is terminal, which is the only state a startup handoff may claim
    // from.
    assert!(
        !store
            .update_session_if(
                &row.id,
                "starting",
                tracon::store::SessionPatch::state("running"),
            )
            .unwrap(),
        "a late startup handoff must not claim a row that already failed"
    );
    tracon::session::materialize::remove(&row.id);
}

/// Work that arrives for a session the operator already stopped.
///
/// Every writer outside the supervisor goes through the same fence, so a
/// check finishing, a permission arriving, or a state the caller still held
/// cannot put a terminal row back into active work — and the refusal is
/// written down rather than silently dropped.
#[tokio::test]
async fn a_late_completion_never_resurrects_a_stopped_session() {
    state::isolate();
    let h = Harness::new(10_000).await;
    let id = insert_running_session(&h.store, 10_000);
    h.store
        .update_session(&id, tracon::store::SessionPatch::state("waiting_on_check"))
        .unwrap();

    // The operator stops it while a check is still executing.
    h.manager.stop(&id).await.unwrap();
    let stopped = h.store.get_session(&id).unwrap().unwrap();
    assert_eq!(stopped.state, "closed");

    // The check finishes afterwards and reports itself back to running.
    h.manager.set_checking(&id, false);
    let after = h.store.get_session(&id).unwrap().unwrap();
    assert_eq!(
        after.state, "closed",
        "a check finishing after the stop must not reopen the session"
    );
    assert_eq!(after.end_reason.as_deref(), Some("killed_user"));
    let kinds: Vec<String> = h
        .store
        .events_after(&id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"late_refused".to_string()),
        "the refusal is recorded: {kinds:?}"
    );

    // The same fence in the store itself: no patch reaches a terminal row.
    assert!(
        !h.store
            .update_session_unless(
                &id,
                tracon::session::state::SessionState::TERMINAL,
                tracon::store::SessionPatch::state("running"),
            )
            .unwrap(),
        "the guarded write refuses a terminal row"
    );
    assert_eq!(
        h.store.get_session(&id).unwrap().unwrap().state,
        "closed",
        "and leaves it exactly as it was"
    );
}

/// A transcript is only interpretable against the thing that produced it, and
/// the row is where that has to live: what the node expected of the harness,
/// what the harness turned out to be, and the protocol revision the session
/// negotiated — on the row, in the start event, and out of the API.
#[tokio::test]
async fn a_started_session_records_what_the_harness_turned_out_to_be() {
    state::isolate();
    let Orientation {
        store,
        manager,
        cfg,
        adapter,
        tools,
        row,
        ..
    } = orientation("compat").await;
    for _ in 0..300 {
        if store
            .get_session(&row.id)
            .unwrap()
            .unwrap()
            .harness_protocol
            .is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let started = store.get_session(&row.id).unwrap().unwrap();
    assert_eq!(started.harness_id, "fake", "what the node ran");
    assert_eq!(
        started.harness_version, "1.0.0",
        "what the node expected of it"
    );
    assert_eq!(started.harness_agent.as_deref(), Some("fake"));
    assert_eq!(started.harness_found.as_deref(), Some("1.0.0"));
    assert_eq!(started.harness_protocol.as_deref(), Some("fake/1"));

    let start_event = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "session_started")
        .expect("a started session logs that it started");
    assert_eq!(start_event.payload["harness_agent"], "fake");
    assert_eq!(start_event.payload["harness_version"], "1.0.0");
    assert_eq!(start_event.payload["harness_expected"], "1.0.0");
    assert_eq!(start_event.payload["harness_protocol"], "fake/1");
    // No `[[repo]]` entry names a recipe for this repository, so the harness
    // runs on the stock base and there is nothing to explain.
    assert_eq!(start_event.payload["image_source"], "stock base");
    assert!(start_event.payload["image"].is_string());
    assert!(start_event.payload["image_note"].is_null());

    let app = tracon::http::router(tracon::http::api::AppState {
        manager: manager.clone(),
        cfg: cfg.clone(),
        adapter: adapter.clone(),
        node_id: "n1".into(),
        tools: tools.clone(),
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    let res = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/sessions/{}", row.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["session"]["harness_agent"], "fake");
    assert_eq!(body["session"]["harness_found"], "1.0.0");
    assert_eq!(body["session"]["harness_protocol"], "fake/1");

    tracon::session::materialize::remove(&row.id);
}

/// A harness whose handshake names a protocol this node was not written
/// against.
struct IncompatibleAdapter;

#[async_trait]
impl HarnessAdapter for IncompatibleAdapter {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn pinned_version(&self) -> &str {
        "1.0.0"
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        tracon::adapter::ProtocolSupport {
            name: "acp",
            min: 1,
            max: 1,
        }
    }
    async fn probe_models(
        &self,
        _r: &dyn Runner,
        _wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        Ok(Vec::new())
    }
    async fn launch(
        &self,
        _runner: &dyn Runner,
        _spec: tracon::adapter::LaunchSpec,
    ) -> Result<
        (
            Box<dyn HarnessHandle>,
            mpsc::Receiver<tracon::adapter::HarnessEvent>,
        ),
        AdapterError,
    > {
        Err(AdapterError::IncompatibleProtocol {
            agent: "oh-my-pi".into(),
            protocol: "acp",
            found: "2".into(),
            supported: "1".into(),
        })
    }
}

/// A harness speaking a protocol this node does not is not a session that went
/// wrong; it is an image that does not match the node. The row ends
/// `incompatible` rather than the generic `error`, names both sides in
/// `last_error`, and the reason reaches anyone watching as an event.
#[tokio::test]
async fn a_harness_speaking_an_unsupported_protocol_fails_the_session_with_the_reason() {
    state::isolate();
    let Orientation { store, row, .. } =
        orientation_with("incompatible", Some(Arc::new(IncompatibleAdapter)), 0).await;
    let mut ended = None;
    for _ in 0..300 {
        let s = store.get_session(&row.id).unwrap().unwrap();
        if s.state == "failed" {
            ended = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let ended = ended.expect("an incompatible harness must fail the session");
    assert_eq!(ended.end_reason.as_deref(), Some("incompatible"));
    assert_eq!(
        ended.last_error.as_deref(),
        Some("harness oh-my-pi reports acp protocol 2; this node supports 1"),
        "the row says which harness, which protocol, and what this node speaks"
    );
    // Nothing to record about a handshake that never landed.
    assert_eq!(ended.harness_protocol, None);
    let errors: Vec<String> = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "error")
        .map(|e| e.payload["error"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("reports acp protocol 2") && e.contains("supports 1")),
        "and a client watching sees it: {errors:?}"
    );

    tracon::session::materialize::remove(&row.id);
}

/// A harness that would load an entry at the workspace root as its own
/// configuration. `.git` stands in for `.claude` because it is the one entry
/// every seeded workspace has; the check is the same.
struct ConfiguredByTheRepoAdapter;

#[async_trait]
impl HarnessAdapter for ConfiguredByTheRepoAdapter {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn pinned_version(&self) -> &str {
        "1.0.0"
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        tracon::adapter::ProtocolSupport {
            name: "fake",
            min: 1,
            max: 1,
        }
    }
    fn refused_workspace_entries(&self) -> &'static [&'static str] {
        &[".git"]
    }
    async fn probe_models(
        &self,
        _r: &dyn Runner,
        _wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        Ok(Vec::new())
    }
    async fn launch(
        &self,
        _runner: &dyn Runner,
        _spec: tracon::adapter::LaunchSpec,
    ) -> Result<
        (
            Box<dyn HarnessHandle>,
            mpsc::Receiver<tracon::adapter::HarnessEvent>,
        ),
        AdapterError,
    > {
        panic!("a workspace the harness would be configured by must not be launched")
    }
}

/// A repository carrying the harness's own configuration is refused before the
/// harness starts, and the reason says what to do about it.
#[tokio::test]
async fn a_workspace_that_would_configure_the_harness_is_refused_before_launch() {
    state::isolate();
    let Orientation { store, row, .. } = orientation_with(
        "configured-by-repo",
        Some(Arc::new(ConfiguredByTheRepoAdapter)),
        0,
    )
    .await;
    let mut ended = None;
    for _ in 0..300 {
        let s = store.get_session(&row.id).unwrap().unwrap();
        if s.state == "failed" {
            ended = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let ended = ended.expect("the session must fail rather than launch");
    let reason = ended.last_error.unwrap_or_default();
    assert!(reason.contains("the workspace carries `.git`"), "{reason}");
    assert!(reason.contains("was not started"), "{reason}");
    assert!(reason.contains("Remove or rename"), "{reason}");

    tracon::session::materialize::remove(&row.id);
}

fn exhausted(reset_ms: Option<i64>) -> tracon::store::exhaustion::Exhausted {
    tracon::store::exhaustion::Exhausted {
        provider: "m".into(),
        model: "m/a".into(),
        status: 429,
        reason: "usage limit reached".into(),
        reset_ms,
    }
}

fn decision(
    policy: tracon::session::exhaustion::Policy,
    outcome: &'static str,
    next_wake_ms: Option<i64>,
) -> tracon::session::exhaustion::Decision {
    tracon::session::exhaustion::Decision {
        policy,
        outcome,
        fallback: (policy != tracon::session::exhaustion::Policy::Pause).then(|| "m/b".into()),
        next_wake_ms,
        note: None,
    }
}

/// An exhausted provider fences the session like a pause, says why and what
/// happens next, and records the safe boundary once nothing of a turn is in
/// flight. A second refused call changes nothing; the operator resuming takes
/// the exhaustion over, so the node will not wake it behind their back.
#[tokio::test]
async fn an_exhausted_provider_pauses_the_session_at_a_recorded_boundary() {
    use tracon::session::exhaustion::{Choice, Policy, OPERATOR, WAITING};
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    rig.store
        .exhaustion_choose(&rig.session_id, &Choice::default())
        .unwrap();
    let reset = 1_791_374_400_000;
    for _ in 0..2 {
        rig.commands
            .send(Command::Exhausted {
                seen: exhausted(Some(reset)),
                decision: decision(Policy::Pause, WAITING, Some(reset)),
            })
            .await
            .unwrap();
    }
    assert!(rig.await_state("paused").await);
    assert!(rig.await_events("exhaustion_boundary", 1).await);
    let events = rig.store.events_after(&rig.session_id, 0, 200).unwrap();
    let decided: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "provider_exhausted")
        .collect();
    assert_eq!(decided.len(), 1, "the second refusal changes nothing");
    let p = &decided[0].payload;
    assert_eq!(p["policy"], "pause");
    assert_eq!(p["outcome"], "waiting");
    assert_eq!(p["model"], "m/a");
    assert_eq!(p["reason"], "usage limit reached");
    assert_eq!(p["next_wake_ms"], reset);
    let paused = events.iter().find(|e| e.kind == "session_paused").unwrap();
    assert_eq!(paused.payload["source"], "exhausted");
    let session = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    let why = session.last_error.unwrap_or_default();
    assert!(
        why.contains("m is exhausted (usage limit reached)"),
        "{why}"
    );
    assert!(why.contains("resets at 2026-10-07 12:00 UTC"), "{why}");
    let row = rig.store.exhaustion(&rig.session_id).unwrap().unwrap();
    assert_eq!(row.outcome.as_deref(), Some(WAITING));
    assert!(row.boundary_seq.is_some());

    // The operator resumes it first: theirs now.
    let (ack, done) = oneshot::channel();
    rig.commands
        .send(Command::Resume {
            source: tracon::session::supervisor::PauseSource::Operator,
            reason: "go on".into(),
            ack,
        })
        .await
        .unwrap();
    assert_eq!(done.await.unwrap(), Ok(()));
    let row = rig.store.exhaustion(&rig.session_id).unwrap().unwrap();
    assert_eq!(row.outcome.as_deref(), Some(OPERATOR));
    assert!(rig.store.exhaustion_due(i64::MAX).unwrap().is_empty());
}

/// The boundary is the fenced turn settling, not the refusal: while the turn
/// is still winding down there is no boundary to resume or continue from.
#[tokio::test]
async fn the_boundary_waits_for_the_fenced_turn_to_settle() {
    use tracon::session::exhaustion::{Choice, Policy, WAITING};
    state::isolate();
    let rig =
        Rig::start_with_handle(100_000, Duration::from_secs(60), Arc::new(BlockingHandle)).await;
    rig.store
        .exhaustion_choose(&rig.session_id, &Choice::default())
        .unwrap();
    rig.open_turn().await;
    rig.commands
        .send(Command::Exhausted {
            seen: exhausted(Some(5)),
            decision: decision(Policy::Pause, WAITING, Some(5)),
        })
        .await
        .unwrap();
    assert!(rig.await_state("paused").await);
    let row = rig.store.exhaustion(&rig.session_id).unwrap().unwrap();
    assert_eq!(row.boundary_seq, None);
    assert!(rig.store.exhaustion_due(i64::MAX).unwrap().is_empty());

    rig.close_turn(10).await;
    assert!(rig.await_events("exhaustion_boundary", 1).await);
    let row = rig.store.exhaustion(&rig.session_id).unwrap().unwrap();
    let turn_end = rig
        .store
        .events_after(&rig.session_id, 0, 200)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "turn_end")
        .map(|e| e.seq)
        .max()
        .unwrap();
    assert!(row.boundary_seq.unwrap() >= turn_end, "{row:?}");
    assert_eq!(rig.store.exhaustion_due(i64::MAX).unwrap().len(), 1);
}

/// Bound for a fallback, the session ends at its boundary as
/// `provider_exhausted`, for a continuation to pick up.
#[tokio::test]
async fn a_session_bound_for_its_fallback_ends_at_its_boundary() {
    use tracon::session::exhaustion::{Choice, Policy, FALLING_BACK};
    state::isolate();
    let rig = Rig::start(10_000, Duration::from_secs(60)).await;
    rig.store
        .exhaustion_choose(
            &rig.session_id,
            &Choice {
                policy: Policy::Fallback,
                fallback: Some("m/b".into()),
            },
        )
        .unwrap();
    rig.commands
        .send(Command::Exhausted {
            seen: exhausted(None),
            decision: decision(Policy::Fallback, FALLING_BACK, None),
        })
        .await
        .unwrap();
    assert!(rig.await_state("closed").await);
    let s = rig.store.get_session(&rig.session_id).unwrap().unwrap();
    assert_eq!(s.end_reason.as_deref(), Some("provider_exhausted"));
    let row = rig.store.exhaustion(&rig.session_id).unwrap().unwrap();
    assert_eq!(row.outcome.as_deref(), Some(FALLING_BACK));
    assert!(row.boundary_seq.is_some());
}

/// A live session, exhausted, through the manager: the node decides under
/// the session's policy, wakes it once the provider's reset has passed (and
/// only once what would refuse it has been checked again), carries it on to
/// its fallback, and holds one whose fallback is spent for the operator.
#[tokio::test]
async fn the_node_wakes_an_exhausted_session_or_carries_it_on() {
    use tracon::session::exhaustion::{Choice, Policy};
    let Orientation {
        store,
        manager,
        adapter,
        row,
        ..
    } = orientation_setup("exhausted-wake", None, 0, &[], Phase::Plan).await;
    manager.set_default_adapter(adapter.clone());
    let wait = |id: String, want: &'static str| {
        let store = store.clone();
        async move {
            for _ in 0..300 {
                if store.get_session(&id).unwrap().unwrap().state == want {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }
    };
    let settled = |id: String| {
        let store = store.clone();
        async move {
            for _ in 0..300 {
                let s = store.get_session(&id).unwrap().unwrap();
                if s.state == "running" && s.turn_active == 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("{id} never went idle");
        }
    };
    settled(row.id.clone()).await;

    // Paused, then woken once the reset has passed. Nothing is due before.
    let past = now_ms() - 1;
    manager
        .provider_exhausted(&row.id, exhausted(Some(past)))
        .await;
    assert!(wait(row.id.clone(), "paused").await);
    for _ in 0..300 {
        if store
            .exhaustion(&row.id)
            .unwrap()
            .unwrap()
            .boundary_seq
            .is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    manager.wake_exhausted().await;
    assert!(wait(row.id.clone(), "running").await);
    let ex = store.exhaustion(&row.id).unwrap().unwrap();
    assert_eq!(ex.outcome.as_deref(), Some("resumed"));
    let kinds: Vec<_> = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.payload))
        .collect();
    assert!(kinds
        .iter()
        .any(|(k, p)| k == "session_resumed" && p["source"] == "wake"));
    assert!(kinds
        .iter()
        .any(|(k, p)| k == "exhaustion_wake" && p["outcome"] == "resumed"));
    settled(row.id.clone()).await;

    // A wake that would be refused holds it for the operator instead.
    manager
        .provider_exhausted(&row.id, exhausted(Some(past)))
        .await;
    assert!(wait(row.id.clone(), "paused").await);
    store
        .update_session(
            &row.id,
            tracon::store::SessionPatch {
                tokens_used: Some(row.budget_tokens),
                ..Default::default()
            },
        )
        .unwrap();
    for _ in 0..300 {
        if store
            .exhaustion(&row.id)
            .unwrap()
            .unwrap()
            .boundary_seq
            .is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    manager.wake_exhausted().await;
    let ex = store.exhaustion(&row.id).unwrap().unwrap();
    assert_eq!(ex.outcome.as_deref(), Some("held"), "{ex:?}");
    assert!(ex.note.unwrap().contains("spent its budget"));
    assert_eq!(store.get_session(&row.id).unwrap().unwrap().state, "paused");
    store
        .update_session(
            &row.id,
            tracon::store::SessionPatch {
                tokens_used: Some(0),
                ..Default::default()
            },
        )
        .unwrap();

    // Bound for a fallback: carried on to it as a continuation.
    manager.resume(&row.id, "operator".into()).await.unwrap();
    settled(row.id.clone()).await;
    store
        .exhaustion_choose(
            &row.id,
            &Choice {
                policy: Policy::Fallback,
                fallback: Some("m/b".into()),
            },
        )
        .unwrap();
    manager.provider_exhausted(&row.id, exhausted(None)).await;
    assert!(wait(row.id.clone(), "closed").await);
    manager.wake_exhausted().await;
    let ex = store.exhaustion(&row.id).unwrap().unwrap();
    assert_eq!(ex.outcome.as_deref(), Some("continued"), "{ex:?}");
    let next = ex.continued_by.unwrap();
    let next_row = store.get_session(&next).unwrap().unwrap();
    assert_eq!(next_row.model, "m/b");
    assert_eq!(next_row.continued_from.as_deref(), Some(row.id.as_str()));
    let handoff = first_prompt(&store, &next).await;
    assert!(handoff.contains("provider was exhausted"), "{handoff}");
    assert!(handoff.contains("m/b"), "{handoff}");
    // The continuation keeps the policy, and has no further fallback: the
    // next exhaustion holds it for the operator rather than waking it.
    assert_eq!(
        store.exhaustion(&next).unwrap().unwrap().choice().policy,
        Policy::Fallback
    );
    settled(next.clone()).await;
    manager
        .provider_exhausted(&next, exhausted(Some(past)))
        .await;
    assert!(wait(next.clone(), "paused").await);
    let ex = store.exhaustion(&next).unwrap().unwrap();
    assert_eq!(ex.outcome.as_deref(), Some("held"));
    assert!(ex.note.unwrap().contains("already on m/b"));
    assert_eq!(ex.next_wake_ms, None);
    tracon::session::materialize::remove(&row.id);
    tracon::session::materialize::remove(&next);
}

/// A session held at its budget, over the API: resuming it as it is and
/// raising the budget to what it has already spent are both refused; raising
/// it past that records the change and the same session carries on.
/// A session whose provider refuses a sign-in that can no longer be renewed
/// waits for a new one rather than ending its turn as answered, and carries
/// on by itself once a new copy is here (here, a handoff from the node that
/// signed in again). A refusal of a sign-in that may still renew waits only
/// once that renewal fails.
#[tokio::test]
async fn a_session_refused_by_an_expired_sign_in_waits_for_a_new_one() {
    let Orientation {
        store,
        manager,
        adapter,
        row,
        cfg,
        tools,
        ..
    } = orientation_setup("sign-in-wait", None, 0, &[], Phase::Plan).await;
    manager.set_default_adapter(adapter.clone());
    let providers = tracon::providers::Providers::new(
        cfg.clone(),
        tools.broker.clone(),
        proto::envelope::DataKey::from_bytes([3u8; 32]),
        "n1".into(),
        Bus::new(),
    );
    manager.set_providers(providers.clone());
    let put = |version: u64, expires_ms: i64| {
        tools.broker.write().unwrap().put(
            "anthropic",
            tracon::broker::Credential {
                kind: tracon::broker::KIND_OAUTH.into(),
                provider: Some("anthropic".into()),
                channels: vec!["personal".into()],
                nodes: vec!["n0".into(), "n1".into()],
                grant_id: Some("g1".into()),
                grant_version: version,
                grant_origin: Some("n0".into()),
                expires_ms: Some(expires_ms),
                env: [("ACCESS_TOKEN".to_string(), format!("t{version}"))].into(),
                ..Default::default()
            },
        );
    };
    let wait = |want: &'static str| {
        let (store, id) = (store.clone(), row.id.clone());
        async move {
            for _ in 0..300 {
                let s = store.get_session(&id).unwrap().unwrap();
                if s.state == want && s.turn_active == 0 {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }
    };
    assert!(wait("running").await);

    // Renewable as far as this node knows: nothing changes yet.
    put(1, now_ms() + 3_600_000);
    manager.provider_auth_refused(&row.id, "anthropic").await;
    manager.wake_signed_in().await;
    assert_eq!(
        store.get_session(&row.id).unwrap().unwrap().state,
        "running"
    );
    assert!(manager.sign_in_wait(&row.id).is_none());

    // That copy then runs out with nothing renewing it: the session waits.
    put(1, now_ms() - 1);
    manager.wake_signed_in().await;
    assert!(wait("paused").await);
    let paused = store.get_session(&row.id).unwrap().unwrap();
    assert_eq!(
        paused.last_error.as_deref(),
        Some("waiting for a sign-in to Anthropic")
    );
    let waiting = manager.sign_in_wait(&row.id).unwrap();
    assert_eq!(waiting["provider"], "anthropic");
    assert_eq!(waiting["credential"], "anthropic");
    assert!(waiting["deadline_ms"].as_i64().unwrap() > now_ms());

    // A second refusal, or a sweep with nothing new, leaves it waiting.
    manager.provider_auth_refused(&row.id, "anthropic").await;
    manager.wake_signed_in().await;
    assert_eq!(store.get_session(&row.id).unwrap().unwrap().state, "paused");

    // The new sign-in arrives by handoff: it carries on by itself.
    put(2, now_ms() + 3_600_000);
    providers.handoff_received(&["anthropic".to_string()]);
    for _ in 0..300 {
        manager.wake_signed_in().await;
        if manager.sign_in_wait(&row.id).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(manager.sign_in_wait(&row.id).is_none());
    assert!(wait("running").await);
    let events: Vec<_> = store
        .events_after(&row.id, 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.payload))
        .collect();
    assert!(events
        .iter()
        .any(|(k, p)| k == "session_paused" && p["source"] == "sign_in"));
    assert!(events
        .iter()
        .any(|(k, p)| k == "sign_in_wait" && p["outcome"] == "waiting"));
    assert!(events
        .iter()
        .any(|(k, p)| k == "sign_in_wait" && p["outcome"] == "resumed"));
    assert!(events
        .iter()
        .any(|(k, p)| k == "session_resumed" && p["source"] == "wake"));
    // It is told to carry on from the call that failed.
    let mut told = false;
    for _ in 0..300 {
        told = store
            .events_after(&row.id, 0, 500)
            .unwrap()
            .into_iter()
            .any(|e| {
                e.kind == "user_prompt"
                    && e.payload["origin"] == "node"
                    && e.payload["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("A new sign-in to Anthropic"))
            });
        if told {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(told, "{events:?}");
}

#[tokio::test]
async fn raising_the_budget_lets_a_session_held_at_it_carry_on() {
    let Orientation {
        store,
        manager,
        adapter,
        cfg,
        tools,
        row,
        ..
    } = orientation_setup("budget-raise", None, 0, &[], Phase::Plan).await;
    let id = row.id.clone();
    let session = || store.get_session(&id).unwrap().unwrap();
    let settled = || async {
        for _ in 0..300 {
            let s = session();
            if s.state != "starting" && s.turn_active == 0 {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{id} never went idle: {:?}", session());
    };
    assert_eq!(settled().await.state, "running");
    let operator = tracon::http::router(AppState {
        manager: manager.clone(),
        cfg,
        adapter: adapter.clone(),
        node_id: "n1".into(),
        tools,
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    let call = |method: &'static str, path: &'static str, body: Value| {
        let operator = operator.clone();
        let uri = format!("/api/sessions/{id}/{path}");
        async move { support::http::call(&operator, method, &uri, Some(body)).await }
    };

    // Raising a running session's budget only raises it.
    let (status, body) = call("POST", "budget", json!({ "budget_tokens": 1200 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(session().budget_tokens, 1200);
    assert_eq!(session().state, "running");

    // One turn spends past it, and the session is held.
    *adapter.tokens.lock().await = 2_000;
    let (status, body) = call("POST", "prompt", json!({ "text": "spend it" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let held = settled().await;
    assert_eq!(held.state, "paused", "{held:?}");
    assert!(held.tokens_used >= 1200, "{held:?}");
    assert_eq!(
        store
            .last_event_payload(&id, "session_paused")
            .unwrap()
            .unwrap()["source"],
        "budget"
    );

    let (status, body) = call("POST", "resume", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let refused = body["error"]["message"].as_str().unwrap();
    assert!(refused.contains("raise the budget first"), "{refused}");
    let (status, body) = call("POST", "prompt", json!({ "text": "go on" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("token budget"),
        "{body}"
    );

    // Not more than it has spent.
    let used = held.tokens_used;
    let (status, body) = call("POST", "budget", json!({ "budget_tokens": used })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already spent"),
        "{body}"
    );
    let (status, body) = call("POST", "budget", json!({ "budget_tokens": -1 })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(session().budget_tokens, 1200);
    assert_eq!(session().state, "paused");

    *adapter.tokens.lock().await = 100;
    let raised = used + 5_000;
    let (status, body) = call("POST", "budget", json!({ "budget_tokens": raised })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = session();
    assert_eq!(s.state, "running");
    assert_eq!(s.budget_tokens, raised);
    let changed = store
        .last_event_payload(&id, "budget_changed")
        .unwrap()
        .unwrap();
    assert_eq!(
        changed,
        json!({ "from": 1200, "to": raised, "tokens_used": used })
    );
    let resumed = store
        .last_event_payload(&id, "session_resumed")
        .unwrap()
        .unwrap();
    assert_eq!(resumed["source"], "operator");
    assert_eq!(resumed["reason"], "operator raised the budget");

    let (status, body) = call("POST", "prompt", json!({ "text": "carry on" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let after = settled().await;
    assert_eq!(after.state, "running", "{after:?}");
    assert_eq!(after.tokens_used, used + 100);
}

/// A run names its own policy over the channel's; a fallback policy without
/// a fallback is refused before anything starts.
#[tokio::test]
async fn a_fallback_policy_without_a_fallback_is_refused_at_create() {
    state::isolate();
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "forge.invalid/o/r",
                "on_exhaustion": { "policy": "fallback_then_wait" },
            })),
        )
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    assert!(
        body.to_string().contains("needs a fallback model"),
        "{body}"
    );
    h.store
        .channel_put(
            "personal",
            b"k",
            r#"{"exhaustion":{"policy":"fallback","fallback":"m/b"}}"#,
        )
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "forge.invalid/o/r",
                "on_exhaustion": { "policy": "pause" },
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().unwrap();
    assert_eq!(
        h.store.exhaustion(id).unwrap().unwrap().policy,
        "pause",
        "the run's choice wins over the channel's"
    );
}

/// A harness whose turns end only when the test lets them, and which writes
/// down every prompt it was sent, so a test can hold a turn open and still see
/// what reached the agent afterwards.
struct GatedAdapter {
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    release: Arc<tokio::sync::Semaphore>,
    tx: Arc<Mutex<Option<mpsc::Sender<HarnessEvent>>>>,
}

struct GatedHandle {
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    release: Arc<tokio::sync::Semaphore>,
}

#[async_trait]
impl HarnessHandle for GatedHandle {
    fn harness_session_id(&self) -> &str {
        "gated"
    }
    fn compat(&self) -> tracon::adapter::HarnessCompat {
        tracon::adapter::HarnessCompat {
            agent: "fake".into(),
            version: "1.0.0".into(),
            protocol: "fake/1".into(),
        }
    }
    async fn prompt(&self, text: String) -> Result<TurnResult, AdapterError> {
        self.prompts.lock().unwrap().push(text);
        self.release.acquire().await.unwrap().forget();
        Ok(TurnResult {
            stop_reason: "end_turn".into(),
            usage: tracon::adapter::types::Usage {
                input_tokens: 5,
                output_tokens: 5,
                total_tokens: 10,
                cached_read_tokens: 0,
                cache_write_tokens: 0,
            },
            unreported: false,
        })
    }
    async fn cancel(&self) -> Result<(), AdapterError> {
        Ok(())
    }
    async fn close(&self) -> Result<(), AdapterError> {
        Ok(())
    }
}

#[async_trait]
impl HarnessAdapter for GatedAdapter {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn pinned_version(&self) -> &str {
        "1.0.0"
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        tracon::adapter::ProtocolSupport {
            name: "fake",
            min: 1,
            max: 1,
        }
    }
    async fn probe_models(
        &self,
        _r: &dyn Runner,
        _wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        Ok(Vec::new())
    }
    async fn launch(
        &self,
        _runner: &dyn Runner,
        _spec: tracon::adapter::LaunchSpec,
    ) -> Result<(Box<dyn HarnessHandle>, mpsc::Receiver<HarnessEvent>), AdapterError> {
        let (tx, rx) = mpsc::channel(64);
        *self.tx.lock().await = Some(tx);
        Ok((
            Box::new(GatedHandle {
                prompts: self.prompts.clone(),
                release: self.release.clone(),
            }),
            rx,
        ))
    }
}

/// #459: the operator could not say anything to a session while its turn ran
/// (a session polling `review_status` stays in one turn until the verdict),
/// because a prompt mid-turn was refused with 409. It is held instead and
/// reaches the agent once: in the next node tool result the session gets, or,
/// if no tool call comes first, as the prompt after the turn ends.
#[tokio::test]
async fn a_prompt_sent_mid_turn_is_queued_and_reaches_the_agent_once() {
    state::isolate();
    let gated = Arc::new(GatedAdapter {
        prompts: Default::default(),
        release: Arc::new(tokio::sync::Semaphore::new(0)),
        tx: Default::default(),
    });
    let o = orientation_with("queued-prompt", Some(gated.clone()), 0).await;
    let id = o.row.id.clone();
    let session = || o.store.get_session(&id).unwrap().unwrap();
    let prompts = || gated.prompts.lock().unwrap().clone();
    // The kickoff turn is running and stays running.
    for _ in 0..1200 {
        if session().turn_active == 1 && prompts().len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(session().turn_active, 1, "{:?}", session());

    let state = AppState {
        manager: o.manager.clone(),
        cfg: o.cfg.clone(),
        adapter: o.adapter.clone(),
        node_id: "n1".into(),
        tools: o.tools.clone(),
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    let harness = tracon::http::harness_router(state.clone());
    let operator = tracon::http::router(state);
    let token = o
        .manager
        .register_tool_token_for_test(&id, "personal")
        .await;
    let send = |text: &'static str| {
        let operator = operator.clone();
        let uri = format!("/api/sessions/{id}/prompt");
        async move {
            let (status, body) =
                support::http::call(&operator, "POST", &uri, Some(json!({ "text": text }))).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            assert_eq!(body["queued"], true, "{body}");
            body["message_id"].as_str().unwrap().to_string()
        }
    };

    // Queued, not refused, and said so in the log.
    let first = send("use the staging database, not prod").await;
    let queued = o.store.last_event_payload(&id, "prompt_queued").unwrap();
    assert_eq!(queued.as_ref().unwrap()["message_id"], first.as_str());

    // The session's next node tool call carries it, after the tool's own
    // result.
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "recall", "arguments": {"query": "tests"}}});
    let (status, answer) = mcp_call(&harness, &id, &token, call.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let content = answer["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{answer}");
    let note = content[1]["text"].as_str().unwrap();
    assert!(note.contains("The operator sent you a message"), "{note}");
    assert!(note.contains("not part of the recall result"), "{note}");
    assert!(
        note.contains("use the staging database, not prod"),
        "{note}"
    );
    let delivered = o
        .store
        .last_event_payload(&id, "prompt_delivered")
        .unwrap()
        .unwrap();
    assert_eq!(delivered["message_ids"], json!([first]));
    assert_eq!(delivered["tool"], "recall");
    // Once: the next call carries nothing.
    let (_, again) = mcp_call(&harness, &id, &token, call).await;
    assert_eq!(
        again["result"]["content"].as_array().unwrap().len(),
        1,
        "{again}"
    );

    // A message no tool call picked up is the prompt after the turn ends.
    let second = send("then rerun the migration").await;
    let third = send("and say what changed").await;
    gated.release.add_permits(1);
    for _ in 0..1200 {
        if prompts().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        prompts().len(),
        2,
        "never sent the queued messages: {:?}",
        session()
    );
    assert_eq!(
        prompts()[1],
        "then rerun the migration\n\nand say what changed",
        "in the order they were sent, and the one already delivered not again"
    );
    let prompt = o
        .store
        .events_after(&id, 0, 1000)
        .unwrap()
        .into_iter()
        .rfind(|e| e.kind == "user_prompt")
        .unwrap();
    assert_eq!(prompt.payload["queued"], json!([second, third]));
    assert_eq!(o.store.queued_prompt_count(&id).unwrap(), 0);
    assert_eq!(
        session().turn_active,
        1,
        "the queued prompt is a turn of its own"
    );
}

// ---- where a session's workspace starts ---------------------------------

fn sh(dir: &std::path::Path, script: &str) -> String {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A bare upstream, a managed clone of it under this binary's state, and the
/// upstream moved on one commit since: the tip a fresh start must reach.
fn managed_clone_behind(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, String) {
    let dir = state::scratch(&format!("start-{tag}"));
    sh(
        &dir,
        "git init -q --bare -b main upstream.git && git clone -q upstream.git work \
         && cd work && echo one > a.txt && git add a.txt \
         && git -c user.name=t -c user.email=t@t commit -qm one && git push -q origin main",
    );
    let clone = tracon::forge::managed_root(&Config::state_dir())
        .join("github.com")
        .join(tag)
        .join("proj");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    sh(
        clone.parent().unwrap(),
        &format!("git clone -q {} proj", dir.join("upstream.git").display()),
    );
    let tip = sh(
        &dir.join("work"),
        "echo two > a.txt && git -c user.name=t -c user.email=t@t commit -qam two \
         && git push -q origin main && git rev-parse HEAD",
    );
    (dir, clone, tip)
}

/// The first event of `kind` a session recorded.
async fn first_event(store: &Store, session_id: &str, kind: &str) -> Value {
    for _ in 0..500 {
        if let Some(e) = store
            .events_after(session_id, 0, 500)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == kind)
        {
            return e.payload;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let s = store.get_session(session_id).unwrap().unwrap();
    panic!(
        "no {kind} event; state={} error={:?}",
        s.state, s.last_error
    )
}

async fn start_on(h: &Harness, repo: &std::path::Path) -> String {
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": repo.to_string_lossy(),
                "initial_prompt": "look",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

/// A session on a managed clone starts from the forge's default branch as
/// just fetched, and its `worktree` event says so: the base it started from,
/// the ref and commit the clone was brought to, and that the start is fresh.
#[tokio::test]
async fn a_session_on_a_managed_clone_records_the_fetched_tip_it_started_from() {
    state::isolate();
    let (_dir, clone, tip) = managed_clone_behind("fresh");
    let h = Harness::new(0).await;
    let id = start_on(&h, &clone).await;

    let worktree = first_event(&h.store, &id, "worktree").await;
    assert_eq!(worktree["base"], tip.as_str(), "{worktree}");
    assert_eq!(
        worktree["synced"]["source_ref"], "origin/main",
        "{worktree}"
    );
    assert_eq!(
        worktree["synced"]["source_commit"],
        tip.as_str(),
        "{worktree}"
    );
    assert!(worktree["synced"]["stale"].is_null(), "{worktree}");
    let orientation = first_event(&h.store, &id, "orientation").await;
    assert!(
        !orientation["text"]
            .as_str()
            .unwrap()
            .contains("base may be stale"),
        "{orientation}"
    );
}

/// A managed clone whose forge cannot be reached still starts, from the
/// default branch it fetched last, and both the operator's log and the
/// session's orientation say the base is stale.
#[tokio::test]
async fn a_session_on_a_clone_that_could_not_be_fetched_is_told_its_base_is_stale() {
    state::isolate();
    let (_dir, clone, _tip) = managed_clone_behind("stale");
    let cloned = sh(&clone, "git rev-parse HEAD");
    sh(
        &clone,
        "git remote set-url origin /nonexistent/upstream.git",
    );
    let h = Harness::new(0).await;
    let id = start_on(&h, &clone).await;

    let worktree = first_event(&h.store, &id, "worktree").await;
    assert_eq!(worktree["base"], cloned.as_str(), "{worktree}");
    assert_eq!(
        worktree["synced"]["source_commit"],
        cloned.as_str(),
        "{worktree}"
    );
    let stale = worktree["synced"]["stale"].as_str().unwrap_or_default();
    assert!(stale.starts_with("stale: last fetched at"), "{worktree}");
    let orientation = first_event(&h.store, &id, "orientation").await;
    let text = orientation["text"].as_str().unwrap();
    assert!(
        text.contains("Your base may be stale (stale: last fetched at"),
        "{text}"
    );
}

/// An operator's own checkout is not a session source: the create is
/// refused, in words that say what to name instead, before anything is
/// written or anything runs in it.
#[tokio::test]
async fn a_session_on_a_host_checkout_is_refused_and_the_checkout_left_alone() {
    state::isolate();
    let dir = state::scratch("start-host");
    sh(
        &dir,
        "git init -q -b main host && cd host && echo one > a.txt && git add a.txt \
         && git -c user.name=t -c user.email=t@t commit -qm one && echo mine > a.txt",
    );
    let host = dir.join("host");
    let root = tracon::forge::managed_root(&Config::state_dir());
    std::fs::create_dir_all(&root).unwrap();
    // `<state>/repos/../scratch/start-host/host`: spelled under managed
    // storage, leading out of it.
    let climbing = root
        .join("..")
        .join("scratch")
        .join("start-host")
        .join("host");
    let h = Harness::new(0).await;
    for repo in [host.clone(), climbing, dir.clone()] {
        let (status, body) = h
            .call(
                "POST",
                "/api/sessions",
                Some(json!({
                    "channel": "personal",
                    "repo_path": repo.to_string_lossy(),
                    "initial_prompt": "look",
                })),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            body["error"]["message"],
            "host checkouts are not a session source; name the forge repository \
             (github.com/owner/name), upload files, or run your own harness and use \
             submit_review",
            "{}",
            repo.display()
        );
    }
    assert!(h.store.list_sessions(None).unwrap().is_empty());
    assert_eq!(sh(&host, "cat a.txt"), "mine");
}

/// A session names its repository by its forge identity. The row keeps the
/// managed clone's absolute path, which images, caches and `[[repo]]`
/// entries are keyed by, and the start is the clone brought to its forge's
/// default branch.
#[tokio::test]
async fn a_session_named_by_its_forge_identity_starts_in_the_managed_clone() {
    state::isolate();
    let (_dir, clone, tip) = managed_clone_behind("identity");
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "github.com/identity/proj",
                "initial_prompt": "look",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["repo_path"], clone.to_string_lossy().as_ref());
    let id = body["id"].as_str().unwrap();

    let worktree = first_event(&h.store, id, "worktree").await;
    assert_eq!(worktree["base"], tip.as_str(), "{worktree}");
    assert_eq!(worktree["synced"]["source_ref"], "origin/main");
    let events = h.store.events_after(id, 0, 500).unwrap();
    assert!(
        !events.iter().any(|e| e.kind == "cloning"),
        "a clone already on the node is not cloned again"
    );
}

/// A session that names a branch its forge has (an open change's) starts
/// from that branch's tip, and works on it.
#[tokio::test]
async fn a_session_naming_a_forge_branch_starts_from_its_tip() {
    state::isolate();
    let (dir, clone, _tip) = managed_clone_behind("branch");
    let pr = sh(
        &dir.join("work"),
        "git checkout -q -b fix/thing && echo fix > a.txt \
         && git -c user.name=t -c user.email=t@t commit -qam fix \
         && git push -q origin fix/thing && git rev-parse HEAD",
    );
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "github.com/branch/proj",
                "branch": "fix/thing",
                "initial_prompt": "look",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["branch"], "fix/thing");
    let id = body["id"].as_str().unwrap();

    let worktree = first_event(&h.store, id, "worktree").await;
    assert_eq!(worktree["base"], pr.as_str(), "{worktree}");
    assert_eq!(worktree["synced"]["source_ref"], "origin/fix/thing");
    assert_eq!(worktree["synced"]["source_commit"], pr.as_str());
    assert_eq!(
        sh(&clone, "git rev-parse main"),
        sh(&dir.join("upstream.git"), "git rev-parse main"),
        "the default branch is still brought up to date"
    );
    // The clone itself stays on its default branch, so whatever reads its
    // tree as the repository reads the default, and no local branch is made
    // for the one the session continues.
    assert_eq!(sh(&clone, "git branch --show-current"), "main");
    assert_eq!(
        sh(&clone, "git rev-parse HEAD"),
        sh(&clone, "git rev-parse main")
    );
    assert_eq!(
        sh(
            &clone,
            "git for-each-ref '--format=%(refname:short)' refs/heads"
        ),
        "main"
    );
}

/// A session starts from its forge's default branch or a branch it names,
/// never from a commit of the caller's choosing.
#[tokio::test]
async fn a_session_naming_a_base_commit_is_refused() {
    state::isolate();
    let (_dir, _clone, tip) = managed_clone_behind("base-sha");
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "github.com/base-sha/proj",
                "base_sha": tip,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not from a commit"),
        "{body}"
    );
    assert!(h.store.list_sessions(None).unwrap().is_empty());
}

/// A repository the node has not cloned is cloned on demand, at the start
/// rather than in the create, and the session's log says so before it waits.
/// Cloning takes the channel's forge credential, or none when the channel
/// has none, as a sync of the clone does: a clone that fails fails the
/// session, saying why, and leaves nothing half-cloned behind.
#[tokio::test]
async fn a_repository_not_cloned_yet_is_cloned_at_the_start_and_a_failed_clone_leaves_nothing() {
    state::isolate();
    let h = Harness::new(0).await;
    let (status, body) = h
        .call(
            "POST",
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "repo_path": "gitlab.invalid/not-cloned/proj",
                "initial_prompt": "look",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let clone =
        tracon::forge::managed_root(&Config::state_dir()).join("gitlab.invalid/not-cloned/proj");
    assert_eq!(body["repo_path"], clone.to_string_lossy().as_ref());
    let id = body["id"].as_str().unwrap();

    let cloning = first_event(&h.store, id, "cloning").await;
    assert_eq!(cloning["repo"], "gitlab.invalid/not-cloned/proj");
    for _ in 0..500 {
        let s = h.store.get_session(id).unwrap().unwrap();
        if s.state == "failed" {
            let error = s.last_error.unwrap_or_default();
            assert!(
                error.starts_with("gitlab.invalid/not-cloned/proj could not be cloned: git clone"),
                "{error}"
            );
            assert!(!clone.exists());
            let left: Vec<_> = std::fs::read_dir(clone.parent().unwrap())
                .unwrap()
                .flatten()
                .collect();
            assert!(left.is_empty(), "left behind: {left:?}");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the session did not fail");
}

/// The fake harness, but closing it takes a while: a session being
/// suspended sits in its suspend that long, after its row already says so.
struct SlowClose(FakeAdapter);

struct SlowCloseHandle(Box<dyn HarnessHandle>);

#[async_trait]
impl HarnessHandle for SlowCloseHandle {
    fn harness_session_id(&self) -> &str {
        self.0.harness_session_id()
    }
    fn compat(&self) -> tracon::adapter::HarnessCompat {
        self.0.compat()
    }
    async fn prompt(&self, text: String) -> Result<TurnResult, AdapterError> {
        self.0.prompt(text).await
    }
    async fn cancel(&self) -> Result<(), AdapterError> {
        self.0.cancel().await
    }
    async fn close(&self) -> Result<(), AdapterError> {
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.0.close().await
    }
}

#[async_trait]
impl HarnessAdapter for SlowClose {
    fn id(&self) -> &'static str {
        self.0.id()
    }
    fn pinned_version(&self) -> &str {
        self.0.pinned_version()
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        self.0.protocol()
    }
    async fn probe_models(
        &self,
        r: &dyn Runner,
        wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        self.0.probe_models(r, wiring).await
    }
    async fn launch(
        &self,
        r: &dyn Runner,
        spec: tracon::adapter::LaunchSpec,
    ) -> Result<(Box<dyn HarnessHandle>, mpsc::Receiver<HarnessEvent>), AdapterError> {
        let (handle, events) = self.0.launch(r, spec).await?;
        Ok((Box::new(SlowCloseHandle(handle)), events))
    }
}

/// A task closed while its idle session is being suspended ends the session:
/// the close reaches a supervisor that is putting the session away and reads
/// no further commands, and the session must not stay suspended on a closed
/// task.
#[tokio::test]
async fn closing_the_task_while_its_session_suspends_ends_the_session() {
    state::isolate();
    let slow = Arc::new(SlowClose(FakeAdapter {
        tx: Default::default(),
        tokens: Arc::new(Mutex::new(10)),
    }));
    // Held here: the harness's event stream lives as long as the adapter.
    let o = orientation_with("suspend-close", Some(slow.clone()), 0).await;
    let id = o.row.id.clone();
    let session = || o.store.get_session(&id).unwrap().unwrap();
    first_prompt(&o.store, &id).await;
    for _ in 0..500 {
        if session().state == "running" && session().turn_active == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    o.store
        .insert_review(&published_review("rv-sc", &id))
        .unwrap();

    // Asked again until it takes: a turn still settling keeps it awake.
    for _ in 0..1000 {
        if session().state == "suspended" {
            break;
        }
        o.manager.suspend_idle_published(Duration::ZERO).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(session().state, "suspended", "{:?}", session());

    tracon::lifecycle::close_task(&o.manager, &o.item.id)
        .await
        .unwrap();
    for _ in 0..500 {
        if session().state == "closed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = session();
    assert_eq!(s.state, "closed", "{s:?}");
    assert_eq!(s.end_reason.as_deref(), Some("item_close"));
}

// ---- asking a session that ended in its own conversation ----------------

/// The fake harness, as one whose conversations outlive its process: it can
/// be launched again on a conversation it had, and compact one on request.
struct Reopening {
    inner: FakeAdapter,
    /// The conversation each launch was asked to carry on, if any.
    resumed: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    /// Whether the record a reopening reads is still there.
    kept: Arc<std::sync::atomic::AtomicBool>,
    /// Whether it numbers its updates, in a log a reopening reads, as the
    /// native harness does.
    numbered: Arc<std::sync::atomic::AtomicBool>,
    /// The last seq each launch was asked to carry on from.
    seqs: Arc<std::sync::Mutex<Vec<u64>>>,
}

impl Reopening {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: FakeAdapter {
                tx: Arc::new(Mutex::new(None)),
                tokens: Arc::new(Mutex::new(100)),
            },
            resumed: Default::default(),
            kept: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            numbered: Default::default(),
            seqs: Default::default(),
        })
    }
}

/// A handle that compacts by saying so, the way an adapter reports the
/// harness's own compaction.
struct CompactingHandle {
    inner: Box<dyn HarnessHandle>,
    tx: mpsc::Sender<HarnessEvent>,
}

#[async_trait]
impl HarnessHandle for CompactingHandle {
    fn harness_session_id(&self) -> &str {
        self.inner.harness_session_id()
    }
    fn compat(&self) -> tracon::adapter::HarnessCompat {
        self.inner.compat()
    }
    async fn prompt(&self, text: String) -> Result<TurnResult, AdapterError> {
        // A harness that compacts on its own says so as it starts.
        if text == "fill the window" {
            let _ = self
                .tx
                .send(HarnessEvent::Other(json!({
                    "sessionUpdate": "context_compacting",
                    "trigger": "threshold",
                })))
                .await;
        }
        self.inner.prompt(text).await
    }
    async fn compact(&self) -> Result<TurnResult, AdapterError> {
        // Its own start signal, as Claude Code's carries no trigger.
        let _ = self
            .tx
            .send(HarnessEvent::Other(json!({
                "sessionUpdate": "context_compacting",
            })))
            .await;
        let _ = self
            .tx
            .send(HarnessEvent::Other(json!({
                "sessionUpdate": "context_compacted",
                "trigger": "manual",
                "tokensBefore": 48_000,
                "tokensAfter": 3_100,
                "summary": "The ledger table is written; the view is next.",
            })))
            .await;
        Ok(TurnResult {
            stop_reason: "end_turn".into(),
            usage: Default::default(),
            unreported: false,
        })
    }
    async fn cancel(&self) -> Result<(), AdapterError> {
        self.inner.cancel().await
    }
    async fn close(&self) -> Result<(), AdapterError> {
        self.inner.close().await
    }
}

#[async_trait]
impl HarnessAdapter for Reopening {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn pinned_version(&self) -> &str {
        self.inner.pinned_version()
    }
    fn protocol(&self) -> tracon::adapter::ProtocolSupport {
        self.inner.protocol()
    }
    fn reopens(&self) -> bool {
        true
    }
    fn compacts(&self) -> bool {
        true
    }
    fn update_log(&self) -> Option<&'static str> {
        self.numbered
            .load(std::sync::atomic::Ordering::SeqCst)
            .then_some("harness/run/events.jsonl")
    }
    async fn has_conversation(
        &self,
        _runner: &dyn Runner,
        _spec: &tracon::adapter::LaunchSpec,
        _harness_session_id: &str,
    ) -> Result<bool, AdapterError> {
        Ok(self.kept.load(std::sync::atomic::Ordering::SeqCst))
    }
    async fn probe_models(
        &self,
        r: &dyn Runner,
        wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<tracon::adapter::ModelOption>, AdapterError> {
        self.inner.probe_models(r, wiring).await
    }
    async fn launch(
        &self,
        r: &dyn Runner,
        spec: tracon::adapter::LaunchSpec,
    ) -> Result<(Box<dyn HarnessHandle>, mpsc::Receiver<HarnessEvent>), AdapterError> {
        self.resumed
            .lock()
            .unwrap()
            .push(spec.resume.as_ref().map(|r| r.harness_session_id.clone()));
        if let Some(resume) = &spec.resume {
            self.seqs.lock().unwrap().push(resume.last_seq);
        }
        let (inner, rx) = self.inner.launch(r, spec).await?;
        let tx = self.inner.tx.lock().await.clone().expect("launched");
        Ok((Box::new(CompactingHandle { inner, tx }), rx))
    }
}

/// An execute session on a reopening harness, idle after its kickoff, and
/// the operator's API.
async fn reopening(tag: &str) -> (Orientation, Arc<Reopening>, axum::Router) {
    let adapter = Reopening::new();
    let o = orientation_setup(tag, Some(adapter.clone()), 0, &[], Phase::Execute).await;
    o.manager.set_adapter(adapter.clone());
    for _ in 0..1200 {
        let s = o.store.get_session(&o.row.id).unwrap().unwrap();
        if s.state == "running"
            && s.turn_active == 0
            && o.store.has_event(&o.row.id, "turn_end").unwrap()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let operator = tracon::http::router(AppState {
        manager: o.manager.clone(),
        cfg: o.cfg.clone(),
        adapter: adapter.clone(),
        node_id: "n1".into(),
        tools: o.tools.clone(),
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    (o, adapter, operator)
}

async fn until_row(
    store: &Store,
    id: &str,
    what: &str,
    ok: impl Fn(&tracon::store::SessionRow) -> bool,
) -> tracon::store::SessionRow {
    for _ in 0..1200 {
        let s = store.get_session(id).unwrap().unwrap();
        if ok(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("session never {what}: {:?}", store.get_session(id).unwrap());
}

fn events_of(store: &Store, id: &str, kind: &str) -> Vec<Value> {
    store
        .events_after(id, 0, 2000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.payload)
        .collect()
}

/// A session the operator stopped is asked again in its own conversation:
/// the same row, its harness relaunched on the conversation it recorded, and
/// the message delivered as an operator's prompt. Nothing joins the lineage.
#[tokio::test]
async fn an_ended_session_is_asked_again_in_its_own_conversation() {
    state::isolate();
    let (o, adapter, operator) = reopening("ask-ended").await;
    let id = o.row.id.clone();
    o.manager.kill(&id).await.unwrap();
    until_row(&o.store, &id, "closed", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;

    let (st, v) =
        support::http::call(&operator, "GET", &format!("/api/sessions/{id}/ask"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["restorable"], true, "{v}");
    assert_eq!(v["compacts"], true, "{v}");

    let (st, v) = support::http::call(
        &operator,
        "POST",
        &format!("/api/sessions/{id}/ask"),
        Some(json!({ "text": "Why did you pick a table over a view?" })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "{v}");
    assert_eq!(v["id"], id.as_str(), "the same session, not a new one");

    let s = until_row(&o.store, &id, "answered", |s| {
        s.state == "running"
            && s.turn_active == 0
            && events_of(&o.store, &s.id, "user_prompt")
                .iter()
                .any(|p| p["text"] == "Why did you pick a table over a view?")
    })
    .await;
    assert_eq!(s.end_reason, None);
    assert_eq!(s.continued_from, None);
    assert_eq!(s.parent_session, None);
    assert_eq!(s.draft, None, "the message left the box once it was sent");
    let asked = events_of(&o.store, &id, "user_prompt")
        .into_iter()
        .find(|p| p["text"] == "Why did you pick a table over a view?")
        .unwrap();
    assert!(
        asked.get("origin").is_none(),
        "the operator's words: {asked}"
    );
    assert_eq!(
        *adapter.resumed.lock().unwrap(),
        [None, Some("fake".to_string())],
        "the relaunch carries on the conversation the row recorded"
    );
    let resumed = events_of(&o.store, &id, "conversation_resumed");
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0]["outcome"], "resumed");
    assert_eq!(resumed[0]["from_state"], "closed");
    assert_eq!(resumed[0]["end_reason"], "killed_user");
    assert_eq!(
        execute_sessions(&o.store),
        1,
        "nothing was added to the lineage"
    );
    tracon::session::materialize::remove(&id);
}

/// A harness that numbers its updates is reopened from the last seq the node
/// knows of: the resume point recorded when it stopped, or for a session
/// stopped before that was recorded, the highest its own log holds. With
/// neither, the reopening is refused and Continue offered.
#[tokio::test]
async fn a_numbered_harness_reopens_after_the_last_update_it_sent() {
    state::isolate();
    let (o, adapter, operator) = reopening("ask-numbered").await;
    adapter
        .numbered
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let id = o.row.id.clone();
    o.manager.kill(&id).await.unwrap();
    until_row(&o.store, &id, "closed", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    let ask = |text: &'static str| {
        let operator = operator.clone();
        let id = id.clone();
        async move {
            support::http::call(
                &operator,
                "POST",
                &format!("/api/sessions/{id}/ask"),
                Some(json!({ "text": text })),
            )
            .await
        }
    };
    let (st, v) = ask("Where did you stop?").await;
    assert!(st.is_client_error(), "{st} {v}");
    assert!(
        v.to_string().contains("last update seq was not recorded"),
        "{v}"
    );

    // Its own log, in the node's copy of its scratch volume.
    let log = tracon::config::Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::scratch_volume_name(&id))
        .join("harness/run/events.jsonl");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(
        &log,
        [
            json!({"event": "update", "session_id": "fake", "seq": 3}),
            json!({"event": "update", "session_id": "fake", "seq": 9}),
            json!({"event": "update", "session_id": "another", "seq": 40}),
        ]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>(),
    )
    .unwrap();
    let (st, v) = ask("Where did you stop?").await;
    assert_eq!(st, StatusCode::ACCEPTED, "{v}");
    until_row(&o.store, &id, "answered", |s| {
        s.state == "running" && s.turn_active == 0
    })
    .await;
    assert_eq!(*adapter.seqs.lock().unwrap(), [9]);
    tracon::session::materialize::remove(&id);
}

/// Each reason a conversation cannot be restored is said, and none touches
/// the session: a live one takes a prompt, a record the harness no longer has
/// leaves it as it ended, and so does a workspace that was removed.
#[tokio::test]
async fn a_conversation_that_cannot_be_restored_says_why() {
    state::isolate();
    let (o, adapter, _operator) = reopening("ask-refused").await;
    let id = o.row.id.clone();
    let live = o.manager.askable(&id).await.unwrap();
    assert!(!live.restorable);
    assert!(live.reason.unwrap().contains("send it a prompt"));

    o.manager.kill(&id).await.unwrap();
    until_row(&o.store, &id, "closed", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;

    // The harness no longer has the record: the reopening is refused before
    // the harness runs, and the row goes back to how it ended.
    adapter
        .kept
        .store(false, std::sync::atomic::Ordering::SeqCst);
    o.manager
        .ask(&id, tracon::session::Ask::Message("still there?".into()))
        .await
        .unwrap();
    let failed = loop {
        if let Some(p) = events_of(&o.store, &id, "conversation_resumed").pop() {
            break p;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["gone"], true);
    let s = until_row(&o.store, &id, "closed again", |s| s.state == "closed").await;
    assert_eq!(s.end_reason.as_deref(), Some("killed_user"));
    assert_eq!(
        adapter.resumed.lock().unwrap().len(),
        1,
        "nothing was launched"
    );
    let gone = o.manager.askable(&id).await.unwrap();
    assert!(!gone.restorable);
    assert!(
        gone.reason
            .as_deref()
            .unwrap()
            .contains("no longer has a record"),
        "{gone:?}"
    );
    let refused = o
        .manager
        .ask(&id, tracon::session::Ask::Message("and now?".into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("cannot be restored"), "{refused}");

    // A removed workspace is said as that.
    o.store
        .conn()
        .execute("DELETE FROM event WHERE kind = 'conversation_resumed'", [])
        .unwrap();
    let backend = tracon::runner::local::LocalBackend;
    tracon::boundary::Backend::remove_volume(&backend, &tracon::workspace::volume_name(&id))
        .await
        .unwrap();
    let removed = o.manager.askable(&id).await.unwrap();
    assert_eq!(removed.reason.as_deref(), Some("its workspace was removed"));
    tracon::session::materialize::remove(&id);
}

/// Closing the task ends its session, and the session stays ended: it is not
/// asked again on a task that is done.
#[tokio::test]
async fn a_session_whose_task_closed_is_not_asked_again() {
    state::isolate();
    let (o, _adapter, _operator) = reopening("ask-closed-task").await;
    let id = o.row.id.clone();
    tracon::lifecycle::close_task(&o.manager, &o.item.id)
        .await
        .unwrap();
    let s = until_row(&o.store, &id, "closed", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    assert_eq!(s.end_reason.as_deref(), Some("item_close"));
    let askable = o.manager.askable(&id).await.unwrap();
    assert!(!askable.restorable, "{askable:?}");
    assert_eq!(askable.reason.as_deref(), Some("its task is closed"));
    let refused = o
        .manager
        .ask(&id, tracon::session::Ask::Message("one more thing".into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("its task is closed"), "{refused}");
    assert_eq!(o.store.get_session(&id).unwrap().unwrap().state, "closed");
    tracon::session::materialize::remove(&id);
}

/// Compact on a live session runs the harness's own compaction as a turn of
/// its own and records it as automatic compaction is; on an ended one it
/// reopens the conversation to compact it, leaving it live to be asked.
#[tokio::test]
async fn compacting_records_the_harnesss_compaction_live_or_ended() {
    state::isolate();
    let (o, adapter, operator) = reopening("compact").await;
    let id = o.row.id.clone();
    let prompts = events_of(&o.store, &id, "user_prompt").len();
    let (st, v) = support::http::call(
        &operator,
        "POST",
        &format!("/api/sessions/{id}/compact"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "{v}");
    let compacted = loop {
        if let Some(p) = events_of(&o.store, &id, "context_compacted").pop() {
            break p;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(compacted["trigger"], "manual");
    assert_eq!(compacted["tokens_before"], 48_000);
    assert_eq!(
        compacted["summary"],
        "The ledger table is written; the view is next."
    );
    until_row(&o.store, &id, "idle", |s| s.turn_active == 0).await;
    assert_eq!(
        events_of(&o.store, &id, "user_prompt").len(),
        prompts,
        "a compaction is nobody's prompt"
    );
    assert!(events_of(&o.store, &id, "turn_end")
        .iter()
        .any(|p| p["compact"] == true));

    o.manager.kill(&id).await.unwrap();
    until_row(&o.store, &id, "closed", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    o.manager.compact(&id).await.unwrap();
    until_row(&o.store, &id, "compacted again", |_| {
        events_of(&o.store, &id, "context_compacted").len() == 2
    })
    .await;
    let s = until_row(&o.store, &id, "live", |s| {
        s.state == "running" && s.turn_active == 0
    })
    .await;
    assert_eq!(s.end_reason, None);
    assert_eq!(
        adapter.resumed.lock().unwrap().last().cloned(),
        Some(Some("fake".to_string()))
    );
    let resumed = events_of(&o.store, &id, "conversation_resumed");
    assert_eq!(resumed[0]["compact"], true, "{resumed:?}");
    tracon::session::materialize::remove(&id);
}

/// A compaction is in the transcript from the moment it starts: the
/// operator's as its turn is dispatched, once even when the harness says so
/// too, and the harness's own when it says it has begun.
#[tokio::test]
async fn a_compaction_is_recorded_as_it_starts_not_only_when_it_ends() {
    state::isolate();
    let (o, _adapter, _operator) = reopening("compacting").await;
    let id = o.row.id.clone();
    let ends = events_of(&o.store, &id, "turn_end").len();
    let since = o
        .store
        .events_after(&id, 0, 2000)
        .unwrap()
        .last()
        .map_or(0, |e| e.seq);
    o.manager.compact(&id).await.unwrap();
    until_row(&o.store, &id, "compacted", |s| {
        s.turn_active == 0 && events_of(&o.store, &id, "turn_end").len() == ends + 1
    })
    .await;
    let kinds: Vec<String> = o
        .store
        .events_after(&id, since, 2000)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .filter(|k| k.starts_with("context_compact") || k == "turn_end")
        .collect();
    assert_eq!(
        kinds,
        ["context_compacting", "context_compacted", "turn_end"],
        "{kinds:?}"
    );
    assert_eq!(
        events_of(&o.store, &id, "context_compacting")[0]["trigger"],
        "manual"
    );

    o.manager
        .prompt(&id, "fill the window".into())
        .await
        .unwrap();
    until_row(&o.store, &id, "turned", |s| {
        s.turn_active == 0 && events_of(&o.store, &id, "turn_end").len() == ends + 2
    })
    .await;
    let started = events_of(&o.store, &id, "context_compacting");
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(started[1]["trigger"], "threshold");
    tracon::session::materialize::remove(&id);
}

/// Before the operator's compaction runs, the session's conversation and
/// scratchpad are saved into its harness-state package, and read back from
/// the session: listed, opened, and exported whole.
#[tokio::test]
async fn a_compaction_is_saved_first_and_read_back_from_the_session() {
    state::isolate();
    let (o, _adapter, operator) = reopening("saved-context").await;
    let id = o.row.id.clone();
    let scratch = tracon::config::Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::scratch_volume_name(&id));
    // The agent's notes, as its sandbox would have handed them back.
    std::fs::create_dir_all(scratch.join("scratchpad/plans")).unwrap();
    std::fs::write(
        scratch.join("scratchpad/plans/next.md"),
        "the view is next\n",
    )
    .unwrap();
    let since = o
        .store
        .events_after(&id, 0, 2000)
        .unwrap()
        .last()
        .map_or(0, |e| e.seq);

    o.manager.compact(&id).await.unwrap();
    until_row(&o.store, &id, "compacted", |s| {
        s.turn_active == 0 && !events_of(&o.store, &id, "context_compacted").is_empty()
    })
    .await;
    let kinds: Vec<String> = o
        .store
        .events_after(&id, since, 2000)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .filter(|k| k.starts_with("context_"))
        .collect();
    assert_eq!(
        kinds,
        ["context_compacting", "context_saved", "context_compacted"],
        "saved before the harness compacted, once: {kinds:?}"
    );
    let saved = &events_of(&o.store, &id, "context_saved")[0];
    assert_eq!(saved["before"], "compaction", "{saved}");
    assert_eq!(saved["trigger"], "manual", "{saved}");
    assert_eq!(saved["scratchpad_files"], 1, "{saved}");
    assert!(saved["error"].is_null(), "{saved}");
    // Beside the harness state, never in the sandbox's mounts.
    assert!(scratch
        .join("saved/0001-compaction/conversation.md")
        .is_file());

    let (st, v) =
        support::http::call(&operator, "GET", &format!("/api/sessions/{id}/saved"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["saves"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["saves"][0]["name"], "0001-compaction", "{v}");

    let (st, v) = support::http::call(
        &operator,
        "GET",
        &format!("/api/sessions/{id}/saved/1"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let conversation = v["conversation"].as_str().unwrap();
    let kickoff = events_of(&o.store, &id, "user_prompt")[0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(conversation.contains(&kickoff), "{conversation}");
    assert!(conversation.contains("## Orientation"), "{conversation}");
    assert_eq!(v["files"][0]["path"], "scratchpad/plans/next.md", "{v}");

    let (st, v) = support::http::call(
        &operator,
        "GET",
        &format!("/api/sessions/{id}/saved/1/export"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "tracon.saved_context", "{v}");
    assert_eq!(v["session_id"], id.as_str(), "{v}");
    assert_eq!(v["manifest"]["before"], "compaction", "{v}");
    assert_eq!(v["files"][0]["text"], "the view is next\n", "{v}");

    let (st, _) = support::http::call(
        &operator,
        "GET",
        &format!("/api/sessions/{id}/saved/9"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // The orientation told the agent where its scratchpad is.
    let told = events_of(&o.store, &id, "orientation")[0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        told.contains("Your scratchpad is `/home/harness/scratchpad`"),
        "{told}"
    );
    tracon::session::materialize::remove(&id);
}

/// A suspended session is asked the same way: it wakes as itself, on its
/// workspace and in its conversation, and is not carried on as a new one.
#[tokio::test]
async fn a_suspended_session_is_asked_again_rather_than_continued() {
    state::isolate();
    let (o, adapter, _operator) = reopening("ask-suspended").await;
    let id = o.row.id.clone();
    o.store
        .insert_review(&published_review("rv-ask", &id))
        .unwrap();
    for _ in 0..1000 {
        if o.store.get_session(&id).unwrap().unwrap().state == "suspended" {
            break;
        }
        o.manager.suspend_idle_published(Duration::ZERO).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    until_row(&o.store, &id, "suspended", |s| {
        s.state == "suspended" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;

    o.manager
        .ask(
            &id,
            tracon::session::Ask::Message("Is the PR ready?".into()),
        )
        .await
        .unwrap();
    let s = until_row(&o.store, &id, "answered", |s| {
        s.state == "running"
            && s.turn_active == 0
            && events_of(&o.store, &s.id, "user_prompt")
                .iter()
                .any(|p| p["text"] == "Is the PR ready?")
    })
    .await;
    assert_eq!(s.continued_from, None);
    assert_eq!(
        adapter.resumed.lock().unwrap().last().cloned(),
        Some(Some("fake".into()))
    );
    assert!(
        !o.store
            .list_sessions(None)
            .unwrap()
            .iter()
            .any(|other| other.continued_from.as_deref() == Some(id.as_str())),
        "nothing continues it"
    );
    tracon::session::materialize::remove(&id);
}

/// A held session whose harness reopens is carried on in its own
/// conversation once what it waited on is decided: the same row, no
/// continuation, the decision as the node's turn, and its own starter kept,
/// so it is still an unattended session.
#[tokio::test]
async fn a_held_session_is_reopened_in_place_once_answered() {
    state::isolate();
    let (h, adapter) = Held::reopening("held-in-place").await;
    let id = h.o.row.id.clone();
    let asked = h
        .tool(
            "ask_operator",
            json!({ "request_id": "in-place", "question": "Keep the ledger?",
                    "wait_secs": 0 }),
        )
        .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    h.write_plan().await;
    h.until(|s| s.state == "waiting_on_you", "held").await;
    h.o.store
        .conn()
        .execute(
            "UPDATE session SET started_by = 'schedule' WHERE id = ?1",
            [id.as_str()],
        )
        .unwrap();
    h.o.manager.suspend_unattended(Duration::ZERO).await;
    h.until(
        |s| s.state == "suspended" && !tracon::session::materialize::holds_state(&s.id),
        "put away",
    )
    .await;

    let (status, body) = support::http::call(
        &h.operator,
        "POST",
        &format!("/api/operator/questions/{question}/answer"),
        Some(json!({ "answer": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let told = |s: &tracon::store::SessionRow| {
        events_of(&h.o.store, &s.id, "user_prompt")
            .into_iter()
            .find(|p| {
                p["origin"] == "node"
                    && p["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("same conversation"))
            })
    };
    let s = h
        .until(
            |s| told(s).is_some() || s.state == "closed",
            "reopened in place",
        )
        .await;
    assert!(
        told(&s).is_some(),
        "{:?}",
        events_of(&h.o.store, &id, "carried_on")
    );
    let prompt = told(&s).unwrap();
    let text = prompt["text"].as_str().unwrap();
    assert!(text.contains("Keep the ledger?"), "{text}");
    assert!(text.contains("\"text\": \"yes\""), "{text}");
    assert_eq!(s.continued_from, None);
    assert_eq!(s.started_by.as_deref(), Some("schedule"));
    assert!(
        !h.o.store
            .list_sessions(None)
            .unwrap()
            .iter()
            .any(|other| other.continued_from.as_deref() == Some(id.as_str())),
        "nothing continues it"
    );
    assert_eq!(
        adapter.resumed.lock().unwrap().last().cloned(),
        Some(Some("fake".into()))
    );
    let carried = events_of(&h.o.store, &id, "carried_on");
    assert_eq!(carried.len(), 1, "{carried:?}");
    assert_eq!(carried[0]["how"], "in_place");
    assert_eq!(carried[0]["kind"], "held");
    let resumed = events_of(&h.o.store, &id, "conversation_resumed");
    assert_eq!(
        resumed.last().unwrap()["started_by"],
        "schedule",
        "{resumed:?}"
    );
    assert_eq!(resumed.last().unwrap()["by_node"], true, "{resumed:?}");
    // The decision is not brought back a second time by its supervisor.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let again = events_of(&h.o.store, &id, "user_prompt")
        .into_iter()
        .filter(|p| {
            p["text"]
                .as_str()
                .is_some_and(|t| t.contains("Keep the ledger?"))
        })
        .count();
    assert_eq!(again, 1, "told once");
    h.o.manager.kill(&id).await.ok();
    tracon::session::materialize::remove(&id);
}

/// Continue on a session a node restart cut off reopens it in its own
/// conversation when its harness can, told why it stopped.
#[tokio::test]
async fn a_restart_continue_reopens_in_place() {
    state::isolate();
    let (o, adapter, _operator) = reopening("restart-in-place").await;
    let id = o.row.id.clone();
    o.manager.shutdown_all().await;
    until_row(&o.store, &id, "stopped with the node", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    let row = o.manager.continue_interrupted(&id).await.unwrap();
    assert_eq!(row.id, id, "the same row");
    let s = until_row(&o.store, &id, "carried on", |s| {
        s.state == "running"
            && events_of(&o.store, &s.id, "user_prompt").iter().any(|p| {
                p["origin"] == "node"
                    && p["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("stopped or restarted"))
            })
    })
    .await;
    assert_eq!(s.continued_from, None);
    assert_eq!(execute_sessions(&o.store), 1);
    assert_eq!(
        adapter.resumed.lock().unwrap().last().cloned(),
        Some(Some("fake".into()))
    );
    let carried = events_of(&o.store, &id, "carried_on");
    assert_eq!(carried[0]["how"], "in_place", "{carried:?}");
    assert_eq!(carried[0]["kind"], "interrupted", "{carried:?}");
    o.manager.kill(&id).await.ok();
    tracon::session::materialize::remove(&id);
}

/// A session that cannot be reopened (here, no conversation was recorded)
/// is carried on as a new session with the handoff, and `carried_on` says
/// why.
#[tokio::test]
async fn a_continue_that_cannot_reopen_falls_back_to_a_new_session() {
    state::isolate();
    let (o, _adapter, _operator) = reopening("restart-fallback").await;
    let id = o.row.id.clone();
    o.manager.shutdown_all().await;
    until_row(&o.store, &id, "stopped with the node", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    o.store
        .conn()
        .execute(
            "UPDATE session SET harness_session_id = NULL WHERE id = ?1",
            [id.as_str()],
        )
        .unwrap();
    let row = o.manager.continue_interrupted(&id).await.unwrap();
    assert_ne!(row.id, id, "a new session");
    assert_eq!(row.continued_from.as_deref(), Some(id.as_str()));
    let carried = events_of(&o.store, &id, "carried_on");
    assert_eq!(carried.len(), 1, "{carried:?}");
    assert_eq!(carried[0]["how"], "new_session");
    assert_eq!(carried[0]["session_id"], row.id.as_str());
    assert!(
        carried[0]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("never started a conversation")),
        "{carried:?}"
    );
    o.manager.kill(&row.id).await.ok();
    tracon::session::materialize::remove(&id);
    tracon::session::materialize::remove(&row.id);
}

/// At start, a session the node stopped under whose sandbox it left running
/// is carried on: the same row reopened on its own conversation, in the
/// image its record kept rather than one chosen again, and told to carry on
/// when it was in a turn. A kept sandbox no session stopped with the node ran
/// in is removed, and its record forgotten.
#[tokio::test]
async fn at_start_a_session_left_in_its_sandbox_is_carried_on_and_any_other_removed() {
    use tracon::runner::reattach::{self, Record};
    state::isolate();
    let (o, adapter, _operator) = reopening("carry-on").await;
    let id = o.row.id.clone();
    o.manager.shutdown_all().await;
    let stopped = until_row(&o.store, &id, "stopped with the node", |s| {
        s.state == "closed" && !tracon::session::materialize::holds_state(&s.id)
    })
    .await;
    assert_eq!(stopped.end_reason.as_deref(), Some("node_restart"));
    let container = stopped.container_name.clone().unwrap();
    let first = events_of(&o.store, &id, "session_started");
    assert_eq!(first.len(), 1, "{first:?}");
    let snapshot = tracon::repo_image::SessionImage {
        image: Some("localhost/tracon-snapshot-carry@sha256:5bd1b3b7".into()),
        toolchain_image: Some("localhost/tracon-repo-carry@sha256:0486154a".into()),
        note: None,
    };
    assert_ne!(
        first[0]["image"].as_str(),
        snapshot.image.as_deref(),
        "the image a start would choose now is another"
    );
    let kept =
        |name: &str, in_turn: bool, image: Option<tracon::repo_image::SessionImage>| Record {
            name: name.into(),
            run: format!("{name}:run"),
            handle: name.into(),
            digest: "ab".repeat(32),
            harness: Some(1),
            in_turn,
            image,
            paused_ms: None,
        };
    reattach::keep(&kept(&container, true, Some(snapshot.clone()))).unwrap();
    reattach::keep(&kept("tracon-h-nobody", false, None)).unwrap();

    o.manager.carry_on_after_restart().await;

    let carried = until_row(&o.store, &id, "carried on", |s| {
        s.state == "running"
            && events_of(&o.store, &s.id, "user_prompt").iter().any(|p| {
                p["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("node restarted"))
            })
    })
    .await;
    assert_eq!(carried.continued_from, None, "the same session");
    let started = events_of(&o.store, &id, "session_started");
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(started[1]["image"].as_str(), snapshot.image.as_deref());
    assert_eq!(started[1]["image_source"], snapshot.source(&o.cfg));
    assert_eq!(
        started[1]["toolchain_image"].as_str(),
        snapshot.toolchain_image.as_deref()
    );
    assert_eq!(
        adapter
            .resumed
            .lock()
            .unwrap()
            .last()
            .cloned()
            .flatten()
            .as_deref(),
        Some("fake"),
        "on its own conversation"
    );
    assert_eq!(
        execute_sessions(&o.store),
        1,
        "nothing was added to the lineage"
    );
    let left: Vec<String> = reattach::all().into_iter().map(|r| r.name).collect();
    assert_eq!(
        left,
        vec![container.clone()],
        "the runner takes the session's own record; the other is gone"
    );
    reattach::forget(&container);
    tracon::session::materialize::remove(&id);
}

/// A session moved here from a peer continues the peer's session across
/// nodes: it holds the work item the peer's session holds, keeps the project
/// the package carried, takes the budget it is given, and links back. The
/// peer's open review stays the peer's: it is not taken over here.
#[tokio::test]
async fn a_moved_session_takes_over_a_peers_item_and_project_but_not_its_review() {
    state::isolate();
    let h = Harness::new(1000).await;
    h.store
        .channel_put(
            "personal",
            b"ring",
            r#"{"phases":{"execute":{"requires_plan":false}}}"#,
        )
        .unwrap();
    let item = tracon::corpus::work::create(
        &h.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "move me".into(),
            body: String::new(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    // The peer's session, as it mirrors here: running, holding the item.
    let template = insert_session_for_item(&h.store, 777, None);
    let mut peer = h.store.get_session(&template).unwrap().unwrap();
    peer.id = uuid::Uuid::now_v7().to_string();
    peer.node_id = "n2".into();
    peer.work_item_id = Some(item.id.clone());
    h.store.ensure_peer_node("n2").unwrap();
    h.store.insert_session(&peer).unwrap();
    let source = peer.id;
    let mut review = published_review("rv-open", &source);
    review.state = "new".into();
    review.node_id = "n2".into();
    h.store.insert_review(&review).unwrap();
    h.store
        .project_put(&tracon::store::ProjectRow {
            id: "p-moved".into(),
            channel: "personal".into(),
            name: "repo".into(),
            remote_url: Some("github.com/owner/repo".into()),
            created_ms: now_ms(),
        })
        .unwrap();

    let row = h
        .manager
        .create(tracon::session::NewSession {
            origin: None,
            channel: "personal".into(),
            repo_path: String::new(),
            branch: Some("feat/moved".into()),
            base: None,
            work_item_id: Some(item.id.clone()),
            model: "m/a".into(),
            budget_tokens: Some(777),
            initial_prompt: Some("moved here".into()),
            node_id: None,
            phase: tracon::session::Phase::Execute,
            review_id: None,
            base_sha: None,
            workspace_id: Some(format!("transfer-{}", uuid::Uuid::now_v7())),
            parent_session: Some(source.clone()),
            continued_from: Some(source.clone()),
            forked_from: None,
            harness: None,
            on_exhaustion: None,
            told_reviews: Vec::new(),
            execute_on: None,
            started_by: Default::default(),
            sessions_budget_tokens: None,
            also_read: None,
            request_id: None,
            project_id: Some("p-moved".into()),
        })
        .await
        .unwrap();
    assert_eq!(row.work_item_id.as_deref(), Some(item.id.as_str()));
    assert_eq!(row.project_id.as_deref(), Some("p-moved"));
    assert_eq!(row.budget_tokens, 777);
    assert_eq!(row.continued_from.as_deref(), Some(source.as_str()));
    assert_eq!(row.parent_session.as_deref(), Some(source.as_str()));
    assert_eq!(
        h.store.session_remote(&row.id).unwrap().as_deref(),
        Some("github.com/owner/repo")
    );
    let review = h.store.get_review("rv-open").unwrap().unwrap();
    assert_eq!(review.session_id.as_deref(), Some(source.as_str()));
}

/// A moved session closes once the receiver confirms its import, naming
/// where its work went; one with no supervisor (paused here) or suspended
/// closes where it is, and a repeated confirmation changes nothing.
#[tokio::test]
async fn a_moved_session_closes_naming_where_its_work_went() {
    state::isolate();
    let h = Harness::new(1000).await;
    for state in ["paused", "suspended"] {
        let id = insert_running_session(&h.store, 1000);
        h.store
            .update_session(&id, tracon::store::SessionPatch::state(state))
            .unwrap();
        assert!(h
            .manager
            .end_moved(&id, "s-there", "n2", "t-1")
            .await
            .unwrap());
        let row = h.store.get_session(&id).unwrap().unwrap();
        assert_eq!(row.state, "closed", "{state}");
        assert_eq!(row.end_reason.as_deref(), Some("moved"), "{state}");
        let moved = h
            .store
            .session_events_of_kind(&id, "moved")
            .unwrap()
            .pop()
            .expect("a moved event");
        assert_eq!(moved.payload["to_session"], "s-there");
        assert_eq!(moved.payload["to_node"], "n2");
        assert!(!h
            .manager
            .end_moved(&id, "s-there", "n2", "t-1")
            .await
            .unwrap());
    }
}

/// A version 2 package's import recreates the real branch: the receiving
/// workspace is on the source's branch at the source's commits, and the new
/// session is given the export note as its first prompt. (No forge here, so
/// the bundle carries the whole history.)
#[tokio::test]
async fn importing_a_package_with_history_recreates_the_branch_and_delivers_the_note() {
    state::isolate();
    let h = Harness::new(1000).await;
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&source, &["init", "-q", "-b", "work"]);
    git(&source, &["config", "user.email", "ada@example.com"]);
    git(&source, &["config", "user.name", "Ada"]);
    std::fs::write(source.join("hello.txt"), "hi\n").unwrap();
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-qm", "first"]);
    std::fs::write(source.join("hello.txt"), "hello\n").unwrap();
    git(&source, &["commit", "-qam", "second"]);
    let head = git(&source, &["rev-parse", "HEAD"]);
    let tree = git(&source, &["rev-parse", "HEAD^{tree}"]);

    let identity = proto::keys::Identity::from_seed(&[7u8; 32]);
    h.store.channel_put("personal", b"ring", "{}").unwrap();
    h.store
        .node_channel_add(&identity.node_id(), "personal")
        .unwrap();
    let candidate_id = format!("{head}:personal");
    h.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate_id.clone(),
            head_sha: head.clone(),
            tree_sha: Some(tree),
            channel: "personal".into(),
            owner_session_id: None,
            source_kind: "git".into(),
            captured_ms: 1,
            capture_json: r#"{"materialized":true}"#.into(),
        })
        .unwrap();
    h.store
        .insert_candidate_files(
            &candidate_id,
            &[tracon::store::CandidateFile {
                path: "hello.txt".into(),
                mode: 0o100644,
                content: b"hello\n".to_vec(),
            }],
        )
        .unwrap();
    let carried = tracon::transfers::capture_git("git", &source, &head, "work", None)
        .await
        .unwrap();
    let transfer = tracon::transfers::export_with(
        &h.store,
        &identity,
        &candidate_id,
        tracon::transfers::ContextSelection {
            note: "carry on from the second commit".into(),
            ..Default::default()
        },
        None,
        tracon::transfers::Extras {
            git: Some(carried),
            source: None,
            fork: None,
            handoff: None,
        },
    )
    .unwrap();
    let (status, staged) = h
        .call(
            "POST",
            "/api/transfers/stage",
            Some(json!({ "transfer": transfer })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{staged}");

    // #1654: staged and not imported, it waits in the home queue.
    let (status, waiting) = h.call("GET", "/api/transfers/waiting", None).await;
    assert_eq!(status, StatusCode::OK, "{waiting}");
    let listed = &waiting["transfers"][0];
    assert_eq!(listed["id"], json!(transfer.id()), "{waiting}");
    assert_eq!(listed["kind"], "handoff");
    assert_eq!(listed["branch"], "work");
    assert_eq!(listed["files"], 1);
    assert_eq!(listed["closes_source"], false);
    assert_eq!(listed["needs_panel"], Value::Null);
    // A second read lists it again: the list is the store's, not a one-off.
    let (_, again) = h.call("GET", "/api/transfers/waiting", None).await;
    assert_eq!(again["transfers"].as_array().unwrap().len(), 1);
    // Dismissed: off the queue, still staged for the Import panel.
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/transfers/{}/dismiss", transfer.id()),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, waiting) = h.call("GET", "/api/transfers/waiting", None).await;
    assert_eq!(waiting["transfers"], json!([]), "dismissed: off the queue");
    let (_, inbox) = h.call("GET", "/api/transfers", None).await;
    assert_eq!(inbox["transfers"].as_array().unwrap().len(), 1, "{inbox}");

    let (status, imported) = h
        .call(
            "POST",
            &format!("/api/transfers/{}/import", transfer.id()),
            Some(json!({ "confirm": true, "model": "m/a" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let (_, waiting) = h.call("GET", "/api/transfers/waiting", None).await;
    assert_eq!(waiting["transfers"], json!([]), "imported: off the queue");
    assert_eq!(imported["history"], json!(true));
    assert_eq!(imported["branch"], json!("work"));
    assert_eq!(imported["session"]["branch"], json!("work"));
    let session_id = imported["session"]["id"].as_str().unwrap();
    let draft = h
        .store
        .get_session(session_id)
        .unwrap()
        .unwrap()
        .draft
        .unwrap_or_default();
    assert!(draft.contains("carry on from the second commit"), "{draft}");
    assert!(draft.contains("with its commits"), "{draft}");

    let workspace = imported["workspace_id"].as_str().unwrap();
    let volume = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::volume_name(workspace));
    assert_eq!(git(&volume, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&volume, &["branch", "--show-current"]), "work");
    assert_eq!(
        git(&volume, &["log", "--format=%an %s"]),
        "Ada second\nAda first"
    );
    assert_eq!(git(&volume, &["status", "--porcelain"]), "");
}

/// A git command in `dir` for the fork tests, its stdout trimmed.
fn fork_git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A source session running here whose workspace is a clone of a forge with
/// `main`, on `feat/x` with two commits of its own and one file it has not
/// committed. Returns the session and its head.
fn forkable_source(
    h: &Harness,
    forge_root: &std::path::Path,
    item: Option<&str>,
) -> (String, String) {
    let forge = forge_root.join("forge.git");
    let seed = forge_root.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    fork_git(
        forge_root,
        &["init", "-q", "--bare", "-b", "main", "forge.git"],
    );
    fork_git(&seed, &["init", "-q", "-b", "main"]);
    fork_git(&seed, &["config", "user.email", "ada@example.com"]);
    fork_git(&seed, &["config", "user.name", "Ada"]);
    std::fs::write(seed.join("README"), "base\n").unwrap();
    fork_git(&seed, &["add", "-A"]);
    fork_git(&seed, &["commit", "-qm", "base"]);
    fork_git(&seed, &["push", "-q", forge.to_str().unwrap(), "main"]);

    let source = insert_session_for_item(&h.store, 4321, item);
    let volume = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::volume_name(&source));
    std::fs::create_dir_all(volume.parent().unwrap()).unwrap();
    fork_git(
        forge_root,
        &[
            "clone",
            "-q",
            forge.to_str().unwrap(),
            volume.to_str().unwrap(),
        ],
    );
    fork_git(&volume, &["config", "user.email", "ada@example.com"]);
    fork_git(&volume, &["config", "user.name", "Ada"]);
    fork_git(&volume, &["checkout", "-q", "-b", "feat/x"]);
    std::fs::write(volume.join("hello.txt"), "hi\n").unwrap();
    fork_git(&volume, &["add", "-A"]);
    fork_git(&volume, &["commit", "-qm", "first"]);
    std::fs::write(volume.join("hello.txt"), "hello\n").unwrap();
    fork_git(&volume, &["commit", "-qam", "second"]);
    std::fs::write(volume.join("scratch.txt"), "not committed\n").unwrap();
    let head = fork_git(&volume, &["rev-parse", "HEAD"]);
    (source, head)
}

/// A fork on the same node needs no package: the new session starts at once
/// on a branch of its own, named from the source's, in a workspace branched
/// from the source's repository with its commits and its view of the forge,
/// and only what was committed. It keeps the source's model and budget,
/// names the source, and is told it is a fork at the head with the note. The
/// source carries on, keeps its task, and records the fork; the fork is not
/// part of the source's lineage.
#[tokio::test]
async fn a_fork_on_the_same_node_branches_from_the_sources_workspace_and_leaves_it_running() {
    state::isolate();
    let h = Harness::new(1000).await;
    h.store
        .channel_put(
            "personal",
            b"ring",
            r#"{"phases":{"execute":{"requires_plan":false}}}"#,
        )
        .unwrap();
    let item = tracon::corpus::work::create(
        &h.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "the source's task".into(),
            body: String::new(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (source, head) = forkable_source(&h, tmp.path(), Some(&item.id));

    // The source's own task is not the fork's to take.
    let (status, refused) = h
        .call(
            "POST",
            &format!("/api/sessions/{source}/fork"),
            Some(json!({ "work_item_id": item.id })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    // Nor is its branch.
    let (status, refused) = h
        .call(
            "POST",
            &format!("/api/sessions/{source}/fork"),
            Some(json!({ "branch": "feat/x" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    // Nor a runtime this node does not offer: refused before anything is
    // made for the fork.
    let (status, refused) = h
        .call(
            "POST",
            &format!("/api/sessions/{source}/fork"),
            Some(json!({ "execute_on": "kubernetes" })),
        )
        .await;
    assert!(status.is_client_error(), "{status} {refused}");
    assert!(
        refused.to_string().contains("this node offers no runtime"),
        "{refused}"
    );

    let (status, forked) = h
        .call(
            "POST",
            &format!("/api/sessions/{source}/fork"),
            Some(json!({ "note": "try the streaming approach instead", "execute_on": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{forked}");
    assert_eq!(forked["delivery"], "local");
    assert_eq!(forked["head_sha"], json!(head));
    assert_eq!(forked["branch"], "feat/x-fork");
    let fork = forked["session"]["id"].as_str().unwrap().to_string();
    let row = h.store.get_session(&fork).unwrap().unwrap();
    assert_eq!(row.forked_from.as_deref(), Some(source.as_str()));
    assert_eq!(row.continued_from, None);
    assert_eq!(row.parent_session, None);
    assert_eq!(row.branch, "feat/x-fork");
    assert_eq!(row.model, "m/a");
    assert_eq!(row.budget_tokens, 4321);
    assert_eq!(row.work_item_id, None, "the source keeps its task");
    let draft = row.draft.unwrap_or_default();
    assert!(draft.contains("is a fork of"), "{draft}");
    assert!(draft.contains(&head[..12]), "{draft}");
    assert!(
        draft.contains("try the streaming approach instead"),
        "{draft}"
    );
    assert!(draft.contains("which stays with it"), "{draft}");
    // Handed the source's bundle here, as a continuation is.
    assert!(draft.contains(&format!("~/handoff/{source}/")), "{draft}");
    assert!(!draft.contains("inherit none"), "{draft}");
    let brief = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::scratch_volume_name(&fork))
        .join("handoff")
        .join(&source)
        .join("brief.md");
    for _ in 0..400 {
        if brief.is_file() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(brief.is_file(), "{}", brief.display());

    // Its workspace: the source's commits on its own branch, the forge's
    // base as the source had it, and nothing uncommitted.
    let workspace = forked["workspace_id"].as_str().unwrap();
    let volume = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::volume_name(workspace));
    assert_eq!(fork_git(&volume, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fork_git(&volume, &["branch", "--show-current"]),
        "feat/x-fork"
    );
    assert_eq!(
        fork_git(&volume, &["log", "--format=%an %s"]),
        "Ada second\nAda first\nAda base"
    );
    assert_eq!(
        fork_git(&volume, &["log", "--format=%s", "origin/HEAD..HEAD"]),
        "second\nfirst"
    );
    assert!(!volume.join("scratch.txt").exists());
    assert_eq!(fork_git(&volume, &["status", "--porcelain"]), "");

    // The source runs on, holding its task, and records its fork.
    let was = h.store.get_session(&source).unwrap().unwrap();
    assert_eq!(was.state, "running");
    assert_eq!(was.work_item_id.as_deref(), Some(item.id.as_str()));
    let recorded = h
        .store
        .session_events_of_kind(&source, "forked")
        .unwrap()
        .pop()
        .expect("a forked event on the source");
    assert_eq!(recorded.payload["to_session"], json!(fork));
    assert_eq!(recorded.payload["to_node"], "n1");
    assert_eq!(recorded.payload["branch"], "feat/x-fork");
    assert_eq!(recorded.payload["head_sha"], json!(head));
    let lineage: Vec<String> = h
        .store
        .session_lineage(&source)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(lineage, vec![source.clone()], "a fork continues nothing");

    // A second fork, on a new task of its own, takes the next free branch.
    let (status, again) = h
        .call(
            "POST",
            &format!("/api/sessions/{source}/fork"),
            Some(json!({
                "new_item": { "title": "split off the follow-up" },
                "budget_tokens": 99,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["branch"], "feat/x-fork-2");
    let second = h
        .store
        .get_session(again["session"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(second.budget_tokens, 99);
    let task = second.work_item_id.expect("a task of its own");
    assert_ne!(task, item.id);
    assert_eq!(
        h.store.work_get(&task).unwrap().unwrap().title,
        "split off the follow-up"
    );
    assert_eq!(second.phase, "execute");
    let forks = h
        .store
        .session_events_of_kind(&source, "forked")
        .unwrap()
        .len();
    assert_eq!(forks, 2);
}

/// A fork package arrives from the source's node, and this node starts the
/// fork once it is staged: on its own branch with the source's commits, its
/// own budget and model, no task of the source's, naming its source, and
/// told it is a fork at the head with the note. A package from a node other
/// than its origin, and one that is not a fork, stay staged for an import.
#[tokio::test]
async fn a_fork_from_another_node_starts_here_once_its_package_is_staged() {
    state::isolate();
    let h = Harness::new(1000).await;
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    fork_git(&source, &["init", "-q", "-b", "work"]);
    fork_git(&source, &["config", "user.email", "ada@example.com"]);
    fork_git(&source, &["config", "user.name", "Ada"]);
    std::fs::write(source.join("hello.txt"), "hi\n").unwrap();
    fork_git(&source, &["add", "-A"]);
    fork_git(&source, &["commit", "-qm", "first"]);
    std::fs::write(source.join("hello.txt"), "hello\n").unwrap();
    fork_git(&source, &["commit", "-qam", "second"]);
    let head = fork_git(&source, &["rev-parse", "HEAD"]);
    let tree = fork_git(&source, &["rev-parse", "HEAD^{tree}"]);

    let identity = proto::keys::Identity::from_seed(&[7u8; 32]);
    let origin = identity.node_id();
    h.store.channel_put("personal", b"ring", "{}").unwrap();
    h.store.node_channel_add(&origin, "personal").unwrap();
    let candidate_id = format!("{head}:personal");
    h.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate_id.clone(),
            head_sha: head.clone(),
            tree_sha: Some(tree),
            channel: "personal".into(),
            owner_session_id: None,
            source_kind: "git".into(),
            captured_ms: 1,
            capture_json: r#"{"materialized":true}"#.into(),
        })
        .unwrap();
    h.store
        .insert_candidate_files(
            &candidate_id,
            &[tracon::store::CandidateFile {
                path: "hello.txt".into(),
                mode: 0o100644,
                content: b"hello\n".to_vec(),
            }],
        )
        .unwrap();
    let carried = tracon::transfers::capture_git("git", &source, &head, "work", None)
        .await
        .unwrap();
    let source_session = uuid::Uuid::now_v7().to_string();
    let described = tracon::transfers::TransferSource {
        intent: tracon::transfers::TransferIntent::Fork,
        session_id: source_session.clone(),
        phase: "execute".into(),
        state: "running".into(),
        model: "m/a".into(),
        harness: "fake".into(),
        budget_tokens: 500,
        tokens_used: 10,
        work_item_id: Some("the-sources-task".into()),
        project: None,
        open_reviews: Vec::new(),
        last_check: None,
        waiting_on: Vec::new(),
    };
    // What the source left, as its node sends it (`handoff::for_transfer`).
    let handed = {
        use base64::Engine;
        let file = |path: &str, text: &str| tracon::transfers::TransferFile {
            path: path.into(),
            mode: 0o100644,
            content_b64: base64::engine::general_purpose::STANDARD.encode(text),
        };
        tracon::transfers::TransferHandoff {
            kind: "fork".into(),
            root_session_id: source_session.clone(),
            continued_from: None,
            forked_from: None,
            tokens_used: 10,
            started_by: None,
            root_prompt: Some(tracon::session::handoff::Prompt {
                session: source_session.clone(),
                origin: None,
                text: "make the cache optional".into(),
            }),
            later: Vec::new(),
            item: None,
            files: vec![
                file("brief.md", "# Brief"),
                file("scratchpad/notes.md", "the cache hides a race"),
            ],
            manifest: json!({"old_id": source_session}),
            sent_transcript: false,
        }
    };
    let package = |target: &str, fork: bool| {
        tracon::transfers::export_with(
            &h.store,
            &identity,
            &candidate_id,
            tracon::transfers::ContextSelection {
                note: "try it without the cache".into(),
                ..Default::default()
            },
            Some(target.into()),
            tracon::transfers::Extras {
                git: Some(carried.clone()),
                source: fork.then(|| described.clone()),
                fork: fork.then(|| tracon::transfers::TransferFork {
                    branch: "work-fork".into(),
                    budget_tokens: Some(4242),
                    ..Default::default()
                }),
                handoff: fork.then(|| handed.clone()),
            },
        )
        .unwrap()
    };

    // Not a fork: it waits for an operator's import.
    let plain = package("n1", false);
    let staged = tracon::transfers::receive_mesh(
        &h.store,
        "n1",
        &origin,
        "personal",
        serde_json::to_value(&plain).unwrap(),
    )
    .unwrap();
    assert!(
        tracon::http::api::start_staged_fork(&h.state, &origin, &staged)
            .await
            .ok()
            .unwrap()
            .is_none()
    );

    let transfer = package("n1", true);
    assert_eq!(
        transfer.payload.version,
        tracon::transfers::TRANSFER_VERSION_HANDOFF
    );
    let staged = tracon::transfers::receive_mesh(
        &h.store,
        "n1",
        &origin,
        "personal",
        serde_json::to_value(&transfer).unwrap(),
    )
    .unwrap();
    // Only the package's origin starts it.
    assert!(
        tracon::http::api::start_staged_fork(&h.state, "someone-else", &staged)
            .await
            .ok()
            .unwrap()
            .is_none()
    );
    let started = tracon::http::api::start_staged_fork(&h.state, &origin, &staged)
        .await
        .ok()
        .unwrap()
        .expect("the fork starts");
    assert_eq!(started["history"], json!(true));
    assert_eq!(started["forked_from"], json!(source_session));
    assert_eq!(started["continued_from"], Value::Null);
    // No mesh here to tell the origin.
    assert_eq!(started["source_notice"], "not_sent");
    assert_eq!(started["source_close"], Value::Null);

    let fork = h
        .store
        .get_session(started["session"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(fork.forked_from.as_deref(), Some(source_session.as_str()));
    assert_eq!(fork.continued_from, None);
    assert_eq!(fork.branch, "work-fork");
    assert_eq!(fork.budget_tokens, 4242);
    assert_eq!(fork.model, "m/a");
    assert_eq!(fork.work_item_id, None);
    let draft = fork.draft.unwrap_or_default();
    assert!(draft.contains("is a fork of"), "{draft}");
    assert!(draft.contains(&head[..12]), "{draft}");
    assert!(draft.contains("try it without the cache"), "{draft}");
    assert!(
        draft.contains("the-sources-task, which stays with it"),
        "{draft}"
    );
    assert!(draft.contains("> make the cache optional"), "{draft}");
    assert!(
        draft.contains(&format!("~/handoff/{source_session}/")),
        "{draft}"
    );
    assert!(!draft.contains("inherit none"), "{draft}");
    // The bundle is in its scratch volume, and the scratchpad copied into
    // its own, once it has started.
    let scratch = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::scratch_volume_name(&fork.id));
    let brief = scratch
        .join("handoff")
        .join(&source_session)
        .join("brief.md");
    for _ in 0..400 {
        if brief.is_file() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(brief.is_file(), "{}", brief.display());
    assert_eq!(
        std::fs::read_to_string(scratch.join("scratchpad/notes.md")).unwrap(),
        "the cache hides a race"
    );

    let workspace = started["workspace_id"].as_str().unwrap();
    let volume = Config::state_dir()
        .join("local-runtime")
        .join(tracon::workspace::volume_name(workspace));
    assert_eq!(fork_git(&volume, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fork_git(&volume, &["branch", "--show-current"]),
        "work-fork"
    );
    assert_eq!(
        fork_git(&volume, &["log", "--format=%an %s"]),
        "Ada second\nAda first"
    );

    // Started once: the same package delivered again starts nothing.
    let again = tracon::http::api::start_staged_fork(&h.state, &origin, &staged).await;
    assert!(again.ok().unwrap().is_none());
}

/// The fork's node tells the source's node it started the fork: the source
/// records the fork and keeps running. Only the node the package was sent
/// to can say so, and saying it twice records it once.
#[tokio::test]
async fn the_source_records_a_fork_another_node_started_and_keeps_running() {
    use tracon::mesh::forward::CommandExecutor;
    state::isolate();
    let (identity, _) = tracon::mesh::identity::load_or_generate().unwrap();
    let me = identity.node_id();
    let h = Harness::new_as(1000, &me).await;
    h.store.channel_put("personal", b"ring", "{}").unwrap();
    // The helper writes a session of node "n1"; this one is this node's.
    h.store.ensure_peer_node("n1").unwrap();
    let template = insert_running_session(&h.store, 1000);
    let mut row = h.store.get_session(&template).unwrap().unwrap();
    row.id = uuid::Uuid::now_v7().to_string();
    row.node_id = me.clone();
    h.store.insert_session(&row).unwrap();
    let source = row.id.clone();

    let head = "8c4be91f03a2d6e7b5c18c4be91f03a2d6e7b5c1".to_string();
    let candidate_id = format!("{head}:personal");
    h.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate_id.clone(),
            head_sha: head.clone(),
            // The empty tree: the package carries no files.
            tree_sha: Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904".into()),
            channel: "personal".into(),
            owner_session_id: Some(source.clone()),
            source_kind: "git".into(),
            captured_ms: 1,
            capture_json: r#"{"materialized":true}"#.into(),
        })
        .unwrap();
    let described = tracon::transfers::describe_source(
        &h.store,
        &row,
        tracon::transfers::TransferIntent::Fork,
        Vec::new(),
    )
    .unwrap();
    let transfer = tracon::transfers::export_with(
        &h.store,
        &identity,
        &candidate_id,
        Default::default(),
        Some("n2".into()),
        tracon::transfers::Extras {
            git: None,
            source: Some(described),
            fork: Some(tracon::transfers::TransferFork {
                branch: "feat/x-fork".into(),
                ..Default::default()
            }),
            handoff: None,
        },
    )
    .unwrap();
    let told = || proto::frame::Command::TransferImported {
        transfer_id: transfer.id().to_string(),
        session_id: "s-fork".into(),
    };
    assert!(h.state.execute("n3", told()).await.is_err());
    let answer = h.state.execute("n2", told()).await.unwrap();
    assert_eq!(answer["forked"], json!(true));
    assert_eq!(answer["closed"], json!(false));
    let still = h.store.get_session(&source).unwrap().unwrap();
    assert_eq!(still.state, "running");
    assert_eq!(still.end_reason, None);
    let recorded = h.store.session_events_of_kind(&source, "forked").unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].payload["to_session"], "s-fork");
    assert_eq!(recorded[0].payload["to_node"], "n2");
    assert_eq!(recorded[0].payload["branch"], "feat/x-fork");
    assert_eq!(recorded[0].payload["head_sha"], json!(head));
    let again = h.state.execute("n2", told()).await.unwrap();
    assert_eq!(again["forked"], json!(false));
    assert_eq!(
        h.store
            .session_events_of_kind(&source, "forked")
            .unwrap()
            .len(),
        1
    );
}

// ---- prompt attachments ---------------------------------------------------

/// The local backend, keeping its volumes as the node keeps a sandbox's
/// trees (`files_for`), as every real runtime does for a session's
/// workspace.
struct Keeping(tracon::runner::local::LocalBackend);

impl Keeping {
    fn store() -> tracon::runner::sandbox_files::FilesStore {
        tracon::runner::sandbox_files::FilesStore::new(Config::state_dir().join("local-runtime"))
    }
}

#[async_trait]
impl tracon::boundary::Backend for Keeping {
    fn kind(&self) -> &'static str {
        self.0.kind()
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        self.0.describe()
    }
    async fn setup(
        &self,
        cfg: &Config,
        rebuild: bool,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> tracon::boundary::BoundaryReport {
        self.0.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<tracon::runner::Mount>) -> Arc<dyn Runner> {
        self.0.runner(extra)
    }
    fn runner_for(&self, harness_id: &str, extra: Vec<tracon::runner::Mount>) -> Arc<dyn Runner> {
        self.0.runner_for(harness_id, extra)
    }
    fn files_for(&self, _volume: &str) -> Option<tracon::runner::sandbox_files::FilesStore> {
        Some(Self::store())
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.export_volume(volume, destination).await
    }
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.export_workspace(volume, destination).await
    }
    fn harness_host(&self) -> String {
        self.0.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        self.0.reconcile(names).await
    }
}

/// A screenshot and a log sent with a prompt are staged in the session's
/// workspace under the fixed path before the prompt goes, the prompt names
/// each with its path, type and size, and the session records each one's
/// name, digest and size. A file the node does not take refuses the prompt
/// with why, and nothing of it is staged or sent.
#[tokio::test]
async fn a_prompts_attachments_are_staged_in_the_workspace_and_named_in_its_turn() {
    use base64::Engine as _;
    let o = orientation_on(
        "attachments",
        None,
        0,
        &[],
        Phase::Plan,
        Arc::new(Keeping(tracon::runner::local::LocalBackend)),
    )
    .await;
    let id = o.row.id.clone();
    // The kickoff turn has run.
    first_prompt(&o.store, &id).await;
    let state = AppState {
        manager: o.manager.clone(),
        cfg: o.cfg.clone(),
        adapter: o.adapter.clone(),
        node_id: "n1".into(),
        tools: o.tools.clone(),
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    let operator = tracon::http::router(state);
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    let uri = format!("/api/sessions/{id}/prompt");

    // Refused at send, with why, and nothing staged.
    let (status, body) = support::http::call(
        &operator,
        "POST",
        &uri,
        Some(json!({ "text": "look", "attachments": [
            { "name": "shot.png", "type": "image/png", "data": b64(png) },
            { "name": "tool.exe", "type": "application/octet-stream", "data": b64(b"MZ\x90\0\x03\0\xff") },
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("tool.exe is not a type the node stages"),
        "{message}"
    );
    let workspace = Keeping::store()
        .tree(&tracon::workspace::volume_name(
            o.row
                .repo_path
                .strip_prefix("workspace://")
                .unwrap_or(&o.row.id),
        ))
        .expect("the session's workspace is kept");
    assert!(!workspace.join(".tracon/attachments").exists());
    assert!(o
        .store
        .last_event_payload(&id, "attachments_staged")
        .unwrap()
        .is_none());

    // Too many files is refused too, saying the limit.
    let many: Vec<Value> = (0..=tracon::session::attachments::MAX_COUNT)
        .map(|n| json!({ "name": format!("{n}.txt"), "data": b64(b"x") }))
        .collect();
    let (status, body) = support::http::call(
        &operator,
        "POST",
        &uri,
        Some(json!({ "text": "many", "attachments": many })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // Accepted: staged, recorded and named.
    let log = b"error: connection refused\n";
    let (status, body) = support::http::call(
        &operator,
        "POST",
        &uri,
        Some(json!({ "text": "why does it fail?", "attachments": [
            { "name": "shot.png", "type": "image/png", "data": b64(png) },
            { "name": "../../server.log", "data": b64(log) },
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let staged = body["attachments"].as_array().unwrap();
    assert_eq!(staged.len(), 2, "{body}");
    let shot = staged[0]["path"].as_str().unwrap();
    let server = staged[1]["path"].as_str().unwrap();
    assert!(
        shot.starts_with(".tracon/attachments/") && shot.ends_with("/shot.png"),
        "{shot}"
    );
    assert!(server.ends_with("/server.log"), "{server}");
    assert_eq!(std::fs::read(workspace.join(shot)).unwrap(), png);
    assert_eq!(std::fs::read(workspace.join(server)).unwrap(), log);
    assert_eq!(staged[1]["type"], "text/plain");
    assert_eq!(staged[1]["size"], log.len());

    let recorded = o
        .store
        .last_event_payload(&id, "attachments_staged")
        .unwrap()
        .unwrap();
    assert_eq!(recorded["attachments"], json!(staged));
    use sha2::Digest as _;
    assert_eq!(
        recorded["attachments"][0]["sha256"],
        hex::encode(sha2::Sha256::digest(png))
    );

    // The prompt that went (or waits for the turn) names each file.
    let mut said = None;
    for _ in 0..300 {
        said = o
            .store
            .events_after(&id, 0, 500)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt" || e.kind == "prompt_queued")
            .filter_map(|e| e.payload["text"].as_str().map(str::to_string))
            .find(|text| text.starts_with("why does it fail?"));
        if said.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let said = said.expect("the prompt was sent");
    assert!(
        said.contains(&format!("- `{shot}` (image/png, 16 bytes)")),
        "{said}"
    );
    assert!(
        said.contains(&format!("- `{server}` (text/plain, 26 bytes)")),
        "{said}"
    );
}

/// A provider CLI's full output reaches a session in its workspace, under
/// `.tracon/output/<run>/`, beside a `.gitignore` of `*` so it never enters
/// the session's change; the result names it relative to the workspace.
#[tokio::test]
async fn a_provider_clis_output_is_handed_into_the_sessions_workspace() {
    let o = orientation_on(
        "provider-output",
        None,
        0,
        &[],
        Phase::Plan,
        Arc::new(Keeping(tracon::runner::local::LocalBackend)),
    )
    .await;
    let id = o.row.id.clone();
    first_prompt(&o.store, &id).await;
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("stdout"), "all of it\n".repeat(5000)).unwrap();
    std::fs::write(out.path().join("stderr"), "").unwrap();
    let access = tracon::mcp::SessionAccess {
        store: o.store.clone(),
        manager: o.manager.clone(),
    };
    let ctx = tracon::mcp::CallContext {
        caller: tracon::mcp::Caller::Session(id.clone()),
        channel: "personal".into(),
        node_id: "n1".into(),
    };
    let dir = tracon::mcp::provider_cli::hand_output(&access, &ctx, "run1", out.path(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(dir, ".tracon/output/run1");
    let workspace = Keeping::store()
        .tree(&tracon::workspace::volume_name(
            o.row
                .repo_path
                .strip_prefix("workspace://")
                .unwrap_or(&o.row.id),
        ))
        .expect("the session's workspace is kept");
    assert_eq!(
        std::fs::read_to_string(workspace.join(&dir).join("stdout")).unwrap(),
        "all of it\n".repeat(5000)
    );
    assert!(workspace.join(&dir).join("stderr").exists());
    assert_eq!(
        std::fs::read_to_string(workspace.join(".tracon/output/.gitignore")).unwrap(),
        "*\n"
    );
}

/// A move or fork carries the handoff bundle only to a node whose hello
/// says it reads version 3 packages; an older peer gets version 2. A
/// portable package, for a node not known yet, carries it.
#[tokio::test]
async fn the_handoff_goes_only_to_a_node_that_reads_it() {
    state::isolate();
    let h = Harness::new(1000).await;
    let id = insert_running_session(&h.store, 1000);
    let row = h.store.get_session(&id).unwrap().unwrap();
    h.store.ensure_peer_node("n2").unwrap();
    let kind = tracon::session::handoff::Kind::Move;
    assert!(h
        .manager
        .transfer_handoff(&row, kind, false, Some("n2"))
        .await
        .is_none());
    let mut peer = h.store.get_node("n2").unwrap().unwrap();
    peer.transfer_version = Some(tracon::transfers::TRANSFER_VERSION_HANDOFF);
    h.store.put_node(&peer).unwrap();
    let bundle = h
        .manager
        .transfer_handoff(&row, kind, false, Some("n2"))
        .await
        .expect("a bundle for a node that reads it");
    assert_eq!(bundle.kind, "move");
    assert!(bundle.files.iter().any(|f| f.path == "brief.md"));
    assert!(h
        .manager
        .transfer_handoff(&row, kind, false, None)
        .await
        .is_some());
}
