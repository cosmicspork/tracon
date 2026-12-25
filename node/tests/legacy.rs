//! Retiring a harness without losing what it did.
//!
//! The OpenCode cutover removed the omp adapter, and tracon-agent's arrival
//! removed OpenCode's; a node that had run either still holds its sessions.
//! They are archived read-only rather than deleted —
//! harness identity, transcript, evidence and workspace all kept — and the way
//! to carry one forward is a new session, never a relaunch of a harness that
//! is gone.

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

struct Harness {
    app: axum::Router,
    store: Arc<Store>,
}

impl Harness {
    async fn new(adapter: Arc<dyn tracon::adapter::HarnessAdapter>) -> Self {
        let store = Arc::new(Store::open_in_memory().unwrap());
        store
            .put_node(&tracon::store::NodeRow {
                id: "n1".into(),
                name: "test".into(),
                state: "ready".into(),
                failed_check: None,
                failed_detail: None,
                harness_id: adapter.id().into(),
                harness_pinned: adapter.pinned_version().into(),
                harness_found: Some(adapter.pinned_version().into()),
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

    async fn fake() -> Self {
        Self::new(Arc::new(FakeAdapter {
            tx: Arc::new(Mutex::new(None)),
            tokens: Arc::new(Mutex::new(100)),
        }))
        .await
    }

    async fn post(&self, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder().method("POST").uri(uri);
        let req = match body {
            Some(v) => req
                .header("content-type", "application/json")
                .body(Body::from(v.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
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

/// Everything the row was is kept; what it loses is the ability to run. A
/// session that had not ended is ended, because the process behind it is long
/// gone, and its pending approvals are closed, because nothing can answer
/// them.
#[tokio::test]
async fn archiving_the_retired_harness_keeps_the_sessions_and_ends_them() {
    state::isolate();
    let h = Harness::fake().await;
    let workspaces = Config::state_dir().join("workspaces");
    let here = |id: &str| workspaces.join(id).to_string_lossy().into_owned();
    std::fs::create_dir_all(here("legacy-1")).unwrap();
    std::fs::create_dir_all(here("legacy-2")).unwrap();
    let mut one = session_row("legacy-1", "omp", "closed");
    one.worktree_path = Some(here("legacy-1"));
    h.store.insert_session(&one).unwrap();
    let mut two = session_row("legacy-2", "omp", "waiting_on_you");
    two.worktree_path = Some(here("legacy-2"));
    h.store.insert_session(&two).unwrap();
    // Moved here from a peer: the path is the peer's.
    h.store
        .insert_session(&session_row("legacy-3", "opencode", "closed"))
        .unwrap();
    h.store
        .insert_session(&session_row("current", "claude", "running"))
        .unwrap();
    h.store
        .insert_permission(&pending_approval("p1", "legacy-2"))
        .unwrap();

    let (status, body) = h.post("/api/sessions/archive-legacy", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["harness"], "omp, opencode");
    assert_eq!(body["archived"], 3);
    assert_eq!(body["approvals_closed"], 1);
    assert_eq!(
        body["workspaces_retained"],
        json!([here("legacy-1"), here("legacy-2")]),
        "workspaces are retained, and the operator is told where they are"
    );
    assert_eq!(body["workspaces_elsewhere"], 1, "{body}");

    let one = h.store.get_session("legacy-1").unwrap().unwrap();
    assert!(one.legacy_ms.is_some());
    assert!(one.archived_ms.is_some());
    // The identity of the thing that produced the transcript, kept so the
    // transcript can still be read against it.
    assert_eq!(one.harness_id, "omp");
    assert_eq!(one.harness_version, "18.0.4");
    assert_eq!(one.harness_agent.as_deref(), Some("oh-my-pi"));
    assert_eq!(one.worktree_path, Some(here("legacy-1")));

    // A session that had already ended keeps what it ended for, which here is
    // nothing: saying the retirement ended it would be a plausible-looking lie
    // in the one place the operator goes to find out what happened.
    assert_eq!(one.state, "closed");
    assert_eq!(one.end_reason, None);

    // A session that had not ended is ended, with the reason on the row.
    let two = h.store.get_session("legacy-2").unwrap().unwrap();
    assert_eq!(two.state, "closed");
    assert_eq!(two.end_reason.as_deref(), Some("harness_retired"));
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
    assert!(h.store.open_permissions().unwrap().is_empty());

    // A session of the harness this node still runs is untouched.
    let current = h.store.get_session("current").unwrap().unwrap();
    assert_eq!(current.state, "running");
    assert!(current.legacy_ms.is_none());

    // Idempotent.
    let (_, again) = h.post("/api/sessions/archive-legacy", None).await;
    assert_eq!(again["archived"], 0);
}

/// The header names the harnesses the archived sessions ran, not every
/// retired one searched, and only the workspaces this node holds are listed
/// as kept: a session that moved between meshed nodes names a peer's path,
/// and one whose workspace has gone names nothing to keep.
#[tokio::test]
async fn the_report_names_what_was_archived_and_what_is_kept_here() {
    state::isolate();
    let h = Harness::fake().await;
    let workspaces = Config::state_dir().join("workspaces");
    let kept = workspaces.join("transfer-01a0ed2d");
    std::fs::create_dir_all(&kept).unwrap();
    let mut here = session_row("oc-here", "opencode", "closed");
    here.worktree_path = Some(kept.to_string_lossy().into_owned());
    h.store.insert_session(&here).unwrap();
    let mut gone = session_row("oc-gone", "opencode", "closed");
    gone.worktree_path = Some(workspaces.join("oc-gone").to_string_lossy().into_owned());
    h.store.insert_session(&gone).unwrap();
    let mut peer = session_row("oc-peer", "opencode", "closed");
    peer.worktree_path = Some("/home/jd/.local/state/tracon/workspaces/oc-peer".into());
    h.store.insert_session(&peer).unwrap();
    let mut climbing = session_row("oc-climbing", "opencode", "closed");
    climbing.worktree_path = Some(format!("{}/../../etc", kept.display()));
    h.store.insert_session(&climbing).unwrap();
    let mut none = session_row("oc-none", "opencode", "closed");
    none.worktree_path = None;
    h.store.insert_session(&none).unwrap();
    assert!(
        tracon::adapter::RETIRED.len() > 1,
        "several retired harnesses are searched"
    );

    let (status, body) = h.post("/api/sessions/archive-legacy", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["archived"], 5);
    assert_eq!(body["harness"], "opencode", "{body}");
    assert_eq!(
        body["workspaces_retained"],
        json!([kept.to_string_lossy()]),
        "{body}"
    );
    assert_eq!(body["workspaces_elsewhere"], 3, "{body}");

    // Nothing left: the reply names what was searched.
    let (_, again) = h.post("/api/sessions/archive-legacy", None).await;
    assert_eq!(again["archived"], 0);
    assert_eq!(again["harness"], tracon::adapter::RETIRED.join(", "));
}

/// Archiving a harness the node still runs would take every live session with
/// it. Refused by name rather than obeyed.
#[tokio::test]
async fn a_supported_harness_cannot_be_archived_as_legacy() {
    state::isolate();
    let h = Harness::fake().await;
    let (status, body) = h
        .post(
            "/api/sessions/archive-legacy",
            Some(json!({ "harness": "claude" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("still runs"),
        "{body}"
    );
}

/// A legacy session is read-only for good. The refusal names the way forward
/// rather than reading as a session that merely will not start.
#[tokio::test]
async fn a_legacy_session_refuses_to_be_put_back_to_work() {
    state::isolate();
    let h = Harness::fake().await;
    h.store
        .insert_session(&session_row("legacy-1", "omp", "paused"))
        .unwrap();
    h.post("/api/sessions/archive-legacy", None).await;

    for (route, body) in [
        (
            "/api/sessions/legacy-1/prompt",
            Some(json!({ "text": "go" })),
        ),
        ("/api/sessions/legacy-1/resume", Some(json!({}))),
        (
            "/api/sessions/legacy-1/budget",
            Some(json!({ "budget_tokens": 5_000 })),
        ),
    ] {
        let (status, answer) = h.post(route, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{route}: {answer}");
        let message = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("retired"), "{route}: {message}");
        assert!(message.contains("session reopen"), "{route}: {message}");
    }
}

/// Reopening is a new session, never the old one restarted: the legacy id
/// names a transcript a harness that is gone produced, and a second session
/// writing under it would make that transcript unreadable.
#[tokio::test]
async fn reopening_makes_a_new_session_with_the_workspace_and_the_lineage() {
    state::isolate();
    let adapter: Arc<dyn tracon::adapter::HarnessAdapter> =
        Arc::new(tracon::adapter::claude::ClaudeAdapter::new(
            tracon::adapter::claude::ClaudeAdapter::PINNED_VERSION,
        ));
    let h = Harness::new(adapter).await;
    h.store
        .insert_session(&session_row("legacy-1", "omp", "closed"))
        .unwrap();
    h.post("/api/sessions/archive-legacy", None).await;

    let (status, row) = h
        .post(
            "/api/sessions/legacy-1/reopen",
            Some(json!({ "harness": "claude" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let new_id = row["id"].as_str().unwrap().to_string();
    assert_ne!(new_id, "legacy-1", "the legacy id is never reused");
    assert_eq!(row["harness_id"], "claude");
    assert_eq!(row["parent_session"], "legacy-1");
    assert_eq!(row["continued_from"], "legacy-1");
    // The retained workspace and the branch it left off on.
    assert_eq!(row["repo_path"], "workspace://ws-1");
    assert_eq!(row["branch"], "feat/half-finished");

    // The handoff note is held as the session's draft until the harness takes
    // it, so it is on the row rather than only in a log line.
    let created = h.store.get_session(&new_id).unwrap().unwrap();
    let note = created.draft.unwrap_or_default();
    assert!(note.contains("legacy-1"), "{note}");
    assert!(note.contains("omp"), "{note}");
    assert!(
        note.contains("handed you what that session left"),
        "the handoff has to say what is carried over: {note}"
    );
    assert!(note.contains("feat/half-finished"), "{note}");

    // And the legacy session is exactly as it was: still there, still
    // read-only, still naming the harness that ran it.
    let old = h.store.get_session("legacy-1").unwrap().unwrap();
    assert!(old.legacy_ms.is_some());
    assert_eq!(old.harness_id, "omp");
    assert_eq!(old.state, "closed");
}

/// A session that was seeded from a checkout keeps its work in a volume under
/// its own id. Reopening it resumes that volume, as continuing one does,
/// rather than seeding the old branch name afresh from wherever the source
/// now is and leaving the old work behind.
#[tokio::test]
async fn reopening_a_session_seeded_from_a_checkout_resumes_its_own_workspace() {
    state::isolate();
    let adapter: Arc<dyn tracon::adapter::HarnessAdapter> =
        Arc::new(tracon::adapter::claude::ClaudeAdapter::new(
            tracon::adapter::claude::ClaudeAdapter::PINNED_VERSION,
        ));
    let h = Harness::new(adapter).await;
    let mut row = session_row("legacy-2", "omp", "closed");
    row.repo_path = "/state/repos/github.com/o/r".into();
    h.store.insert_session(&row).unwrap();
    h.post("/api/sessions/archive-legacy", None).await;

    let (status, row) = h
        .post(
            "/api/sessions/legacy-2/reopen",
            Some(json!({ "harness": "claude" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    assert_eq!(row["repo_path"], "workspace://legacy-2");
    assert_eq!(row["branch"], "feat/half-finished");
}

/// Either supported harness may be named: the node holds an image for each and
/// a session runs the one it names, whatever the node's default is. Only a
/// harness that does not exist is refused.
#[tokio::test]
async fn reopening_names_either_harness_and_refuses_an_unknown_one() {
    state::isolate();
    let adapter: Arc<dyn tracon::adapter::HarnessAdapter> =
        Arc::new(tracon::adapter::claude::ClaudeAdapter::new(
            tracon::adapter::claude::ClaudeAdapter::PINNED_VERSION,
        ));
    let h = Harness::new(adapter).await;
    h.store
        .insert_session(&session_row("legacy-1", "omp", "closed"))
        .unwrap();
    h.post("/api/sessions/archive-legacy", None).await;

    // The node's default is Claude Code; the other harness is still a valid
    // name.
    let (status, row) = h
        .post(
            "/api/sessions/legacy-1/reopen",
            Some(json!({ "harness": "native" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    assert_eq!(row["harness_id"], "native");

    // And a harness that does not exist at all is refused by name.
    let (status, body) = h
        .post(
            "/api/sessions/legacy-1/reopen",
            Some(json!({ "harness": "omp" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("no harness `omp`"));
}

/// The node will not start against the retired harness, and what it says is
/// the migration path rather than a list of adapter names.
#[test]
fn a_node_configured_for_the_retired_harness_refuses_to_start() {
    let mut cfg = Config::default();
    cfg.harness.id = "opencode".into();
    let error = match tracon::adapter::adapter_for(&cfg) {
        Ok(_) => panic!("the retired harness must not resolve to an adapter"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("was removed"), "{error}");
    assert!(error.contains("archive-legacy"), "{error}");
    assert!(error.contains("session reopen"), "{error}");
}
