//! Starting work from a prompt: one call writes the item and starts the
//! session on it. What matters here is the refusal path — the operator's words
//! are the only copy, so a session that will not start must not take them
//! with it.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tower::ServiceExt;

use tracon::{
    config::Config,
    http::api::AppState,
    session::Manager,
    store::{now_ms, NodeRow, Store},
    stream::Bus,
};

use support::fake::FakeAdapter;

struct Harness {
    app: axum::Router,
    state: AppState,
}

impl Harness {
    async fn new(models_json: Option<&str>) -> Self {
        Self::with_config(models_json, Config::default()).await
    }

    async fn with_config(models_json: Option<&str>, mut cfg: Config) -> Self {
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
                models_json: models_json.map(Into::into),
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
        let adapter = Arc::new(FakeAdapter {
            tx: Arc::new(Mutex::new(None)),
            tokens: Arc::new(Mutex::new(100)),
        });
        cfg.session.budget_tokens = 1000;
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
            Default::default(),
            Arc::new(tracon::runner::local::LocalBackend),
        );
        let state = AppState {
            manager,
            cfg,
            adapter,
            node_id: "n1".into(),
            tools,
            mesh: None,
            auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
            enroll: Default::default(),
        };
        let app = tracon::http::router(state.clone());
        Self { app, state }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder().method(method).uri(uri);
        let mut req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        // From the node's own machine, as the interface there calls it.
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                5000,
            ))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

