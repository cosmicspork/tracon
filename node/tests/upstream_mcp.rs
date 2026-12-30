//! An MCP server outside the node, offered through the node's own endpoint.
//! A fake server runs in-process; the node lists its tools under the
//! server's name, runs an allowed call with the brokered credential, holds an
//! asked one as an approval carrying its exact arguments, refuses a denied
//! one without reaching the server, and says so when the server is down.

#[path = "support/mod.rs"]
mod support;

use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json,
};
use serde_json::{json, Value};
use tracon::{
    broker::SharedBroker,
    config::{Config, McpServer},
    mcp::{CallContext, SessionAccess, Tools},
    session::{Manager, OperatorAnswer},
    store::{approvals, Store},
    stream::Bus,
};

#[derive(Default)]
struct Fake {
    /// Each call the server received: tool, arguments, Authorization.
    calls: parking_lot::Mutex<Vec<(String, Value, Option<String>)>>,
    sessions: parking_lot::Mutex<Vec<String>>,
    initialized: AtomicUsize,
    /// Forget every session, as a restarted server does.
    forget: AtomicBool,
    /// Responses the client sent back to the server's own requests.
    answers: parking_lot::Mutex<Vec<Value>>,
    /// The headers of every request, in order.
    headers: parking_lot::Mutex<Vec<HeaderMap>>,
    /// What `tracon/preview` answers: a `result` or an `error` member, or
    /// null for nothing at all. The method is unknown while this is `None`.
    preview: parking_lot::Mutex<Option<Value>>,
    /// The params of each `tracon/preview` received.
    previews: parking_lot::Mutex<Vec<Value>>,
    /// The `_meta` of each call, null for none.
    metas: parking_lot::Mutex<Vec<Value>>,
    /// Refuse a call as made against something that moved.
    moved: AtomicBool,
    /// `annotations.readOnlyHint` of each tool that has one.
    hints: parking_lot::Mutex<std::collections::BTreeMap<String, Value>>,
    /// Answer `tools/list` with an error.
    unlistable: AtomicBool,
}

async fn mcp(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Json(msg): Json<Value>,
) -> Response {
    fake.headers.lock().push(headers.clone());
    let method = msg["method"].as_str().unwrap_or_default().to_string();
    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if method == "initialize" {
        let n = fake.initialized.fetch_add(1, Ordering::SeqCst);
        let id = format!("session-{n}");
        fake.sessions.lock().push(id.clone());
        fake.forget.store(false, Ordering::SeqCst);
        return (
            [("mcp-session-id", id)],
            Json(json!({
                "jsonrpc": "2.0", "id": msg["id"],
                "result": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "fake", "version": "1" },
                },
            })),
        )
            .into_response();
    }
    let known = session
        .as_ref()
        .is_some_and(|s| fake.sessions.lock().contains(s));
    if !known || fake.forget.load(Ordering::SeqCst) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if msg.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    if msg.get("method").is_none() {
        fake.answers.lock().push(msg);
        return StatusCode::ACCEPTED.into_response();
    }
    match method.as_str() {
        "tools/list" if fake.unlistable.load(Ordering::SeqCst) => {
            Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "error": { "code": -32000, "message": "not now" } }))
                .into_response()
        }
        "tools/list" => {
            let mut tools = json!([
                {
                    "name": "echo",
                    "description": "Says back what it is given.",
                    "inputSchema": { "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] },
                    "_meta": { "anthropic/alwaysLoad": true },
                },
                { "name": "create_issue", "description": "Opens an issue.", "inputSchema": { "type": "object", "properties": { "title": { "type": "string" } } } },
                { "name": "delete_issue", "description": "Deletes an issue.", "inputSchema": { "type": "object" } },
                { "name": "issues.search", "inputSchema": null },
                { "name": "broken", "inputSchema": { "type": "object" } },
            ]);
            let hints = fake.hints.lock();
            for tool in tools.as_array_mut().unwrap() {
                if let Some(hint) = hints.get(tool["name"].as_str().unwrap()) {
                    tool["annotations"] = json!({ "readOnlyHint": hint });
                }
            }
            Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "result": { "tools": tools } }))
                .into_response()
        }
        "tools/call" => {
            let tool = msg["params"]["name"].as_str().unwrap_or_default().to_string();
            let args = msg["params"]["arguments"].clone();
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            fake.calls.lock().push((tool.clone(), args.clone(), auth));
            fake.metas.lock().push(msg["params"]["_meta"].clone());
            if fake.moved.load(Ordering::SeqCst) {
                return Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "error": {
                    "code": -32002, "message": "the issue moved", "data": { "stale": true },
                } }))
                .into_response();
            }
            let result = if tool == "broken" {
                json!({ "content": [{ "type": "text", "text": "it broke" }], "isError": true })
            } else {
                json!({ "content": [{ "type": "text", "text": format!("{tool}: {args}") }] })
            };
            // Answered as an event stream, after a notification and a ping
            // of its own.
            let body = format!(
                "event: message\ndata: {}\n\nevent: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": {} }),
                json!({ "jsonrpc": "2.0", "id": "srv-1", "method": "ping" }),
                json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result }),
            );
            ([("content-type", "text/event-stream")], body).into_response()
        }
        "tracon/preview" if fake.preview.lock().is_some() => {
            fake.previews.lock().push(msg["params"].clone());
            let mut answer = fake.preview.lock().clone().unwrap();
            if answer.is_null() {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            answer["jsonrpc"] = json!("2.0");
            answer["id"] = msg["id"].clone();
            Json(answer).into_response()
        }
        "tracon/preview" => {
            fake.previews.lock().push(msg["params"].clone());
            Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "error": { "code": -32601, "message": "no" } }))
                .into_response()
        }
        _ => Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "error": { "code": -32601, "message": "no" } }))
            .into_response(),
    }
}

