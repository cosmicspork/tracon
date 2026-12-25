//! Following a published request on its forge: the first look is the
//! baseline, each later change is recorded on the submitting session and
//! named, and a request that closed is not read again.

#[path = "support/mod.rs"]
mod support;
use support::{harness::harness, rows::session_row};

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use tracon::broker::Credential;
use tracon::store::publication::PublicationBegin;
use tracon::store::ReviewRow;

/// The pull request the stub serves, and how many times it was read.
#[derive(Default)]
struct Forge {
    pr: Value,
    checks: Value,
    reads: usize,
    /// When set, the pull request is answered with GitHub's rate-limit 403,
    /// resetting at this epoch second.
    limited_until: Option<i64>,
    /// The merge commit's sha and its check runs, read after a merge.
    merge: Option<(String, Value)>,
    merge_reads: usize,
}

type Shared = Arc<Mutex<Forge>>;

async fn stub(base: &str, forge: Shared) {
    let pr = {
        let forge = forge.clone();
        move || {
            let forge = forge.clone();
            async move {
                use axum::response::IntoResponse;
                let mut f = forge.lock().unwrap();
                f.reads += 1;
                if let Some(reset) = f.limited_until {
                    return (
                        axum::http::StatusCode::FORBIDDEN,
                        [
                            ("x-ratelimit-remaining", "0".to_string()),
                            ("x-ratelimit-reset", reset.to_string()),
                        ],
                        Json(json!({ "message": "API rate limit exceeded" })),
                    )
                        .into_response();
                }
                Json(f.pr.clone()).into_response()
            }
        }
    };
    let checks = {
        let forge = forge.clone();
        move |axum::extract::Path(sha): axum::extract::Path<String>| {
            let forge = forge.clone();
            async move {
                let mut f = forge.lock().unwrap();
                match f.merge.clone() {
                    Some((merge, checks)) if merge == sha => {
                        f.merge_reads += 1;
                        Json(checks)
                    }
                    _ => Json(f.checks.clone()),
                }
            }
        }
    };
    let app = Router::new()
        .route("/repos/owner/name/pulls/7", get(pr))
        .route("/repos/owner/name/commits/{sha}/check-runs", get(checks))
        .route(
            "/repos/owner/name/pulls/7/reviews",
            get(|| async { Json(json!([])) }),
        );
    let l = tokio::net::TcpListener::bind(base).await.unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
}

fn review(node: &str) -> ReviewRow {
    let now = tracon::store::now_ms();
    ReviewRow {
        id: "r1".into(),
        session_id: Some("s1".into()),
        node_id: node.into(),
        channel: "personal".into(),
        kind: "pr".into(),
        title: "feat: the thing".into(),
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
        state: "published".into(),
        verdict_reason: None,
        publish_result: None,
        claimed_ms: None,
        created_ms: now,
        created_mono_ms: 0,
        resolved_mono_ms: None,
        updated_ms: now,
        checks_json: None,
        review_session_id: None,
        ai_verdict_json: None,
        revision_patch: None,
        lane: None,
        publication_failed: None,
        after: Vec::new(),
    }
}

fn set(forge: &Shared, draft: bool, state: &str, merged: bool, comments: u64, test: &str) {
    let mut f = forge.lock().unwrap();
    f.pr = json!({
        "number": 7, "title": "t", "state": state, "draft": draft, "merged": merged,
        "head": { "ref": "feat", "sha": "abc" }, "base": { "ref": "main" },
        "comments": comments, "html_url": "https://github.test/owner/name/pull/7",
    });
    f.checks = json!({ "check_runs": [
        { "name": "test", "status": "completed", "conclusion": test },
    ] });
}

