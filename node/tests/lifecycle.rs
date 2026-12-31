//! How a piece of work goes on and ends, and what it is linked to: Continue
//! from an ended attempt's workspace, a merged change ending its session,
//! the links of a session, and what an older release's tasks still give.

#[path = "support/mod.rs"]
mod support;

use axum::http::StatusCode;
use serde_json::{json, Value};
use support::harness::{harness, Harness};
use support::http::call;
use support::rows::{review_row, session_row, stored_task};
use tracon::store::session_plan::SessionPlanRow;
use tracon::store::tasks::StoredTask;
use tracon::store::{now_ms, NewEvent, SessionRow};

fn ended(id: &str, at: i64, end: &str, from: Option<&str>) -> SessionRow {
    let mut r = session_row(id, "n1", "personal");
    r.state = if end == "error" { "failed" } else { "closed" }.into();
    r.end_reason = Some(end.into());
    r.created_ms = at;
    r.continued_from = from.map(str::to_string);
    r.parent_session = from.map(str::to_string);
    r
}

fn task(h: &Harness, title: &str) -> StoredTask {
    stored_task(&h.store, "personal", title, "why it matters")
}

/// What a plan session of an older release left behind: the plan as a
/// document its item points at. Nothing writes one now; it is still read.
fn write_plan(h: &Harness, item: &str) -> String {
    let slug = format!("plan-{}", &item[..12]);
    support::rows::stored_document(
        &h.store,
        "personal",
        &slug,
        "Add the table, then the view.",
        false,
    );
    h.store
        .conn()
        .execute(
            "UPDATE work_item SET phase_plan_slug = ?1 WHERE id = ?2",
            [slug.as_str(), item],
        )
        .unwrap();
    slug
}

/// The plan `session` wrote with `plan_write`.
fn session_plan(h: &Harness, session: &str, body: &str) {
    h.store
        .put_session_plan(&SessionPlanRow::new(session, body, now_ms()))
        .unwrap();
}

async fn ready(h: &Harness) {
    h.store
        .conn()
        .execute("UPDATE node SET state='ready' WHERE id='n1'", [])
        .unwrap();
}

