//! The forge issue tools against stubs of GitHub's and GitLab's APIs: reads
//! run unattended, every write waits on the operator, a project the
//! credential cannot reach and an edit written against an older issue are
//! refused before anything is asked, and a half-made issue says so (#1307).

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::{Arc, Mutex};

use axum::{routing::any, Json, Router};
use serde_json::{json, Value};
use tracon::mcp::{CallContext, Tools};

/// Method, path and query, and the JSON body.
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// The issue's title as one stub holds it: an edit changes it.
type Title = Arc<Mutex<String>>;

async fn stub(
    axum::extract::State((seen, title)): axum::extract::State<(Seen, Title)>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    body: String,
) -> (axum::http::StatusCode, Json<Value>) {
    let target = match uri.query() {
        Some(q) => format!("{}?{q}", uri.path()),
        None => uri.path().to_string(),
    };
    let sent: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    seen.lock()
        .unwrap()
        .push((method.to_string(), target, sent.clone()));
    let ok = |v: Value| (axum::http::StatusCode::OK, Json(v));
    let issue = || {
        json!({
            "number": 3, "title": title.lock().unwrap().clone(), "body": "It breaks.",
            "state": "open", "labels": [{ "name": "bug" }], "assignees": [{ "login": "ana" }],
            "user": { "login": "ana" }, "html_url": "https://github.test/owner/name/issues/3",
        })
    };
    match (method.as_str(), uri.path()) {
        ("GET", "/repos/owner/name") => ok(json!({ "full_name": "owner/name" })),
        ("GET", "/repos/owner/name/issues/3") => ok(issue()),
        ("PATCH", "/repos/owner/name/issues/3") => {
            if let Some(new) = sent["title"].as_str() {
                *title.lock().unwrap() = new.to_string();
            }
            ok(issue())
        }
        ("GET", "/repos/owner/name/issues/3/comments") => ok(json!([
            { "user": { "login": "bo" }, "body": "Seen it too.", "created_at": "t",
              "html_url": "https://github.test/c1" }
        ])),
        ("GET", "/repos/owner/name/issues") => ok(json!([
            issue(),
            { "number": 4, "title": "A pull request", "pull_request": {} },
        ])),
        ("POST", "/repos/owner/name/issues") => (
            axum::http::StatusCode::CREATED,
            Json(json!({
                "number": 9, "title": sent["title"], "body": sent["body"], "state": "open",
                "labels": [], "assignees": [],
                "html_url": "https://github.test/owner/name/issues/9",
            })),
        ),
        ("POST", "/repos/owner/name/issues/9/labels") => (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "message": "Validation Failed" })),
        ),
        // GitLab
        ("GET", "/api/v4/projects/group%2Fapp") => ok(json!({ "id": 1 })),
        ("GET", "/api/v4/projects/group%2Fapp/issues") => ok(json!([{
            "iid": 5, "title": "Slow page", "description": "Loads in 9s.", "state": "opened",
            "labels": ["perf"], "assignees": [{ "username": "cy" }],
            "author": { "username": "cy" }, "web_url": "https://gitlab.test/group/app/-/issues/5",
        }])),
        ("PUT", "/api/v4/projects/group%2Fapp/issues/5") => ok(json!({
            "iid": 5, "title": "Slow page", "description": "Loads in 9s.", "state": "closed",
            "labels": [], "assignees": [], "web_url": "https://gitlab.test/group/app/-/issues/5",
        })),
        ("POST", "/api/v4/projects/group%2Fapp/issues/5/notes") => (
            axum::http::StatusCode::CREATED,
            Json(json!({ "id": 77, "body": sent["body"] })),
        ),
        _ => (
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({ "message": "Not Found" })),
        ),
    }
}