#[tokio::test]
async fn a_published_request_is_followed_until_it_closes() {
    let h = harness().await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    drop(listener);
    let forge = Shared::default();
    set(&forge, true, "open", false, 0, "success");
    stub(&addr, forge.clone()).await;
    h.tools.broker.write().unwrap().put(
        "gh",
        Credential {
            env: BTreeMap::from([
                ("GH_TOKEN".to_string(), "t".to_string()),
                ("GITHUB_API".to_string(), format!("http://{addr}")),
            ]),
            channels: vec!["personal".to_string()],
            ..Credential::default()
        },
    );
    let node = h.manager.node_id().to_string();
    h.store
        .insert_session(&session_row("s1", &node, "personal"))
        .unwrap();
    h.store.insert_review(&review(&node)).unwrap();
    h.store
        .publication_begin(&PublicationBegin {
            id: "p1",
            review_id: "r1",
            revision_id: None,
            candidate_id: "c1",
            channel: "personal",
            node_id: &node,
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat",
            head_sha: "abc",
            instance: "i",
        })
        .unwrap();
    h.store
        .publication_opened("p1", "https://github.test/owner/name/pull/7")
        .unwrap();

    // What it already was is the baseline, not news.
    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    let baseline = h
        .store
        .latest_event_payload("s1", "forge_follow", "p1")
        .unwrap()
        .expect("the first look is recorded");
    assert_eq!(baseline["snapshot"]["draft"], true);

    set(&forge, false, "open", false, 2, "failure");
    let moved = tracon::follow::tick(&h.tools).await;
    assert_eq!(moved.len(), 1);
    assert_eq!(
        moved[0].changes,
        ["marked ready", "CI failed on `test`", "2 new comments"]
    );
    let recorded = h
        .store
        .latest_event_payload("s1", "forge_follow", "p1")
        .unwrap()
        .unwrap();
    assert_eq!(recorded["review_id"], "r1");
    assert_eq!(recorded["changes"][1], "CI failed on `test`");

    // Nothing new is nothing recorded.
    assert!(tracon::follow::tick(&h.tools).await.is_empty());

    set(&forge, false, "closed", true, 2, "success");
    let merged = tracon::follow::tick(&h.tools).await;
    assert_eq!(merged[0].changes, ["merged", "CI passed"]);
    let reads = forge.lock().unwrap().reads;
    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    assert_eq!(
        forge.lock().unwrap().reads,
        reads,
        "a closed request is not read again"
    );
}

async fn mcp(app: &axum::Router, sid: &str, token: &str, name: &str, args: Value) -> Value {
    use tower::ServiceExt;
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
    let req = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/mcp/{sid}"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(text).unwrap_or(json!({ "raw": text }))
}

const URL: &str = "https://github.test/owner/name/pull/7";

/// A forge serving PR 7 open, a session `s1` holding a new item, and its
/// review published as `p1`, carrying candidate `c1`, as approval leaves it.
async fn published_item() -> (
    support::harness::Harness,
    Shared,
    tracon_sync::work::WorkItem,
) {
    published_item_as(|_| {}).await
}