async fn fake_server() -> (String, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    let app = axum::Router::new()
        .route("/mcp", post(mcp))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/mcp"), fake)
}

/// An address nothing listens on.
async fn closed_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{addr}/mcp")
}

struct Rig {
    store: Arc<Store>,
    tools: Arc<Tools>,
    ctx: CallContext,
}

fn entry(name: &str, url: &str) -> McpServer {
    McpServer {
        name: name.into(),
        url: url.into(),
        channels: vec!["personal".into()],
        credential: Some("fake".into()),
        allow: vec!["echo".into(), "broken".into()],
        deny: vec!["delete_*".into()],
        ..Default::default()
    }
}

fn rig(servers: Vec<McpServer>) -> Rig {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node("n1").unwrap();
    store.channel_put("personal", &[], "{}").unwrap();
    store.channel_put("work", &[], "{}").unwrap();
    store
        .insert_session(&support::rows::session_row("s1", "n1", "personal"))
        .unwrap();
    store
        .insert_session(&support::rows::session_row("s2", "n1", "work"))
        .unwrap();
    let cfg = Arc::new(Config {
        mcp_server: servers,
        ..Default::default()
    });
    let broker: SharedBroker = Arc::new(
        toml::from_str(
            r#"
            [credentials.fake]
            channels = ["personal"]
            [credentials.fake.env]
            TOKEN = "s3cret"
            [credentials.access-id]
            channels = ["personal"]
            [credentials.access-id.env]
            TOKEN = "id.access"
            [credentials.access-secret]
            channels = ["personal"]
            [credentials.access-secret.env]
            TOKEN = "hush\n"
            [credentials.elsewhere]
            channels = ["work"]
            [credentials.elsewhere.env]
            TOKEN = "not-here"
        "#,
        )
        .unwrap(),
    );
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
        Bus::new(),
        cfg,
        "n1".into(),
        tools.clone(),
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let _ = tools.session.set(SessionAccess {
        store: store.clone(),
        manager,
    });
    Rig {
        store,
        tools,
        ctx: CallContext::session("s1", "personal", "n1"),
    }
}

impl Rig {
    async fn rpc(&self, ctx: &CallContext, method: &str, params: Value) -> Value {
        self.tools
            .handle(
                ctx,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
            )
            .await
            .unwrap()["result"]
            .clone()
    }