#[tokio::test]
async fn a_prompt_writes_the_item_and_starts_the_session() {
    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    let (st, body) = h
        .call(
            "POST",
            "/api/compose",
            Some(json!({
                "channel": "personal",
                "title": "Archive ended sessions from the home",
                "body": "in bulk and per row",
                "repo_path": "forge.invalid/o/r",
                "model": "m/a",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["work"]["title"],
        "Archive ended sessions from the home"
    );
    assert_eq!(body["session"]["work_item_id"], body["work"]["id"]);
    // Plan is the phase a prompt starts in, without saying so.
    assert_eq!(body["session"]["phase"], "plan");
    // The item is in the ledger, held by its session.
    let (st, item) = h
        .call(
            "GET",
            &format!("/api/work/{}", body["work"]["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{item}");
    assert_eq!(item["item"]["body"], "in bulk and per row");
}

#[tokio::test]
async fn a_refused_session_keeps_the_item_and_says_where_it_went() {
    state::isolate();
    let h = Harness::new(None).await;
    // No model, no binding to supply one, and no node catalogue to fall back to.
    let (st, body) = h
        .call(
            "POST",
            "/api/compose",
            Some(json!({
                "channel": "personal",
                "title": "Something worth keeping",
                "repo_path": "forge.invalid/o/r",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no usable model"));
    let id = body["work_item_id"]
        .as_str()
        .expect("the refusal names the item it saved");
    let (st, item) = h.call("GET", &format!("/api/work/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{item}");
    assert_eq!(item["item"]["title"], "Something worth keeping");
}

#[tokio::test]
async fn composing_straight_to_execute_is_refused_before_anything_is_written() {
    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    let (st, body) = h
        .call(
            "POST",
            "/api/compose",
            Some(json!({
                "channel": "personal",
                "title": "Cannot have a plan yet",
                "repo_path": "forge.invalid/o/r",
                "phase": "execute",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.get("work_item_id").is_none(), "{body}");
    let (st, items) = h.call("GET", "/api/work?channel=personal", None).await;
    assert_eq!(st, StatusCode::OK, "{items}");
    assert!(
        !items.to_string().contains("Cannot have a plan yet"),
        "{items}"
    );
}

#[tokio::test]
async fn an_unknown_field_is_refused_before_anything_is_written() {
    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    let (st, body) = h
        .call(
            "POST",
            "/api/compose",
            Some(json!({
                "channel": "personal",
                "title": "Misspelt",
                "repo_path": "forge.invalid/o/r",
                "priorty": 1,
            })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["kind"], "unknown_field", "{body}");
    assert_eq!(
        body["error"]["message"],
        "unknown field \"priorty\"; did you mean \"priority\"?"
    );
    let (st, items) = h.call("GET", "/api/work?channel=personal", None).await;
    assert_eq!(st, StatusCode::OK, "{items}");
    assert!(!items.to_string().contains("Misspelt"), "{items}");
}

#[tokio::test]
async fn a_prompt_takes_the_channel_s_bound_model() {
    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    let (st, body) = h
        .call("POST", "/api/channels", Some(json!({ "name": "personal" })))
        .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = h
        .call(
            "PUT",
            "/api/channels/personal/bindings",
            Some(json!({ "phases.plan.model": "m/plan" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = h
        .call(
            "POST",
            "/api/compose",
            Some(json!({
                "channel": "personal",
                "title": "No model named here",
                "repo_path": "forge.invalid/o/r",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["session"]["model"], "m/plan");
}

#[tokio::test]
async fn peer_compose_applies_its_scoped_work_before_the_mesh_tap_arrives() {
    use tracon::mesh::forward::CommandExecutor;

    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    h.state.store().ensure_peer_node("sender").unwrap();
    for node in ["sender", "n1"] {
        h.state.store().node_channel_add(node, "personal").unwrap();
    }
    let source = Store::open_in_memory().unwrap();
    let item = tracon::corpus::work::create(
        &source,
        &Bus::new(),
        "sender",
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Keep the operator's prompt".into(),
            body: "Plan the work on the selected peer.".into(),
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
    let change = source
        .work_item_change("sender", "personal", &item.id)
        .unwrap()
        .unwrap();
    // A forwarded create names a clone the receiver has, by its path.
    let repo = state::managed_clone("forwarded-compose");
    let command = json!({
        "op": "create",
        "spec": {
            "channel": "personal", "phase": "plan", "repo_path": repo,
            "work_item_id": item.id, "model": "m/a",
            // A newer sender's field this node does not have: ignored, not
            // refused, so mesh version skew keeps working.
            "a_field_from_a_newer_node": true,
        },
        "work_item": change,
    });
    assert!(h.state.store().work_get(&item.id).unwrap().is_none());

    // An authenticated member still cannot smuggle another site's work into
    // this command; a rejected prerequisite must leave no work or session.
    let mut forged = command.clone();
    forged["work_item"]["site"] = json!("another-node");
    assert!(h
        .state
        .execute("sender", serde_json::from_value(forged).unwrap())
        .await
        .is_err());
    assert!(h.state.store().work_get(&item.id).unwrap().is_none());
    assert!(h.state.store().list_sessions(None).unwrap().is_empty());

    let session = h
        .state
        .execute("sender", serde_json::from_value(command).unwrap())
        .await
        .unwrap();
    assert_eq!(session["work_item_id"], item.id);
    assert_eq!(session["node_id"], "n1");
    let received = h.state.store().work_get(&item.id).unwrap().unwrap();
    assert_eq!(received.title, "Keep the operator's prompt");
    assert_eq!(received.body, "Plan the work on the selected peer.");
}

/// A sign-in of `codex` serving `channels`.
fn codex_sign_in(channels: &[&str]) -> tracon::broker::Credential {
    let mut cred = tracon::broker::Credential {
        kind: tracon::broker::KIND_API_KEY.into(),
        provider: Some("codex".into()),
        channels: channels.iter().map(|c| c.to_string()).collect(),
        ..Default::default()
    };
    cred.env.insert("API_KEY".into(), "k".into());
    cred
}

fn listed(ids: &[&str]) -> tracon::catalogue::Catalogue {
    serde_json::from_value(json!({
        "models": ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>(),
        "fetched_ms": 1,
    }))
    .unwrap()
}

/// One provider signed in to two accounts, one per channel, each listing
/// its own models: a channel is offered, defaulted to and allowed only its
/// own sign-in's (#1523).
#[tokio::test]
async fn a_channel_runs_only_the_models_its_own_sign_in_lists() {
    state::isolate();
    let mut cfg = Config::default();
    cfg.providers.insert(
        "codex".into(),
        tracon::config::Provider {
            credential: "codex".into(),
            shape: tracon::config::SHAPE_ANTHROPIC.into(),
            discover: true,
            ..Default::default()
        },
    );
    let h = Harness::with_config(
        Some(r#"[{"value":"codex/sol","name":"Sol"},{"value":"codex/luna","name":"Luna"}]"#),
        cfg,
    )
    .await;
    for channel in ["personal", "work"] {
        let (st, body) = h
            .call("POST", "/api/channels", Some(json!({ "name": channel })))
            .await;
        assert_eq!(st, StatusCode::OK, "{body}");
    }
    {
        let mut broker = h.state.tools.broker.write().unwrap();
        broker.put("codex", codex_sign_in(&["personal"]));
        broker.put("codex@work", codex_sign_in(&["work"]));
    }
    tracon::catalogue::set("codex", "codex", listed(&["luna"]));
    tracon::catalogue::set("codex", "codex@work", listed(&["sol", "luna"]));
    let compose = |channel: &str, model: Option<&str>| {
        let mut body = json!({
            "channel": channel,
            "title": "Pick a model",
            "repo_path": "forge.invalid/o/r",
        });
        if let Some(model) = model {
            body["model"] = json!(model);
        }
        h.call("POST", "/api/compose", Some(body))
    };

    // Named outright: refused on the channel whose sign-in lacks it.
    let (st, body) = compose("personal", Some("codex/sol")).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let why = body["error"]["message"].as_str().unwrap();
    assert!(
        why.contains("codex/sol is not offered on channel personal")
            && why.contains("it lists luna")
            && why.contains("Name another"),
        "{why}"
    );
    let (st, body) = compose("work", Some("codex/sol")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    // With nothing named, the node's list is walked past what the channel's
    // sign-in does not list.
    let (st, body) = compose("personal", None).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["session"]["model"], "codex/luna");

    // A binding saved here to a model the channel's sign-in does not list
    // is refused; one it lists is kept.
    let (st, body) = h
        .call(
            "PUT",
            "/api/channels/personal/bindings",
            Some(json!({ "phases.plan.model": "codex/sol" })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Change the channel's model for this phase"),
        "{body}"
    );
    let (st, body) = h
        .call(
            "PUT",
            "/api/channels/work/bindings",
            Some(json!({ "phases.plan.model": "codex/sol" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    // A binding that stopped being listed (saved elsewhere, or the list
    // moved) refuses the start rather than running another model.
    tracon::catalogue::set("codex", "codex@work", listed(&["luna"]));
    let (st, body) = compose("work", None).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("codex/sol is not offered on channel work"),
        "{body}"
    );

    // A list never fetched checks nothing: declared models still start.
    tracon::catalogue::forget("codex", "codex@work");
    let (st, body) = compose("work", Some("codex/anything")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}