/// [`published_item`], with the review as `edit` leaves it.
async fn published_item_as(
    edit: impl FnOnce(&mut ReviewRow),
) -> (
    support::harness::Harness,
    Shared,
    tracon_sync::work::WorkItem,
) {
    let h = harness().await;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    drop(listener);
    let forge = Shared::default();
    set(&forge, false, "open", false, 0, "success");
    stub(&addr, forge.clone()).await;
    h.tools.broker.write().unwrap().put(
        "gh",
        Credential {
            env: BTreeMap::from([
                ("GH_TOKEN".to_string(), "t".to_string()),
                ("GITHUB_API".to_string(), format!("http://{addr}")),
            ]),
            channels: vec!["personal".to_string()],
            ..Credential::default()
        },
    );
    let node = h.manager.node_id().to_string();
    let item = tracon::corpus::work::create(
        &h.store,
        &h.bus,
        &node,
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Ship the thing".into(),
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
    let mut session = session_row("s1", &node, "personal");
    session.work_item_id = Some(item.id.clone());
    h.store.insert_session(&session).unwrap();
    let mut row = review(&node);
    edit(&mut row);
    h.store.insert_review(&row).unwrap();
    open_publication(&h, "p1", "c1");
    (h, forge, item)
}

/// A publication of review `r1` that opened PR 7, and the item marked
/// published with its candidate, as approving it does.
fn open_publication(h: &support::harness::Harness, id: &str, candidate: &str) {
    open_publication_at(h, id, candidate, "abc")
}

/// [`open_publication`] of the revision at `head`.
fn open_publication_at(h: &support::harness::Harness, id: &str, candidate: &str, head: &str) {
    let node = h.manager.node_id().to_string();
    h.store
        .publication_begin(&PublicationBegin {
            id,
            review_id: "r1",
            revision_id: None,
            candidate_id: candidate,
            channel: "personal",
            node_id: &node,
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat",
            head_sha: head,
            instance: "i",
        })
        .unwrap();
    h.store.publication_opened(id, URL).unwrap();
    let item = h
        .store
        .get_session("s1")
        .unwrap()
        .unwrap()
        .work_item_id
        .unwrap();
    tracon::corpus::work::record_published(&h.store, &h.bus, &node, &item, URL, candidate).unwrap();
}

/// A plain coding task ends at merge: published, it reads as waiting on the
/// merge (to the work views and to agents); merged, it closes and the
/// session holding it is told, with no step left for the operator.
#[tokio::test]
async fn a_merge_closes_the_task_it_published() {
    let (h, forge, item) = published_item().await;
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;

    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    let open = h.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(open.state, "open", "publishing does not close it");
    assert_eq!(open.change_state.as_deref(), Some("published"));
    assert_eq!(open.change_url.as_deref(), Some(URL));
    assert_eq!(open.landing(), Some(tracon_sync::work::Landing::Merge));

    // The agent reads the published-but-unmerged state.
    let shown = mcp(&h.harness, "s1", &token, "work_show", json!({})).await;
    assert!(shown.get("acceptance").is_none(), "{shown}");
    assert!(shown["change"].get("accepted").is_none(), "{shown}");
    assert_eq!(shown["change"]["url"], URL, "{shown}");
    assert_eq!(shown["change"]["state"], "published", "{shown}");
    assert_eq!(shown["change"]["awaiting"], "merge", "{shown}");
    let listed = mcp(
        &h.harness,
        "s1",
        &token,
        "work_list",
        json!({ "state": "published" }),
    )
    .await;
    assert_eq!(listed["items"][0]["id"], item.id, "{listed}");
    assert_eq!(
        listed["items"][0]["change"]["awaiting"], "merge",
        "{listed}"
    );
    // And so does the operator's ledger.
    let (_, v) = support::http::call(&h.operator, "GET", "/api/work?channel=personal", None).await;
    assert_eq!(v["items"][0]["change_state"], "published", "{v}");

    set(&forge, false, "closed", true, 0, "success");
    tracon::follow::tick(&h.tools).await;
    let closed = h.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(closed.state, "closed", "the merge closed it");
    assert_eq!(closed.change_state.as_deref(), Some("merged"));
    assert_eq!(closed.closed_by_session, None);
    let said: Vec<String> = h
        .store
        .events_after("s1", 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(said.iter().any(|k| k == "work_closed"), "{said:?}");
}

/// The state and end reason `id` has.
fn ended(h: &support::harness::Harness, id: &str) -> (String, Option<String>) {
    let row = h.store.get_session(id).unwrap().unwrap();
    (row.state, row.end_reason)
}

fn suspend(h: &support::harness::Harness, id: &str) {
    h.store
        .conn()
        .execute("UPDATE session SET state = 'suspended' WHERE id = ?1", [id])
        .unwrap();
}

/// A merge ends the session holding the item it closes, as `merged` rather
/// than as an operator's close.
#[tokio::test]
async fn a_merge_ends_the_session_holding_its_task() {
    let (h, forge, _) = published_item().await;
    suspend(&h, "s1");
    tracon::follow::tick(&h.tools).await;
    assert_eq!(ended(&h, "s1"), ("suspended".into(), None));

    set(&forge, false, "closed", true, 0, "success");
    tracon::follow::tick(&h.tools).await;
    assert_eq!(ended(&h, "s1"), ("closed".into(), Some("merged".into())));
}

/// With no item, the session carrying the work now ends: the last that
/// continued the one that published, never a fork or a child of it. Another
/// review of that work still open keeps it.
#[tokio::test]
async fn a_merge_ends_the_last_session_of_its_lineage() {
    for other_open in [false, true] {
        let (h, forge, item) = published_item().await;
        let node = h.manager.node_id().to_string();
        h.store
            .conn()
            .execute(
                "UPDATE session SET work_item_id = NULL, state = 'closed',
                    end_reason = 'continued' WHERE id = 's1'",
                [],
            )
            .unwrap();
        let mut next = session_row("s2", &node, "personal");
        next.continued_from = Some("s1".into());
        let mut fork = session_row("fork", &node, "personal");
        fork.forked_from = Some("s1".into());
        let mut child = session_row("child", &node, "personal");
        child.parent_session = Some("s1".into());
        for row in [&next, &fork, &child] {
            h.store.insert_session(row).unwrap();
            suspend(&h, &row.id);
        }
        if other_open {
            let mut second = review(&node);
            second.id = "r2".into();
            second.session_id = Some("s2".into());
            second.state = "new".into();
            h.store.insert_review(&second).unwrap();
        }
        tracon::follow::tick(&h.tools).await;
        set(&forge, false, "closed", true, 0, "success");
        tracon::follow::tick(&h.tools).await;

        let want = if other_open {
            ("suspended".to_string(), None)
        } else {
            ("closed".to_string(), Some("merged".to_string()))
        };
        assert_eq!(ended(&h, "s2"), want, "another review open: {other_open}");
        assert_eq!(ended(&h, "fork"), ("suspended".into(), None));
        assert_eq!(ended(&h, "child"), ("suspended".into(), None));
        assert_eq!(ended(&h, "s1").1.as_deref(), Some("continued"));
        let _ = item;
    }
}

/// `work_update` no longer takes `acceptance`: a call that still passes it
/// is refused naming the argument, and changes nothing.
#[tokio::test]
async fn work_update_with_acceptance_is_refused() {
    let (h, _forge, item) = published_item().await;
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        "work_update",
        json!({ "id": item.id, "acceptance": "operator", "title": "Renamed" }),
    )
    .await;
    let said = v.to_string();
    assert!(said.contains("`acceptance`"), "{v}");
    assert!(said.contains("closes when its change merges"), "{v}");
    let now = h.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(now.title, "Ship the thing", "nothing changed");
}

/// A task an older release left open after its merge, waiting on the
/// operator's acceptance, is closed as the node starts, and the session
/// holding it ends with the reason; one whose change is still open stays
/// open and closes when it merges.
#[tokio::test]
async fn a_task_left_waiting_on_acceptance_after_its_merge_closes_at_start() {
    let (h, _forge, item) = published_item().await;
    let node = h.manager.node_id().to_string();
    let still_open = tracon::corpus::work::create(
        &h.store,
        &h.bus,
        &node,
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "Not merged yet".into(),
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
    // As an older release left them: set to need acceptance, one merged.
    h.store
        .conn()
        .execute(
            "UPDATE work_item SET acceptance = 'operator', change_state = 'merged' WHERE id = ?1",
            [&item.id],
        )
        .unwrap();
    h.store
        .conn()
        .execute(
            "UPDATE work_item SET acceptance = 'operator', change_url = ?2,
                 change_state = 'published' WHERE id = ?1",
            [&still_open.id, URL],
        )
        .unwrap();

    tracon::lifecycle::close_merged(&h.manager).await;
    let closed = h.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(closed.state, "closed");
    let said: Vec<String> = h
        .store
        .events_after("s1", 0, 500)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(said.iter().any(|k| k == "work_closed"), "{said:?}");
    assert_eq!(
        h.store.work_get(&still_open.id).unwrap().unwrap().state,
        "open",
        "its change has not merged"
    );
    // Run again, nothing changes.
    tracon::lifecycle::close_merged(&h.manager).await;
    assert_eq!(h.store.work_get(&item.id).unwrap().unwrap().state, "closed");
}

/// PR 7 open at `head`, with the check runs given (each `(name, conclusion,
/// the commit it ran on)`), mergeable or not.
fn set_head(forge: &Shared, head: &str, mergeable: Option<bool>, runs: &[(&str, &str, &str)]) {
    let mut f = forge.lock().unwrap();
    f.pr = json!({
        "number": 7, "title": "t", "state": "open", "draft": false, "merged": false,
        "mergeable": mergeable,
        "head": { "ref": "feat", "sha": head }, "base": { "ref": "main" },
        "comments": 0, "html_url": URL,
    });
    f.checks = json!({ "check_runs": runs.iter().map(|(name, conclusion, sha)| json!({
        "name": name, "status": "completed", "conclusion": conclusion, "head_sha": sha,
    })).collect::<Vec<_>>() });
}

#[tokio::test]
async fn the_head_and_conflict_state_are_recorded_and_ci_is_tied_to_the_head() {
    let (h, forge, _) = published_item().await;
    set_head(&forge, "abc", Some(true), &[("test", "failure", "abc")]);
    assert!(
        tracon::follow::tick(&h.tools).await.is_empty(),
        "the baseline"
    );
    let seen = h
        .store
        .latest_event_payload("s1", "forge_follow", "p1")
        .unwrap()
        .unwrap();
    assert_eq!(seen["published_sha"], "abc");
    assert_eq!(seen["snapshot"]["head_sha"], "abc");
    assert_eq!(seen["snapshot"]["checks_sha"], "abc");
    assert_eq!(seen["snapshot"]["conflicts"], false);
    assert_eq!(seen["snapshot"]["checks"]["test"], "failed");

    // New commits, and the forge still answers with the old head's run:
    // that result is stale, never the change's state.
    set_head(&forge, "def", None, &[("test", "failure", "abc")]);
    let moved = tracon::follow::tick(&h.tools).await;
    assert_eq!(moved[0].changes, ["new commits"]);
    let seen = h
        .store
        .latest_event_payload("s1", "forge_follow", "p1")
        .unwrap()
        .unwrap();
    assert_eq!(seen["snapshot"]["head_sha"], "def");
    assert_eq!(seen["published_sha"], "abc", "what the node published");
    assert_eq!(seen["snapshot"]["checks"], json!({}), "{seen}");
    assert_eq!(seen["snapshot"]["stale_checks"]["test"], "failed");

    // The same check failing again, now on the new head, is news; so is a
    // conflict with the base.
    set_head(&forge, "def", Some(false), &[("test", "failure", "def")]);
    let failed = tracon::follow::tick(&h.tools).await;
    assert_eq!(
        failed[0].changes,
        ["CI failed on `test`", "conflicts with its base"]
    );
    let (_, review) = support::http::call(&h.operator, "GET", "/api/reviews/r1", None).await;
    assert_eq!(review["forge_state"]["head_sha"], "def", "{review}");
    assert_eq!(review["forge_state"]["conflicts"], true, "{review}");
}

#[tokio::test]
async fn a_resubmitted_review_is_followed_once() {
    let (h, forge, _) = published_item().await;
    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    // Resubmitted and published again: the same pull request.
    open_publication(&h, "p2", "c2");
    let reads = forge.lock().unwrap().reads;
    assert!(
        tracon::follow::tick(&h.tools).await.is_empty(),
        "what was seen before the resubmission is still the baseline"
    );
    assert_eq!(forge.lock().unwrap().reads, reads + 1, "one read per tick");
    assert!(h
        .store
        .latest_event_payload("s1", "forge_follow", "p2")
        .unwrap()
        .is_none());

    set(&forge, false, "open", false, 1, "success");
    let moved = tracon::follow::tick(&h.tools).await;
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].publication_id, "p2");
    assert_eq!(moved[0].changes, ["1 new comment"]);
    assert_eq!(forge.lock().unwrap().reads, reads + 2);
}

