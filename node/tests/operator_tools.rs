//! The three ways an agent reaches the operator, and what each one is
//! allowed to cost. Reporting an issue is a draft the operator reads when
//! they like; a notification is a ping with a link; only a question stops the
//! agent and joins the queue of things waiting on a person. The separation is
//! the subject: none of the first two may pause a session, mark it blocked,
//! or be counted as something the operator owes an answer to.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tracon::{
    broker::Broker,
    config::Config,
    mcp::{wait::MAX_WAIT_SECS, CallContext, SessionAccess, Tools},
    session::Manager,
    store::{now_ms, PushSubscriptionRow, Store},
    stream::Bus,
};

/// A p256 public key and auth secret a browser would have registered.
const KEY: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

struct Rig {
    store: Arc<Store>,
    tools: Arc<Tools>,
    ctx: CallContext,
    /// The node's frame bus, where the notifier hears of a question.
    bus: Bus,
    /// The operator's API, where a draft is published or discarded.
    operator: axum::Router,
}

fn rig() -> Rig {
    rig_with(Config::default(), Broker::default().shared())
}

fn rig_with(cfg: Config, broker: tracon::broker::SharedBroker) -> Rig {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node("n1").unwrap();
    store.channel_put("personal", &[], "{}").unwrap();
    store
        .insert_session(&support::rows::session_row("s1", "n1", "personal"))
        .unwrap();
    let cfg = Arc::new(cfg);
    let bus = Bus::new();
    let tools = Arc::new(Tools {
        broker,
        cfg: cfg.clone(),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let manager = Manager::new(
        store.clone(),
        bus.clone(),
        cfg.clone(),
        "n1".into(),
        tools.clone(),
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let _ = tools.session.set(SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    let operator = tracon::http::router(tracon::http::api::AppState {
        manager,
        cfg,
        adapter: Arc::new(support::fake::FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: "n1".into(),
        tools: tools.clone(),
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    Rig {
        store,
        tools,
        ctx: CallContext::session("s1", "personal", "n1"),
        bus,
        operator,
    }
}

/// A rig whose node publishes to a stub of GitHub's API that records each
/// request it is sent (in `forge.requests`, a JSON line each) and answers an
/// issue's creation as issue 362.
async fn publishing_rig(name: &str) -> Rig {
    let dir = state::scratch(&format!("operator-{name}"));
    let log = dir.join("forge.requests");
    let stub = move |method: axum::http::Method, uri: axum::http::Uri, body: String| {
        let log = log.clone();
        async move {
            let sent: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let line = json!({ "method": method.as_str(), "path": uri.path(), "body": sent });
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log)
                .unwrap();
            writeln!(f, "{line}").unwrap();
            match (method.as_str(), uri.path()) {
                ("POST", "/repos/cosmicspork/tracon/issues") => (
                    axum::http::StatusCode::CREATED,
                    axum::Json(json!({
                        "number": 362, "title": sent["title"], "body": sent["body"],
                        "state": "open", "labels": [], "assignees": [],
                        "html_url": "https://github.test/cosmicspork/tracon/issues/362",
                    })),
                ),
                _ => (
                    axum::http::StatusCode::NOT_FOUND,
                    axum::Json(json!({ "message": "Not Found" })),
                ),
            }
        }
    };
    let app = axum::Router::new().route("/{*path}", axum::routing::any(stub));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    let broker = toml::from_str(&format!(
        r#"
        [credentials.gh]
        channels = ["personal"]
        [credentials.gh.env]
        GH_TOKEN = "brokered"
        GITHUB_API = "{base}"
    "#
    ))
    .unwrap();
    rig_with(Config::default(), Arc::new(broker))
}

impl Rig {
    async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
        self.tools.call(&self.ctx, name, &args).await
    }
    async fn draft(&self, ctx: &CallContext, title: &str) -> String {
        let out = self
            .tools
            .call(
                ctx,
                "report_issue",
                &json!({ "title": title, "expected": "e", "actual": "a" }),
            )
            .await
            .unwrap();
        out["issue_id"].as_str().unwrap().to_string()
    }
    fn state(&self) -> String {
        self.store.get_session("s1").unwrap().unwrap().state
    }
    fn kinds(&self) -> Vec<String> {
        self.store
            .events_after("s1", 0, 200)
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }
    /// A live device whose endpoint refuses the connection: the point is that
    /// an attempt is recorded, not that a phone lit up.
    fn subscribe(&self) {
        self.store
            .push_subscription_upsert(&PushSubscriptionRow {
                id: "dev-1".into(),
                session_hash: None,
                endpoint: "http://127.0.0.1:1/push/dev-1".into(),
                p256dh: KEY.into(),
                auth: AUTH.into(),
                user_agent: Some("test".into()),
                created_ms: now_ms(),
                last_ok_ms: None,
                fail_count: 0,
                last_error: None,
                last_error_ms: None,
            })
            .unwrap();
    }
}

/// Reporting is how the agent says something about tracon itself. It is not
/// how it says it is stuck: the draft lands, the operator reads it when they
/// like, and the session carries on without waiting for anyone.
#[tokio::test]
async fn reporting_an_issue_leaves_the_session_running_and_the_queue_empty() {
    state::isolate();
    let rig = rig();
    let out = rig
        .call(
            "report_issue",
            json!({
                "title": "the worktree lock outlived the session",
                "expected": "the lock is released at teardown",
                "actual": "the next session refused to start",
            }),
        )
        .await
        .unwrap();
    assert_eq!(out["state"], "draft");
    assert!(out["issue_id"].as_str().is_some_and(|id| !id.is_empty()));

    assert_eq!(rig.state(), "running", "a report is not a pause");
    assert!(
        rig.store.open_operator_questions().unwrap().is_empty(),
        "a report is not a question"
    );
    assert!(
        !rig.kinds()
            .iter()
            .any(|kind| kind == "session_paused" || kind == "state"),
        "a report must not move the session: {:?}",
        rig.kinds()
    );
    let drafts = rig.store.issue_drafts(false).unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].state, "draft");
    assert!(drafts[0].published_url.is_none());
}

/// A notification is delivered and recorded as a delivery, not filed as
/// something the operator owes an answer to.
#[tokio::test]
async fn notifying_records_a_delivery_and_never_a_question() {
    state::isolate();
    let rig = rig();
    rig.subscribe();
    let out = rig
        .call(
            "notify_operator",
            json!({ "title": "checks are green", "message": "ready whenever you are" }),
        )
        .await
        .unwrap();
    assert_eq!(out["deduplicated"], false);
    let id = out["notification_id"].as_str().unwrap().to_string();
    assert_eq!(
        rig.store.notification_attempts(&id).unwrap().len(),
        1,
        "the attempt on the subscribed device is recorded"
    );
    // The tool is honest about what an attempt proves, and says nothing about
    // an answer, because nothing is being asked.
    let receipt = out["receipt"].as_str().unwrap_or_default().to_lowercase();
    for phrasing in ["answer", "question", "reply"] {
        assert!(!receipt.contains(phrasing), "{receipt}");
    }

    assert!(
        rig.store.open_operator_questions().unwrap().is_empty(),
        "a notification is not a question"
    );
    assert_eq!(
        rig.store.session_operator_questions("s1").unwrap().len(),
        0,
        "and it does not show on the session as one either"
    );
    assert_eq!(rig.state(), "running", "a notification is not a pause");
}

/// A notification no device received says so: an empty list of attempts
/// read as a success when no device anywhere had been tried.
#[tokio::test]
async fn notifying_with_no_device_to_try_says_so() {
    state::isolate();
    let rig = rig();
    let out = rig
        .call(
            "notify_operator",
            json!({ "title": "checks are green", "message": "ready whenever you are" }),
        )
        .await
        .unwrap();
    let attempts = out["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1, "{out}");
    assert_eq!(attempts[0]["device_id"], "node:n1");
    assert_eq!(attempts[0]["outcome"], "no matching live device");
}

/// The regression that keeps the separation meaningful: asking really does
/// create a question, block the caller, and show up in the operator's queue.
#[tokio::test]
async fn asking_still_creates_a_question_that_waits_for_an_answer() {
    state::isolate();
    let rig = rig();
    let tools = rig.tools.clone();
    let ctx = rig.ctx.clone();
    let asking = tokio::spawn(async move {
        tools
            .call(
                &ctx,
                "ask_operator",
                &json!({ "request_id": "q-1", "question": "which remote should this push to?" }),
            )
            .await
    });

    let mut open = Vec::new();
    for _ in 0..200 {
        open = rig.store.open_operator_questions().unwrap();
        if !open.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(open.len(), 1, "asking queues a question");
    assert_eq!(open[0].prompt, "which remote should this push to?");
    assert!(!asking.is_finished(), "and the agent waits for the answer");

    rig.store
        .answer_operator_question(&open[0].id, "\"origin\"")
        .unwrap()
        .unwrap();
    let answered = tokio::time::timeout(Duration::from_secs(5), asking)
        .await
        .expect("the answer releases the caller")
        .unwrap()
        .unwrap();
    assert_eq!(answered["answer"], "origin");
    assert!(rig.store.open_operator_questions().unwrap().is_empty());
}

/// A question is something waiting on a person, so asking one tells the
/// notifier, which pushes it like an approval. Asking again with the same
/// request_id is the same question and is not news.
#[tokio::test]
async fn asking_tells_the_notifier_once() {
    state::isolate();
    let rig = rig();
    let mut frames = rig.bus.subscribe();
    let args = json!({ "request_id": "q-push", "question": "ship it?", "wait_secs": 0 });
    rig.call("ask_operator", args.clone()).await.unwrap();
    let waiting = loop {
        match tokio::time::timeout(Duration::from_secs(2), frames.recv()).await {
            Ok(Ok(tracon::stream::Frame::Questions { waiting })) => break waiting,
            Ok(Ok(_)) => continue,
            other => panic!("no questions frame: {other:?}"),
        }
    };
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].prompt, "ship it?");

    rig.call("ask_operator", args).await.unwrap();
    loop {
        match tokio::time::timeout(Duration::from_millis(200), frames.recv()).await {
            Ok(Ok(tracon::stream::Frame::Questions { .. })) => {
                panic!("a recovered question was announced again")
            }
            Ok(Ok(_)) => continue,
            _ => break,
        }
    }
}

/// A peer's question mirrored here, asked by its own external harness under
/// the same request_id, is not this node's: a local caller with no session
/// still gets a question of its own, and keeps getting that one, however
/// recent the peer's is.
#[tokio::test]
async fn a_peers_mirrored_question_never_answers_a_local_external_ask() {
    state::isolate();
    let rig = rig();
    rig.store.ensure_peer_node("n2").unwrap();
    let mut peer_session = support::rows::session_row("peer-ext", "n2", "personal");
    peer_session.harness_id = "external".into();
    rig.store.insert_session(&peer_session).unwrap();
    let mirrored = tracon::store::OperatorQuestionRow {
        id: "peer-question".into(),
        session_id: Some("peer-ext".into()),
        channel: "personal".into(),
        node_id: "n2".into(),
        request_key: Some("q-shared".into()),
        prompt: "the peer's question".into(),
        choices_json: "[]".into(),
        state: "unanswered".into(),
        answer_json: None,
        created_ms: now_ms() + 60_000,
        answered_ms: None,
    };
    assert!(rig
        .store
        .upsert_operator_question_mirror(&mirrored)
        .unwrap());

    let local = CallContext::external(None, "personal", "n1");
    let args = json!({ "request_id": "q-shared", "question": "ship it?", "wait_secs": 0 });
    let asked = rig
        .tools
        .call(&local, "ask_operator", &args)
        .await
        .expect("the local caller's own question");
    let own = asked["question_id"].as_str().unwrap().to_string();
    assert_ne!(own, "peer-question");
    let row = rig.store.operator_question(&own).unwrap().unwrap();
    assert_eq!(row.node_id, "n1");
    assert_eq!(row.session_id, None);
    assert_eq!(row.prompt, "ship it?");

    let again = rig
        .tools
        .call(&local, "ask_operator", &args)
        .await
        .expect("asking again finds the same question");
    assert_eq!(again["question_id"], own.as_str());
}

/// The agent that drafted an issue learns it was published, and as which
/// issue, from the node rather than by searching GitHub for its title.
#[tokio::test]
async fn a_published_draft_reports_its_issue_number_to_the_agent() {
    state::isolate();
    let rig = publishing_rig("published").await;
    let out = rig
        .call(
            "report_issue",
            json!({ "title": "drafts go quiet", "expected": "e", "actual": "a" }),
        )
        .await
        .unwrap();
    assert!(out["next"]
        .as_str()
        .unwrap()
        .contains("issue_report_status"));
    let id = out["issue_id"].as_str().unwrap().to_string();

    let pending = rig
        .call(
            "issue_report_status",
            json!({ "issue_id": id, "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(pending["state"], "draft", "{pending}");
    assert_eq!(pending["still_waiting"], true);

    let (status, published) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/publish"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{published}");

    let done = rig
        .call("issue_report_status", json!({ "issue_id": id }))
        .await
        .unwrap();
    assert_eq!(done["state"], "published", "{done}");
    assert_eq!(done["number"], 362);
    assert_eq!(
        done["url"],
        "https://github.test/cosmicspork/tracon/issues/362"
    );
    assert_eq!(done["title"], "drafts go quiet");
    assert_eq!(done["still_waiting"], false);
}

/// A draft its maker passes back by `issue_id` is replaced, keeping its id,
/// until the operator decides it; another caller's is not theirs to revise,
/// and a published or discarded one says which it was.
#[tokio::test]
async fn a_draft_is_revised_by_its_maker_until_it_is_decided() {
    state::isolate();
    let rig = publishing_rig("revised").await;
    let id = rig.draft(&rig.ctx, "drafts go quiet").await;
    let revised = rig
        .call(
            "report_issue",
            json!({ "issue_id": id, "title": "drafts go quiet after a restart",
                    "expected": "e2", "actual": "a2" }),
        )
        .await
        .unwrap();
    assert_eq!(revised["issue_id"], id.as_str());
    assert_eq!(revised["revised"], true);
    let row = rig.store.issue_draft(&id).unwrap().unwrap();
    assert_eq!(row.title, "drafts go quiet after a restart");
    assert!(row.body.contains("e2"), "{}", row.body);
    assert_eq!(
        rig.store.issue_drafts(false).unwrap().len(),
        1,
        "no second draft"
    );

    // Another session's draft is not this one's to revise.
    let other = CallContext::session("s2", "personal", "n1");
    let err = rig
        .tools
        .call(
            &other,
            "report_issue",
            &json!({ "issue_id": id, "title": "t", "expected": "e", "actual": "a" }),
        )
        .await
        .unwrap_err();
    assert!(err.contains("no draft"), "{err}");

    let (status, published) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/publish"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{published}");
    let sent = forge_received("revised");
    assert_eq!(sent[0]["body"]["title"], "drafts go quiet after a restart");
    let err = rig
        .call(
            "report_issue",
            json!({ "issue_id": id, "title": "t", "expected": "e", "actual": "a" }),
        )
        .await
        .unwrap_err();
    assert!(
        err.contains("already published as https://github.test/"),
        "{err}"
    );

    let gone = rig.draft(&rig.ctx, "a duplicate").await;
    assert!(rig
        .store
        .discard_issue_draft(&gone, Some("duplicate"))
        .unwrap());
    let err = rig
        .call(
            "report_issue",
            json!({ "issue_id": gone, "title": "t", "expected": "e", "actual": "a" }),
        )
        .await
        .unwrap_err();
    assert!(err.contains("was discarded (duplicate)"), "{err}");
}

/// Discarding is a decision the agent hears about, with the operator's
/// reason, and it ends the draft: nothing can publish it afterwards. A wait
/// already in progress returns as soon as it is made.
#[tokio::test]
async fn a_discarded_draft_tells_the_waiting_agent_why() {
    state::isolate();
    let rig = publishing_rig("discarded").await;
    let id = rig.draft(&rig.ctx, "a duplicate of something").await;

    let tools = rig.tools.clone();
    let ctx = rig.ctx.clone();
    let wait_id = id.clone();
    let waiting = tokio::spawn(async move {
        tools
            .call(&ctx, "issue_report_status", &json!({ "issue_id": wait_id }))
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished(), "an undecided draft is waited on");

    let (status, body) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/discard"),
        Some(json!({ "reason": "  already filed as #300  " })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let out = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the discard releases the wait")
        .unwrap()
        .unwrap();
    assert_eq!(out["state"], "discarded", "{out}");
    assert_eq!(out["reason"], "already filed as #300");

    let (status, _) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/publish"),
        None,
    )
    .await;
    assert_eq!(status, 409, "a discarded draft is not published");
    let (status, _) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/discard"),
        None,
    )
    .await;
    assert_eq!(status, 409, "and is not discarded twice");
    let (status, _) = support::http::call(
        &rig.operator,
        "POST",
        "/api/operator/issues/no-such-draft/discard",
        None,
    )
    .await;
    assert_eq!(status, 404);
}

/// The wait is bounded and says so, for one draft or several.
#[tokio::test]
async fn an_undecided_draft_is_still_waiting_after_a_short_wait() {
    state::isolate();
    let rig = rig();
    let first = rig.draft(&rig.ctx, "one").await;
    let second = rig.draft(&rig.ctx, "two").await;

    let started = std::time::Instant::now();
    let out = rig
        .call(
            "issue_report_status",
            json!({ "issue_id": first, "wait_secs": 1 }),
        )
        .await
        .unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(out["state"], "draft");
    assert_eq!(out["still_waiting"], true);

    let both = rig
        .call(
            "issue_report_status",
            json!({ "issue_ids": [first, second], "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(both["still_waiting"], true, "{both}");
    assert_eq!(both["issues"].as_array().unwrap().len(), 2);

    assert!(rig
        .call("issue_report_status", json!({}))
        .await
        .unwrap_err()
        .contains("issue_id"));
}

/// A draft is read back only by whoever drafted it: its session, or the
/// channel's external callers on the node that drafted it when there was no
/// session. Another channel's id reads as no draft at all.
#[tokio::test]
async fn another_callers_draft_is_refused() {
    state::isolate();
    let rig = rig();
    let work = CallContext::external(None, "work", "n1");
    let theirs = rig.draft(&work, "on the work channel").await;
    let status = |ctx: CallContext| {
        let tools = rig.tools.clone();
        let theirs = theirs.clone();
        async move {
            tools
                .call(
                    &ctx,
                    "issue_report_status",
                    &json!({ "issue_id": theirs, "wait_secs": 0 }),
                )
                .await
        }
    };

    let refused = status(rig.ctx.clone()).await.unwrap_err();
    assert!(refused.contains("no issue draft"), "{refused}");
    assert!(status(CallContext::external(None, "personal", "n1"))
        .await
        .is_err());
    assert!(
        status(CallContext::external(None, "work", "n2"))
            .await
            .is_err(),
        "the same channel on another node did not draft it"
    );
    let own = status(CallContext::external(Some("lane".into()), "work", "n1"))
        .await
        .unwrap();
    assert_eq!(own["state"], "draft", "{own}");

    let mine = rig.draft(&rig.ctx, "from the session").await;
    assert!(rig
        .tools
        .call(
            &work,
            "issue_report_status",
            &json!({ "issue_id": mine, "wait_secs": 0 }),
        )
        .await
        .is_err());
}

// ---------------------------------------------------------------------------
// A question outlives the call that asked it. An MCP client gives up on a
// call long before a person answers (Claude Code at five minutes, whatever
// its config says), so `ask_operator` returns inside the wait budget and
// `question_status` carries the wait, the way `review_status` does.
// ---------------------------------------------------------------------------

impl Rig {
    async fn answer(&self, id: &str, answer: &str) -> (axum::http::StatusCode, Value) {
        support::http::call(
            &self.operator,
            "POST",
            &format!("/api/operator/questions/{id}/answer"),
            Some(json!({ "answer": answer })),
        )
        .await
    }
}

/// Unanswered at the deadline, the call returns a handle; the question
/// stays in the queue, and an answer given after the call returned is read
/// by the next status call and by a retried ask alike.
#[tokio::test]
async fn an_unanswered_question_returns_a_handle_and_keeps_the_later_answer() {
    state::isolate();
    let rig = rig();
    let asked_at = std::time::Instant::now();
    let asked = rig
        .call(
            "ask_operator",
            json!({ "request_id": "q-late", "question": "ship it?", "wait_secs": 1 }),
        )
        .await
        .unwrap();
    assert!(asked_at.elapsed() < Duration::from_secs(3), "{asked}");
    assert_eq!(asked["state"], "unanswered", "{asked}");
    assert_eq!(asked["still_waiting"], true);
    assert_eq!(asked["request_id"], "q-late");
    assert!(asked["message"]
        .as_str()
        .unwrap()
        .contains("question_status"));
    let id = asked["question_id"].as_str().unwrap().to_string();
    let open = rig.store.open_operator_questions().unwrap();
    assert_eq!(open.len(), 1, "the card stays open after the call returned");
    assert_eq!(open[0].id, id);

    let waiting = rig
        .call(
            "question_status",
            json!({ "question_id": id, "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(waiting["state"], "unanswered", "{waiting}");
    assert_eq!(waiting["still_waiting"], true);

    let (status, body) = rig.answer(&id, "yes").await;
    assert_eq!(status, 200, "{body}");

    let answered = rig
        .call(
            "question_status",
            json!({ "question_id": id, "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(answered["state"], "answered", "{answered}");
    assert_eq!(answered["answer"]["text"], "yes");
    assert_eq!(answered["still_waiting"], false);

    // Asking again under the same request_id is the same question, answered.
    let again = rig
        .call(
            "ask_operator",
            json!({ "request_id": "q-late", "question": "ship it?", "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(again["question_id"], id.as_str());
    assert_eq!(again["answer"]["text"], "yes", "{again}");
    assert_eq!(rig.store.open_operator_questions().unwrap().len(), 0);
}

/// Nothing asked may hold a call past the wait budget, even when the
/// caller asks for longer or names no wait at all.
#[tokio::test(start_paused = true)]
async fn asking_never_blocks_past_the_wait_budget() {
    state::isolate();
    let rig = rig();
    for (request_id, wait) in [("q-default", None), ("q-long", Some(3600))] {
        let mut args = json!({ "request_id": request_id, "question": "which remote?" });
        if let Some(wait) = wait {
            args["wait_secs"] = json!(wait);
        }
        let started = tokio::time::Instant::now();
        let asked = rig.call("ask_operator", args).await.unwrap();
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_secs(MAX_WAIT_SECS)
                && waited < Duration::from_secs(MAX_WAIT_SECS + 2),
            "{request_id}: {waited:?}"
        );
        assert_eq!(asked["still_waiting"], true, "{asked}");

        let id = asked["question_id"].as_str().unwrap();
        let started = tokio::time::Instant::now();
        let status = rig
            .call(
                "question_status",
                json!({ "question_id": id, "wait_secs": 600 }),
            )
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(MAX_WAIT_SECS + 2));
        assert_eq!(status["still_waiting"], true, "{status}");
    }
}

/// A status call that is waiting returns as soon as the answer lands.
#[tokio::test]
async fn a_waiting_status_call_is_released_by_the_answer() {
    state::isolate();
    let rig = rig();
    let asked = rig
        .call(
            "ask_operator",
            json!({ "request_id": "q-wait", "question": "which remote?", "choices": ["origin", "fork"], "wait_secs": 0 }),
        )
        .await
        .unwrap();
    let id = asked["question_id"].as_str().unwrap().to_string();
    let tools = rig.tools.clone();
    let ctx = rig.ctx.clone();
    let waiting = {
        let id = id.clone();
        tokio::spawn(async move {
            tools
                .call(&ctx, "question_status", &json!({ "question_id": id }))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());
    let (status, body) = rig.answer(&id, "fork").await;
    assert_eq!(status, 200, "{body}");
    let answered = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the answer releases the wait")
        .unwrap()
        .unwrap();
    assert_eq!(answered["state"], "answered", "{answered}");
    // The single-field form picks the choice on a question that has them.
    assert_eq!(
        answered["answer"],
        json!({ "choice": "fork" }),
        "{answered}"
    );
}

impl Rig {
    async fn answer_with(&self, id: &str, body: Value) -> (axum::http::StatusCode, Value) {
        support::http::call(
            &self.operator,
            "POST",
            &format!("/api/operator/questions/{id}/answer"),
            Some(body),
        )
        .await
    }

    async fn ask_choices(&self, request_id: &str) -> String {
        let asked = self
            .call(
                "ask_operator",
                json!({ "request_id": request_id, "question": "retry?",
                        "choices": ["retry", "skip"], "wait_secs": 0 }),
            )
            .await
            .unwrap();
        asked["question_id"].as_str().unwrap().to_string()
    }

    async fn answer_of(&self, id: &str) -> Value {
        let read = self
            .call(
                "question_status",
                json!({ "question_id": id, "wait_secs": 0 }),
            )
            .await
            .unwrap();
        assert_eq!(read["state"], "answered", "{read}");
        read["answer"].clone()
    }
}

/// A question with choices still takes the operator's own words: beside a
/// choice, or instead of one. A choice must still be one that was offered.
#[tokio::test]
async fn a_question_with_choices_takes_free_text_too() {
    state::isolate();
    let rig = rig();

    let both = rig.ask_choices("q-both").await;
    let (status, body) = rig
        .answer_with(
            &both,
            json!({ "choice": "skip", "text": "  the key lands Monday " }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        rig.answer_of(&both).await,
        json!({ "choice": "skip", "text": "the key lands Monday" })
    );

    let text_only = rig.ask_choices("q-text").await;
    let (status, body) = rig
        .answer_with(
            &text_only,
            json!({ "choice": "", "text": "neither: ask Sam" }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        rig.answer_of(&text_only).await,
        json!({ "text": "neither: ask Sam" })
    );

    let refused = rig.ask_choices("q-refused").await;
    for (body, want) in [
        (json!({ "choice": "maybe", "text": "x" }), 422),
        (json!({ "choice": " ", "text": "" }), 400),
        (json!({}), 400),
        (json!({ "answer": "retry", "text": "x" }), 400),
        (json!({ "answer": "maybe" }), 422),
        (json!({ "text": "x".repeat(8 * 1024 + 1) }), 400),
    ] {
        let (status, reply) = rig.answer_with(&refused, body.clone()).await;
        assert_eq!(status.as_u16(), want, "{body} -> {reply}");
    }
    assert_eq!(
        rig.store.open_operator_questions().unwrap().len(),
        1,
        "a refused answer leaves the question open"
    );
}

/// Before an answer could carry both, a picked choice was stored as
/// `{text}`. It reads back as the choice it was; free text on a question
/// without choices stays text.
#[tokio::test]
async fn an_answer_stored_before_choice_and_text_reads_as_a_choice() {
    state::isolate();
    let rig = rig();
    let picked = rig.ask_choices("q-legacy").await;
    rig.store
        .answer_operator_question(&picked, r#"{"text":"retry"}"#)
        .unwrap()
        .unwrap();
    assert_eq!(rig.answer_of(&picked).await, json!({ "choice": "retry" }));

    let free = rig
        .call(
            "ask_operator",
            json!({ "request_id": "q-legacy-free", "question": "why?", "wait_secs": 0 }),
        )
        .await
        .unwrap();
    let free = free["question_id"].as_str().unwrap().to_string();
    rig.store
        .answer_operator_question(&free, r#"{"text":"retry"}"#)
        .unwrap()
        .unwrap();
    assert_eq!(rig.answer_of(&free).await, json!({ "text": "retry" }));
}

/// The client dropping the call (its timeout, a restart) takes nothing with
/// it: the question can still be answered, and the answer is still read.
#[tokio::test]
async fn a_dropped_ask_leaves_the_question_answerable() {
    state::isolate();
    let rig = rig();
    let tools = rig.tools.clone();
    let ctx = rig.ctx.clone();
    let asking = tokio::spawn(async move {
        tools
            .call(
                &ctx,
                "ask_operator",
                &json!({ "request_id": "q-drop", "question": "keep the old API?" }),
            )
            .await
    });
    let mut open = Vec::new();
    for _ in 0..200 {
        open = rig.store.open_operator_questions().unwrap();
        if !open.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(open.len(), 1);
    asking.abort();
    assert!(asking.await.unwrap_err().is_cancelled());

    let (status, body) = rig.answer(&open[0].id, "no").await;
    assert_eq!(status, 200, "{body}");
    let answered = rig
        .call(
            "question_status",
            json!({ "question_id": open[0].id, "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(answered["state"], "answered", "{answered}");
    assert_eq!(answered["answer"]["text"], "no");
}

/// Several questions wait together; a cancelled one is a decision with no
/// answer; another caller's question reads as none at all.
#[tokio::test]
async fn questions_wait_together_and_only_for_whoever_asked() {
    state::isolate();
    let rig = rig();
    let mut ids = Vec::new();
    for n in 0..2 {
        let asked = rig
            .call(
                "ask_operator",
                json!({ "request_id": format!("q-{n}"), "question": format!("question {n}"), "wait_secs": 0 }),
            )
            .await
            .unwrap();
        ids.push(asked["question_id"].as_str().unwrap().to_string());
    }
    let both = rig
        .call(
            "question_status",
            json!({ "question_ids": ids, "wait_secs": 0 }),
        )
        .await
        .unwrap();
    assert_eq!(both["still_waiting"], true, "{both}");
    assert_eq!(both["questions"].as_array().unwrap().len(), 2);

    let (status, body) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/questions/{}/cancel", ids[1]),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let decided = rig
        .call("question_status", json!({ "question_ids": ids }))
        .await
        .unwrap();
    assert_eq!(decided["still_waiting"], false, "{decided}");
    assert_eq!(decided["questions"][0]["state"], "unanswered");
    assert_eq!(decided["questions"][1]["state"], "cancelled");

    for other in [
        CallContext::session("s2", "personal", "n1"),
        CallContext::external(None, "personal", "n1"),
        CallContext::external(None, "work", "n1"),
    ] {
        let refused = rig
            .tools
            .call(
                &other,
                "question_status",
                &json!({ "question_id": ids[0], "wait_secs": 0 }),
            )
            .await
            .unwrap_err();
        assert!(refused.contains("no question"), "{refused}");
    }
    assert!(rig
        .call("question_status", json!({}))
        .await
        .unwrap_err()
        .contains("question_id"));
}

/// A question on this node's session, as an agent here would ask it.
fn question_on(store: &Store, id: &str, session_id: Option<&str>, node: &str) {
    store
        .insert_operator_question(&tracon::store::OperatorQuestionRow {
            id: id.into(),
            session_id: session_id.map(str::to_string),
            channel: "personal".into(),
            node_id: node.into(),
            request_key: Some(id.into()),
            prompt: "which remote?".into(),
            choices_json: r#"["origin","fork"]"#.into(),
            state: "unanswered".into(),
            answer_json: None,
            created_ms: now_ms(),
            answered_ms: None,
        })
        .unwrap();
}

fn relayed_answer(question_id: &str) -> proto::frame::Command {
    proto::frame::Command::AnswerQuestion {
        question_id: question_id.into(),
        choice: Some("fork".into()),
        text: None,
    }
}

/// An answer relayed from a peer is the owner's to take only from a member
/// of the question's channel, and only for a question asked on a session:
/// one with no session is answered where it was asked.
#[tokio::test]
async fn a_relayed_answer_from_outside_the_channel_or_to_a_sessionless_question_is_refused() {
    use tracon::mesh::forward::CommandExecutor;

    let h = support::harness::harness().await;
    for node in ["member", "outsider"] {
        h.store.ensure_peer_node(node).unwrap();
    }
    for (node, channel) in [
        ("n1", "personal"),
        ("member", "personal"),
        ("outsider", "work"),
    ] {
        h.store.node_channel_add(node, channel).unwrap();
    }
    h.store
        .insert_session(&support::rows::session_row("asked-here", "n1", "personal"))
        .unwrap();
    question_on(&h.store, "on-session", Some("asked-here"), "n1");
    question_on(&h.store, "no-session", None, "n1");

    let refusal = h
        .state
        .execute("outsider", relayed_answer("on-session"))
        .await
        .expect_err("a node outside the channel");
    assert!(refusal.contains("not a member"), "{refusal}");
    let refusal = h
        .state
        .execute("member", relayed_answer("no-session"))
        .await
        .expect_err("a question with no session");
    assert!(refusal.contains("no such operator question"), "{refusal}");
    for id in ["on-session", "no-session"] {
        assert_eq!(
            h.store.operator_question(id).unwrap().unwrap().state,
            "unanswered",
            "{id}"
        );
    }
}

/// A question mirrored here from the node that asked it is that node's to
/// answer: a relayed answer for it is refused here, not recorded on the copy.
#[tokio::test]
async fn a_relayed_answer_to_a_question_mirrored_from_another_node_is_refused() {
    use tracon::mesh::forward::CommandExecutor;

    let h = support::harness::harness().await;
    for node in ["member", "n2"] {
        h.store.ensure_peer_node(node).unwrap();
    }
    for node in ["n1", "member", "n2"] {
        h.store.node_channel_add(node, "personal").unwrap();
    }
    h.store
        .insert_session(&support::rows::session_row("asked-on-n2", "n2", "personal"))
        .unwrap();
    let mut mirrored = tracon::store::OperatorQuestionRow {
        id: "theirs".into(),
        session_id: Some("asked-on-n2".into()),
        channel: "personal".into(),
        node_id: "n2".into(),
        request_key: Some("theirs".into()),
        prompt: "which remote?".into(),
        choices_json: r#"["origin","fork"]"#.into(),
        state: "unanswered".into(),
        answer_json: None,
        created_ms: now_ms(),
        answered_ms: None,
    };
    assert!(h.store.upsert_operator_question_mirror(&mirrored).unwrap());

    for sender in ["member", "n2"] {
        let refusal = h
            .state
            .execute(sender, relayed_answer("theirs"))
            .await
            .expect_err(sender);
        assert!(
            refusal.contains("belongs to another node"),
            "{sender}: {refusal}"
        );
    }
    mirrored = h.store.operator_question("theirs").unwrap().unwrap();
    assert_eq!(mirrored.state, "unanswered");
    assert_eq!(mirrored.answer_json, None);
}

/// What the stub forge of [`publishing_rig`] was sent: each request's
/// method, path and JSON body.
fn forge_received(name: &str) -> Vec<Value> {
    let dir = std::path::PathBuf::from(std::env::var_os("TRACON_STATE_DIR").unwrap())
        .join("scratch")
        .join(format!("operator-{name}"));
    std::fs::read_to_string(dir.join("forge.requests"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// `report_issue` as `tools/list` hands it to the agent.
async fn report_issue_definition(rig: &Rig) -> Value {
    let res = rig
        .tools
        .handle(
            &rig.ctx,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .await
        .unwrap();
    res["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "report_issue")
        .cloned()
        .expect("report_issue is listed")
}

/// Three attachments whose JSON-escaping (quotes, newlines, backslashes)
/// makes their published form longer than their content.
fn three_attachments() -> Value {
    let content = "a \"quoted\" line\\with a backslash\n".repeat(40);
    json!([
        { "name": "one.log", "content": content },
        { "name": "two.log", "content": content },
        { "name": "three.log", "content": content },
    ])
}

/// Every limit the node checks is stated where the agent reads the tool: a
/// `maxLength` on each string, and the total and title limits in the
/// description, from the same constants.
#[tokio::test]
async fn report_issue_states_its_limits_in_its_schema() {
    use tracon::mcp::operator::*;
    state::isolate();
    let rig = rig();
    let def = report_issue_definition(&rig).await;
    let props = &def["inputSchema"]["properties"];
    assert_eq!(props["title"]["maxLength"], GITHUB_ISSUE_TITLE_MAX_CHARS);
    for key in [
        "expected",
        "actual",
        "reproduction",
        "versions",
        "errors",
        "recovery",
        "diagnosis",
    ] {
        assert_eq!(props[key]["maxLength"], REPORT_FIELD_MAX_CHARS, "{key}");
    }
    let item = &props["attachments"]["items"]["properties"];
    assert_eq!(item["name"]["maxLength"], REPORT_ATTACHMENT_NAME_MAX_CHARS);
    assert_eq!(item["content"]["maxLength"], REPORT_ATTACHMENT_MAX_CHARS);
    assert_eq!(props["attachments"]["maxItems"], MAX_ATTACHMENTS);
    let strings = props
        .as_object()
        .unwrap()
        .values()
        .chain(item.as_object().unwrap().values())
        .filter(|p| p["type"] == "string");
    for p in strings {
        assert!(p["maxLength"].is_u64(), "every string has a maxLength: {p}");
    }
    let description = def["description"].as_str().unwrap();
    assert!(description.contains("60,000 characters"), "{description}");
    assert!(description.contains("at most 256"), "{description}");
}

/// A long diagnosis uses the room the short fields leave: the 9,000-character
/// diagnosis refused on 2026-11-19 is accepted.
#[tokio::test]
async fn a_long_diagnosis_fits_when_the_other_fields_are_short() {
    state::isolate();
    let rig = rig();
    let out = rig
        .call(
            "report_issue",
            json!({
                "title": "a long diagnosis",
                "expected": "e",
                "actual": "a",
                "diagnosis": "d".repeat(9_000),
            }),
        )
        .await;
    assert_eq!(out.unwrap()["state"], "draft");
}

/// Each field is refused one character past its cap, naming the field, its
/// size and the cap; characters are counted, not bytes.
#[tokio::test]
async fn a_field_one_character_over_its_cap_is_refused_by_name() {
    use tracon::mcp::operator::*;
    state::isolate();
    let rig = rig();
    let report = |extra: Value| {
        let mut args = json!({ "title": "t", "expected": "e", "actual": "a" });
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };

    let err = rig
        .call(
            "report_issue",
            report(json!({ "diagnosis": "d".repeat(REPORT_FIELD_MAX_CHARS + 1) })),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "diagnosis is 60,001 characters; a field may be at most 60,000"
    );

    // A non-ASCII title is measured in characters, as GitHub measures it.
    let title = "é".repeat(GITHUB_ISSUE_TITLE_MAX_CHARS);
    assert!(rig
        .call("report_issue", report(json!({ "title": title })))
        .await
        .is_ok());
    let err = rig
        .call(
            "report_issue",
            report(json!({ "title": "é".repeat(GITHUB_ISSUE_TITLE_MAX_CHARS + 1) })),
        )
        .await
        .unwrap_err();
    assert_eq!(err, "title is 257 characters; GitHub allows 256");

    let at_cap = "é".repeat(REPORT_ATTACHMENT_MAX_CHARS);
    assert!(rig
        .call(
            "report_issue",
            report(json!({ "attachments": [{ "name": "x", "content": at_cap }] })),
        )
        .await
        .is_ok());
    let err = rig
        .call(
            "report_issue",
            report(json!({ "attachments": [{
                "name": "x.log",
                "content": "é".repeat(REPORT_ATTACHMENT_MAX_CHARS + 1),
            }] })),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "attachment x.log is 8,193 characters; an attachment may be at most 8,192"
    );
    let err = rig
        .call(
            "report_issue",
            report(json!({ "attachments": [{
                "name": "n".repeat(REPORT_ATTACHMENT_NAME_MAX_CHARS + 1),
                "content": "c",
            }] })),
        )
        .await
        .unwrap_err();
    assert!(
        err.starts_with("attachment name is 257 characters"),
        "{err}"
    );
}

/// The binding limit is the body as published, attachments pretty-printed
/// and JSON-escaped: a draft exactly at it is accepted and one character
/// more is refused with the total, the limit and the largest fields. The
/// accepted draft reaches the forge as exactly the body that was measured.
#[tokio::test]
async fn the_published_body_is_held_to_its_limit_and_sent_as_measured() {
    use tracon::mcp::operator::*;
    state::isolate();
    let rig = publishing_rig("at-the-limit").await;
    let args = |diagnosis: String| {
        json!({
            "title": "at the limit",
            "expected": "e",
            "actual": "a",
            "reproduction": "r".repeat(10_000),
            "diagnosis": diagnosis,
            "attachments": three_attachments(),
        })
    };
    // Measure the published body with a one-character diagnosis, then pad
    // the diagnosis (with two-byte characters) to land exactly on the limit.
    let probe = rig.call("report_issue", args("é".into())).await.unwrap();
    let probe = rig
        .store
        .issue_draft(probe["issue_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let attachments: Value = serde_json::from_str(&probe.attachments_json).unwrap();
    let measured = published_issue_body(&probe.body, &attachments, &probe.id)
        .chars()
        .count();
    let fill = 1 + REPORT_BODY_MAX_CHARS - measured;

    let err = rig
        .call("report_issue", args("é".repeat(fill + 1)))
        .await
        .unwrap_err();
    assert!(
        err.starts_with(
            "the published issue body would be 60,001 characters; the limit is 60,000. \
             Largest fields: diagnosis "
        ),
        "{err}"
    );
    assert!(err.contains("reproduction 10,000"), "{err}");

    let out = rig
        .call("report_issue", args("é".repeat(fill)))
        .await
        .unwrap();
    let id = out["issue_id"].as_str().unwrap().to_string();
    let stored = rig.store.issue_draft(&id).unwrap().unwrap();
    let attachments: Value = serde_json::from_str(&stored.attachments_json).unwrap();
    let expected = published_issue_body(&stored.body, &attachments, &stored.id);
    assert_eq!(expected.chars().count(), REPORT_BODY_MAX_CHARS);

    let (status, published) = support::http::call(
        &rig.operator,
        "POST",
        &format!("/api/operator/issues/{id}/publish"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{published}");
    // Through the one path that writes an issue, `issue_create`'s, to
    // tracon's repository.
    let sent = forge_received("at-the-limit");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["method"], "POST");
    assert_eq!(sent[0]["path"], "/repos/cosmicspork/tracon/issues");
    assert_eq!(sent[0]["body"]["title"], "at the limit");
    let body = sent[0]["body"]["body"].as_str().unwrap().to_string();
    assert_eq!(body, expected, "the forge is sent the measured body");
    assert!(body.chars().count() <= REPORT_BODY_MAX_CHARS);
    assert!(body.len() > REPORT_BODY_MAX_CHARS, "the body is multibyte");
}