    async fn listed(&self, ctx: &CallContext) -> Vec<Value> {
        self.rpc(ctx, "tools/list", json!({})).await["tools"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn call(&self, name: &str, args: Value) -> Value {
        self.rpc(
            &self.ctx,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        )
        .await
    }
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_registered_servers_tools_are_listed_under_its_name_and_deferred() {
    let (url, _fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    let tools = rig.listed(&rig.ctx).await;
    let named = |name: &str| tools.iter().find(|t| t["name"] == name).cloned();

    let echo = named("fake__echo").expect("the server's tool is offered under its name");
    assert!(echo["description"].as_str().unwrap().contains("fake"));
    assert_eq!(echo["inputSchema"]["required"], json!(["text"]));
    // Deferred behind tool search like the node's other non-core tools: the
    // server's own claim to be always loaded is not carried through.
    assert!(echo.get("_meta").is_none(), "{echo}");
    assert!(named("fake__create_issue").is_some());
    // A name a function cannot carry is spelled one it can.
    let search = named("fake__issues_search").unwrap();
    assert_eq!(search["inputSchema"]["type"], "object");
    // The node's own tools are still there, and the core ones still loaded.
    assert!(named("doc_read").is_some());
    assert!(named("submit_review").unwrap()["_meta"]["anthropic/alwaysLoad"] == true);

    // A channel the server does not serve is offered none of it.
    let work = CallContext::session("s2", "work", "n1");
    assert!(rig
        .listed(&work)
        .await
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("fake__")));
    // Nor is a plan session.
    let plan = rig
        .tools
        .list_for("personal", "n1", tracon::session::Phase::Plan);
    assert!(plan
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("fake__")));
}

#[tokio::test]
async fn an_allowed_call_runs_with_the_brokered_credential() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    let out = rig.call("fake__echo", json!({ "text": "hi" })).await;
    assert_eq!(out["isError"], false, "{out}");
    assert_eq!(text(&out), r#"echo: {"text":"hi"}"#);
    let calls = fake.calls.lock().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "echo");
    assert_eq!(calls[0].1, json!({ "text": "hi" }));
    assert_eq!(calls[0].2.as_deref(), Some("Bearer s3cret"));
    // The server's ping on the stream was answered, with an empty result.
    let answers = fake.answers.lock().clone();
    assert!(
        answers.contains(&json!({ "jsonrpc": "2.0", "id": "srv-1", "result": {} })),
        "{answers:?}"
    );

    // A result the server marks as an error reaches the caller as one.
    let out = rig.call("fake__broken", json!({})).await;
    assert_eq!(out["isError"], true);
    assert!(text(&out).contains("it broke"), "{out}");
}

fn headers(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(header, credential)| (header.to_string(), credential.to_string()))
        .collect()
}

/// A server behind an access proxy that wants a service token as two
/// headers: each is sent with every request, the handshake and the listing
/// too, valued from its own credential.
#[tokio::test]
async fn each_named_header_carries_its_own_credential_on_every_request() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![McpServer {
        credential: None,
        headers: headers(&[
            ("CF-Access-Client-Id", "access-id"),
            ("CF-Access-Client-Secret", "access-secret"),
        ]),
        ..entry("fake", &url)
    }]);
    let out = rig.call("fake__echo", json!({ "text": "hi" })).await;
    assert_eq!(out["isError"], false, "{out}");
    let seen = fake.headers.lock().clone();
    assert!(seen.len() >= 4, "{seen:?}");
    for request in &seen {
        assert_eq!(request["cf-access-client-id"], "id.access");
        assert_eq!(request["cf-access-client-secret"], "hush");
        assert!(request.get("authorization").is_none());
    }
    // The operator sees which credentials it uses, never their values.
    let status = &rig.tools.upstream_status()[0];
    assert_eq!(
        status["headers"],
        json!({ "CF-Access-Client-Id": "access-id", "CF-Access-Client-Secret": "access-secret" })
    );
}

#[tokio::test]
async fn named_headers_are_sent_beside_the_servers_credential() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![McpServer {
        headers: headers(&[("X-Proxy-Token", "access-id")]),
        ..entry("fake", &url)
    }]);
    let out = rig.call("fake__echo", json!({ "text": "hi" })).await;
    assert_eq!(out["isError"], false, "{out}");
    for request in fake.headers.lock().iter() {
        assert_eq!(request["authorization"], "Bearer s3cret");
        assert_eq!(request["x-proxy-token"], "id.access");
    }
}

/// A header's credential narrows a server as `credential` does: a channel it
/// is not bound to is offered none of the tools and can call none.
#[tokio::test]
async fn a_header_credential_the_channel_may_not_use_withholds_the_server() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![McpServer {
        channels: vec!["personal".into(), "work".into()],
        credential: None,
        headers: headers(&[("X-Proxy-Token", "elsewhere")]),
        ..entry("fake", &url)
    }]);
    let work = CallContext::session("s2", "work", "n1");
    assert!(rig
        .listed(&work)
        .await
        .iter()
        .any(|t| t["name"] == "fake__echo"));
    assert!(rig
        .listed(&rig.ctx)
        .await
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("fake__")));
    let out = rig
        .call("fake__create_issue", json!({ "title": "x" }))
        .await;
    assert_eq!(out["isError"], true, "{out}");
    assert!(text(&out).contains("needs credential elsewhere"), "{out}");
    assert!(fake.calls.lock().is_empty());
}