#[tokio::test]
async fn a_rate_limited_read_pauses_following_on_that_host_until_the_reset() {
    let (h, forge, _) = published_item().await;
    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    let reset_secs = tracon::store::now_ms() / 1000 + 2;
    forge.lock().unwrap().limited_until = Some(reset_secs);
    let reads = forge.lock().unwrap().reads;

    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    assert_eq!(forge.lock().unwrap().reads, reads + 1);
    let now = tracon::store::now_ms();
    assert_eq!(
        tracon::follow::paused_until("github.test", now),
        Some(reset_secs * 1000)
    );
    let (_, review) = support::http::call(&h.operator, "GET", "/api/reviews/r1", None).await;
    assert_eq!(
        review["forge_state"]["paused_until_ms"],
        reset_secs * 1000,
        "{review}"
    );

    // Paused: the host is not asked again before its reset.
    forge.lock().unwrap().limited_until = None;
    set(&forge, false, "open", false, 3, "success");
    assert!(tracon::follow::tick(&h.tools).await.is_empty());
    assert_eq!(
        forge.lock().unwrap().reads,
        reads + 1,
        "not read while paused"
    );

    tokio::time::sleep(std::time::Duration::from_millis(
        (reset_secs * 1000 - tracon::store::now_ms() + 50).max(0) as u64,
    ))
    .await;
    let moved = tracon::follow::tick(&h.tools).await;
    assert_eq!(moved[0].changes, ["3 new comments"]);
    assert_eq!(
        tracon::follow::paused_until("github.test", tracon::store::now_ms()),
        None
    );
}

