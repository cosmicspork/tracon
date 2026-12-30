//! Memory through the surfaces that use it: the MCP tools a session calls,
//! and the operator API the interface and the CLI call; and the documents an
//! older release stored, as `tracon doc export` reads them.

#[path = "support/mod.rs"]
mod support;
use support::harness::harness;
use support::http::call_with;
use support::state;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn mcp(app: &axum::Router, sid: &str, token: &str, body: Value) -> Value {
    let req = Request::builder()
        .method("POST")
        .uri(format!("/mcp/{sid}"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn tool_call(id: u64, name: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}

fn text(v: &Value) -> String {
    v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn every_session_is_offered_memory_tools_and_none_for_documents() {
    state::isolate();
    let h = harness().await;
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for n in ["recall", "retain"] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }
    assert!(!names.iter().any(|n| n.starts_with("doc_")), "{names:?}");
    assert!(
        !names.contains(&"pr_status"),
        "no credential, no forge tools"
    );

    // What the phase cannot work without stays loaded where a harness defers
    // MCP tools; the rest is loaded when the model asks for it.
    let meta = |name: &str| {
        v["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .map(|t| t["_meta"].clone())
            .unwrap()
    };
    assert_eq!(
        meta("submit_review"),
        json!({ "anthropic/alwaysLoad": true })
    );
    assert_eq!(meta("recall"), Value::Null);
}

#[tokio::test]
async fn retain_then_recall_round_trips_and_a_lesson_waits_for_the_batch() {
    state::isolate();
    let h = harness().await;
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;
    // A session with no project identity retains globally.
    let v = mcp(&h.harness, "s1", &token, tool_call(1, "retain", json!({"kind": "fact", "scope": "global", "body": "the test command is just test", "confidence": 0.95}))).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert!(text(&v).contains("active"));
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(
            2,
            "retain",
            json!({"kind": "lesson", "scope": "global", "body": "flaky tests hide behind retries"}),
        ),
    )
    .await;
    assert!(text(&v).contains("candidate"), "{v}");
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(
            3,
            "retain",
            json!({"kind": "directive", "scope": "global", "body": "no"}),
        ),
    )
    .await;
    assert_eq!(
        v["result"]["isError"], true,
        "directives are the operator's"
    );
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(
            4,
            "retain",
            json!({"kind": "fact", "scope": "project", "body": "x"}),
        ),
    )
    .await;
    assert_eq!(
        v["result"]["isError"], true,
        "no project identity on this session"
    );

    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(5, "recall", json!({"query": "how do I run the tests?"})),
    )
    .await;
    let hits: Vec<Value> = serde_json::from_str::<Value>(&text(&v)).unwrap()["hits"]
        .as_array()
        .cloned()
        .unwrap();
    assert_eq!(
        hits.len(),
        1,
        "the candidate lesson is not context: {hits:?}"
    );
    assert_eq!(hits[0]["kind"], "fact");
    // And the operator sees both, with the lesson held.
    let (_, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal",
        None,
        &[],
    )
    .await;
    let states: Vec<&str> = v["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["state"].as_str().unwrap())
        .collect();
    assert!(states.contains(&"active") && states.contains(&"candidate"));
    // A directive from the operator ranks first.
    let (st, v) = call_with(
        &h.operator,
        "POST",
        "/api/memories",
        Some(json!({"channel": "personal", "body": "run just test before every commit"})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(6, "recall", json!({"query": "test"})),
    )
    .await;
    let hits: Vec<Value> = serde_json::from_str::<Value>(&text(&v)).unwrap()["hits"]
        .as_array()
        .cloned()
        .unwrap();
    assert_eq!(hits[0]["kind"], "directive");
    assert_eq!(hits[1]["kind"], "fact");
}

/// The documents an older release stored, by the CLI's own route: GET the
/// list, then each one, and write the files. Awkward on purpose: an archived
/// document, no heading, no kind prefix, no final newline, CRLF and non-ASCII,
/// each of which a format that normalised anything would change.
#[tokio::test]
async fn stored_documents_are_read_only_and_export_as_the_files_they_were() {
    use tracon::corpus::{export, html::HtmlFile};
    state::isolate();
    let h = harness().await;
    let markdown = [
        (
            "guide-workspace",
            "# Workspace\n\nRun `just test`.\n",
            false,
        ),
        ("note-odd", "no heading at all, and no final newline", false),
        (
            "plan-crlf",
            "# Plan\r\n\r\ntrailing spaces:   \n\n\n",
            false,
        ),
        ("scratch", "# \u{dc}nicode\n\nna\u{ef}ve\n", false),
        ("meeting-old", "# Standup\n", true),
    ];
    for (slug, body, archived) in markdown {
        support::rows::stored_document(&h.store, "personal", slug, body, archived);
    }
    let page = |slug: &str, files: &[(&str, &str)], archived| {
        let files = files
            .iter()
            .map(|(path, bytes)| HtmlFile {
                path: path.to_string(),
                bytes: bytes.as_bytes().to_vec(),
            })
            .collect();
        h.store
            .write_html_document_change(
                "n1",
                "personal",
                slug,
                slug,
                "index.html",
                files,
                None,
                true,
                archived,
                None,
            )
            .unwrap();
    };
    let whole = "<title>Whole</title><p>one page</p>";
    let split = "<title>Split</title><link rel=stylesheet href=a.css>";
    page("ref-whole", &[("index.html", whole)], Some(true));
    page(
        "ref-split",
        &[("index.html", split), ("a.css", "p {}")],
        None,
    );
    page("shown-1", &[("index.html", "<title>Shown</title>")], None);

    let get = |path: String| {
        let app = h.operator.clone();
        async move { call_with(&app, "GET", &path, None, &[]).await }
    };
    let (st, live) = get("/api/docs?channel=personal".into()).await;
    assert_eq!(st, StatusCode::OK, "{live}");
    let (_, list) = get("/api/docs?channel=personal&archived=true".into()).await;
    let count = |list: &Value| list["docs"].as_array().unwrap().len();
    assert_eq!((count(&live), count(&list)), (6, 8));
    let (mut docs, mut left) = (Vec::new(), Vec::new());
    for listed in list["docs"].as_array().unwrap() {
        let slug = listed["slug"].as_str().unwrap();
        if !export::exported(slug) {
            continue;
        }
        let (st, doc) = get(format!("/api/docs/personal/{slug}")).await;
        assert_eq!(st, StatusCode::OK, "{doc}");
        let (doc, said) = export::from_api(&doc);
        docs.push(doc);
        left.extend(said);
    }
    assert_eq!(
        left,
        ["ref-split.html: 1 other file of its bundle was not written"]
    );
    let dir = state::scratch("document-export");
    let report = export::sync_dir(&dir, &docs, tracon::mcp::docs::KINDS).unwrap();
    assert_eq!((report.written, docs.len()), (7, 7), "{report:?}");
    for (slug, body, archived) in markdown {
        let name = format!("{}{slug}.md", if archived { "archive/" } else { "" });
        assert_eq!(
            std::fs::read(dir.join(&name)).unwrap(),
            body.as_bytes(),
            "{name}"
        );
    }
    for (name, body) in [("archive/ref-whole.html", whole), ("ref-split.html", split)] {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), body);
    }
    // Nothing but those: no sidecar, no manifest, no shown page.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 6);
    assert_eq!(std::fs::read_dir(dir.join("archive")).unwrap().count(), 2);

    // Nothing writes or removes one.
    for method in ["PUT", "DELETE"] {
        let (st, _) = call_with(
            &h.operator,
            method,
            "/api/docs/personal/guide-workspace",
            Some(json!({ "body": "x" })),
            &[],
        )
        .await;
        assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

#[tokio::test]
async fn active_memories_are_browsed_edited_in_place_and_retired() {
    state::isolate();
    let h = harness().await;
    let (st, v) = call_with(
        &h.operator,
        "POST",
        "/api/memories",
        Some(json!({"channel": "personal", "body": "run just test before every commit"})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let id = v["id"].as_str().unwrap().to_string();

    let (st, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal&state=active",
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(
        v["memories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == id),
        "{v}"
    );

    // Editing changes only the body.
    let (st, v) = call_with(
        &h.operator,
        "PATCH",
        &format!("/api/memories/{id}"),
        Some(json!({"body": "run just test --compact before every commit"})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal&state=active",
        None,
        &[],
    )
    .await;
    let row = v["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .unwrap();
    assert_eq!(row["body"], "run just test --compact before every commit");
    assert_eq!(
        row["kind"], "directive",
        "editing the body leaves the rest alone"
    );

    // An empty body is refused.
    let (st, _) = call_with(
        &h.operator,
        "PATCH",
        &format!("/api/memories/{id}"),
        Some(json!({"body": "   "})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Editing a memory that does not exist is a 404.
    let (st, _) = call_with(
        &h.operator,
        "PATCH",
        "/api/memories/does-not-exist",
        Some(json!({"body": "x"})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Retiring removes it from the active list.
    let (st, _) = call_with(
        &h.operator,
        "DELETE",
        &format!("/api/memories/{id}"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal&state=active",
        None,
        &[],
    )
    .await;
    assert!(
        !v["memories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == id),
        "{v}"
    );
}

/// A correction names the memory it replaces. It always waits for the
/// operator, recall marks the old memory meanwhile, and promoting it retires
/// the old one while rejecting leaves it live.
#[tokio::test]
async fn a_retained_correction_waits_for_the_operator_and_promoting_it_retires_the_old_memory() {
    state::isolate();
    let h = harness().await;
    let token = h
        .manager
        .register_tool_token_for_test("s1", "personal")
        .await;
    let retain = |id: u64, args: Value| {
        let (app, token) = (h.harness.clone(), token.clone());
        async move { mcp(&app, "s1", &token, tool_call(id, "retain", args)).await }
    };
    let made = |v: &Value| {
        serde_json::from_str::<Value>(&text(v)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let v = retain(1, json!({"kind": "fact", "scope": "global", "body": "the gateway tests need the fixture registry in egress", "confidence": 0.95})).await;
    let old = made(&v);
    let v = retain(2, json!({"kind": "fact", "scope": "global", "body": "the deploy runs from the release branch", "confidence": 0.95})).await;
    let kept = made(&v);

    // A confident fact would be active on its own; as a correction it waits.
    let v = retain(3, json!({"kind": "fact", "scope": "global", "body": "the gateway tests vendor the fixture registry now", "confidence": 0.95, "supersedes": old})).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    let out: Value = serde_json::from_str(&text(&v)).unwrap();
    assert_eq!(out["state"], "candidate", "{out}");
    assert_eq!(out["supersedes"], old.as_str());
    let fix = out["id"].as_str().unwrap().to_string();
    // Without a scope, a correction reaches as far as what it replaces: this
    // session has no project, so the default scope would be refused.
    let v = retain(4, json!({"kind": "fact", "body": "the deploy runs from main", "confidence": 0.95, "supersedes": kept})).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    let wrong = made(&v);

    // Refused before anything is written: a directive, another channel's
    // memory, or one that does not exist.
    let (_, v) = call_with(
        &h.operator,
        "POST",
        "/api/memories",
        Some(json!({"channel": "personal", "body": "never push to main"})),
        &[],
    )
    .await;
    let directive = v["id"].as_str().unwrap().to_string();
    let (_, v) = call_with(
        &h.operator,
        "POST",
        "/api/memories",
        Some(json!({"channel": "work", "kind": "fact", "body": "work fact", "state": "active"})),
        &[],
    )
    .await;
    let elsewhere = v["id"].as_str().unwrap().to_string();
    // A memory still waiting for the operator is not one recall returns, so
    // it cannot be superseded either.
    let v = retain(
        5,
        json!({"kind": "lesson", "scope": "global", "body": "a lesson still waiting"}),
    )
    .await;
    let waiting = made(&v);
    for (i, target) in [
        directive.as_str(),
        elsewhere.as_str(),
        "no-such-memory",
        waiting.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        let v = retain(10 + i as u64, json!({"kind": "fact", "scope": "global", "body": "refused correction", "supersedes": target})).await;
        assert_eq!(v["result"]["isError"], true, "{target}: {v}");
    }
    let (_, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal",
        None,
        &[],
    )
    .await;
    let rows = v["memories"].as_array().unwrap();
    assert!(
        !rows.iter().any(|m| m["body"] == "refused correction"),
        "{v}"
    );
    let row = rows.iter().find(|m| m["id"] == fix.as_str()).unwrap();
    assert_eq!(row["supersedes"], old.as_str(), "the link is stored");
    let row = rows.iter().find(|m| m["id"] == wrong.as_str()).unwrap();
    assert_eq!(row["scope"], "global", "the scope of what it replaces");

    // Until it is decided, the old memory is still recalled, marked.
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(20, "recall", json!({"query": "gateway fixture registry"})),
    )
    .await;
    let hits: Value = serde_json::from_str(&text(&v)).unwrap();
    let hit = hits["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == old.as_str())
        .cloned()
        .unwrap_or_else(|| panic!("{hits}"));
    assert_eq!(hit["correction_pending"], fix.as_str());

    // The batch shows each correction beside what it replaces.
    let (_, v) = call_with(&h.operator, "POST", "/api/promotions/batch", None, &[]).await;
    let pid = v["created"][0].as_str().unwrap().to_string();
    let (_, p) = call_with(
        &h.operator,
        "GET",
        &format!("/api/promotions/{pid}"),
        None,
        &[],
    )
    .await;
    let item = p["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["memory_id"] == fix.as_str())
        .cloned()
        .unwrap();
    assert_eq!(item["supersedes"], old.as_str());
    assert_eq!(
        item["replaces"]["body"],
        "the gateway tests need the fixture registry in egress"
    );

    // One decision each: the promoted correction retires the old memory, the
    // rejected one leaves its target live.
    let (st, v) = call_with(
        &h.operator,
        "POST",
        &format!("/api/promotions/{pid}/verdict"),
        Some(json!({"verdicts": {fix.clone(): "promote", wrong.clone(): "reject"}})),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, v) = call_with(
        &h.operator,
        "GET",
        "/api/memories?channel=personal",
        None,
        &[],
    )
    .await;
    let state_of = |id: &str| {
        v["memories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == id)
            .map(|m| m["state"].as_str().unwrap().to_string())
            .unwrap()
    };
    assert_eq!(state_of(&old), "retired");
    assert_eq!(state_of(&fix), "promoted");
    assert_eq!(state_of(&kept), "active");
    assert_eq!(state_of(&wrong), "rejected");
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(21, "recall", json!({"query": "gateway fixture registry"})),
    )
    .await;
    let hits: Value = serde_json::from_str(&text(&v)).unwrap();
    let ids: Vec<&str> = hits["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![fix.as_str()], "one memory where there were two");
    let v = mcp(
        &h.harness,
        "s1",
        &token,
        tool_call(22, "recall", json!({"query": "deploy release branch"})),
    )
    .await;
    let hits: Value = serde_json::from_str(&text(&v)).unwrap();
    let hit = &hits["hits"][0];
    assert_eq!(hit["id"], kept.as_str());
    assert!(
        hit.get("correction_pending").is_none(),
        "a rejected correction is no longer pending: {hit}"
    );
}