#[tokio::test]
async fn an_asked_call_is_held_as_an_approval_with_its_exact_arguments() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    let args = json!({ "title": "Rotate keys", "labels": ["ops", "urgent"] });
    let out = rig.call("fake__create_issue", args.clone()).await;
    let held: Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(held["state"], "awaiting_operator", "{held}");
    // Nothing reached the server while it waits.
    assert!(fake.calls.lock().is_empty());

    let id = held["approval_id"].as_str().unwrap();
    let card = rig.store.get_approval(id).unwrap().unwrap();
    assert_eq!(card.tool, "fake__create_issue");
    assert_eq!(card.state, approvals::PENDING);
    assert_eq!(
        serde_json::from_str::<Value>(&card.arguments).unwrap(),
        args
    );
    assert!(card.title.contains("Rotate keys"), "{}", card.title);

    // Allowed, it runs once with what the operator saw.
    rig.tools
        .answer_approval(
            id,
            OperatorAnswer {
                option_id: tracon::adapter::types::OPTION_ALLOW_ONCE.into(),
                arguments: None,
                reason: None,
                notes: None,
                arguments_hash: None,
                preview_hash: None,
                by: None,
                statement: None,
            },
        )
        .await
        .unwrap();
    let mut settled = None;
    for _ in 0..100 {
        let row = rig.store.get_approval(id).unwrap().unwrap();
        if row.state != approvals::PENDING && row.state != approvals::RUNNING {
            settled = Some(row);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let settled = settled.expect("the approved call settles");
    assert_eq!(settled.state, approvals::SUCCEEDED, "{:?}", settled.reason);
    let calls = fake.calls.lock().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "create_issue");
    assert_eq!(calls[0].1, args);
}

#[tokio::test]
async fn a_denied_call_is_refused_without_reaching_the_server() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    let out = rig.call("fake__delete_issue", json!({ "id": 7 })).await;
    assert_eq!(out["isError"], true);
    let said = text(&out);
    assert!(said.contains("mcp_server.fake.deny"), "{said}");
    assert!(fake.calls.lock().is_empty());
    assert!(rig.store.approvals_of_session("s1").unwrap().is_empty());

    // A signed policy denial reaches another server's tools as it reaches
    // the node's own: the shipped bundle refuses a push by substring.
    let out = rig
        .call("fake__echo", json!({ "text": "git push origin main" }))
        .await;
    assert_eq!(out["isError"], true);
    assert!(text(&out).contains("review-before-publish"), "{out}");
    assert!(fake.calls.lock().is_empty());
}

#[tokio::test]
async fn a_server_that_is_down_is_reported_and_never_asked_about() {
    let rig = rig(vec![entry("gone", &closed_url().await)]);
    let tools = rig.listed(&rig.ctx).await;
    assert!(tools
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("gone__")));
    // The node's own tools are unaffected.
    assert!(tools.iter().any(|t| t["name"] == "doc_read"));

    let out = rig
        .call("gone__create_issue", json!({ "title": "x" }))
        .await;
    assert_eq!(out["isError"], true);
    assert!(text(&out).contains("cannot be reached"), "{out}");
    assert!(rig.store.approvals_of_session("s1").unwrap().is_empty());

    let status = rig.tools.upstream_status();
    assert_eq!(status[0]["name"], "gone");
    assert_eq!(status[0]["listed"], false);
    assert!(status[0]["error"].as_str().unwrap().contains("unreachable"));
}

#[tokio::test]
async fn a_server_that_forgets_its_session_is_started_again() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    rig.call("fake__echo", json!({ "text": "one" })).await;
    let before = fake.initialized.load(Ordering::SeqCst);
    fake.forget.store(true, Ordering::SeqCst);
    let out = rig.call("fake__echo", json!({ "text": "two" })).await;
    assert_eq!(out["isError"], false, "{out}");
    assert!(fake.initialized.load(Ordering::SeqCst) > before);
    assert_eq!(fake.calls.lock().len(), 2);
}

