//! The model gateway: the harness's placeholder key never reaches a provider,
//! the broker's credential does, bindings refuse before anything is forwarded,
//! and what passed through is counted.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::{json, Value};
use tower::ServiceExt;

use tracon::{
    broker::Broker,
    config::{Config, Provider, SHAPE_ANTHROPIC, SHAPE_OPENAI, SHAPE_OPENAI_CODEX},
    http::api::AppState,
    mcp::Tools,
    session::Manager,
    store::Store,
    stream::Bus,
};

use support::fake::FakeAdapter;

/// `(method, uri, headers, body)` as the stub saw it.
type SeenRequest = (String, String, Vec<(String, String)>, String);

/// A provider's whole answer: status, headers and body.
type Answer = (u16, Vec<(&'static str, String)>, &'static str);

#[derive(Clone, Default)]
struct Seen {
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    /// When set, the stub answers this status with a provider-shaped error
    /// body instead of the usual stream — a live provider's 429.
    refuse: Arc<Mutex<Option<u16>>>,
    /// When set, the stub answers exactly this: status, headers and body.
    answer: Arc<Mutex<Option<Answer>>>,
    /// When set, the stub streams an answer carrying no `usage` at all — a
    /// self-hosted server that reports nothing.
    no_usage: Arc<Mutex<bool>>,
    /// When set, the stub answers 401 to a request bearing this token, as a
    /// provider does to an access token it ended before its expiry.
    refuse_bearer: Arc<Mutex<Option<String>>>,
}

/// A provider stub that records every request and answers a two-event stream
/// carrying usage, the way Anthropic does.
async fn start_upstream(seen: Seen) -> u16 {
    let app = axum::Router::new().fallback(any(
        move |req: Request<Body>| {
            let seen = seen.clone();
            async move {
                let (parts, body) = req.into_parts();
                let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                let headers: Vec<(String, String)> = parts
                    .headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
                    .collect();
                seen.requests.lock().unwrap().push((
                    parts.method.to_string(),
                    parts.uri.to_string(),
                    headers,
                    String::from_utf8_lossy(&body).into_owned(),
                ));
                let bearer = parts
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer "));
                if bearer.is_some()
                    && bearer == seen.refuse_bearer.lock().unwrap().as_deref()
                {
                    return (
                        StatusCode::UNAUTHORIZED,
                        [("content-type", "application/json")],
                        r#"{"error":{"message":"Your authentication token has expired. Please try refreshing it.","code":"token_expired"}}"#,
                    )
                        .into_response();
                }
                if let Some((code, headers, body)) = seen.answer.lock().unwrap().clone() {
                    let mut res = (
                        StatusCode::from_u16(code).unwrap(),
                        [("content-type", "application/json")],
                        body,
                    )
                        .into_response();
                    for (k, v) in headers {
                        res.headers_mut().insert(k, v.parse().unwrap());
                    }
                    return res;
                }
                if let Some(code) = *seen.refuse.lock().unwrap() {
                    return (
                        StatusCode::from_u16(code).unwrap(),
                        [("content-type", "application/json")],
                        r#"{"type":"error","error":{"type":"rate_limit_error","message":"Error"}}"#,
                    )
                        .into_response();
                }
                let sse = if *seen.no_usage.lock().unwrap() {
                    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n\
                     event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                } else {
                    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":9,\"output_tokens\":1}}}\n\n\
                     event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":5}}\n\n"
                };
                (
                    [("content-type", "text/event-stream"), ("x-upstream", "stub")],
                    sse,
                )
                    .into_response()
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    port
}

struct Harness {
    app: axum::Router,
    /// The operator's API on the same node.
    api: axum::Router,
    store: Arc<Store>,
    manager: Manager,
    seen: Seen,
    state: AppState,
}

async fn harness(broker_toml: &str, allow: &[&str]) -> Harness {
    let seen = Seen::default();
    let port = start_upstream(seen.clone()).await;
    let store = Arc::new(Store::open_in_memory().unwrap());
    let mut cfg = Config::default();
    cfg.gateway.allow_hosts = allow.iter().map(|s| s.to_string()).collect();
    cfg.providers.clear();
    cfg.providers.insert(
        "stub".into(),
        Provider {
            credential: "stubcred".into(),
            upstream: format!("http://127.0.0.1:{port}"),
            shape: SHAPE_ANTHROPIC.into(),
            login: None,
            price: None,
            models: Vec::new(),
            discover: true,
            models_defaulted: false,
        },
    );
    // A ChatGPT/Codex subscription, answered by the same stub.
    cfg.providers.insert(
        "codex".into(),
        Provider {
            credential: "stubcred".into(),
            upstream: format!("http://127.0.0.1:{port}"),
            shape: SHAPE_OPENAI_CODEX.into(),
            login: None,
            price: None,
            models: Vec::new(),
            discover: true,
            models_defaulted: false,
        },
    );
    // One that embeds, with a sign-in of its own.
    cfg.providers.insert(
        "openai".into(),
        Provider {
            credential: "openaicred".into(),
            upstream: format!("http://127.0.0.1:{port}"),
            shape: SHAPE_OPENAI.into(),
            login: None,
            price: None,
            models: Vec::new(),
            discover: false,
            models_defaulted: false,
        },
    );
    cfg.providers.insert(
        "elsewhere".into(),
        Provider {
            credential: "stubcred".into(),
            upstream: "https://example.com".into(),
            shape: SHAPE_ANTHROPIC.into(),
            login: None,
            price: None,
            models: Vec::new(),
            ..Default::default()
        },
    );
    let cfg = Arc::new(cfg);
    let broker: Broker = toml::from_str(broker_toml).unwrap();
    let tools = Arc::new(Tools {
        broker: broker.shared(),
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
        manager: manager.clone(),
        cfg,
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: "n1".into(),
        tools,
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    let app = tracon::http::harness_router(state.clone());
    let api = tracon::http::router(state.clone());
    Harness {
        app,
        api,
        store,
        manager,
        seen,
        state,
    }
}

const STORE: &str = r#"
    [credentials.stubcred]
    kind = "api_key"
    provider = "stub"
    channels = ["work"]
    [credentials.stubcred.env]
    API_KEY = "real-key"
"#;
const LOOPBACK: &[&str] = &[r"^127\.0\.0\.1$"];

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Vec<(String, String)>, String) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("x-api-key", key)
        .header("authorization", format!("Bearer {key}"))
        .header("anthropic-beta", "effort-2025-11-24")
        .header("accept-encoding", "gzip, deflate, br")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

#[tokio::test]
async fn the_placeholder_never_reaches_the_provider_and_the_credential_does() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let token = h.manager.register_tool_token_for_test("s1", "work").await;
    let (status, headers, body) = call(
        &h.app,
        "POST",
        "/model/stub/v1/messages?beta=true",
        &token,
        json!({"model": "claude-x", "stream": true, "messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header(&headers, "x-upstream"), Some("stub"));
    assert!(
        body.contains("message_delta"),
        "body streamed through: {body}"
    );

    let seen = h.seen.requests.lock().unwrap();
    let (method, uri, up, up_body) = &seen[0];
    assert_eq!(method, "POST");
    assert_eq!(uri, "/v1/messages?beta=true");
    assert_eq!(header(up, "x-api-key"), Some("real-key"));
    assert!(
        header(up, "authorization").is_none(),
        "placeholder bearer stripped"
    );
    assert_eq!(header(up, "anthropic-beta"), Some("effort-2025-11-24"));
    // Asked uncompressed, so the node can read what comes back.
    assert_eq!(header(up, "accept-encoding"), Some("identity"));
    assert!(
        !format!("{up:?}{up_body}").contains(&token),
        "token leaked upstream"
    );
    assert!(up_body.contains("claude-x"));
    drop(seen);

    // Counted, with the tokens read off the stream.
    let totals = h.store.usage_since(Some("work"), 0).unwrap();
    assert_eq!(totals.len(), 1);
    assert_eq!(totals[0].provider, "stub");
    assert_eq!(totals[0].model.as_deref(), Some("claude-x"));
    assert_eq!(
        (
            totals[0].requests,
            totals[0].input_tokens,
            totals[0].output_tokens
        ),
        (1, 9, 5)
    );
}

/// A provider signed in once per channel: each session's request carries
/// the key of the sign-in its channel is served by.
#[tokio::test]
async fn each_channel_is_served_by_its_own_sign_in() {
    state::isolate();
    let store = format!(
        "{STORE}{}",
        r#"
    [credentials."stubcred@personal"]
    kind = "api_key"
    provider = "stub"
    channels = ["personal"]
    [credentials."stubcred@personal".env]
    API_KEY = "personal-key"
"#
    );
    let h = harness(&store, LOOPBACK).await;
    for (session, channel) in [("s1", "work"), ("s2", "personal")] {
        let token = h
            .manager
            .register_tool_token_for_test(session, channel)
            .await;
        let (status, _, body) = call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "stream": true, "messages": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{channel}: {body}");
    }
    let seen = h.seen.requests.lock().unwrap();
    let keys: Vec<_> = seen
        .iter()
        .map(|(_, _, up, _)| header(up, "x-api-key").map(str::to_string))
        .collect();
    assert_eq!(
        keys,
        [
            Some("real-key".to_string()),
            Some("personal-key".to_string())
        ]
    );
}

#[tokio::test]
async fn an_unknown_key_is_unauthorized_and_nothing_is_forwarded() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", "nope", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(h.seen.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_channel_without_the_credential_is_refused_before_forwarding() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let token = h
        .manager
        .register_tool_token_for_test("s2", "personal")
        .await;
    let (status, _, body) =
        call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("not bound"), "{body}");
    assert!(h.seen.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_channel_bound_to_other_providers_is_refused() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    h.store
        .channel_put("work", b"ring", r#"{"providers":["local-only"]}"#)
        .unwrap();
    let token = h.manager.register_tool_token_for_test("s3", "work").await;
    let (status, _, body) =
        call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("not bound to provider stub"), "{body}");
    assert!(h.seen.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_upstream_off_the_egress_allowlist_is_refused() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let token = h.manager.register_tool_token_for_test("s4", "work").await;
    let (status, _, body) = call(
        &h.app,
        "POST",
        "/model/elsewhere/v1/messages",
        &token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains("allowlist"), "{body}");
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/nowhere/v1/messages",
        &token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_probe_lists_models_and_cannot_call_inference() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let probe = h.manager.probe_token().to_string();
    let (status, _, _) = call(&h.app, "GET", "/model/stub/v1/models", &probe, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    for (method, path) in [
        ("POST", "/model/stub/v1/messages"),
        ("POST", "/model/stub/v1/messages/count_tokens"),
        ("GET", "/model/stub/v1/models/claude-x"),
    ] {
        let (status, _, body) = call(&h.app, method, path, &probe, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert!(body.contains("the node's own token"), "{body}");
    }
    let seen = h.seen.requests.lock().unwrap();
    assert_eq!(seen.len(), 1, "only the models list was forwarded");
    assert_eq!(header(&seen[0].2, "x-api-key"), Some("real-key"));
}

/// The node lists each provider's models through its own gateway with the
/// probe token, keeps the list in its store, and a failure keeps the last
/// good list (#1318).
#[tokio::test]
async fn the_node_lists_each_providers_models_through_its_gateway() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let page = json!({
        "data": [{"id": "claude-x", "display_name": "Claude X", "max_input_tokens": 200000, "lifecycle": "active"}],
        "has_more": false,
        "last_id": "claude-x",
    });
    let page: &'static str = Box::leak(page.to_string().into_boxed_str());
    *h.seen.answer.lock().unwrap() = Some((200, Vec::new(), page));
    tracon::http::api::refresh_catalogues(&h.state).await;
    let held = tracon::catalogue::of_provider("stub");
    assert_eq!(held.len(), 1, "one sign-in, one list: {held:?}");
    let (sign_in, stub) = held.into_iter().next().expect("listed");
    assert_eq!(stub.models.len(), 1);
    assert_eq!(stub.models[0].context, Some(200_000));
    assert!(stub.fetched_ms.is_some());
    assert_eq!(
        h.store.sign_in_catalogues().unwrap()[&("stub".to_string(), sign_in.clone())],
        stub
    );
    {
        let seen = h.seen.requests.lock().unwrap();
        let asked: Vec<_> = seen.iter().map(|r| r.1.as_str()).collect();
        assert!(asked.contains(&"/v1/models?limit=1000"), "{asked:?}");
        // Anthropic refuses a list without `anthropic-version` (#1383).
        let anthropic = seen.iter().find(|r| r.1.starts_with("/v1/models")).unwrap();
        assert_eq!(
            header(&anthropic.2, "anthropic-version"),
            Some("2023-06-01")
        );
        let codex = seen
            .iter()
            .find(|r| r.1.starts_with("/codex/models"))
            .unwrap();
        assert_eq!(header(&codex.2, "anthropic-version"), None);
        assert!(
            asked
                .iter()
                .any(|a| a.starts_with("/codex/models?client_version=")),
            "{asked:?}"
        );
        assert!(seen
            .iter()
            .all(|r| header(&r.2, "x-api-key") == Some("real-key")
                || header(&r.2, "authorization").is_some_and(|a| a.contains("real-key"))));
    }
    // The merged list is what the harness is wired with.
    let wiring = tracon::gateway::model::harness_wiring(
        &h.state.cfg,
        "h",
        "t",
        |_, _| true,
        tracon::catalogue::merged_union,
    );
    let stub_wired = wiring.providers.iter().find(|p| p.name == "stub").unwrap();
    assert_eq!(stub_wired.models[0].id, "claude-x");

    // A failure keeps what was listed, and says why.
    *h.seen.answer.lock().unwrap() = None;
    *h.seen.refuse.lock().unwrap() = Some(503);
    tracon::http::api::refresh_catalogues(&h.state).await;
    let after = tracon::catalogue::get("stub", &sign_in).unwrap();
    assert_eq!(after.models, stub.models);
    assert!(
        after.error.as_deref().is_some_and(|e| e.contains("503")),
        "{after:?}"
    );
}

#[tokio::test]
async fn only_inference_methods_and_paths_reach_the_provider() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let sid = "s-allow";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;

    // What inference needs, on an Anthropic-shaped provider.
    for (method, path) in [
        ("POST", "/model/stub/v1/messages"),
        ("POST", "/model/stub/v1/messages/count_tokens"),
        ("GET", "/model/stub/v1/models"),
        ("GET", "/model/stub/v1/models/claude-x"),
    ] {
        let (status, _, body) = call(&h.app, method, path, &token, json!({"messages": []})).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {body}");
    }
    assert_eq!(h.seen.requests.lock().unwrap().len(), 4);
    h.seen.requests.lock().unwrap().clear();

    // The account behind the credential, reachable on the same host with the
    // same key, is not this gateway's to lend — nor is a method inference
    // never uses.
    for (method, path) in [
        ("GET", "/model/stub/v1/organizations/me/api_keys"),
        ("POST", "/model/stub/v1/organizations/invites"),
        ("GET", "/model/stub/v1/organizations/usage_report/messages"),
        ("POST", "/model/stub/v1/files"),
        ("DELETE", "/model/stub/v1/messages/msg_1"),
        ("PUT", "/model/stub/v1/messages"),
    ] {
        let (status, _, body) = call(&h.app, method, path, &token, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert!(
            body.contains("is not a model call this gateway forwards"),
            "{method} {path}: {body}"
        );
        assert!(
            body.contains(method),
            "the refusal names the method: {body}"
        );
    }
    assert!(
        h.seen.requests.lock().unwrap().is_empty(),
        "the credential never reached upstream"
    );

    // The operator sees each refusal on the session that made it.
    let refused: Vec<_> = h
        .store
        .events_after(sid, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "gateway_refused")
        .collect();
    assert_eq!(refused.len(), 6);
    assert_eq!(refused[0].payload["provider"], "stub");
    assert_eq!(refused[0].payload["method"], "GET");
    assert_eq!(refused[0].payload["attempt"], 1);
    assert!(refused[0].payload["reason"]
        .as_str()
        .unwrap()
        .contains("/v1/organizations/me/api_keys"));
}

#[tokio::test]
async fn a_path_that_only_normalises_into_the_allowlist_is_refused() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let token = h
        .manager
        .register_tool_token_for_test("s-walk", "work")
        .await;
    for path in [
        "/model/stub/v1/messages/../../v1/organizations/me/api_keys",
        "/model/stub/v1/..%2forganizations%2fme",
        "/model/stub/v1/%2e%2e/organizations/me",
        "/model/stub/v1/messages%2f..%2forganizations",
        "/model/stub/v1/%252e%252e/organizations",
        "/model/stub/v1/organizations/me/api_keys?beta=true",
    ] {
        let (status, _, body) = call(&h.app, "GET", path, &token, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
    assert!(h.seen.requests.lock().unwrap().is_empty());

    // Redundant separators around an allowed path are normalised, and the
    // normalised path is what upstream is asked for.
    let (status, _, body) = call(
        &h.app,
        "POST",
        "/model/stub//v1/./messages?beta=true",
        &token,
        json!({"messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.seen.requests.lock().unwrap()[0].1,
        "/v1/messages?beta=true"
    );
}

#[tokio::test]
async fn an_oauth_credential_becomes_a_bearer_with_the_beta_flag_merged() {
    state::isolate();
    const OAUTH: &str = r#"
        [credentials.stubcred]
        kind = "oauth"
        provider = "stub"
        channels = ["work"]
        [credentials.stubcred.env]
        ACCESS_TOKEN = "at-1"
        REFRESH_TOKEN = "rt-1"
    "#;
    let h = harness(OAUTH, LOOPBACK).await;
    let token = h.manager.register_tool_token_for_test("s5", "work").await;
    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let seen = h.seen.requests.lock().unwrap();
    let up = &seen[0].2;
    assert_eq!(header(up, "authorization"), Some("Bearer at-1"));
    assert!(header(up, "x-api-key").is_none());
    assert_eq!(
        header(up, "anthropic-beta"),
        Some("oauth-2025-04-20,effort-2025-11-24")
    );
    assert!(
        !format!("{up:?}").contains("rt-1"),
        "refresh token never leaves the node"
    );
}

/// Claude Code's WebSearch is a server-side tool: the harness names it in
/// its Messages request and the provider runs the search, so it reaches
/// nothing but the provider. The gateway forwards it as asked, on a key and
/// on a subscription alike, and the provider's search results come back as
/// they were sent, while the harness's client-side fetch stays at the
/// boundary.
#[tokio::test]
async fn claude_codes_server_side_web_search_goes_through_the_gateway() {
    state::isolate();
    const OAUTH: &str = r#"
        [credentials.stubcred]
        kind = "oauth"
        provider = "stub"
        channels = ["work"]
        [credentials.stubcred.env]
        ACCESS_TOKEN = "at-1"
        REFRESH_TOKEN = "rt-1"
    "#;
    let search = json!({
        "type": "web_search_20250305",
        "name": "web_search",
        "max_uses": 5,
    });
    let answered = r#"{"type":"message","content":[{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search","input":{"query":"tracon"}},{"type":"web_search_tool_result","tool_use_id":"srvtoolu_1","content":[{"type":"web_search_result","url":"https://example.com/","title":"Example"}]}],"usage":{"input_tokens":3,"output_tokens":2,"server_tool_use":{"web_search_requests":1}}}"#;
    for broker in [STORE, OAUTH] {
        let h = harness(broker, LOOPBACK).await;
        *h.seen.answer.lock().unwrap() = Some((200, Vec::new(), answered));
        let token = h.manager.register_tool_token_for_test("s6", "work").await;
        let (status, _, body) = call(
            &h.app,
            "POST",
            "/model/stub/v1/messages?beta=true",
            &token,
            json!({
                "model": "claude-x",
                "messages": [{ "role": "user", "content": "search for tracon" }],
                "tools": [search],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let back: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(back["content"][1]["type"], "web_search_tool_result");
        let seen = h.seen.requests.lock().unwrap();
        let sent: Value = serde_json::from_str(&seen[0].3).unwrap();
        assert_eq!(sent["tools"], json!([search]), "{sent}");
    }
}

/// An Anthropic subscription is Claude Code's alone. A tracon-agent session
/// that reaches for it is refused before anything is forwarded, and the refusal is
/// on its log; a Claude Code session on the same credential goes through.
#[tokio::test]
async fn a_subscription_is_lent_to_claude_code_and_refused_to_native() {
    state::isolate();
    const OAUTH: &str = r#"
        [credentials.stubcred]
        kind = "oauth"
        provider = "stub"
        channels = ["work"]
        [credentials.stubcred.env]
        ACCESS_TOKEN = "at-1"
        REFRESH_TOKEN = "rt-1"
    "#;
    let h = harness(OAUTH, LOOPBACK).await;
    running_session_on(&h.store, "s-oc", "native");
    running_session_on(&h.store, "s-cc", "claude");

    let token = h.manager.register_tool_token_for_test("s-oc", "work").await;
    let (status, _, body) =
        call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body.to_string().contains("Claude Code only"),
        "the refusal names why: {body}"
    );
    assert!(h.seen.requests.lock().unwrap().is_empty());
    let refused = h.store.events_after("s-oc", 0, 100).unwrap();
    assert!(
        refused.iter().any(|e| e.kind == "gateway_refused"),
        "the refusal is on the session's log"
    );

    let token = h.manager.register_tool_token_for_test("s-cc", "work").await;
    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.seen.requests.lock().unwrap().len(), 1);
}

fn running_session_on(store: &Store, id: &str, harness: &str) {
    store.ensure_peer_node("n1").unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, tokens_used, state, turn_active, created_ms, updated_ms)
             VALUES (?1, 'n1', 'work', '/r', 'b', ?2, '1', 'm', 1000, 0, 'running', 1, 1, 1)",
            [id, harness],
        )
        .unwrap();
}

/// A running session row for `id` on the `work` channel, so events have
/// somewhere to land.
fn running_session(store: &Store, id: &str) {
    store.ensure_peer_node("n1").unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, tokens_used, state, turn_active, created_ms, updated_ms)
             VALUES (?1, 'n1', 'work', '/r', 'b', 'fake', '1', 'm', 1000, 0, 'running', 1, 1, 1)",
            [id],
        )
        .unwrap();
}

#[tokio::test]
async fn a_provider_that_refuses_a_turn_is_reported_on_the_session_as_it_retries() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let sid = "s-429";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    *h.seen.refuse.lock().unwrap() = Some(429);

    // The harness's own retry loop: two attempts, each answered by the
    // provider's own body, which reaches the harness unchanged.
    for _ in 0..2 {
        let (status, _, body) = call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "messages": []}),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(body.contains("rate_limit_error"), "{body}");
    }

    let errors: Vec<_> = h
        .store
        .events_after(sid, 0, 50)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "provider_error")
        .collect();
    assert_eq!(errors.len(), 2, "one event per failed attempt");
    assert_eq!(errors[0].payload["provider"], "stub");
    assert_eq!(errors[0].payload["status"], 429);
    assert_eq!(errors[0].payload["message"], "Error");
    assert_eq!(
        errors[0].payload["cause"], "throttled",
        "a bare rate_limit_error is throttling, not a spent window"
    );
    assert_eq!(errors[0].payload["attempt"], 1);
    assert_eq!(errors[1].payload["attempt"], 2);
    // Informational: the harness has not given up, so neither has the session.
    assert_eq!(
        h.store.get_session(sid).unwrap().unwrap().state,
        "running",
        "a provider error during a turn does not end the session"
    );

    // The node's own probe belongs to no session, so its failures record
    // nothing — and a call that succeeds says nothing either.
    let probe = h.manager.probe_token().to_string();
    call(&h.app, "GET", "/model/stub/v1/models", &probe, json!({})).await;
    *h.seen.refuse.lock().unwrap() = None;
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/stub/v1/messages",
        &token,
        json!({"model": "claude-x", "messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        h.store
            .events_after(sid, 0, 50)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "provider_error")
            .count(),
        2
    );
}

/// Each refusal says what kind it is, and an exhausted window carries the
/// reset the provider sent, and only that: a refusal without one has none.
#[tokio::test]
async fn a_refusal_is_classified_and_an_exhaustion_keeps_the_providers_reset() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let sid = "s-exhausted";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    let cases: Vec<Answer> = vec![
        (
            429,
            vec![
                ("anthropic-ratelimit-unified-status", "rejected".into()),
                ("anthropic-ratelimit-unified-reset", "1791374400".into()),
            ],
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Error"}}"#,
        ),
        (
            429,
            vec![],
            r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota"}}"#,
        ),
        (
            401,
            vec![],
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
        ),
        (
            529,
            vec![],
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ),
    ];
    for answer in cases {
        *h.seen.answer.lock().unwrap() = Some(answer);
        call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "messages": []}),
        )
        .await;
    }
    let errors: Vec<_> = h
        .store
        .events_after(sid, 0, 50)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "provider_error")
        .map(|e| e.payload)
        .collect();
    let causes: Vec<_> = errors.iter().map(|p| p["cause"].clone()).collect();
    assert_eq!(
        causes,
        vec![
            json!("exhausted"),
            json!("exhausted"),
            json!("auth"),
            json!("outage")
        ]
    );
    assert_eq!(errors[0]["reset_ms"], 1_791_374_400_000i64);
    assert!(errors[1]["reset_ms"].is_null(), "no reset is invented");
}