async fn rig() -> (Tools, Seen) {
    let seen = Seen::default();
    let title = Title::new(Mutex::new("Export fails".into()));
    let app = Router::new()
        .route("/{*path}", any(stub))
        .with_state((seen.clone(), title));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    let creds = format!(
        r#"
        [credentials.gh]
        channels = ["work"]
        [credentials.gh.env]
        GITHUB_API = "{base}"
        GH_TOKEN = "gh-secret"
        [credentials.glab]
        channels = ["work"]
        [credentials.glab.env]
        GITLAB_HOST = "{base}"
        GITLAB_TOKEN = "gl-secret"
        "#
    );
    let tools = Tools {
        broker: Arc::new(toml::from_str(&creds).unwrap()),
        cfg: Arc::new(tracon::config::Config::default()),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    };
    (tools, seen)
}

fn allowing(names: &str) -> Arc<parking_lot::RwLock<tracon::policy::Policy>> {
    Arc::new(parking_lot::RwLock::new(
        toml::from_str(&format!(
            r#"
        version = 9
        [[rule]]
        id = "test-allow"
        verdict = "allow"
        reason = "Under test."
        kinds = ["tool"]
        matches = [{names}]
        "#
        ))
        .unwrap(),
    ))
}

fn ctx() -> CallContext {
    CallContext::session("s", "work", "n1")
}

async fn call(t: &Tools, name: &str, args: Value) -> (bool, Value) {
    let res = t
        .handle(
            &ctx(),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
        )
        .await
        .unwrap();
    let text = res["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    (
        res["result"]["isError"] == true,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn writes(seen: &Seen) -> Vec<(String, String, Value)> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(m, ..)| m != "GET")
        .cloned()
        .collect()
}

#[tokio::test]
async fn the_issue_tools_are_offered_with_either_forge_credential() {
    state::isolate();
    let (t, _) = rig().await;
    let names: Vec<String> = t
        .list("work", "n1")
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_string())
        .collect();
    for n in tracon::mcp::issues::TOOLS {
        assert_eq!(names.iter().filter(|x| x == n).count(), 1, "{n}");
    }
    assert!(t.list("personal", "n1").is_empty());
}

