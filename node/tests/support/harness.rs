//! A node's operator and harness routers over an in-memory store and the
//! fake adapter: what the MCP-tool tests start from.

#![allow(dead_code)]

use std::sync::Arc;

use tracon::{
    broker::Broker, config::Config, http::api::AppState, mcp::Tools, session::Manager,
    store::Store, stream::Bus,
};

use super::fake::FakeAdapter;

pub struct Harness {
    pub harness: axum::Router,
    pub operator: axum::Router,
    pub store: Arc<Store>,
    pub manager: Manager,
    /// The tool surface behind both routers, and with it the working
    /// agreements. A test whose subject is what a tool *does*, rather than
    /// that it is asked, widens these the way `work_tools.rs` does.
    pub tools: Arc<Tools>,
    /// What the interface would be watching: tests that care about a live
    /// client, rather than a fresh page load, assert on these.
    pub bus: Bus,
    /// The state behind the routers, for a test that drives what the mesh
    /// would (`CommandExecutor`).
    pub state: AppState,
}

pub async fn harness() -> Harness {
    harness_with(Config::default()).await
}

pub async fn harness_with(cfg: Config) -> Harness {
    harness_on(cfg, Arc::new(tracon::runner::local::LocalBackend)).await
}

/// As `harness_with`, on a backend of the test's own: one that can build
/// images, say, which the local backend cannot.
pub async fn harness_on(cfg: Config, backend: Arc<dyn tracon::boundary::Backend>) -> Harness {
    harness_as(cfg, backend, "n1").await
}

/// As `harness_on`, for a node whose id is `node_id`: a real one, where a
/// test signs statements that name it.
pub async fn harness_as(
    cfg: Config,
    backend: Arc<dyn tracon::boundary::Backend>,
    node_id: &str,
) -> Harness {
    super::state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node(node_id).unwrap();
    let cfg = Arc::new(cfg);
    let tools = Arc::new(Tools {
        broker: Broker::default().shared(),
        cfg: cfg.clone(),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let bus = Bus::new();
    let manager = Manager::new(
        store.clone(),
        bus.clone(),
        cfg.clone(),
        node_id.into(),
        tools.clone(),
        Default::default(),
        backend,
    );
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    let state = AppState {
        manager: manager.clone(),
        cfg,
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: node_id.into(),
        tools: tools.clone(),
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    Harness {
        harness: tracon::http::harness_router(state.clone()),
        operator: tracon::http::router(state.clone()),
        state,
        store,
        manager,
        tools,
        bus,
    }
}

/// Leave `retain` to the operator, as any tool no rule names is: a call that
/// is asked, needs nothing set up, and whose effect is one memory.
pub fn ask_about_retain(h: &Harness) {
    for rule in h.tools.policy.write().rules.iter_mut() {
        rule.matches.retain(|name| name != "retain");
    }
}

/// What `retain` takes to keep `body`.
pub fn fact(body: &str) -> serde_json::Value {
    serde_json::json!({ "kind": "fact", "scope": "global", "body": body })
}

/// How many memories `retain` left on `channel` saying `body`.
pub fn retained(h: &Harness, channel: &str, body: &str) -> usize {
    let memories = h.store.memory_list(channel, None, 100).unwrap();
    memories.iter().filter(|m| m.body == body).count()
}