#[tokio::test]
async fn the_status_names_each_tools_answer() {
    let (url, _fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    rig.tools.refresh_upstream("n1", true).await;
    let status = rig.tools.upstream_status();
    let tool = |name: &str| {
        status[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["remote"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(status[0]["listed"], true);
    assert_eq!(tool("echo")["decision"], "allow");
    assert_eq!(tool("create_issue")["decision"], "ask");
    assert_eq!(tool("create_issue")["setting"], Value::Null);
    assert_eq!(tool("delete_issue")["decision"], "deny");
}

/// A stdio server the node starts itself (`command`): its tools are listed
/// under its name on its channels only, decided by its entry's lists as an
/// HTTP server's are, and run in a process lent the credential's fields.
#[tokio::test]
async fn a_stdio_server_the_node_starts_is_brokered_as_an_http_one_is() {
    use std::os::unix::fs::PermissionsExt as _;
    support::state::isolate();
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("fake-mcp");
    std::fs::write(&program, include_str!("support/fake_stdio_mcp.sh")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rig = rig(vec![McpServer {
        name: "mail".into(),
        command: program.display().to_string(),
        args: vec!["mcp".into()],
        channels: vec!["personal".into()],
        credential: Some("fake".into()),
        allow: vec!["envelope_list".into(), "env".into()],
        ask: vec!["message_compose".into()],
        deny: vec!["delete_*".into()],
        preview: true,
        ..Default::default()
    }]);
    let tools = rig.listed(&rig.ctx).await;
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"mail__envelope_list"), "{names:?}");
    assert!(names.contains(&"mail__message_compose"));
    let work = CallContext::session("s2", "work", "n1");
    assert!(rig
        .listed(&work)
        .await
        .iter()
        .all(|t| !t["name"].as_str().unwrap().starts_with("mail__")));

    // Allowed: runs unattended, in a process lent the credential.
    let out = rig.call("mail__envelope_list", json!({})).await;
    assert_eq!(out["isError"], false, "{out}");
    assert_eq!(text(&out), "ran envelope_list");
    let out = rig.call("mail__env", json!({})).await;
    assert!(text(&out).contains("token=s3cret"), "{out}");

    // Asked: held as an approval; unlisted: asked too; denied: refused.
    for asked in ["mail__message_compose", "mail__sample"] {
        let out = rig.call(asked, json!({ "to": "x" })).await;
        let held: Value = serde_json::from_str(&text(&out)).unwrap();
        assert_eq!(held["state"], "awaiting_operator", "{asked}: {held}");
    }
    let out = rig.call("mail__delete_all", json!({})).await;
    assert_eq!(out["isError"], true);
    assert!(text(&out).contains("mcp_server.mail.deny"), "{out}");

    // Previewed over the same pipe, as its entry says.
    let held = rig
        .call("mail__message_compose", json!({ "to": "y" }))
        .await;
    let held: Value = serde_json::from_str(&text(&held)).unwrap();
    let id = held["approval_id"].as_str().unwrap();
    let shown = rig.open(id).await.unwrap();
    assert_eq!(shown["preview"]["summary"], "would run message_compose");
    rig.answer(id, ALLOW, Some(&shown), None).await.unwrap();
    let settled = rig.settled(id).await;
    let result = settled.result.unwrap();
    assert!(result.contains("ran message_compose on v1"), "{result}");

    // The status says it is a command and where it runs.
    let status = rig
        .tools
        .upstream_status()
        .into_iter()
        .find(|s| s["name"] == "mail")
        .unwrap();
    assert_eq!(status["command"], program.display().to_string());
    assert_eq!(status["running"], json!(["personal"]));
}

/// `entry` with previews on.
fn previewing(url: &str) -> McpServer {
    McpServer {
        preview: true,
        ..entry("fake", url)
    }
}

fn preview_of(body: &str, token: &str) -> Option<Value> {
    Some(json!({ "result": {
        "previewable": true, "summary": "opens OPS-7", "body": body, "token": token,
    } }))
}

impl Rig {
    /// Call `create_issue`, which is asked, and answer its approval's id.
    async fn ask(&self, args: Value) -> String {
        let out = self.call("fake__create_issue", args).await;
        let held: Value = serde_json::from_str(&text(&out)).unwrap();
        assert_eq!(held["state"], "awaiting_operator", "{held}");
        held["approval_id"].as_str().unwrap().to_string()
    }

    /// What the card is shown when it opens.
    async fn open(&self, id: &str) -> Option<Value> {
        let row = self.store.get_approval(id).unwrap().unwrap();
        let args = serde_json::from_str(&row.arguments).unwrap();
        self.tools.approval_preview(&row, &args).await
    }

    async fn answer(
        &self,
        id: &str,
        option: &str,
        read: Option<&Value>,
        edit: Option<Value>,
    ) -> Result<(), tracon::session::SessionError> {
        let answer = OperatorAnswer {
            option_id: option.into(),
            arguments: edit,
            preview_hash: read
                .and_then(|r| r["preview"]["token_sha256"].as_str())
                .map(str::to_string),
            ..Default::default()
        };
        self.tools.answer_approval(id, answer).await
    }

    async fn settled(&self, id: &str) -> approvals::ApprovalRow {
        for _ in 0..200 {
            let row = self.store.get_approval(id).unwrap().unwrap();
            if row.state != approvals::PENDING && row.state != approvals::RUNNING {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the approved call did not settle");
    }
}

const ALLOW: &str = tracon::adapter::types::OPTION_ALLOW_ONCE;
const REJECT: &str = tracon::adapter::types::OPTION_REJECT_ONCE;

#[tokio::test]
async fn a_servers_preview_is_shown_and_the_allowed_call_carries_its_token() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![previewing(&url)]);
    *fake.preview.lock() = preview_of("+ Rotate keys", "v1");
    // A call that runs unasked is never previewed, and carries no token.
    rig.call("fake__echo", json!({ "text": "hi" })).await;
    assert!(fake.previews.lock().is_empty());
    assert_eq!(fake.metas.lock()[0], Value::Null);

    let args = json!({ "title": "Rotate keys" });
    let id = rig.ask(args.clone()).await;
    // Nothing is shown yet, so nothing can be allowed.
    let unseen = rig.answer(&id, ALLOW, None, None).await.unwrap_err();
    assert!(
        unseen.to_string().contains("open the card to allow it")
            && unseen.to_string().contains("`preview = false`"),
        "{unseen}"
    );

    let shown = rig.open(&id).await.expect("a preview");
    assert_eq!(shown["preview"]["status"], "shown", "{shown}");
    assert_eq!(shown["preview"]["summary"], "opens OPS-7");
    assert_eq!(shown["preview"]["body"], "+ Rotate keys");
    assert!(shown["preview"].get("token").is_none(), "{shown}");
    assert!(shown.get("allow_blocked").is_none(), "{shown}");
    // The server's own name for the tool and the arguments, and no more.
    assert_eq!(
        fake.previews.lock().clone(),
        [json!({ "name": "create_issue", "arguments": args })]
    );
    let sent = fake.headers.lock().last().unwrap().clone();
    assert_eq!(sent["authorization"], "Bearer s3cret");
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.title, "fake: create_issue · opens OPS-7");
    assert_eq!(
        rig.tools.previewing_server("fake__create_issue"),
        Some(json!({ "name": "fake", "tool": "create_issue" }))
    );

    rig.answer(&id, ALLOW, Some(&shown), None).await.unwrap();
    let settled = rig.settled(&id).await;
    assert_eq!(settled.state, approvals::SUCCEEDED, "{:?}", settled.reason);
    assert_eq!(fake.calls.lock().last().unwrap().1, args);
    assert_eq!(
        *fake.metas.lock().last().unwrap(),
        json!({ "tracon": { "preview_token": "v1" } })
    );
}

#[tokio::test]
async fn a_server_that_gives_no_preview_holds_allow_and_says_why() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![McpServer {
        timeout_secs: 1,
        ..previewing(&url)
    }]);
    let id = rig.ask(json!({ "title": "x" })).await;
    for (answer, said) in [
        (None, None),
        (
            Some(json!({ "error": { "code": -32000, "message": "no such project" } })),
            Some("no such project"),
        ),
        (Some(Value::Null), Some("did not answer tracon/preview")),
        (
            Some(json!({ "result": { "previewable": true, "summary": "s", "body": 3 } })),
            Some("body is not a string"),
        ),
    ] {
        *fake.preview.lock() = answer.clone();
        let shown = rig.open(&id).await.expect("a reason");
        let why = shown["allow_blocked"].as_str().unwrap();
        assert!(
            why.contains("fake offered no preview") && why.contains("[[mcp_server]]"),
            "{why}"
        );
        match said {
            Some(said) => {
                assert_eq!(shown["preview"]["status"], "refused", "{answer:?}");
                let error = shown["preview"]["error"].as_str().unwrap();
                assert!(error.contains(said), "{error}");
                assert!(!error.contains("mutation-outcome-unknown"), "{error}");
            }
            None => assert!(shown.get("preview").is_none(), "{shown}"),
        }
        assert!(rig.answer(&id, ALLOW, None, None).await.is_err());
    }
    // One it cannot show the effect of counts as shown.
    *fake.preview.lock() = Some(json!({ "result": {
        "previewable": false, "summary": "a read", "body": "It changes nothing.", "token": null,
    } }));
    let shown = rig.open(&id).await.unwrap();
    assert!(shown.get("allow_blocked").is_none(), "{shown}");
    // Turning a call down never needs one.
    *fake.preview.lock() = None;
    rig.open(&id).await;
    rig.answer(&id, REJECT, None, None).await.unwrap();
    assert!(fake.calls.lock().is_empty());
}