/// A plain session's links are its lineage's, oldest first; an unrelated
/// session stays out of them. Nothing derived: no next step, no intent.
#[tokio::test]
async fn a_plain_lineage_links_its_sessions_and_branch() {
    let h = harness().await;
    h.store
        .insert_session(&ended("a", 1, "killed_user", None))
        .unwrap();
    h.store
        .insert_session(&ended("b", 2, "node_restart", Some("a")))
        .unwrap();
    h.store
        .insert_session(&ended("other", 3, "killed_user", None))
        .unwrap();
    for from in ["a", "b"] {
        let (st, v) = call(
            &h.operator,
            "GET",
            &format!("/api/sessions/{from}/links"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert!(v.get("task").is_none(), "{v}");
        let ids: Vec<_> = v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(v["sessions"][1]["end_reason"], "node_restart");
        assert_eq!(v["sessions"][1]["continued_from"], "a");
        assert!(v.get("next").is_none() && v.get("actions").is_none(), "{v}");
    }
    let (st, _) = call(&h.operator, "GET", "/api/sessions/nope/links", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

/// The plan an older release wrote as its task's document is still found from
/// a session of that task; the session's own plan counts over it.
#[tokio::test]
async fn a_sessions_links_find_the_plan_of_an_older_releases_task() {
    let h = harness().await;
    let item = task(&h, "Lay the schema");
    let mut planned = ended("p", 1, "phase_done", None);
    planned.phase = "plan".into();
    planned.work_item_id = Some(item.id.clone());
    h.store.insert_session(&planned).unwrap();
    let (_, v) = call(&h.operator, "GET", "/api/sessions/p/links", None).await;
    assert_eq!(v["plan"], Value::Null, "no plan document yet");
    let slug = write_plan(&h, &item.id);
    let (st, v) = call(&h.operator, "GET", "/api/sessions/p/links", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["plan"]["slug"], slug.as_str(), "{v}");
    assert_eq!(v["plan"]["session"], Value::Null, "{v}");
    assert_eq!(v["sessions"][0]["id"], "p");
    assert_eq!(v["sessions"][0]["phase"], "plan");
    // The session's own plan is the one that counts once it has one.
    session_plan(&h, "p", "Add the table.");
    let (_, v) = call(&h.operator, "GET", "/api/sessions/p/links", None).await;
    assert_eq!(v["plan"]["session"], "p", "{v}");
    assert_eq!(v["plan"].get("slug"), None, "{v}");
    assert_eq!(
        v["plan"]["hash"],
        tracon::corpus::hash_body("Add the table.")
    );
}

/// The continuation view, acceptance and abandon are gone: their routes
/// answer 404, and so does the old continue route.
#[tokio::test]
async fn the_continuation_view_acceptance_and_abandon_are_gone() {
    let h = harness().await;
    h.store
        .insert_session(&ended("a", 1, "killed_user", None))
        .unwrap();
    for (method, uri, body) in [
        ("GET", "/api/sessions/a/continuation", None),
        (
            "POST",
            "/api/continuation/abandon",
            Some(json!({ "session_id": "a" })),
        ),
        (
            "POST",
            "/api/continuation/continue",
            Some(json!({ "session_id": "a" })),
        ),
    ] {
        let (st, v) = call(&h.operator, method, uri, body).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{method} {uri}: {v}");
    }
}

/// Continue makes a new attempt on the same workspace with the lineage on its
/// row. Once per attempt, and never from a live one.
#[tokio::test]
async fn continuing_carries_the_work_on_once() {
    let h = harness().await;
    ready(&h).await;
    h.store
        .insert_session(&ended("a", 1, "error", None))
        .unwrap();
    let mut live = session_row("live", "n1", "personal");
    live.created_ms = 2;
    h.store.insert_session(&live).unwrap();

    let (st, row) = call(&h.operator, "POST", "/api/sessions/a/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["continued_from"], "a");
    assert_eq!(row["repo_path"], "workspace://a");
    let next = row["id"].as_str().unwrap();
    let note = h
        .store
        .get_draft(next)
        .unwrap()
        .map(|(text, _)| text)
        .unwrap_or_default();
    assert!(note.contains("continues session a"), "{note}");
    assert!(note.contains("handed you what that session left"), "{note}");

    let (st, v) = call(&h.operator, "POST", "/api/sessions/a/continue", None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v.to_string().contains(&tracon::names::session(next)), "{v}");

    let (st, v) = call(&h.operator, "POST", "/api/sessions/live/continue", None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
}

/// Continuing after a plan session that wrote its plan executes the plan in
/// that session's workspace; a plan session cut off before it finished goes
/// on planning.
#[tokio::test]
async fn continuing_a_written_plan_executes_it() {
    let h = harness().await;
    ready(&h).await;
    let item = task(&h, "Lay the schema");
    let slug = write_plan(&h, &item.id);
    let mut planned = ended("p", 1, "phase_done", None);
    planned.phase = "plan".into();
    planned.work_item_id = Some(item.id.clone());
    h.store.insert_session(&planned).unwrap();

    let (st, row) = call(&h.operator, "POST", "/api/sessions/p/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["phase"], "execute");
    assert_eq!(row["continued_from"], "p");
    assert_eq!(row["repo_path"], "workspace://p");
    assert_eq!(row["work_item_id"], Value::Null, "nothing holds a task now");
    let note = h
        .store
        .get_draft(row["id"].as_str().unwrap())
        .unwrap()
        .map(|(text, _)| text)
        .unwrap_or_default();
    assert!(note.starts_with("Carry out the plan session"), "{note}");
    assert!(note.contains("`plan_read` returns it whole"), "{note}");
    assert!(!note.contains(&slug), "{note}");
    assert!(note.contains("`submit_review`"), "{note}");

    let other = task(&h, "Build the ledger");
    let mut cut = ended("q", 2, "node_restart", None);
    cut.phase = "plan".into();
    cut.work_item_id = Some(other.id.clone());
    h.store.insert_session(&cut).unwrap();
    let (st, row) = call(&h.operator, "POST", "/api/sessions/q/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["phase"], "plan");
}

/// A plan needs no work item: Execute on the session that wrote it starts the
/// next one on its words, and so does carrying on from a session further down
/// the lineage.
#[tokio::test]
async fn a_plan_is_found_along_the_lineage_without_a_task() {
    let h = harness().await;
    ready(&h).await;
    let mut planned = ended("p", 1, "phase_done", None);
    planned.phase = "plan".into();
    h.store.insert_session(&planned).unwrap();
    session_plan(&h, "p", "Add the table, then the view.");

    let (st, row) = call(&h.operator, "POST", "/api/sessions/p/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["phase"], "execute");
    assert_eq!(row["continued_from"], "p");
    assert_eq!(row["work_item_id"], Value::Null);
    let note = h
        .store
        .get_draft(row["id"].as_str().unwrap())
        .unwrap()
        .map(|(text, _)| text)
        .unwrap_or_default();
    assert!(note.starts_with("Carry out the plan session"), "{note}");
    assert!(note.contains("`plan_read`"), "{note}");

    // Two hops down, past a session that wrote none of its own.
    let mut first = ended("e1", 2, "killed_user", Some("p"));
    first.phase = "execute".into();
    let mut second = ended("e2", 3, "killed_user", Some("e1"));
    second.phase = "execute".into();
    h.store.insert_session(&first).unwrap();
    h.store.insert_session(&second).unwrap();
    let (st, v) = call(&h.operator, "GET", "/api/sessions/e2/links", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["plan"]["session"], "p", "{v}");
    let (st, row) = call(&h.operator, "POST", "/api/sessions/e2/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["phase"], "execute");

    // A nearer plan wins over one further up.
    session_plan(&h, "e1", "Only the view.");
    let (_, v) = call(&h.operator, "GET", "/api/sessions/e2/links", None).await;
    assert_eq!(v["plan"]["session"], "e1", "{v}");
}

/// A review the operator sent back for changes outlives the attempt that
/// submitted it: continuing that attempt, generically or by its written plan,
/// hands the review to the new one and tells it the notes, that a patch came
/// with them, and to resubmit under the same id. A review already decided
/// stays with the attempt it was decided for.
#[tokio::test]
async fn continuing_an_attempt_hands_its_review_in_revision_to_the_next() {
    let h = harness().await;
    ready(&h).await;
    let item = task(&h, "Lay the schema");
    write_plan(&h, &item.id);
    let mut planned = ended("p", 1, "phase_done", None);
    planned.phase = "plan".into();
    planned.work_item_id = Some(item.id.clone());
    h.store.insert_session(&planned).unwrap();
    h.store
        .insert_session(&ended("a", 2, "killed_user", None))
        .unwrap();
    for (review, session, patch) in [
        ("rv-p", "p", None),
        ("rv-a", "a", Some("diff --git a/x b/x\n")),
    ] {
        let mut sent_back = review_row(review, session, "revising");
        sent_back.verdict_reason = Some(format!("Rename the table in {review}."));
        sent_back.revision_patch = patch.map(str::to_string);
        h.store.insert_review(&sent_back).unwrap();
    }
    h.store
        .insert_review(&review_row("rv-done", "a", "approved"))
        .unwrap();

    for (from, review, plan, patch) in [
        ("p", "rv-p", true, "No edited diff is attached."),
        ("a", "rv-a", false, "An edited diff is attached"),
    ] {
        let (st, row) = call(
            &h.operator,
            "POST",
            &format!("/api/sessions/{from}/continue"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{row}");
        let next = row["id"].as_str().unwrap();
        let note = h
            .store
            .get_draft(next)
            .unwrap()
            .map(|(text, _)| text)
            .unwrap_or_default();
        assert_eq!(
            note.starts_with("Carry out the plan session"),
            plan,
            "{note}"
        );
        assert!(note.contains(&format!("`{review}`")), "{note}");
        assert!(
            note.contains(&format!("Rename the table in {review}.")),
            "{note}"
        );
        assert!(note.contains(patch), "{note}");
        assert!(note.contains("`review_status`"), "{note}");
        assert!(note.contains("same review_id"), "{note}");
        let moved = h.store.get_review(review).unwrap().unwrap();
        assert_eq!(moved.session_id.as_deref(), Some(next));
        assert_eq!(moved.state, "revising");
        let taken = h
            .store
            .session_events_of_kind(next, "review_taken_over")
            .unwrap();
        assert_eq!(taken.len(), 1, "{taken:?}");
        assert_eq!(taken[0].payload["review_id"], review);
        assert_eq!(taken[0].payload["from_session"], from);
        assert_eq!(taken[0].payload["to_session"], next);
    }
    let decided = h.store.get_review("rv-done").unwrap().unwrap();
    assert_eq!(decided.session_id.as_deref(), Some("a"));
}

/// A session's links name its review, the request that review was published
/// as, and what the forge last showed of it, so the links row can say a pull
/// request is merged without opening it.
#[tokio::test]
async fn the_links_of_a_published_review_carry_its_request_and_forge_state() {
    let h = harness().await;
    h.store
        .insert_session(&ended("a", 1, "phase_done", None))
        .unwrap();
    let mut published = review_row("rv-1", "a", "published");
    published.publish_result = Some("https://github.test/owner/name/pull/149".into());
    h.store.insert_review(&published).unwrap();
    h.store
        .publication_begin(&tracon::store::publication::PublicationBegin {
            id: "p1",
            review_id: "rv-1",
            revision_id: None,
            candidate_id: "c1",
            channel: "personal",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat",
            head_sha: "abc",
            instance: "i",
        })
        .unwrap();
    h.store
        .publication_opened("p1", "https://github.test/owner/name/pull/149")
        .unwrap();
    let (_, v) = call(&h.operator, "GET", "/api/sessions/a/links", None).await;
    assert_eq!(v["reviews"][0]["id"], "rv-1", "{v}");
    assert_eq!(
        v["reviews"][0]["url"], "https://github.test/owner/name/pull/149",
        "{v}"
    );
    assert_eq!(v["reviews"][0]["forge_state"], Value::Null, "{v}");

    h.store
        .append_event(&NewEvent {
            session_id: "a".into(),
            work_item_id: None,
            kind: "forge_follow".into(),
            ref_id: Some("p1".into()),
            payload: json!({ "review_id": "rv-1", "changes": ["merged"], "snapshot": { "state": "merged" } }),
            at_ms: now_ms(),
            mono_ms: 0,
        })
        .unwrap();
    let (st, v) = call(&h.operator, "GET", "/api/sessions/a/links", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["reviews"][0]["forge_state"], "merged", "{v}");
}

/// Continue on a suspended attempt carries it on, told where its work
/// landed, and the suspended one ends as continued.
#[tokio::test]
async fn continuing_a_suspended_attempt_carries_it_on_and_ends_it() {
    let h = harness().await;
    ready(&h).await;
    let item = task(&h, "Fix the invoices");
    write_plan(&h, &item.id);
    let mut s = session_row("s", "n1", "personal");
    s.state = "suspended".into();
    s.work_item_id = Some(item.id.clone());
    h.store.insert_session(&s).unwrap();

    let (st, row) = call(&h.operator, "POST", "/api/sessions/s/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["continued_from"], "s");
    assert_eq!(row["work_item_id"], Value::Null);
    let old = h.store.get_session("s").unwrap().unwrap();
    assert_eq!(old.state, "closed");
    assert_eq!(old.end_reason.as_deref(), Some("continued"));
}

/// Continue asked of one suspended attempt several times at once, with and
/// without another model, starts one session between them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_suspended_attempt_asked_to_continue_at_once_is_carried_on_once() {
    let h = harness().await;
    ready(&h).await;
    let item = task(&h, "Fix the invoices");
    write_plan(&h, &item.id);
    let mut s = session_row("s", "n1", "personal");
    s.state = "suspended".into();
    s.work_item_id = Some(item.id.clone());
    h.store.insert_session(&s).unwrap();

    let asks = [
        ("/api/sessions/s/continue", None),
        ("/api/sessions/s/continue", None),
        (
            "/api/sessions/s/continue",
            Some(json!({ "model": "claude-opus-5-5" })),
        ),
        ("/api/sessions/s/continue", None),
        ("/api/sessions/s/continue", None),
    ];
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(asks.len()));
    let calls: Vec<_> = asks
        .into_iter()
        .map(|(uri, body)| {
            let operator = h.operator.clone();
            let start = start.clone();
            tokio::spawn(async move {
                start.wait().await;
                call(&operator, "POST", uri, body).await
            })
        })
        .collect();
    let mut answers = Vec::new();
    for c in calls {
        answers.push(c.await.unwrap());
    }
    let created = answers
        .iter()
        .filter(|(st, _)| *st == StatusCode::CREATED)
        .count();
    assert_eq!(created, 1, "{answers:?}");
    let continuations: Vec<_> = h
        .store
        .list_sessions(None)
        .unwrap()
        .into_iter()
        .filter(|r| r.continued_from.as_deref() == Some("s"))
        .collect();
    assert_eq!(continuations.len(), 1, "{continuations:?}");
    let old = h.store.get_session("s").unwrap().unwrap();
    assert_eq!(old.end_reason.as_deref(), Some("continued"));
}

/// A suspended session ends once every review it submitted had its change
/// merged or closed, and is kept while one is still open. One an older
/// release started on a task ends the same.
#[tokio::test]
async fn a_suspended_session_ends_when_its_changes_land() {
    let h = harness().await;
    let item = task(&h, "Fix the invoices");
    let cases = [
        ("merged", Some("merged"), None, "closed"),
        ("unmerged", Some("closed"), None, "closed"),
        ("open", Some("open"), None, "suspended"),
        ("unfollowed", None, None, "suspended"),
        ("tasked", Some("merged"), Some(item.id.clone()), "closed"),
    ];
    for (i, (id, state, work_item, _)) in cases.iter().enumerate() {
        let mut s = session_row(id, "n1", "personal");
        s.state = "suspended".into();
        s.work_item_id = work_item.clone();
        h.store.insert_session(&s).unwrap();
        let review = format!("rv-{id}");
        h.store
            .insert_review(&review_row(&review, id, "approved"))
            .unwrap();
        let publication = format!("p-{id}");
        let url = format!("https://github.test/owner/name/pull/{i}");
        h.store
            .publication_begin(&tracon::store::publication::PublicationBegin {
                id: &publication,
                review_id: &review,
                revision_id: None,
                candidate_id: "c1",
                channel: "personal",
                node_id: "n1",
                provider: "github",
                project: "owner/name",
                base: "main",
                branch: id,
                head_sha: "abc",
                instance: "i",
            })
            .unwrap();
        h.store.publication_opened(&publication, &url).unwrap();
        if let Some(state) = state {
            h.store
                .append_event(&NewEvent {
                    session_id: id.to_string(),
                    work_item_id: None,
                    kind: "forge_follow".into(),
                    ref_id: Some(publication.clone()),
                    payload: json!({ "review_id": review, "snapshot": { "state": state } }),
                    at_ms: now_ms(),
                    mono_ms: 0,
                })
                .unwrap();
        }
    }
    // A rejected review beside a merged one does not keep it.
    h.store
        .insert_review(&review_row("rv-merged-2", "merged", "rejected"))
        .unwrap();

    h.manager.end_closed_suspended().await;
    for (id, _, _, want) in cases {
        let row = h.store.get_session(id).unwrap().unwrap();
        assert_eq!(row.state, want, "{id}");
        let reason = match id {
            "merged" | "tasked" => Some("merged"),
            "unmerged" => Some("change_landed"),
            _ => None,
        };
        assert_eq!(row.end_reason.as_deref(), reason, "{id}");
    }
}

/// Stop on a suspended session ends it where it is, with its state event.
#[tokio::test]
async fn a_suspended_session_can_be_stopped() {
    let h = harness().await;
    let mut s = session_row("held", "n1", "personal");
    s.state = "suspended".into();
    h.store.insert_session(&s).unwrap();
    let (st, v) = call(&h.operator, "POST", "/api/sessions/held/stop", None).await;
    assert!(st.is_success(), "{st} {v}");
    let row = h.store.get_session("held").unwrap().unwrap();
    assert_eq!(row.state, "closed");
    assert_eq!(row.end_reason.as_deref(), Some("killed_user"));
}

/// Continuing an ended attempt whose work was published tells the new one
/// where it landed.
#[tokio::test]
async fn continuing_published_work_is_told_where_it_landed() {
    let h = harness().await;
    ready(&h).await;
    h.store
        .insert_session(&ended("s", 1, "killed_user", None))
        .unwrap();
    let mut published = review_row("rv", "s", "approved");
    published.publish_result = Some("https://github.test/me/repo/pull/149".into());
    h.store.insert_review(&published).unwrap();

    let (st, row) = call(&h.operator, "POST", "/api/sessions/s/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    let note = h
        .store
        .get_draft(row["id"].as_str().unwrap())
        .unwrap()
        .map(|(text, _)| text)
        .unwrap_or_default();
    assert!(
        note.contains("https://github.test/me/repo/pull/149"),
        "{note}"
    );
}

/// A session started from a link keeps the page it came from, and so does
/// each session that continues it. Only an `https` page is one, and only
/// with App links on in Labs.
#[tokio::test]
async fn an_origin_is_an_https_page_kept_through_a_continuation() {
    let h = harness().await;
    ready(&h).await;
    let page = "https://board.example.com/items/42";
    let spec = |origin: &str| {
        Some(json!({
            "channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a",
            "initial_prompt": "Fix the invoices", "origin": origin,
        }))
    };
    let (st, v) = call(&h.operator, "POST", "/api/sessions", spec(page)).await;
    assert_eq!(st, StatusCode::CONFLICT, "off until turned on: {v}");
    assert!(v.to_string().contains("App links"), "{v}");

    h.store.kv_put("labs", r#"{"app-links": true}"#).unwrap();
    for bad in [
        "http://board.example.com/items/42",
        "javascript:alert(1)",
        "https://me:secret@board.example.com/",
        "/items/42",
        "",
    ] {
        let (st, v) = call(&h.operator, "POST", "/api/sessions", spec(bad)).await;
        assert_eq!(st, StatusCode::CONFLICT, "{bad}: {v}");
        assert!(v.to_string().contains("https address"), "{bad}: {v}");
    }
    assert!(h.store.list_sessions(None).unwrap().is_empty());

    let (st, row) = call(&h.operator, "POST", "/api/sessions", spec(page)).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["origin"], page);

    let mut first = session_row("first", "n1", "personal");
    first.state = "suspended".into();
    first.origin = Some(page.into());
    h.store.insert_session(&first).unwrap();
    let (st, next) = call(&h.operator, "POST", "/api/sessions/first/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{next}");
    assert_eq!(next["continued_from"], "first");
    assert_eq!(next["origin"], page);
}

/// `tracon work export` reads every task an older release kept from here: every channel,
/// closed items included, deleted ones not, each with its project, what it
/// waits on, who holds it and what it published.
#[tokio::test]
async fn the_export_has_every_item_whole() {
    let h = harness().await;
    h.store
        .project_put(&tracon::store::corpus::ProjectRow {
            id: "p1".into(),
            channel: "personal".into(),
            name: "invoices".into(),
            remote_url: Some("github.com/owner/invoices".into()),
            created_ms: now_ms(),
        })
        .unwrap();
    let set = |id: &str, column: &str, value: &dyn rusqlite::ToSql| {
        h.store
            .conn()
            .execute(
                &format!("UPDATE work_item SET {column} = ?1 WHERE id = ?2"),
                rusqlite::params![value, id],
            )
            .unwrap();
    };
    let create =
        |channel: &str, title: &str| stored_task(&h.store, channel, title, "line one\nline two");
    let done = create("personal", "Done");
    let held = create("personal", "Held");
    let other = create("work", "Elsewhere");
    let gone = create("personal", "Gone");
    set(&done.id, "state", &"closed");
    set(&gone.id, "deleted", &1);
    set(&held.id, "project_id", &"p1");
    set(&held.id, "priority", &2);
    set(&held.id, "deps_json", &json!([done.id]).to_string());
    let mut s = session_row("s1", "n1", "personal");
    s.work_item_id = Some(held.id.clone());
    h.store.insert_session(&s).unwrap();
    let url = "https://github.test/owner/invoices/pull/1";
    set(&held.id, "change_url", &url);
    set(&held.id, "change_state", &"published");

    let (st, v) = call(&h.operator, "GET", "/api/work/export", None).await;
    assert!(st.is_success(), "{st} {v}");
    let items = v["items"].as_array().unwrap();
    let ids: Vec<&str> = items.iter().filter_map(|i| i["id"].as_str()).collect();
    assert_eq!(ids.len(), 3, "{v}");
    for id in [&done.id, &held.id, &other.id] {
        assert!(ids.contains(&id.as_str()), "{v}");
    }
    let of = |id: &str| items.iter().find(|i| i["id"] == id).unwrap();
    assert_eq!(of(&done.id)["state"], "closed");
    assert_eq!(of(&done.id)["project"], Value::Null);
    assert_eq!(of(&done.id)["holder"], Value::Null);
    assert_eq!(of(&done.id)["change"], Value::Null);
    assert_eq!(of(&other.id)["channel"], "work");
    let row = of(&held.id);
    assert_eq!(row["title"], "Held");
    assert_eq!(row["body"], "line one\nline two");
    assert_eq!(row["state"], "open");
    assert_eq!(row["priority"], 2);
    assert_eq!(
        row["project"],
        json!({ "id": "p1", "name": "invoices", "repo_remote": "github.com/owner/invoices" })
    );
    assert_eq!(row["deps"], json!([done.id]));
    assert_eq!(row["holder"], "s1");
    assert_eq!(row["change"], json!({ "url": url, "state": "published" }));
}