#[tokio::test]
async fn a_channel_at_its_daily_ceiling_is_refused_and_told_once_per_session() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    h.store
        .channel_put("work", b"ring", r#"{"ceiling_tokens_per_day": 100}"#)
        .unwrap();
    h.store.ensure_peer_node("n1").unwrap();
    // A running session on the channel, so the ceiling event has a row to land on.
    let sid = "s-ceiling";
    h.store
        .conn()
        .execute(
            "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, tokens_used, state, turn_active, created_ms, updated_ms)
             VALUES (?1, 'n1', 'work', '/r', 'b', 'fake', '1', 'm', 1000, 0, 'running', 0, 1, 1)",
            [sid],
        )
        .unwrap();
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    // Under the ceiling: the call goes through and its usage is counted.
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/stub/v1/messages",
        &token,
        json!({"model": "claude-x", "messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Spend the rest of today's tokens.
    h.store
        .record_usage(&tracon::store::UsageRow {
            channel: "work".into(),
            node_id: "n1".into(),
            session_id: Some(sid.into()),
            provider: "stub".into(),
            model: None,
            at_ms: tracon::store::now_ms(),
            input_tokens: 90,
            output_tokens: 10,
            requests: 1,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            request_id: None,
        })
        .unwrap();
    for _ in 0..2 {
        let (status, _, body) = call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "messages": []}),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert!(
            body.contains("daily ceiling") && body.contains("of 100 tokens"),
            "{body}"
        );
    }
    assert_eq!(
        h.seen.requests.lock().unwrap().len(),
        1,
        "nothing forwarded at the ceiling"
    );
    let kinds: Vec<String> = h
        .store
        .events_after(sid, 0, 50)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        kinds.iter().filter(|k| *k == "ceiling").count(),
        1,
        "{kinds:?}"
    );
    // The channel reports it, and a new session on it is refused with the figures.
    let (st, chans) = {
        let app = tracon::http::router(tracon::http::api::AppState {
            manager: h.manager.clone(),
            cfg: Arc::new(Config::default()),
            adapter: Arc::new(FakeAdapter {
                tx: Arc::new(tokio::sync::Mutex::new(None)),
                tokens: Arc::new(tokio::sync::Mutex::new(0)),
            }),
            node_id: "n1".into(),
            tools: Arc::new(Tools {
                broker: Broker::default().shared(),
                cfg: Arc::new(Config::default()),
                policy: tracon::policy::Policy::shipped_shared(),
                http: reqwest::Client::new(),
                session: Default::default(),
                upstream: Default::default(),
            }),
            mesh: None,
            auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
            enroll: Default::default(),
        });
        let req = Request::builder()
            .method("GET")
            .uri("/api/channels")
            .header("host", "127.0.0.1:7420")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let st = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let req = Request::builder()
            .method("POST")
            .uri("/api/sessions")
            .header("host", "127.0.0.1:7420")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"channel": "work", "repo_path": "/r", "model": "m", "work_item_id": "x", "phase": "plan"}).to_string(),
            ))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        (st, v)
    };
    assert_eq!(st, StatusCode::OK);
    let work = chans
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "work")
        .unwrap();
    assert_eq!(work["ceiling"]["state"], "at");
    assert_eq!(work["ceiling"]["ceiling"], 100);
    assert!(work["ceiling"]["usage_today"].as_i64().unwrap() >= 100);
}