#[tokio::test]
async fn a_target_that_moves_before_or_after_allow_changes_nothing() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![previewing(&url)]);
    *fake.preview.lock() = preview_of("one", "v1");
    let id = rig.ask(json!({ "title": "x" })).await;
    let read = rig.open(&id).await.unwrap();
    *fake.preview.lock() = preview_of("two", "v2");
    let refused = rig.answer(&id, ALLOW, Some(&read), None).await.unwrap_err();
    assert!(
        matches!(refused, tracon::session::SessionError::Stale(_)),
        "{refused:?}"
    );
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.state, approvals::PENDING);
    assert!(fake.calls.lock().is_empty());

    // Read again it is allowed, and the server finds that it moved since.
    let read = rig.open(&id).await.unwrap();
    assert_eq!(read["preview"]["body"], "two");
    fake.moved.store(true, Ordering::SeqCst);
    rig.answer(&id, ALLOW, Some(&read), None).await.unwrap();
    let settled = rig.settled(&id).await;
    assert_eq!(settled.state, approvals::FAILED);
    let reason = settled.reason.unwrap();
    assert!(reason.starts_with(approvals::STALE_REASON), "{reason}");
}

#[tokio::test]
async fn an_edit_is_previewed_as_edited_and_runs_on_its_own_token() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![previewing(&url)]);
    *fake.preview.lock() = preview_of("one", "v1");
    let id = rig.ask(json!({ "title": "x" })).await;
    let read = rig.open(&id).await.unwrap();
    let edit = json!({ "title": "y" });
    assert!(rig
        .answer(&id, ALLOW, Some(&read), Some(edit.clone()))
        .await
        .is_err());
    *fake.preview.lock() = preview_of("two", "v2");
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    let read = rig.tools.preview_edit(&row, &edit).await.unwrap().unwrap();
    assert_eq!(fake.previews.lock().last().unwrap()["arguments"], edit);
    rig.answer(&id, ALLOW, Some(&read), Some(edit.clone()))
        .await
        .unwrap();
    assert_eq!(rig.settled(&id).await.state, approvals::SUCCEEDED);
    assert_eq!(fake.calls.lock().last().unwrap().1, edit);
    assert_eq!(
        fake.metas.lock().last().unwrap()["tracon"]["preview_token"],
        "v2"
    );
}

