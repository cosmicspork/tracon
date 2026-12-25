//! Retiring a harness without losing what it did.
//!
//! The OpenCode cutover removed the omp adapter, and tracon-agent's arrival
//! removed OpenCode's; a node that had run either still holds its sessions.
//! A store migration archives them read-only rather than deleting them:
//! harness identity, transcript, evidence and workspace are all kept, and
//! nothing relaunches a harness that is gone.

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
    store::{now_ms, PermissionRow, SessionRow, Store},
    stream::Bus,
};

use support::fake::FakeAdapter;

fn session_row(id: &str, harness: &str, state: &str) -> SessionRow {
    SessionRow {
        id: id.into(),
        node_id: "n1".into(),
        channel: "personal".into(),
        work_item_id: None,
        repo_path: "workspace://ws-1".into(),
        worktree_path: Some(format!("/state/workspaces/{id}")),
        branch: "feat/half-finished".into(),
        harness_id: harness.into(),
        harness_version: "18.0.4".into(),
        harness_agent: Some("oh-my-pi".into()),
        harness_found: Some("18.0.4".into()),
        harness_protocol: Some("acp/1".into()),
        harness_session_id: None,
        container_name: None,
        model: "m/a".into(),
        project_id: None,
        phase: "execute".into(),
        policy_version: None,
        review_id: None,
        budget_tokens: 1000,
        tokens_used: 400,
        cost_usd: None,
        context_used: None,
        context_size: None,
        state: state.into(),
        end_reason: None,
        last_error: None,
        turn_active: 0,
        draft: None,
        draft_updated_ms: None,
        created_ms: now_ms(),
        started_mono_ms: None,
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

fn pending_approval(id: &str, session_id: &str) -> PermissionRow {
    PermissionRow {
        id: id.into(),
        session_id: Some(session_id.into()),
        node_id: "n1".into(),
        rpc_id: 1,
        tool_call_id: None,
        title: "write src/main.rs".into(),
        kind: Some("edit".into()),
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now_ms() + 900_000,
    }
}

fn node_row(harness: &str, version: &str) -> tracon::store::NodeRow {
    tracon::store::NodeRow {
        id: "n1".into(),
        name: "test".into(),
        state: "ready".into(),
        failed_check: None,
        failed_detail: None,
        harness_id: harness.into(),
        harness_pinned: version.into(),
        harness_found: Some(version.into()),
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
    }
}

struct Harness {
    app: axum::Router,
    store: Arc<Store>,
}

impl Harness {
    /// A node serving `store`.
    async fn new(store: Store) -> Self {
        let store = Arc::new(store);
        let adapter: Arc<dyn tracon::adapter::HarnessAdapter> = Arc::new(FakeAdapter {
            tx: Arc::new(Mutex::new(None)),
            tokens: Arc::new(Mutex::new(100)),
        });
        let cfg = Arc::new(Config::default());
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
        let app = tracon::http::router(AppState {
            manager,
            cfg,
            adapter,
            node_id: "n1".into(),
            tools,
            mesh: None,
            auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
            enroll: Default::default(),
        });
        Self { app, store }
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(req).await
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, Value) {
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

/// A database `fill` writes, opened by the release that archives retired
/// sessions as an older one left it.
fn upgraded(fill: impl FnOnce(&Store)) -> Store {
    let path = tempfile::tempdir().unwrap().keep().join("node.db");
    let store = Store::open(&path).unwrap();
    store.put_node(&node_row("claude", "1")).unwrap();
    fill(&store);
    // What later migrations added, which the older release's store had not.
    store
        .conn()
        .execute_batch("ALTER TABLE session DROP COLUMN origin;")
        .unwrap();
    store
        .conn()
        .pragma_update(None, "user_version", ARCHIVES - 1)
        .unwrap();
    drop(store);
    Store::open(&path).unwrap()
}

/// The migration that archives them.
const ARCHIVES: i64 = 125;

/// The upgrade keeps everything a retired harness's session was; what it
/// loses is the ability to run. One that had not ended is ended, because the
/// process behind it is long gone, and its pending approvals are closed,
/// because nothing can answer them.
#[tokio::test]
async fn an_upgrade_archives_the_retired_harnesses_sessions_and_ends_them() {
    state::isolate();
    let store = upgraded(|store| {
        for (id, harness, state) in [
            ("ended", "omp", "closed"),
            ("waiting", "omp", "waiting_on_you"),
            ("running", "opencode", "running"),
            ("current", "claude", "running"),
        ] {
            store
                .insert_session(&session_row(id, harness, state))
                .unwrap();
        }
        for (id, session) in [("p1", "waiting"), ("p2", "current")] {
            store
                .insert_permission(&pending_approval(id, session))
                .unwrap();
        }
        store
            .append_event(&tracon::store::NewEvent {
                session_id: "waiting".into(),
                work_item_id: None,
                kind: "agent_text".into(),
                ref_id: None,
                payload: json!({ "text": "half way there" }),
                at_ms: now_ms(),
                mono_ms: 0,
            })
            .unwrap();
    });
    let mut export = Vec::new();
    let identity = tracon::mesh::identity::load_or_generate().unwrap().0;
    tracon::contract::export(&store, &identity, &Config::state_dir(), &mut export).unwrap();
    let h = Harness::new(store).await;

    let of = |id: &str| h.store.get_session(id).unwrap().unwrap();
    for id in ["ended", "waiting", "running"] {
        let row = of(id);
        assert_eq!(row.state, "closed", "{id}");
        assert!(row.legacy_ms.is_some() && row.archived_ms.is_some(), "{id}");
        // What produced the transcript, so it can still be read against it.
        assert_eq!(row.harness_version, "18.0.4");
        assert_eq!(row.harness_agent.as_deref(), Some("oh-my-pi"));
        assert_eq!(row.worktree_path, Some(format!("/state/workspaces/{id}")));
    }
    // One that had already ended keeps what it ended for, which is nothing.
    assert_eq!(of("ended").end_reason, None);
    assert_eq!(of("waiting").end_reason.as_deref(), Some("harness_retired"));
    assert_eq!(of("running").end_reason.as_deref(), Some("harness_retired"));
    let approval = h.store.get_permission("p1").unwrap().unwrap();
    assert_eq!(approval.state, "expired");
    assert!(
        approval
            .answer_option_id
            .as_deref()
            .unwrap_or_default()
            .contains("retired"),
        "the reason is visible on the card: {approval:?}"
    );

    // A session of a harness the node runs is untouched.
    let current = of("current");
    assert_eq!(current.state, "running");
    assert!(current.legacy_ms.is_none());
    let open: Vec<String> = h
        .store
        .open_permissions()
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(open, ["p2"]);

    // Its transcript still reads, and it is in the node's data export.
    let (status, events) = h.get("/api/sessions/waiting/events").await;
    assert_eq!(status, StatusCode::OK, "{events}");
    assert!(events.to_string().contains("half way there"), "{events}");
    let mut exported = false;
    tracon::contract::read(std::io::BufReader::new(&export[..]), |record| {
        exported |= record.to_string().contains("half way there");
    })
    .unwrap();
    assert!(exported, "the export has its transcript");
}

/// A retired harness's session is read-only for good, one that arrived after
/// the upgrade (mirrored from a peer) as much as one it archived. The refusal
/// says the harness is gone and what is kept.
#[tokio::test]
async fn a_retired_harnesss_session_refuses_to_be_put_back_to_work() {
    state::isolate();
    let store = upgraded(|store| {
        store
            .insert_session(&session_row("archived", "omp", "paused"))
            .unwrap();
    });
    let h = Harness::new(store).await;
    h.store
        .insert_session(&session_row("arrived", "opencode", "paused"))
        .unwrap();

    for id in ["archived", "arrived"] {
        for (route, body) in [
            ("prompt", json!({ "text": "go" })),
            ("resume", json!({})),
            ("budget", json!({ "budget_tokens": 5_000 })),
        ] {
            let route = format!("/api/sessions/{id}/{route}");
            let (status, answer) = h.post(&route, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{route}: {answer}");
            let message = answer["error"]["message"].as_str().unwrap_or_default();
            assert!(message.contains("was removed"), "{route}: {message}");
            assert!(message.contains("are kept"), "{route}: {message}");
            assert!(!message.contains("reopen"), "{route}: {message}");
        }
    }
}
