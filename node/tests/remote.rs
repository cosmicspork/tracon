//! An agent off the node's host, through agentgateway (`[remote]`): admitted
//! only on a token one of `[[remote.gateway]]` signed, for a channel that
//! gateway lists, on a listener that serves nothing of the operator's. It is
//! who the token names, it is offered the channel's content and no more, and
//! what it asks for is its own.

#[path = "support/mod.rs"]
mod support;
use support::harness::{harness_with, Harness};
use support::http::{call, call_local};
use support::state;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use serde_json::{json, Value};
use tower::ServiceExt;
use tracon::config::{Config, RemoteGateway};

const CHANNEL: &str = "work";

fn key() -> SigningKey {
    SigningKey::from_slice(&[3u8; 32]).unwrap()
}

fn config() -> Config {
    let mut cfg = Config::default();
    cfg.external.enabled = true;
    cfg.remote.enabled = true;
    cfg.remote.gateways = vec![RemoteGateway {
        name: "homelab".into(),
        issuer: "agentgateway-homelab".into(),
        audience: "tracon-remote".into(),
        channels: vec![CHANNEL.into()],
        key: Some(*key().verifying_key()),
        ..RemoteGateway::default()
    }];
    cfg
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// A token the gateway would sign for `sub`.
fn token_for(sub: &str) -> String {
    sign(
        &key(),
        json!({"alg": "ES256", "typ": "JWT"}),
        json!({
            "iss": "agentgateway-homelab", "aud": "tracon-remote", "sub": sub,
            "client": "claude-code", "iat": now(), "exp": now() + 120,
        }),
    )
}

fn sign(key: &SigningKey, header: Value, claims: Value) -> String {
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let sig: Signature = key.sign(signed.as_bytes());
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

fn remote_app(h: &Harness) -> axum::Router {
    tracon::http::remote::router(h.state.clone())
}

async fn send(
    app: &axum::Router,
    path: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "127.0.0.1:7427")
        .header("content-type", "application/json");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A message from the agent `sub` on `channel`.
async fn mcp_as(h: &Harness, sub: &str, channel: &str, body: Value) -> (StatusCode, Value) {
    let bearer = format!("Bearer {}", token_for(sub));
    send(
        &remote_app(h),
        &format!("/mcp/remote/{channel}"),
        &[("authorization", &bearer)],
        body,
    )
    .await
}

async fn external(h: &Harness, body: Value) -> (StatusCode, Value) {
    send(&h.operator, &format!("/mcp/external/{CHANNEL}"), &[], body).await
}

fn tool_call(name: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}})
}

fn outcome(v: &Value) -> (bool, Value) {
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    (
        v["result"]["isError"] == json!(true),
        serde_json::from_str(text).unwrap_or(json!(text)),
    )
}

async fn listed(h: &Harness, sub: &str) -> Vec<String> {
    let (status, v) = mcp_as(
        h,
        sub,
        CHANNEL,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

fn ping() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"ping"})
}