#[tokio::test]
async fn a_session_over_budget_is_refused_mid_turn() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    h.store.ensure_peer_node("n1").unwrap();
    // 600 of a 1000-token budget already charged by settled turns.
    let sid = "s-budget";
    h.store
        .conn()
        .execute(
            "INSERT INTO session (id, node_id, channel, repo_path, branch, harness_id, harness_version, model,
                budget_tokens, tokens_used, state, turn_active, created_ms, updated_ms)
             VALUES (?1, 'n1', 'work', '/r', 'b', 'fake', '1', 'm', 1000, 600, 'running', 1, 1, 1)",
            [sid],
        )
        .unwrap();
    h.store.begin_turn(sid).unwrap();
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    let send = || {
        call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "messages": []}),
        )
    };
    let (status, _, _) = send().await;
    assert_eq!(status, StatusCode::OK);
    // The open turn spends the rest; the supervisor has not charged it yet.
    let usage = |input: i64| tracon::store::UsageRow {
        channel: "work".into(),
        node_id: "n1".into(),
        session_id: Some(sid.into()),
        provider: "stub".into(),
        model: None,
        at_ms: tracon::store::now_ms(),
        input_tokens: input,
        output_tokens: 0,
        requests: 1,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        request_id: None,
    };
    h.store.record_usage(&usage(400)).unwrap();
    assert_eq!(h.store.get_session(sid).unwrap().unwrap().tokens_used, 600);
    let (status, _, body) = send().await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body.contains("over its token budget"), "{body}");
    let forwarded = h.seen.requests.lock().unwrap().len();
    assert_eq!(forwarded, 1, "nothing forwarded over budget");
    let refused: Vec<_> = h
        .store
        .events_after(sid, 0, 50)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "gateway_refused")
        .collect();
    assert_eq!(refused.len(), 1);

    // Once the turn settles its spend is in `tokens_used`, not counted twice:
    // a raised budget lets the next turn through.
    tracon::metrics::settle_turn(&h.store, sid, Some(400), None);
    h.store
        .conn()
        .execute(
            "UPDATE session SET tokens_used = 1000, budget_tokens = 1500 WHERE id = ?1",
            [sid],
        )
        .unwrap();
    h.store.begin_turn(sid).unwrap();
    let (status, _, body) = send().await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Finding 10, from the gateway's side. A provider that answers without