#[tokio::test]
async fn a_server_without_the_key_is_never_asked_for_a_preview() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![entry("fake", &url)]);
    *fake.preview.lock() = preview_of("one", "v1");
    let id = rig.ask(json!({ "title": "x" })).await;
    assert_eq!(rig.open(&id).await, None);
    assert_eq!(rig.tools.previewing_server("fake__create_issue"), None);
    rig.answer(&id, ALLOW, None, None).await.unwrap();
    assert_eq!(rig.settled(&id).await.state, approvals::SUCCEEDED);
    assert!(fake.previews.lock().is_empty());
    assert_eq!(*fake.metas.lock(), [Value::Null]);
}

/// The answers a plugin may give are the ones a server may.
#[tokio::test]
async fn a_server_answers_in_the_shapes_a_plugin_does() {
    let (url, fake) = fake_server().await;
    let rig = rig(vec![previewing(&url)]);
    let id = rig.ask(json!({ "title": "x" })).await;
    let shapes: Value =
        serde_json::from_str(include_str!("fixtures/plugin_contract/preview_shapes.json")).unwrap();
    for case in shapes["cases"].as_array().unwrap() {
        let name = &case["name"];
        *fake.preview.lock() = Some(json!({ "result": case["answer"] }));
        let shown = rig.open(&id).await.unwrap()["preview"].clone();
        if let Some(refused) = case["refused"].as_str() {
            assert_eq!(shown["status"], "refused", "{name}");
            assert!(shown["error"].as_str().unwrap().contains(refused), "{name}");
            continue;
        }
        assert_eq!(shown["status"], "shown", "{name}: {shown}");
        assert_eq!(shown["body"], case["answer"]["body"], "{name}");
        for member in ["changes", "table"] {
            let kept = case[format!("keeps_{member}")] == true;
            assert_eq!(shown.get(member).is_some(), kept, "{name}: {member}");
        }
    }
}

/// `entry` with its lists empty and the server's read-only marks trusted.
fn trusting(url: &str) -> McpServer {
    McpServer {
        allow: vec![],
        deny: vec![],
        trust_read_hints: true,
        ..entry("fake", url)
    }
}

/// Whether a call ran (`true`) or was put to the operator (`false`).
fn ran(out: &Value) -> bool {
    assert_eq!(out["isError"], false, "{out}");
    match serde_json::from_str::<Value>(&text(out)) {
        Ok(held) => {
            assert_eq!(held["state"], "awaiting_operator", "{held}");
            false
        }
        Err(_) => true,
    }
}