#[tokio::test]
async fn only_a_gateways_signed_token_for_a_listed_channel_is_admitted() {
    state::isolate();
    let h = harness_with(config()).await;
    let app = remote_app(&h);
    let path = format!("/mcp/remote/{CHANNEL}");

    // Loopback is nobody here: no token, no entry.
    let (status, v) = send(&app, &path, &[], ping()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{v}");
    assert_eq!(v["error"]["code"], json!(-31001), "{v}");

    let other = SigningKey::from_slice(&[4u8; 32]).unwrap();
    let forged = sign(
        &other,
        json!({"alg": "ES256"}),
        json!({"iss": "agentgateway-homelab", "aud": "tracon-remote", "sub": "ana", "iat": now(), "exp": now() + 60}),
    );
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({"alg": "none"}).to_string()),
        URL_SAFE_NO_PAD.encode(json!({"iss": "agentgateway-homelab", "aud": "tracon-remote", "sub": "ana", "iat": now(), "exp": now() + 60}).to_string())
    );
    let expired = sign(
        &key(),
        json!({"alg": "ES256"}),
        json!({"iss": "agentgateway-homelab", "aud": "tracon-remote", "sub": "ana", "iat": now() - 200, "exp": now() - 100}),
    );
    for bad in ["nonsense", &forged, &unsigned, &expired] {
        let bearer = format!("Bearer {bad}");
        let (status, _) = send(&app, &path, &[("authorization", &bearer)], ping()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{bad}");
    }

    let bearer = format!("Bearer {}", token_for("ana"));
    // A channel the gateway does not list.
    let (status, _) = send(
        &app,
        "/mcp/remote/personal",
        &[("authorization", &bearer)],
        ping(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // No browser reaches this door, token or not.
    for (name, value) in [("origin", "http://127.0.0.1:7420"), ("cookie", "s=1")] {
        let (status, _) = send(
            &app,
            &path,
            &[("authorization", &bearer), (name, value)],
            ping(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}");
    }
    let (status, v) = send(&app, &path, &[("authorization", &bearer)], ping()).await;
    assert_eq!(status, StatusCode::OK, "{v}");

    // Nothing of the operator's is served on this listener.
    for other in [
        "/api/approvals",
        "/api/permissions/x/answer",
        "/mcp/external/work",
        "/api/remote",
    ] {
        let (status, _) = send(&app, other, &[("authorization", &bearer)], ping()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
    }
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_remote_agent_is_offered_content_and_refused_the_rest_by_name() {
    state::isolate();
    let h = harness_with(config()).await;
    let tools = listed(&h, "ana").await;
    for offered in [
        "doc_read",
        "doc_search",
        "doc_write",
        "recall",
        "retain",
        "work_list",
        "work_discover",
        "work_update",
        "approval_status",
    ] {
        assert!(tools.iter().any(|t| t == offered), "{offered}: {tools:?}");
    }
    for refused in [
        "submit_review",
        "review_status",
        "check_run",
        "session_start",
        "session_status",
        "provider_cli_run",
        "work_close",
        "doc_delete",
        "web_fetch",
        "show_work",
        "ask_operator",
        "repo_setup_draft",
    ] {
        assert!(!tools.iter().any(|t| t == refused), "{refused}: {tools:?}");
    }
    for refused in ["submit_review", "session_start", "check_run", "work_close"] {
        let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call(refused, json!({}))).await;
        let (err, out) = outcome(&v);
        assert!(err, "{refused}: {out}");
        assert!(
            out.as_str()
                .unwrap_or_default()
                .contains("not offered to a remote agent"),
            "{refused}: {out}"
        );
    }
    assert!(h.store.open_permission_views().unwrap().is_empty());
}

/// Ask for something the operator decides, as `sub`.
async fn ask(h: &Harness, sub: &str, slug: &str) -> String {
    let (_, v) = mcp_as(
        h,
        sub,
        CHANNEL,
        tool_call("doc_write", json!({ "slug": slug, "body": "hello" })),
    )
    .await;
    let (err, out) = outcome(&v);
    assert!(!err, "{out}");
    assert_eq!(out["state"], "awaiting_operator", "{out}");
    out["approval_id"].as_str().unwrap().to_string()
}

async fn status_as(h: &Harness, sub: Option<&str>, id: &str) -> (bool, Value) {
    let body = tool_call(
        "approval_status",
        json!({ "approval_id": id, "wait_secs": 0 }),
    );
    let (_, v) = match sub {
        Some(sub) => mcp_as(h, sub, CHANNEL, body).await,
        None => external(h, body).await,
    };
    outcome(&v)
}

#[tokio::test]
async fn what_a_remote_agent_asks_for_is_its_own_and_runs_as_it() {
    state::isolate();
    let h = harness_with(config()).await;
    // A label header means nothing on this door: the lane is derived.
    let bearer = format!("Bearer {}", token_for("ana"));
    let (_, v) = send(
        &remote_app(&h),
        &format!("/mcp/remote/{CHANNEL}"),
        &[("authorization", &bearer), ("x-tracon-agent", "spoof")],
        tool_call("doc_write", json!({ "slug": "plan-r", "body": "hello" })),
    )
    .await;
    let (_, out) = outcome(&v);
    let id = out["approval_id"].as_str().unwrap().to_string();
    let row = h.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.lane.as_deref(), Some("remote:homelab/ana"));
    assert_eq!(row.session_id, None);

    // Another agent, and a harness of the operator's, do not see it.
    let (err, out) = status_as(&h, Some("bo"), &id).await;
    assert!(err && out.to_string().contains("no approval"), "{out}");
    let (err, out) = status_as(&h, None, &id).await;
    assert!(err && out.to_string().contains("no approval"), "{out}");
    let (err, out) = status_as(&h, Some("ana"), &id).await;
    assert!(!err, "{out}");
    assert_eq!(out["state"], "still_waiting", "{out}");

    // The same call from another agent is another card.
    let other = ask(&h, "bo", "plan-r").await;
    assert_ne!(other, id);
    // And the reverse: ana does not read bo's.
    let (err, _) = status_as(&h, Some("ana"), &other).await;
    assert!(err);

    let (status, _) = call(
        &h.operator,
        "POST",
        &format!("/api/permissions/{id}/answer"),
        Some(json!({ "option_id": "allow_once" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut out = Value::Null;
    for _ in 0..100 {
        out = status_as(&h, Some("ana"), &id).await.1;
        if !matches!(out["state"].as_str(), Some("still_waiting" | "running")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(out["state"], "succeeded", "{out}");
    assert_eq!(
        h.store.doc_get(CHANNEL, "plan-r").unwrap().unwrap().body,
        "hello"
    );

    // Logged as the remote agent, apart from the operator's own lanes.
    let (_, log) = call(
        &h.operator,
        "GET",
        &format!("/api/external/{CHANNEL}/events"),
        None,
    )
    .await;
    let calls: Vec<&Value> = log["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "tool_call")
        .collect();
    assert!(calls
        .iter()
        .any(|e| e["lane"] == "remote:homelab/ana" && e["caller"] == "remote"));
    for e in &calls {
        let remote = e["lane"]
            .as_str()
            .is_some_and(|l| l.starts_with("remote:homelab/"));
        assert_eq!(e["caller"] == "remote", remote, "{e}");
    }
    let (_, v) = call(&h.operator, "GET", "/api/remote", None).await;
    let lanes = v["lanes"].as_array().unwrap();
    assert!(
        lanes
            .iter()
            .any(|l| l["subject"] == "ana" && l["gateway"] == "homelab"),
        "{v}"
    );
    let (_, v) = call(&h.operator, "GET", "/api/external", None).await;
    assert!(
        !v["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["lane"].as_str().is_some_and(|l| l.starts_with("remote:"))),
        "{v}"
    );
}

#[tokio::test]
async fn a_harness_of_the_operators_cannot_label_itself_a_remote_agent() {
    state::isolate();
    let h = harness_with(config()).await;
    let (_, v) = send(
        &h.operator,
        &format!("/mcp/external/{CHANNEL}"),
        &[("x-tracon-agent", "remote:homelab/ana")],
        tool_call("doc_write", json!({ "slug": "plan-s", "body": "x" })),
    )
    .await;
    let (_, out) = outcome(&v);
    let id = out["approval_id"].as_str().unwrap();
    let lane = h.store.get_approval(id).unwrap().unwrap().lane.unwrap();
    assert!(!lane.starts_with("remote:"), "{lane}");
    let (err, _) = status_as(&h, Some("ana"), id).await;
    assert!(err);
}

#[tokio::test]
async fn a_remote_agents_items_are_marked_as_its_and_it_closes_none() {
    state::isolate();
    let h = harness_with(config()).await;
    let (_, v) = mcp_as(
        &h,
        "ana",
        CHANNEL,
        tool_call("work_discover", json!({ "title": "port the tracker" })),
    )
    .await;
    let (err, out) = outcome(&v);
    assert!(!err, "{out}");
    let id = out["id"].as_str().unwrap().to_string();
    let item = h.store.work_get(&id).unwrap().unwrap();
    assert_eq!(
        item.discovered_by_lane.as_deref(),
        Some("remote:homelab/ana")
    );
    assert_eq!(item.project_id, None);

    let (_, v) = mcp_as(
        &h,
        "ana",
        CHANNEL,
        tool_call("work_update", json!({ "id": id, "state": "closed" })),
    )
    .await;
    let (err, out) = outcome(&v);
    assert!(err, "{out}");
    assert_eq!(h.store.work_get(&id).unwrap().unwrap().state, "open");
}

#[tokio::test]
async fn a_remote_agents_memories_are_the_channels() {
    state::isolate();
    let h = harness_with(config()).await;
    let (_, v) = mcp_as(
        &h,
        "ana",
        CHANNEL,
        tool_call(
            "retain",
            json!({ "kind": "fact", "body": "The importer retries twice.", "confidence": 0.95 }),
        ),
    )
    .await;
    let (err, out) = outcome(&v);
    assert!(!err, "{out}");
    let (_, v) = mcp_as(
        &h,
        "ana",
        CHANNEL,
        tool_call(
            "retain",
            json!({ "kind": "fact", "body": "x", "scope": "project" }),
        ),
    )
    .await;
    let (err, out) = outcome(&v);
    assert!(err, "{out}");
}

#[tokio::test]
async fn stopping_remote_agents_leaves_external_harnesses_and_the_reverse() {
    state::isolate();
    let h = harness_with(config()).await;
    let ping_call = || tool_call("work_list", json!({}));

    let (status, _) = call(
        &h.operator,
        "POST",
        &format!("/api/remote/{CHANNEL}/stop"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = mcp_as(&h, "ana", CHANNEL, ping_call()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let (status, _) = external(&h, ping_call()).await;
    assert_eq!(status, StatusCode::OK);
    let (_, v) = call(&h.operator, "GET", "/api/remote", None).await;
    assert_eq!(v["stopped"], json!([CHANNEL]), "{v}");

    // Starting again is an admin action: at the node.
    let (status, _) = call_local(
        &h.operator,
        "POST",
        &format!("/api/remote/{CHANNEL}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &h.operator,
        "POST",
        &format!("/api/external/{CHANNEL}/stop"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = mcp_as(&h, "ana", CHANNEL, ping_call()).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (status, _) = external(&h, ping_call()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Claude's connector reaches the gateway with `server/discover` and then
/// `tools/list`, with no `initialize`: the remote door answers the
/// per-request `_meta` era as the external door does.
#[tokio::test]
async fn a_modern_client_discovers_and_lists_with_no_handshake() {
    state::isolate();
    let h = harness_with(config()).await;
    let bearer = format!("Bearer {}", token_for("ana"));
    let modern = |method: &str| {
        json!({
            "jsonrpc": "2.0", "id": "m1", "method": method,
            "params": { "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": { "name": "claude-ai", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {},
            } },
        })
    };
    let path = format!("/mcp/remote/{CHANNEL}");
    let (status, v) = send(
        &remote_app(&h),
        &path,
        &[
            ("authorization", &bearer),
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", "server/discover"),
        ],
        modern("server/discover"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["result"]["supportedVersions"][0], "2026-07-28", "{v}");
    let (status, v) = send(
        &remote_app(&h),
        &path,
        &[
            ("authorization", &bearer),
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", "tools/list"),
        ],
        modern("tools/list"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"doc_read"), "{names:?}");
    assert!(!names.contains(&"submit_review"), "{names:?}");
}

/// An MCP server listing `read_note`, `add_note` and `drop_note`, which
/// answers each call with the tool's name.
async fn notes_server() -> String {
    use axum::{response::IntoResponse, routing::post, Json};
    let answer = |Json(msg): Json<Value>| async move {
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "notes", "version": "1" },
            }),
            "tools/list" => {
                let tools = ["read_note", "add_note", "drop_note"].map(|name| {
                    json!({
                        "name": name,
                        "inputSchema": { "type": "object" },
                        "annotations": { "readOnlyHint": name == "read_note" },
                    })
                });
                json!({ "tools": tools })
            }
            "tools/call" => json!({ "content": [{
                "type": "text",
                "text": format!("ran {}", msg["params"]["name"].as_str().unwrap()),
            }] }),
            "tracon/preview" => json!({
                "previewable": true, "summary": "adds a note", "body": "+ note", "token": "v1",
            }),
            _ => return StatusCode::ACCEPTED.into_response(),
        };
        Json(json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result })).into_response()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route("/mcp", post(answer));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/mcp")
}

/// Two servers on `CHANNEL`, one offered to remote agents, and a third
/// offered to them on another channel only.
async fn with_servers() -> Harness {
    harness_with(servers(&notes_server().await)).await
}

fn servers(url: &str) -> Config {
    let entry = |name: &str, remote: bool, channel: &str| tracon::config::McpServer {
        name: name.into(),
        url: url.into(),
        channels: vec![channel.into()],
        allow: vec!["read_note".into(), "drop_note".into()],
        remote,
        ..Default::default()
    };
    let mut cfg = config();
    cfg.mcp_server = vec![
        entry("open", true, CHANNEL),
        entry("kept", false, CHANNEL),
        entry("elsewhere", true, "personal"),
    ];
    cfg
}

#[tokio::test]
async fn an_mcp_servers_tools_reach_remote_agents_only_with_remote_and_on_its_channels() {
    state::isolate();
    let h = with_servers().await;
    let tools = listed(&h, "ana").await;
    let namespaced: Vec<&String> = tools.iter().filter(|t| t.contains("__")).collect();
    assert_eq!(
        namespaced,
        ["open__read_note", "open__add_note", "open__drop_note"]
    );

    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__read_note", json!({}))).await;
    assert_eq!(outcome(&v), (false, json!("ran read_note")), "{v}");

    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("kept__read_note", json!({}))).await;
    let (err, out) = outcome(&v);
    let said = out.as_str().unwrap_or_default();
    assert!(
        err && said.contains("kept__read_note is not offered to a remote agent"),
        "{out}"
    );
    assert!(said.contains("remote = true"), "{out}");
    let (_, v) = mcp_as(
        &h,
        "ana",
        CHANNEL,
        tool_call("elsewhere__read_note", json!({})),
    )
    .await;
    assert!(outcome(&v).0, "{v}");
    assert!(h.store.open_permission_views().unwrap().is_empty());

    // A harness of the operator's is offered both, as before.
    let (_, v) = external(&h, tool_call("kept__read_note", json!({}))).await;
    assert_eq!(outcome(&v), (false, json!("ran read_note")), "{v}");
}

#[tokio::test]
async fn an_mcp_servers_asked_call_is_a_card_of_the_remote_agents_lane() {
    state::isolate();
    let url = notes_server().await;
    let h = harness_with(servers(&url)).await;
    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__add_note", json!({}))).await;
    let (err, out) = outcome(&v);
    assert!(!err, "{out}");
    assert_eq!(out["state"], "awaiting_operator", "{out}");
    let id = out["approval_id"].as_str().unwrap().to_string();
    let row = h.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.lane.as_deref(), Some("remote:homelab/ana"));
    let (err, out) = status_as(&h, Some("ana"), &id).await;
    assert!(!err, "{out}");
    assert_eq!(out["state"], "still_waiting", "{out}");
    assert!(status_as(&h, Some("bo"), &id).await.0);

    // Allowed after the operator stopped offering the server, it runs
    // nothing; offered again, it runs as the agent that asked.
    let path = state::scratch("remote-mcp-live").join("node.toml");
    let apply = |cfg: Config, file: &str| {
        std::fs::write(&path, file).unwrap();
        let hash = tracon::config::edit::file_hash(&path).unwrap();
        h.state.cfg.apply_live_at(&path, &cfg, &hash);
    };
    let answer = || async {
        call(
            &h.operator,
            "POST",
            &format!("/api/permissions/{id}/answer"),
            Some(json!({ "option_id": "allow_once" })),
        )
        .await
    };
    let mut withheld = servers(&url);
    withheld.mcp_server[0].remote = false;
    apply(withheld, "# withheld");
    let (status, v) = answer().await;
    assert_ne!(status, StatusCode::OK, "{v}");
    assert!(
        v.to_string().contains("not offered to a remote agent"),
        "{v}"
    );
    apply(servers(&url), "# offered");
    let (status, v) = answer().await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let mut out = Value::Null;
    for _ in 0..100 {
        out = status_as(&h, Some("ana"), &id).await.1;
        if !matches!(out["state"].as_str(), Some("still_waiting" | "running")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(out["state"], "succeeded", "{out}");
}

#[tokio::test]
async fn a_signed_denial_wins_over_an_mcp_servers_allow_for_a_remote_agent() {
    state::isolate();
    let h = with_servers().await;
    h.tools.policy.write().rules.insert(
        0,
        tracon::policy::Rule {
            id: "no-dropping".into(),
            verdict: tracon::policy::Verdict::Deny,
            reason: "notes are kept".into(),
            kinds: vec!["tool".into()],
            matches: vec!["open__drop_note".into()],
            args: Default::default(),
            channels: vec![],
        },
    );
    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__drop_note", json!({}))).await;
    let (err, out) = outcome(&v);
    assert!(err && out.to_string().contains("no-dropping"), "{out}");
    assert!(h.store.open_permission_views().unwrap().is_empty());
}

#[tokio::test]
async fn a_remote_agents_call_to_an_mcp_server_is_previewed_on_its_card() {
    state::isolate();
    let mut cfg = servers(&notes_server().await);
    cfg.mcp_server[0].preview = true;
    let h = harness_with(cfg).await;
    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__add_note", json!({}))).await;
    let id = outcome(&v).1["approval_id"].as_str().unwrap().to_string();
    let path = format!("/api/permissions/{id}/answer");
    let allow = Some(json!({ "option_id": "allow_once" }));
    let (status, v) = call(&h.operator, "POST", &path, allow.clone()).await;
    assert_ne!(status, StatusCode::OK, "{v}");
    let (status, card) = call(&h.operator, "GET", &format!("/api/approvals/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(card["preview"]["body"], "+ note", "{card}");
    assert_eq!(
        card["server"],
        json!({ "name": "open", "tool": "add_note" })
    );
    let (status, v) = call(&h.operator, "POST", &path, allow).await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn a_trusted_mcp_servers_reads_run_unasked_for_a_remote_agent_too() {
    state::isolate();
    let mut cfg = servers(&notes_server().await);
    cfg.mcp_server[0].allow.clear();
    cfg.mcp_server[0].trust_read_hints = true;
    let h = harness_with(cfg).await;
    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__read_note", json!({}))).await;
    assert_eq!(outcome(&v), (false, json!("ran read_note")), "{v}");
    let (_, v) = mcp_as(&h, "ana", CHANNEL, tool_call("open__add_note", json!({}))).await;
    assert_eq!(outcome(&v).1["state"], "awaiting_operator", "{v}");
}