/// The `ci_follow_up` events recorded on `s1`, oldest first.
fn follow_ups(h: &support::harness::Harness) -> Vec<Value> {
    h.store
        .events_after("s1", 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "ci_follow_up")
        .map(|e| e.payload)
        .collect()
}

/// A failed check on the revision the node published is handed back to the
/// session that made it, on a channel that asks for it: once per head, up to
/// the channel's cap, never for a failure on another commit, and not once
/// the operator stops it. A session that cannot be brought back has why
/// recorded, and the change waits on the operator.
#[tokio::test]
async fn a_failed_check_on_the_published_revision_is_followed_up_up_to_the_cap() {
    let (h, forge, _) = published_item().await;
    set_head(&forge, "abc", Some(true), &[("test", "success", "abc")]);
    assert!(
        tracon::follow::tick(&h.tools).await.is_empty(),
        "the baseline"
    );

    // Off by default: a failure is reported and nothing else.
    set_head(&forge, "abc", Some(true), &[("test", "failure", "abc")]);
    tracon::follow::tick(&h.tools).await;
    assert!(follow_ups(&h).is_empty());

    let keyring = h
        .store
        .channel_get("personal")
        .unwrap()
        .map(|c| c.keyring)
        .unwrap_or_default();
    h.store
        .channel_put("personal", &keyring, r#"{"follow_up":{"ci":true,"max":1}}"#)
        .unwrap();
    // A check still running holds it until the run settles.
    set_head(
        &forge,
        "abc",
        Some(true),
        &[("test", "failure", "abc"), ("lint", "pending", "abc")],
    );
    {
        let mut f = forge.lock().unwrap();
        f.checks["check_runs"][1]["status"] = json!("in_progress");
        f.checks["check_runs"][1]["conclusion"] = Value::Null;
    }
    tracon::follow::tick(&h.tools).await;
    assert!(follow_ups(&h).is_empty());

    set_head(&forge, "abc", Some(true), &[("test", "failure", "abc")]);
    tracon::follow::tick(&h.tools).await;
    let made = follow_ups(&h);
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0]["checks"], json!(["test"]));
    assert_eq!(made[0]["sha"], "abc");
    assert_eq!(made[0]["count"], 1);
    assert_eq!(made[0]["max"], 1);
    // `s1` is a row with no harness behind it: it cannot be prompted, and
    // the change waits on the operator, saying why.
    assert_eq!(made[0]["outcome"], "refused", "{made:?}");
    assert!(made[0]["reason"].as_str().unwrap().contains("prompted"));
    let row = h.store.follow_up("r1").unwrap().unwrap();
    assert_eq!(row.count, 1);
    assert_eq!(row.last_sha.as_deref(), Some("abc"));

    // The same failure, read again: not followed up twice.
    set_head(&forge, "abc", Some(false), &[("test", "failure", "abc")]);
    tracon::follow::tick(&h.tools).await;
    assert_eq!(follow_ups(&h).len(), 1);

    // New commits the node did not publish fail: nothing.
    set_head(&forge, "def", Some(true), &[("test", "failure", "def")]);
    tracon::follow::tick(&h.tools).await;
    assert_eq!(follow_ups(&h).len(), 1);

    // The revision published after it fails too: the cap is reached, and
    // said once.
    open_publication_at(&h, "p2", "c2", "def");
    set_head(&forge, "def", Some(false), &[("test", "failure", "def")]);
    tracon::follow::tick(&h.tools).await;
    set_head(&forge, "def", Some(true), &[("test", "failure", "def")]);
    tracon::follow::tick(&h.tools).await;
    let made = follow_ups(&h);
    assert_eq!(made.len(), 2, "{made:?}");
    assert_eq!(made[1]["outcome"], "capped");

    let (_, review) = support::http::call(&h.operator, "GET", "/api/reviews/r1", None).await;
    assert_eq!(review["follow_up"]["on"], true, "{review}");
    assert_eq!(review["follow_up"]["count"], 1, "{review}");
    assert!(review["follow_up"]["capped_ms"].is_i64(), "{review}");
    assert_eq!(review["forge_state"]["published_sha"], "def", "{review}");
    assert_eq!(
        review["forge_state"]["checks"]["test"], "failed",
        "{review}"
    );

    // Stopped by the operator: nothing more, whatever fails.
    let (status, view) = support::http::call(
        &h.operator,
        "POST",
        "/api/reviews/r1/follow-up",
        Some(json!({ "stop": true })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{view}");
    assert!(view["stopped_ms"].is_i64(), "{view}");
    h.store
        .channel_put("personal", &keyring, r#"{"follow_up":{"ci":true,"max":5}}"#)
        .unwrap();
    open_publication_at(&h, "p3", "c3", "fed");
    set_head(&forge, "fed", Some(true), &[("test", "failure", "fed")]);
    tracon::follow::tick(&h.tools).await;
    assert_eq!(follow_ups(&h).len(), 2);
}

#[tokio::test]
async fn a_published_change_needs_a_look_until_opened_and_its_base_ci_is_read_after_the_merge() {
    let (h, forge, _) = published_item_as(|review| {
        review.state = "approved".into();
        review.target =
            r#"{"provider":"github","project":"owner/name","base":"main","branch":"feat"}"#.into();
        review.publish_result = Some(URL.into());
    })
    .await;
    let standing = |h: &support::harness::Harness| {
        let review = h.store.get_review("r1").unwrap().unwrap();
        tracon::follow::standing(&h.store, &review).unwrap()
    };
    let needs_look = |h: &support::harness::Harness| {
        let h = h.operator.clone();
        async move {
            let (status, body) =
                support::http::call(&h, "GET", "/api/reviews?view=needs_look", None).await;
            assert_eq!(status, axum::http::StatusCode::OK, "{body}");
            body["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(standing(&h), None, "not looked at yet");

    assert!(
        tracon::follow::tick(&h.tools).await.is_empty(),
        "the baseline"
    );
    let st = standing(&h).unwrap();
    assert_eq!(
        (st.state.as_str(), st.ci, st.ci_on),
        ("open", Some("passed"), "head")
    );
    assert!(st.needs_look.is_empty(), "{st:?}");
    assert!(needs_look(&h).await.is_empty());

    set(&forge, false, "open", false, 2, "success");
    assert_eq!(tracon::follow::tick(&h.tools).await.len(), 1);
    let st = standing(&h).unwrap();
    assert_eq!(st.unread, 2);
    assert_eq!(st.needs_look, ["comments"]);
    assert_eq!(needs_look(&h).await, ["r1"]);
    let (_, all) =
        support::http::call(&h.operator, "GET", "/api/reviews?view=published", None).await;
    assert_eq!(all["reviews"][0]["standing"]["unread"], 2, "{all}");
    assert_eq!(all["reviews"][0]["reachable"], true, "{all}");

    // Opening it is the look.
    support::http::call(&h.operator, "GET", "/api/reviews/r1", None).await;
    let st = standing(&h).unwrap();
    assert_eq!((st.unread, st.needs_look.len()), (0, 0), "{st:?}");
    assert!(needs_look(&h).await.is_empty());

    // Merged, and the base branch's CI on the merge commit fails: it is
    // read, recorded once it settles, and the row says so.
    {
        let mut f = forge.lock().unwrap();
        set_merged(&mut f);
        f.merge = Some((
            "m1".into(),
            json!({ "check_runs": [
                { "name": "test", "status": "in_progress", "conclusion": null, "head_sha": "m1" },
            ] }),
        ));
    }
    assert_eq!(tracon::follow::tick(&h.tools).await[0].changes, ["merged"]);
    tracon::follow::tick(&h.tools).await;
    let st = standing(&h).unwrap();
    assert_eq!(
        (st.state.as_str(), st.ci, st.ci_on),
        ("merged", Some("pending"), "base")
    );
    forge.lock().unwrap().merge.as_mut().unwrap().1 = json!({ "check_runs": [
        { "name": "test", "status": "completed", "conclusion": "failure", "head_sha": "m1" },
    ] });
    tracon::follow::tick(&h.tools).await;
    let said = h
        .store
        .latest_event_payload("s1", "forge_follow", "p1")
        .unwrap()
        .unwrap();
    assert_eq!(
        said["changes"],
        json!(["CI failed on `test` on the base after the merge"])
    );
    let st = standing(&h).unwrap();
    assert_eq!((st.ci, st.ci_on), (Some("failed"), "base"));
    assert_eq!(st.needs_look, ["base_ci_failed"]);
    assert_eq!(needs_look(&h).await, ["r1"]);
    assert!(follow_ups(&h).is_empty(), "nothing is started by it");

    // Settled: read no more.
    let reads = forge.lock().unwrap().merge_reads;
    tracon::follow::tick(&h.tools).await;
    assert_eq!(forge.lock().unwrap().merge_reads, reads);
}

fn set_merged(f: &mut Forge) {
    f.pr = json!({
        "number": 7, "title": "t", "state": "closed", "draft": false, "merged": true,
        "merge_commit_sha": "m1",
        "head": { "ref": "feat", "sha": "abc" }, "base": { "ref": "main" },
        "comments": 2, "html_url": URL,
    });
}