#[tokio::test]
async fn an_issue_is_read_with_its_comments_and_listed_without_pull_requests() {
    state::isolate();
    let (t, seen) = rig().await;
    let gh = json!({ "provider": "github", "project": "owner/name" });
    let mut args = gh.clone();
    args["number"] = json!(3);
    let (err, v) = call(&t, "issue_read", args).await;
    assert!(!err, "{v}");
    assert_eq!(v["title"], "Export fails");
    assert_eq!(v["labels"], json!(["bug"]));
    assert_eq!(v["assignees"], json!(["ana"]));
    assert_eq!(v["comments"][0]["body"], "Seen it too.");
    assert_eq!(
        v["hash"],
        tracon::mcp::issues::hash("Export fails", "It breaks.")
    );

    let (err, v) = call(&t, "issue_list", gh).await;
    assert!(!err, "{v}");
    let numbers: Vec<_> = v["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["number"].clone())
        .collect();
    assert_eq!(numbers, [json!(3)]);

    // GitLab's issues come back in the same shape.
    let (err, v) = call(
        &t,
        "issue_list",
        json!({ "provider": "gitlab", "project": "group/app", "labels": ["perf"] }),
    )
    .await;
    assert!(!err, "{v}");
    assert_eq!(v["issues"][0]["number"], 5);
    assert_eq!(v["issues"][0]["state"], "open");
    assert_eq!(v["issues"][0]["body"], "Loads in 9s.");
    assert!(writes(&seen).is_empty(), "reads write nothing");
}

#[tokio::test]
async fn a_write_waits_on_the_operator_and_a_half_made_issue_says_so() {
    state::isolate();
    let (mut t, seen) = rig().await;
    let args = json!({
        "provider": "github", "project": "owner/name",
        "title": "Lists stop at 100", "body": "Page two is never read.", "labels": ["bug"],
    });
    let (err, v) = call(&t, "issue_create", args.clone()).await;
    assert!(err);
    assert!(v.as_str().unwrap_or_default().contains("approval"), "{v}");
    assert!(
        writes(&seen).is_empty(),
        "nothing written before it is allowed"
    );

    t.policy = allowing(r#""issue_create""#);
    let (err, v) = call(&t, "issue_create", args).await;
    assert!(!err, "{v}");
    assert_eq!(v["number"], 9);
    assert_eq!(v["partial"], true);
    let said = v["error"].as_str().unwrap();
    assert!(
        said.contains("https://github.test/owner/name/issues/9")
            && said.contains("do not create it again"),
        "{said}"
    );
    let written = writes(&seen);
    assert_eq!(written.len(), 2, "{written:?}");
    assert_eq!(written[0].2["body"], "Page two is never read.");
}

#[tokio::test]
async fn a_project_the_credential_cannot_reach_is_refused_before_asking() {
    state::isolate();
    let (t, seen) = rig().await;
    let (err, v) = call(
        &t,
        "issue_comment",
        json!({ "provider": "github", "project": "else/where", "number": 1, "body": "hi" }),
    )
    .await;
    assert!(err);
    let said = v.as_str().unwrap_or_default();
    assert!(
        said.contains("else/where") && !said.contains("approval_id"),
        "{said}"
    );
    assert!(writes(&seen).is_empty());
}

#[tokio::test]
async fn an_edit_against_an_issue_that_moved_is_refused_and_one_that_did_not_lands() {
    state::isolate();
    let (mut t, seen) = rig().await;
    t.policy = allowing(r#""issue_edit""#);
    let old = tracon::mcp::issues::hash("Export failed", "It breaks.");
    let (err, v) = call(
        &t,
        "issue_edit",
        json!({ "provider": "github", "project": "owner/name", "number": 3,
                "hash": old, "title": "Export fails on Safari" }),
    )
    .await;
    assert!(err);
    assert!(v.as_str().unwrap_or_default().contains("issue_read"), "{v}");
    assert!(writes(&seen).is_empty());

    let now = tracon::mcp::issues::hash("Export fails", "It breaks.");
    let (err, v) = call(
        &t,
        "issue_edit",
        json!({ "provider": "github", "project": "owner/name", "number": 3,
                "hash": now, "title": "Export fails on Safari" }),
    )
    .await;
    assert!(!err, "{v}");
    assert_eq!(v["title"], "Export fails on Safari");
    assert_eq!(writes(&seen).len(), 1);
}

#[tokio::test]
async fn a_gitlab_issue_is_closed_with_its_comment_first() {
    state::isolate();
    let (mut t, seen) = rig().await;
    t.policy = allowing(r#""issue_close""#);
    let (err, v) = call(
        &t,
        "issue_close",
        json!({ "provider": "gitlab", "project": "group/app", "number": 5,
                "comment": "Fixed by the cache." }),
    )
    .await;
    assert!(!err, "{v}");
    assert_eq!(v["state"], "closed");
    let written = writes(&seen);
    assert_eq!(written.len(), 2, "{written:?}");
    assert!(written[0].1.ends_with("/issues/5/notes"));
    assert_eq!(written[1].2["state_event"], "close");
}

#[tokio::test]
async fn an_edits_card_compares_against_the_issue_as_it_stands() {
    state::isolate();
    let (t, _seen) = rig().await;
    let ctx = ctx();
    let edit = |hash: &str| {
        json!({ "provider": "github", "project": "owner/name", "number": 3,
                "hash": hash, "body": "It breaks on Safari." })
    };
    let now = tracon::mcp::issues::hash("Export fails", "It breaks.");
    let v = tracon::mcp::issues::edit_approval_context(&t.broker, &t.http, &ctx, &edit(&now)).await;
    assert_eq!(v["issue"]["title"], "Export fails");
    assert_eq!(v["issue"]["body"], "It breaks.");
    assert_eq!(v["issue"]["hash"], now);
    assert_eq!(v["stale"], false);

    let old = tracon::mcp::issues::hash("Export failed", "It breaks.");
    let v = tracon::mcp::issues::edit_approval_context(&t.broker, &t.http, &ctx, &edit(&old)).await;
    assert_eq!(v["stale"], true);

    let mut missing = edit(&now);
    missing["number"] = json!(404);
    let v = tracon::mcp::issues::edit_approval_context(&t.broker, &t.http, &ctx, &missing).await;
    assert!(v["issue"].is_null());
    assert!(
        v["issue_error"].as_str().is_some_and(|e| !e.is_empty()),
        "{v}"
    );
}
