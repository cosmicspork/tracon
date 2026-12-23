//! Schedules: a session start kept on the node that runs it, fired from
//! the housekeeping tick. What matters is that a run is an ordinary start
//! (refused in its own words, recorded as a failed run), that a schedule
//! missed while the node was down fires once, and that a schedule whose
//! runs keep failing stops.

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
        let mut cfg = Config::default();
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

const MODELS: &str = r#"[{"value":"m/a","name":"A"}]"#;

fn every_day() -> Value {
    json!({ "kind": "every", "unit": "day", "at": "09:00", "tz": "UTC" })
}

async fn add(h: &Harness, body: Value) -> Value {
    let (st, s) = h.call("POST", "/api/schedules", Some(body)).await;
    assert_eq!(st, StatusCode::CREATED, "{s}");
    s
}

/// Fire what is due and wait for the runs it started to have an answer.
async fn tick(h: &Harness, id: &str) -> Value {
    tracon::schedule::tick(&h.state.manager).await;
    for _ in 0..200 {
        let (st, s) = h.call("GET", &format!("/api/schedules/{id}"), None).await;
        if st != StatusCode::OK
            || !s["runs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["outcome"] == "starting")
        {
            return s;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("a run never got an answer");
}

fn make_due(h: &Harness, id: &str, at: i64) {
    let store = h.state.store();
    let mut row = store.get_schedule(id).unwrap().unwrap();
    row.next_due_ms = Some(at);
    store.update_schedule(&row).unwrap();
}

#[tokio::test]
async fn a_due_schedule_starts_an_ordinary_session_that_says_so() {
    state::isolate();
    let h = Harness::new(Some(MODELS)).await;
    let s = add(
        &h,
        json!({
            "channel": "personal",
            "start": { "prompt": "Check the links\nin docs/", "repo_path": "forge.invalid/o/r", "model": "m/a" },
            "rule": every_day(),
        }),
    )
    .await;
    let id = s["id"].as_str().unwrap();
    assert_eq!(s["name"], "Check the links");
    assert_eq!(s["describe"], "every day at 09:00 (UTC)");
    assert_eq!(s["overlap"], "skip");
    assert!(s["next_due_ms"].as_i64().unwrap() > now_ms());

    // Missed three times while the node was down: fired once, on start.
    let three_days_ago = now_ms() - 3 * 86_400_000;
    make_due(&h, id, three_days_ago);
    let s = tick(&h, id).await;
    let runs = s["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1, "{s}");
    assert_eq!(runs[0]["outcome"], "started", "{s}");
    assert_eq!(runs[0]["due_ms"], three_days_ago);
    assert!(s["next_due_ms"].as_i64().unwrap() > now_ms());

    let session = runs[0]["session_id"].as_str().unwrap();
    let events = h.state.store().events_after(session, 0, 500).unwrap();
    let said = events
        .iter()
        .find(|e| e.kind == "scheduled_start")
        .expect("the session records that a schedule started it");
    assert_eq!(said.payload["schedule_id"], id);
    assert_eq!(said.payload["rule"], "every day at 09:00 (UTC)");
    // And its row says what started it, so it gives its sandbox back
    // while it waits on the operator.
    let row = h.state.store().get_session(session).unwrap().unwrap();
    assert_eq!(row.started_by.as_deref(), Some("schedule"));
    assert_eq!(s["keep_sandbox"], false);

    // Due again while that run is still going: skipped, with why. (The
    // run's own session soon fails here, as `forge.invalid` cannot be
    // cloned, so the run is pointed at one that is still working.)
    let mut going = support::rows::session_row("going", "n1", "personal");
    going.state = "running".into();
    h.state.store().insert_session(&going).unwrap();
    h.state
        .store()
        .settle_schedule_run(
            runs[0]["id"].as_str().unwrap(),
            "started",
            Some("going"),
            None,
        )
        .unwrap();
    make_due(&h, id, now_ms() - 1000);
    let s = tick(&h, id).await;
    let runs = s["runs"].as_array().unwrap();
    assert_eq!(runs[0]["outcome"], "skipped", "{s}");
    assert!(runs[0]["detail"].as_str().unwrap().contains("still going"));
}

/// A run in the plan phase starts on its prompt: no task is made to hold it.
#[tokio::test]
async fn a_schedule_in_the_plan_phase_leaves_no_task() {
    state::isolate();
    let h = Harness::new(Some(MODELS)).await;
    let s = add(
        &h,
        json!({
            "channel": "personal",
            "start": { "prompt": "Plan the week", "repo_path": "forge.invalid/o/r",
                       "model": "m/a", "phase": "plan" },
            "rule": every_day(),
        }),
    )
    .await;
    let id = s["id"].as_str().unwrap();
    make_due(&h, id, now_ms() - 1);
    let s = tick(&h, id).await;
    assert_eq!(s["runs"][0]["outcome"], "started", "{s}");
    let session = s["runs"][0]["session_id"].as_str().unwrap();
    let row = h.state.store().get_session(session).unwrap().unwrap();
    assert_eq!(row.phase, "plan");
    assert_eq!(row.work_item_id, None);
    let items: i64 = h
        .state
        .store()
        .conn()
        .query_row("SELECT COUNT(*) FROM work_item", [], |r| r.get(0))
        .unwrap();
    assert_eq!(items, 0);
}

#[tokio::test]
async fn a_refused_start_is_a_failed_run_and_enough_of_them_pause_it() {
    state::isolate();
    // No model anywhere: the node refuses every start.
    let h = Harness::new(None).await;
    let s = add(
        &h,
        json!({
            "channel": "personal",
            "name": "Nightly audit",
            "start": { "prompt": "Audit dependencies", "repo_path": "forge.invalid/o/r" },
            "rule": every_day(),
            "overlap": "start",
            "pause_after": 2,
        }),
    )
    .await;
    let id = s["id"].as_str().unwrap();
    make_due(&h, id, now_ms() - 1000);
    let s = tick(&h, id).await;
    assert_eq!(s["runs"][0]["outcome"], "failed", "{s}");
    assert!(
        s["runs"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("no usable model"),
        "{s}"
    );
    assert!(s["runs"][0]["session_id"].is_null());
    assert!(s["paused"].is_null());

    make_due(&h, id, now_ms() - 1000);
    let s = tick(&h, id).await;
    assert_eq!(s["failures_in_a_row"], 2, "{s}");
    let reason = s["paused"]["reason"]
        .as_str()
        .expect("paused after two failures");
    assert!(reason.contains("2 failed runs in a row"), "{reason}");
    assert!(reason.contains("no usable model"), "{reason}");
    assert!(s["next_due_ms"].is_null());

    // Resumed: due again from now, not made up for.
    let (st, s) = h
        .call("POST", &format!("/api/schedules/{id}/resume"), None)
        .await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert!(s["paused"].is_null());
    assert!(s["next_due_ms"].as_i64().unwrap() > now_ms());
}

#[tokio::test]
async fn a_one_off_is_removed_once_it_has_run() {
    state::isolate();
    let h = Harness::new(Some(MODELS)).await;
    let s = add(
        &h,
        json!({
            "channel": "personal",
            "start": { "prompt": "Take a benchmark baseline", "repo_path": "forge.invalid/o/r", "model": "m/a" },
            "rule": { "kind": "once", "at_ms": now_ms() + 3_600_000 },
        }),
    )
    .await;
    let id = s["id"].as_str().unwrap();
    make_due(&h, id, now_ms() - 1000);
    tick(&h, id).await;
    let mut gone = false;
    for _ in 0..100 {
        let (st, _) = h.call("GET", &format!("/api/schedules/{id}"), None).await;
        if st == StatusCode::NOT_FOUND {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(gone, "a one-off is removed once its run has started");
    // Its run is kept, naming the session it started.
    let runs = h.state.store().schedule_runs(id, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, "started");
    assert!(runs[0].session_id.is_some());
}

#[tokio::test]
async fn a_schedule_that_could_never_run_is_refused_when_kept() {
    state::isolate();
    let h = Harness::new(Some(MODELS)).await;
    let cases = [
        (
            json!({ "kind": "every", "unit": "day", "at": "9am", "tz": "UTC" }),
            "not a time of day",
        ),
        (
            json!({ "kind": "every", "unit": "day", "at": "09:00", "tz": "Nowhere/Here" }),
            "not a time zone",
        ),
        (
            json!({ "kind": "every", "unit": "week", "at": "09:00", "tz": "UTC" }),
            "names its day",
        ),
        (
            json!({ "kind": "once", "at_ms": now_ms() - 86_400_000 }),
            "that time has passed",
        ),
    ];
    for (rule, words) in cases {
        let (st, body) = h
            .call(
                "POST",
                "/api/schedules",
                Some(json!({
                    "channel": "personal",
                    "start": { "prompt": "x", "repo_path": "forge.invalid/o/r" },
                    "rule": rule,
                })),
            )
            .await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let message = body["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(words), "{message}");
    }
    // An unknown field is named, not dropped.
    let (st, body) = h
        .call(
            "POST",
            "/api/schedules",
            Some(json!({
                "channel": "personal",
                "start": { "prompt": "x", "repo_path": "forge.invalid/o/r", "cron": "* * * * *" },
                "rule": every_day(),
            })),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("cron"), "{body}");
}

#[tokio::test]
async fn a_schedule_is_changed_paused_run_by_hand_and_removed() {
    state::isolate();
    let h = Harness::new(Some(MODELS)).await;
    let s = add(
        &h,
        json!({
            "channel": "personal",
            "start": { "prompt": "Weekly report", "repo_path": "forge.invalid/o/r", "model": "m/a" },
            "rule": every_day(),
        }),
    )
    .await;
    let id = s["id"].as_str().unwrap().to_string();
    let (st, s) = h
        .call(
            "PATCH",
            &format!("/api/schedules/{id}"),
            Some(json!({
                "rule": { "kind": "every", "unit": "week", "at": "17:30", "tz": "Europe/London", "on": "fri" },
                "start": { "budget_tokens": 500 },
                "keep_sandbox": true,
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!(s["keep_sandbox"], true);
    assert_eq!(s["describe"], "every Friday at 17:30 (Europe/London)");
    assert_eq!(s["start"]["budget_tokens"], 500);
    assert_eq!(s["start"]["prompt"], "Weekly report");

    let (_, s) = h
        .call("POST", &format!("/api/schedules/{id}/pause"), None)
        .await;
    assert_eq!(s["paused"]["reason"], "paused by the operator");
    assert!(s["next_due_ms"].is_null());

    // Run by hand while paused: it starts, and the rule stays paused.
    let (st, run) = h
        .call("POST", &format!("/api/schedules/{id}/run"), None)
        .await;
    assert_eq!(st, StatusCode::ACCEPTED, "{run}");
    assert_eq!(run["manual"], true);
    let s = tick(&h, &id).await;
    assert_eq!(s["runs"][0]["outcome"], "started", "{s}");
    assert!(s["paused"].is_object());

    let (st, _) = h
        .call("DELETE", &format!("/api/schedules/{id}"), None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (_, all) = h.call("GET", "/api/schedules", None).await;
    assert_eq!(all["schedules"], json!([]));
}