/// reporting usage leaves the count at zero — there is nothing on the wire to
/// count and no estimator anywhere — but the requests are recorded beside it,
/// and that is what lets the turn be settled as *unmetered* rather than as a
/// turn that cost nothing. The zero and the requests have to travel together
/// or the distinction is lost here rather than later.
#[tokio::test]
async fn a_provider_that_reports_no_usage_leaves_a_turn_that_settles_unmetered() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let sid = "s-unmetered";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    *h.seen.no_usage.lock().unwrap() = true;

    for _ in 0..2 {
        let (status, _, body) = call(
            &h.app,
            "POST",
            "/model/stub/v1/messages",
            &token,
            json!({"model": "claude-x", "messages": []}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let totals = h.store.usage_since(Some("work"), 0).unwrap();
    assert_eq!(totals[0].requests, 2, "the requests happened");
    assert_eq!(
        (totals[0].input_tokens, totals[0].output_tokens),
        (0, 0),
        "and nothing on the wire said what they cost"
    );
    let settled = tracon::metrics::settle_turn(&h.store, sid, None, None);
    assert!(
        settled.unmetered(),
        "a turn the gateway could not count was settled as {settled:?}"
    );

    // A provider that does report usage settles as an ordinary turn.
    *h.seen.no_usage.lock().unwrap() = false;
    let sid = "s-metered";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/stub/v1/messages",
        &token,
        json!({"model": "claude-x", "messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let settled = tracon::metrics::settle_turn(&h.store, sid, Some(14), None);
    assert!(!settled.unmetered(), "{settled:?}");
}

/// A Codex plan's headers on a streamed answer and on a refusal: each call's
/// snapshot is kept beside its usage row and the newest is what the Usage
/// API reports. The same headers from any other shape are not read.
#[tokio::test]
async fn a_codex_subscription_s_limits_are_recorded_per_call_and_reported() {
    state::isolate();
    let h = harness(STORE, LOOPBACK).await;
    let sid = "s-codex";
    running_session(&h.store, sid);
    let token = h.manager.register_tool_token_for_test(sid, "work").await;
    let limits = |used: &str| {
        vec![
            ("content-type", "text/event-stream".to_string()),
            ("x-codex-primary-used-percent", used.to_string()),
            ("x-codex-primary-window-minutes", "300".to_string()),
            ("x-codex-primary-reset-at", "1792600000".to_string()),
            ("x-codex-secondary-used-percent", "12".to_string()),
            ("x-codex-secondary-window-minutes", "10080".to_string()),
            ("x-codex-credits-has-credits", "true".to_string()),
            ("x-codex-credits-balance", "7.5".to_string()),
            ("x-codex-credits-something-new", "kept".to_string()),
        ]
    };
    *h.seen.answer.lock().unwrap() = Some((
        200,
        limits("40"),
        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":3}}}\n\n",
    ));
    let (status, headers, _) = call(
        &h.app,
        "POST",
        "/model/codex/responses",
        &token,
        json!({"model": "gpt-5", "input": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header(&headers, "x-codex-primary-used-percent"),
        Some("40"),
        "the harness still sees the headers"
    );
    let first = h
        .store
        .latest_limit_snapshot("work", "codex", 0, None)
        .unwrap()
        .unwrap();
    assert!(first.usage_id.is_some());
    assert_eq!(first.primary.as_ref().unwrap().used_percent, 40.0);
    assert_eq!(
        first.secondary.as_ref().unwrap().window_minutes,
        Some(10_080)
    );
    assert_eq!(
        first.credits.as_ref().unwrap().balance.as_deref(),
        Some("7.5")
    );
    let raw: Value = serde_json::from_str(&first.raw_json).unwrap();
    assert_eq!(raw["x-codex-credits-something-new"], "kept");

    // The plan refuses: the refusal's own snapshot says which limit it hit.
    let mut refused = limits("100");
    refused[0] = ("content-type", "application/json".to_string());
    refused.push((
        "x-codex-rate-limit-reached-type",
        "rate_limit_reached".to_string(),
    ));
    *h.seen.answer.lock().unwrap() = Some((
        429,
        refused,
        r#"{"error":{"type":"usage_limit_reached","message":"limit"}}"#,
    ));
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/codex/responses",
        &token,
        json!({"model": "gpt-5", "input": []}),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let last = h
        .store
        .latest_limit_snapshot("work", "codex", 0, None)
        .unwrap()
        .unwrap();
    assert_ne!(last.usage_id, first.usage_id, "one snapshot per call");
    assert_eq!(last.reached_type.as_deref(), Some("rate_limit_reached"));
    assert_eq!(last.primary.as_ref().unwrap().used_percent, 100.0);

    let req = Request::builder()
        .uri("/api/usage?channel=work&since_ms=0")
        .header("host", "127.0.0.1:7420")
        .body(Body::empty())
        .unwrap();
    let res = h.api.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let reported = &v["codex_limits"][0];
    assert_eq!(reported["provider"], "codex");
    assert_eq!(reported["primary"]["used_percent"], 100.0);
    assert_eq!(reported["primary"]["window_minutes"], 300);
    assert_eq!(reported["primary"]["resets_at"], 1_792_600_000);
    assert_eq!(reported["credits"]["has_credits"], true);
    assert_eq!(reported["reached_type"], "rate_limit_reached");
    assert!(reported["observed_ms"].as_i64().unwrap() > 0);
    assert_eq!(v["codex_limits"].as_array().unwrap().len(), 1);
    // A window that ends before the first call shows no snapshot.
    let req = Request::builder()
        .uri("/api/usage?channel=work&since_ms=0&until_ms=1")
        .header("host", "127.0.0.1:7420")
        .body(Body::empty())
        .unwrap();
    let res = h.api.clone().oneshot(req).await.unwrap();
    let v: Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v["codex_limits"], json!([]));

    // An Anthropic-shaped provider sending the same headers records nothing.
    *h.seen.answer.lock().unwrap() = Some((200, limits("5"), "{}"));
    let (status, _, _) = call(
        &h.app,
        "POST",
        "/model/stub/v1/messages",
        &token,
        json!({"model": "claude-x", "messages": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(h
        .store
        .latest_limit_snapshot("work", "stub", 0, None)
        .unwrap()
        .is_none());
}

/// A subscription signed in with a refresh token the fake will renew, and the
/// node's providers wired to the gateway's broker against that fake.
async fn renewable_subscription() -> (Harness, support::oauth_fake::OAuthFake) {
    const OAUTH: &str = r#"
        [credentials.stubcred]
        kind = "oauth"
        provider = "stub"
        channels = ["work"]
        expires_ms = 4102444800000
        [credentials.stubcred.env]
        ACCESS_TOKEN = "at-1"
        REFRESH_TOKEN = "rt-1"
    "#;
    let h = harness(OAUTH, LOOPBACK).await;
    let fake = support::oauth_fake::OAuthFake::start().await;
    fake.with(|f| f.live_refresh = Some("rt-1".into()));
    let mut cfg = (*h.state.cfg).clone();
    cfg.providers.get_mut("stub").unwrap().login = Some("anthropic".into());
    let providers = tracon::providers::Providers::with_endpoints(
        Arc::new(cfg),
        h.state.tools.broker.clone(),
        proto::envelope::DataKey::from_bytes([9u8; 32]),
        fake.endpoints(),
        "n1".into(),
        Bus::new(),
    );
    h.manager.set_providers(providers);
    *h.seen.refuse_bearer.lock().unwrap() = Some("at-1".into());
    (h, fake)
}

fn bearers(seen: &Seen) -> Vec<String> {
    seen.requests
        .lock()
        .unwrap()
        .iter()
        .map(|(_, _, headers, _)| header(headers, "authorization").unwrap_or("").to_string())
        .collect()
}

/// A provider may end a subscription token days before the expiry it was
/// issued with. The clock would leave it refused until then; the gateway
/// renews it on the refusal and sends the call again, so the harness and
/// the node's own model listing never see the 401.
#[tokio::test]
async fn a_token_the_provider_ends_early_is_renewed_and_the_call_sent_again() {
    state::isolate();
    let (h, fake) = renewable_subscription().await;
    let token = h.manager.register_tool_token_for_test("s1", "work").await;

    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fake.with(|f| f.refreshes), 1);
    assert_eq!(bearers(&h.seen), ["Bearer at-1", "Bearer sk-ant-access-1"]);
    let held = h
        .state
        .tools
        .broker
        .read()
        .unwrap()
        .get("stubcred")
        .cloned()
        .unwrap();
    assert_eq!(held.env["ACCESS_TOKEN"], "sk-ant-access-1");
    assert_eq!(held.env["REFRESH_TOKEN"], "sk-ant-refresh-1");
    assert_eq!(held.grant_version, 1);

    // The next call carries the renewed token from the start.
    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fake.with(|f| f.refreshes), 1);
    assert_eq!(bearers(&h.seen).last().unwrap(), "Bearer sk-ant-access-1");
}

/// A token still refused once renewed is answered as refused: the gateway
/// renews a sign-in once, not on every retry the harness makes, and the copy
/// it renewed to is not renewed again in its turn.
#[tokio::test]
async fn a_token_still_refused_after_renewal_is_not_renewed_again_on_every_retry() {
    state::isolate();
    let (h, fake) = renewable_subscription().await;
    let token = h.manager.register_tool_token_for_test("s1", "work").await;
    *h.seen.refuse.lock().unwrap() = Some(401);
    *h.seen.refuse_bearer.lock().unwrap() = None;

    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(fake.with(|f| f.refreshes), 1);
    assert_eq!(bearers(&h.seen), ["Bearer at-1", "Bearer sk-ant-access-1"]);

    for _ in 0..3 {
        let (status, _, _) =
            call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        fake.with(|f| f.refreshes),
        1,
        "the renewed copy is not renewed again"
    );
    assert_eq!(
        h.seen.requests.lock().unwrap().len(),
        2 + 3,
        "each retry is sent once"
    );
}

/// A refresh the provider refuses ends in a new sign-in, as it does from the
/// clock, and the refusal is answered without a retry.
#[tokio::test]
async fn a_refused_token_whose_renewal_is_refused_asks_for_a_new_sign_in() {
    state::isolate();
    let (h, fake) = renewable_subscription().await;
    fake.with(|f| f.reject_refresh = true);
    let token = h.manager.register_tool_token_for_test("s1", "work").await;

    for _ in 0..2 {
        let (status, _, _) =
            call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(fake.with(|f| f.refreshes), 1);
    assert_eq!(bearers(&h.seen), ["Bearer at-1", "Bearer at-1"]);
    let listed = h.manager.providers().unwrap().list_private();
    let stub = listed.iter().find(|p| p["name"] == "stub").unwrap();
    assert_eq!(stub["state"], "needs_reconnect", "{stub}");
}

/// An API key the provider refuses is the operator's to replace; nothing is
/// renewed and the call is not sent twice.
#[tokio::test]
async fn a_refused_api_key_is_answered_as_refused_and_not_sent_again() {
    state::isolate();
    let (h, fake) = renewable_subscription().await;
    h.state.tools.broker.write().unwrap().put(
        "stubcred",
        toml::from_str::<tracon::broker::Credential>(
            "kind = \"api_key\"\nprovider = \"stub\"\nchannels = [\"work\"]\n[env]\nAPI_KEY = \"real-key\"\n",
        )
        .unwrap(),
    );
    *h.seen.refuse.lock().unwrap() = Some(401);
    let token = h.manager.register_tool_token_for_test("s1", "work").await;
    let (status, _, _) = call(&h.app, "POST", "/model/stub/v1/messages", &token, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(h.seen.requests.lock().unwrap().len(), 1);
    assert_eq!(fake.with(|f| f.refreshes), 0);
}

const EMBEDS: &str = r#"
    [credentials.openaicred]
    kind = "api_key"
    provider = "openai"
    channels = ["work"]
    [credentials.openaicred.env]
    API_KEY = "work-key"
    [credentials."openaicred@personal"]
    kind = "api_key"
    provider = "openai"
    channels = ["personal"]
    [credentials."openaicred@personal".env]
    API_KEY = "personal-key"
"#;

/// The node embeds a channel's text as that channel: on the channel's own
/// sign-in, counted against it, and refused where a session of the channel
/// would be (#1670).
#[tokio::test]
async fn the_node_embeds_for_a_channel_as_that_channel() {
    state::isolate();
    let h = harness(EMBEDS, LOOPBACK).await;
    for channel in ["work", "personal", "elsewhere", "home"] {
        h.store.channel_put(channel, b"ring", "{}").unwrap();
    }
    *h.seen.answer.lock().unwrap() = Some((
        200,
        Vec::new(),
        r#"{"data":[{"index":0,"embedding":[1.0]}],"model":"e","usage":{"prompt_tokens":60,"total_tokens":60}}"#,
    ));
    let embed = |channel: &str| {
        tracon::gateway::model::embed_for_channel(
            h.state.clone(),
            "openai".into(),
            channel.into(),
            json!({"model": "e", "input": ["text"]})
                .to_string()
                .into_bytes(),
        )
    };
    for (channel, key) in [
        ("work", "Bearer work-key"),
        ("personal", "Bearer personal-key"),
    ] {
        let (status, body) = embed(channel).await.unwrap();
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).contains("embedding"));
        let seen = h.seen.requests.lock().unwrap();
        let (method, uri, headers, _) = seen.last().unwrap();
        assert_eq!((method.as_str(), uri.as_str()), ("POST", "/v1/embeddings"));
        assert_eq!(header(headers, "authorization"), Some(key));
    }
    assert_eq!(h.store.usage_tokens_since("work", 0).unwrap(), 60);
    assert_eq!(h.store.usage_tokens_since("personal", 0).unwrap(), 60);

    // No sign-in, another provider's channel, and a channel out of budget.
    h.store
        .channel_put("home", b"ring", r#"{"providers":["local-only"]}"#)
        .unwrap();
    h.store
        .channel_put("work", b"ring", r#"{"ceiling_tokens_per_day": 60}"#)
        .unwrap();
    for (channel, refused) in [("elsewhere", 403), ("home", 403), ("work", 429)] {
        let (status, body) = embed(channel).await.unwrap();
        assert_eq!(
            status,
            refused,
            "{channel}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    assert_eq!(h.seen.requests.lock().unwrap().len(), 2);
}

/// The probe's token lists models. It cannot embed: that is a call for a
/// channel, and the token names none.
#[tokio::test]
async fn the_probe_may_not_embed() {
    state::isolate();
    let h = harness(EMBEDS, LOOPBACK).await;
    let probe = h.manager.probe_token().to_string();
    let (status, _, body) = call(
        &h.app,
        "POST",
        "/model/openai/v1/embeddings",
        &probe,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(h.seen.requests.lock().unwrap().is_empty());
}

/// Refusals reach the embedder as the channel's, not as an endpoint that is
/// down, and one channel refused does not stop a search of the others.
#[tokio::test]
async fn a_refused_channel_does_not_stop_the_others_embedding() {
    state::isolate();
    let h = harness(EMBEDS, LOOPBACK).await;
    for (channel, id) in [("elsewhere", "m1"), ("work", "m2")] {
        h.store.channel_put(channel, b"ring", "{}").unwrap();
        h.store
            .write_change(
                "n1",
                channel,
                "memory",
                tracon_sync::ChangeOp::Upsert,
                id,
                json!({
                    "channel": channel, "scope": "global", "kind": "fact", "body": "text",
                    "confidence": 1.0, "state": "active", "created_ms": 1, "updated_ms": 1,
                }),
            )
            .unwrap();
    }
    *h.seen.answer.lock().unwrap() = Some((
        200,
        Vec::new(),
        r#"{"data":[{"index":0,"embedding":[1.0,0.0]}]}"#,
    ));
    let mut cfg = (*h.state.cfg).clone();
    cfg.embed.enabled = true;
    cfg.embed.provider = Some("openai".into());
    cfg.embed.model = "e".into();
    cfg.embed.dim = 2;
    let gateway = {
        let state = h.state.clone();
        Arc::new(move |call: tracon::embed::Call| {
            Box::pin(tracon::gateway::model::embed_for_channel(
                state.clone(),
                call.provider,
                call.channel,
                call.body,
            )) as futures_core::future::BoxFuture<'static, _>
        })
    };
    let shared = Arc::new(tracon::embed::Shared::default());
    shared.set_gateway(gateway);
    let e = tracon::embed::Embedder::new(Arc::new(cfg), h.store.clone(), reqwest::Client::new())
        .sharing(shared);
    let err = e
        .index_record("memory", "m1", "elsewhere", "text")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, tracon::embed::EmbedError::Refused { channel, .. } if channel == "elsewhere"),
        "{err}"
    );
    assert_eq!(
        e.index_record("memory", "m2", "work", "text")
            .await
            .unwrap(),
        1
    );
    // The rebuild says which channel it could not do, once it has done the rest.
    assert!(tracon::embed::rebuild(&e).await.is_err());
    let near = e.neighbours(None, "question", 5).await;
    assert!(!near.degraded);
    assert_eq!(near.hits.len(), 1);
    // Asked of the refused channel alone, the search says it fell short.
    assert!(
        e.neighbours(Some("elsewhere"), "question", 5)
            .await
            .degraded
    );
}

async fn api(h: &Harness, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:7420")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5555,
        ))));
    let res = h.api.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())),
    )
}

/// Settings › Channels › Search: what it offers, what a save says, and what
/// is refused (#1670).
#[tokio::test]
async fn a_channel_is_given_an_embedding_model() {
    state::isolate();
    let h = harness(EMBEDS, LOOPBACK).await;
    h.store.channel_put("work", b"ring", "{}").unwrap();
    let path = "/api/channels/work/embedding";
    let bindings = "/api/channels/work/bindings";
    let (status, _) = api(&h, "GET", path, json!(null)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "off until turned on in Labs");
    h.store
        .kv_put("labs", r#"{"channel-embedding": true}"#)
        .unwrap();
    let (status, v) = api(&h, "GET", path, json!(null)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["choice"], Value::Null);
    // Only the one that can embed, and holds a sign-in for this channel.
    assert_eq!(
        v["providers"],
        json!([{ "name": "openai", "host": "127.0.0.1", "this_machine": true, "models": [] }])
    );

    for (model, why) in [("stub/e", "`anthropic`-shaped"), ("nonsense", "neither")] {
        let (status, v) = api(&h, "PUT", bindings, json!({ "embed.model": model })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{model}: {v}");
        assert!(v.to_string().contains(why), "{model}: {v}");
    }

    // The model answers no embedding: the save stands and says so.
    *h.seen.answer.lock().unwrap() = Some((400, Vec::new(), "no such model"));
    let (status, v) = api(&h, "PUT", bindings, json!({ "embed.model": "openai/e" })).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(
        v["embedding_error"]
            .as_str()
            .unwrap()
            .contains("no such model"),
        "{v}"
    );
    let (_, v) = api(&h, "GET", path, json!(null)).await;
    assert_eq!(v["choice"], "openai/e");
    assert_eq!(v["model"], "openai/e");
    assert_eq!(v["sent_to"]["this_machine"], true);
    assert!(
        v["error"].as_str().unwrap().contains("no such model"),
        "{v}"
    );

    // Another model that does.
    *h.seen.answer.lock().unwrap() = Some((
        200,
        Vec::new(),
        r#"{"data":[{"index":0,"embedding":[1.0,0.0]}]}"#,
    ));
    let (_, v) = api(&h, "PUT", bindings, json!({ "embed.model": "openai/f" })).await;
    assert_eq!(v["embedding_error"], Value::Null, "{v}");
    let (_, v) = api(&h, "PUT", bindings, json!({ "embed.model": null })).await;
    assert_eq!(v["bindings"]["embed"]["model"], Value::Null, "{v}");
}
