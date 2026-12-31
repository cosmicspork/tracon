//! Starting a session from a prompt over HTTP and from another node: which
//! model it runs on, and that a node keeping no tasks refuses a create that
//! names one rather than starting without it.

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
            "/api/sessions",
            Some(json!({
                "channel": "personal",
                "phase": "plan",
                "initial_prompt": "No model named here",
                "repo_path": "forge.invalid/o/r",
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "m/plan");
}

/// An older node starts work here on a task of its own ledger. This one
/// keeps no tasks, so it says so and starts nothing, whether the task came
/// whole or by its id. A create with no task still starts.
#[tokio::test]
async fn an_older_peers_create_naming_a_task_is_refused_and_starts_nothing() {
    use tracon::mesh::forward::CommandExecutor;

    state::isolate();
    let h = Harness::new(Some(r#"[{"value":"m/a","name":"A"}]"#)).await;
    h.state.store().ensure_peer_node("sender").unwrap();
    for node in ["sender", "n1"] {
        h.state.store().node_channel_add(node, "personal").unwrap();
    }
    // A forwarded create names a clone the receiver has, by its path.
    let repo = state::managed_clone("forwarded-create");
    let command = |item: Value, change: Value| {
        serde_json::from_value(json!({
            "op": "create",
            "spec": {
                "channel": "personal", "phase": "plan", "repo_path": repo,
                "work_item_id": item, "model": "m/a", "initial_prompt": "Plan the work.",
                // A newer sender's field this node does not have: ignored, not
                // refused, so mesh version skew keeps working.
                "a_field_from_a_newer_node": true,
            },
            "work_item": change,
        }))
        .unwrap()
    };
    let change = json!({
        "channel": "personal", "table": "work_item", "op": "upsert", "id": "it-1",
        "row": { "title": "Keep the operator's prompt" }, "site": "sender",
        "site_seq": 1, "hlc_ms": 1, "hlc_ctr": 0,
    });
    for (item, change) in [(json!("it-1"), change), (json!("it-1"), Value::Null)] {
        let refused = h
            .state
            .execute("sender", command(item, change))
            .await
            .unwrap_err();
        assert!(
            format!("{refused:?}").contains("keeps no tasks"),
            "{refused:?}"
        );
    }
    assert!(h.state.store().list_sessions(None).unwrap().is_empty());

    let session = h
        .state
        .execute("sender", command(Value::Null, Value::Null))
        .await
        .unwrap();
    assert_eq!(session["work_item_id"], Value::Null);
    assert_eq!(session["node_id"], "n1");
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
    let start = |channel: &str, model: Option<&str>| {
        let mut body = json!({
            "channel": channel,
            "phase": "plan",
            "initial_prompt": "Pick a model",
            "repo_path": "forge.invalid/o/r",
        });
        if let Some(model) = model {
            body["model"] = json!(model);
        }
        h.call("POST", "/api/sessions", Some(body))
    };

    // Named outright: refused on the channel whose sign-in lacks it.
    let (st, body) = start("personal", Some("codex/sol")).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let why = body["error"]["message"].as_str().unwrap();
    assert!(
        why.contains("codex/sol is not offered on channel personal")
            && why.contains("it lists luna")
            && why.contains("Name another"),
        "{why}"
    );
    let (st, body) = start("work", Some("codex/sol")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");

    // With nothing named, the node's list is walked past what the channel's
    // sign-in does not list.
    let (st, body) = start("personal", None).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    assert_eq!(body["model"], "codex/luna");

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
    let (st, body) = start("work", None).await;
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
    let (st, body) = start("work", Some("codex/anything")).await;
    assert_eq!(st, StatusCode::CREATED, "{body}");
}