#[tokio::test]
async fn a_trusted_servers_read_only_tools_run_unasked_and_the_rest_are_asked() {
    let (url, fake) = fake_server().await;
    *fake.hints.lock() = [
        ("echo".to_string(), json!(true)),
        ("create_issue".to_string(), json!(false)),
        ("issues.search".to_string(), json!("true")),
    ]
    .into();
    let rig = rig(vec![trusting(&url)]);
    assert!(ran(&rig.call("fake__echo", json!({ "text": "hi" })).await));
    // No mark, a mark of false, and one that is not a boolean.
    for name in [
        "fake__delete_issue",
        "fake__create_issue",
        "fake__issues_search",
    ] {
        assert!(!ran(&rig.call(name, json!({})).await), "{name}");
    }
    assert_eq!(fake.calls.lock().len(), 1);

    // Settings says which run only because of the mark.
    let status = rig.tools.upstream_status();
    assert_eq!(status[0]["trust_read_hints"], true);
    let marked: Vec<&Value> = status[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["by_read_hint"] == true)
        .collect();
    assert_eq!(marked.len(), 1, "{status:?}");
    assert_eq!(marked[0]["remote"], "echo");
    assert_eq!(marked[0]["decision"], "allow");
    assert_eq!(marked[0]["rule_id"], "configured-server-reads");
}

#[tokio::test]
async fn the_entrys_ask_and_deny_and_a_signed_denial_win_over_a_read_only_mark() {
    let (url, fake) = fake_server().await;
    fake.hints.lock().insert("echo".into(), json!(true));

    let asks = rig(vec![McpServer {
        ask: vec!["echo".into()],
        ..trusting(&url)
    }]);
    assert!(!ran(&asks.call("fake__echo", json!({ "text": "a" })).await));
    // Nor does the card blame an old policy for what the entry asks.
    asks.tools
        .policy
        .write()
        .rules
        .retain(|r| r.id != "configured-server-reads");
    asks.tools.policy.write().version = 36;
    let out = asks.call("fake__echo", json!({ "text": "b" })).await;
    assert!(!text(&out).contains("policy_note"), "{out}");

    let denies = rig(vec![McpServer {
        deny: vec!["echo".into()],
        ..trusting(&url)
    }]);
    let out = denies.call("fake__echo", json!({ "text": "a" })).await;
    assert_eq!(out["isError"], true, "{out}");
    assert!(text(&out).contains("mcp_server.fake.deny"), "{out}");

    let signed = rig(vec![trusting(&url)]);
    let out = signed
        .call("fake__echo", json!({ "text": "git push origin main" }))
        .await;
    assert_eq!(out["isError"], true, "{out}");
    assert!(text(&out).contains("review-before-publish"), "{out}");
    assert!(fake.calls.lock().is_empty());
}

#[tokio::test]
async fn a_read_only_mark_is_nothing_without_the_key_or_the_rule() {
    let (url, fake) = fake_server().await;
    fake.hints.lock().insert("echo".into(), json!(true));
    let off = rig(vec![McpServer {
        trust_read_hints: false,
        ..trusting(&url)
    }]);
    assert!(!ran(&off.call("fake__echo", json!({ "text": "a" })).await));

    // A bundle from before the rule: asked, and the card says a newer one
    // would allow it.
    let older = rig(vec![trusting(&url)]);
    {
        let mut policy = older.tools.policy.write();
        policy.rules.retain(|r| r.id != "configured-server-reads");
        policy.version = 36;
    }
    let out = older.call("fake__echo", json!({ "text": "a" })).await;
    assert!(!ran(&out));
    assert!(text(&out).contains("configured-server-reads"), "{out}");
    // An untrusted bundle allows nothing.
    let untrusted = rig(vec![trusting(&url)]);
    untrusted.tools.policy.write().trusted = false;
    assert!(!ran(&untrusted
        .call("fake__echo", json!({ "text": "a" }))
        .await));
    assert!(fake.calls.lock().is_empty());
}

#[tokio::test]
async fn a_mark_the_server_took_back_or_can_no_longer_give_is_asked() {
    let (url, fake) = fake_server().await;
    fake.hints.lock().insert("echo".into(), json!(true));
    let rig = rig(vec![trusting(&url)]);
    assert!(ran(&rig.call("fake__echo", json!({ "text": "a" })).await));

    // The server cannot be listed again: what it said before is no longer
    // taken for what it says.
    fake.unlistable.store(true, Ordering::SeqCst);
    rig.tools.refresh_upstream("n1", true).await;
    assert!(!ran(&rig.call("fake__echo", json!({ "text": "b" })).await));

    fake.unlistable.store(false, Ordering::SeqCst);
    rig.tools.refresh_upstream("n1", true).await;
    assert!(ran(&rig.call("fake__echo", json!({ "text": "c" })).await));

    // Listed again without the mark, on the same running node.
    fake.hints.lock().clear();
    rig.tools.refresh_upstream("n1", true).await;
    assert!(!ran(&rig.call("fake__echo", json!({ "text": "d" })).await));
    assert_eq!(fake.calls.lock().len(), 2);
}
