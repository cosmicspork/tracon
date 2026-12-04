//! One sign-in for the mesh (#1298): signed in at home, the operator is
//! signed in on any node of the mesh by home's word, signed with the
//! operator key the node pins, without the node holding a passkey or a
//! token of its own.

#[path = "support/mod.rs"]
mod support;
use support::{fake::FakeAdapter, state};

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use tracon::{
    broker::Broker,
    config::Config,
    http::{
        api::AppState,
        auth::{self, AuthState},
        mesh_auth,
    },
    mcp::Tools,
    session::Manager,
    store::{now_ms, AuthSessionRow, Store},
    stream::Bus,
};

const REMOTE: &str = "203.0.113.7:5000";
const HOME_ORIGIN: &str = "https://home.example.org";
const NODE_ORIGIN: &str = "https://laptop.example.org";
const TOKEN: &str = "trc1.secret";

fn home_id() -> String {
    "a".repeat(64)
}
fn node_id() -> String {
    "b".repeat(64)
}

struct Node {
    app: axum::Router,
    store: Arc<Store>,
    host: &'static str,
}

fn node(id: &str, origin: &'static str, home: bool) -> Node {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node(id).unwrap();
    store.set_operator_token(Some(&auth::hash(TOKEN))).unwrap();
    let mut cfg = Config::default();
    cfg.auth.public_origin = Some(origin.into());
    cfg.mesh.home = home;
    let cfg = Arc::new(cfg);
    let tools = Arc::new(Tools {
        broker: Broker::default().shared(),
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
        id.into(),
        tools.clone(),
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let state = AppState {
        manager,
        cfg,
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: id.into(),
        tools,
        mesh: None,
        auth: Arc::new(AuthState::load(&store, "127.0.0.1".into())),
        enroll: Default::default(),
    };
    let app = tracon::http::router(state.clone())
        .layer(axum::middleware::from_fn_with_state(state, auth::guard));
    let host = origin.strip_prefix("https://").unwrap();
    Node { app, store, host }
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    cookies: Vec<String>,
    text: String,
}

async fn send(
    n: &Node,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    content_type: Option<&str>,
    body: String,
) -> Reply {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", n.host);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    if let Some(ct) = content_type {
        b = b.header("content-type", ct);
    }
    let mut req = b.body(Body::from(body)).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(REMOTE.parse::<SocketAddr>().unwrap()));
    let res = n.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let location = res
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let cookies = res
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    Reply {
        status,
        location,
        cookies,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn signed_in(store: &Store) -> String {
    let now = now_ms();
    store
        .auth_session_insert(&AuthSessionRow {
            token_hash: auth::hash("home-browser"),
            created_ms: now,
            last_seen_ms: now,
            expires_ms: now + 600_000,
            user_agent: None,
            paired_ms: None,
            delegated_from: None,
        })
        .unwrap();
    "tracon_session=home-browser".into()
}

/// The assertion the page home showed posts, as the form would.
fn posted(page: &str) -> String {
    let start = page.find("name=\"assertion\" value=\"").expect("a form") + 24;
    let end = start + page[start..].find('"').unwrap();
    let json = page[start..end]
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("assertion", &json)
        .finish()
}

const FORM: &str = "application/x-www-form-urlencoded";

#[tokio::test]
async fn signed_in_at_home_the_operator_is_signed_in_on_another_node() {
    state::isolate();
    let (signing, _) = tracon::policy::bundle::generate_key();
    tracon::policy::bundle::write_key(&signing).unwrap();
    let home = node(&home_id(), HOME_ORIGIN, true);
    let laptop = node(&node_id(), NODE_ORIGIN, false);
    home.store.ensure_peer_node(&node_id()).unwrap();
    // What each heard in the other's hello.
    mesh_auth::note_hello(
        &home.store,
        &node_id(),
        &json!({ "public_origin": NODE_ORIGIN }),
    );
    mesh_auth::note_hello(
        &laptop.store,
        &home_id(),
        &json!({ "public_origin": HOME_ORIGIN, "home": true }),
    );

    // A browser with no session on the laptop is offered home's sign-in.
    let access = send(
        &laptop,
        "GET",
        "/api/admin/access",
        &[],
        None,
        String::new(),
    )
    .await;
    let access: serde_json::Value = serde_json::from_str(&access.text).unwrap();
    let url = format!("{HOME_ORIGIN}/auth/mesh/sign-in?target={}", node_id());
    assert_eq!(access["home_sign_in"], url.as_str());

    // Not signed in at home: sign in there first, then carry on.
    let path = format!("/auth/mesh/sign-in?target={}", node_id());
    let r = send(&home, "GET", &path, &[], None, String::new()).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r
        .location
        .unwrap()
        .starts_with("/?next=%2Fauth%2Fmesh%2Fsign-in"));

    // Signed in at home: a form that posts home's word to the laptop.
    let cookie = signed_in(&home.store);
    let r = send(
        &home,
        "GET",
        &path,
        &[("cookie", &cookie)],
        None,
        String::new(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        r.text
            .contains(&format!("action=\"{NODE_ORIGIN}/auth/mesh/accept\"")),
        "{}",
        r.text
    );
    let body = posted(&r.text);

    // The laptop takes it once, and gives the browser its own cookie.
    let r = send(
        &laptop,
        "POST",
        "/auth/mesh/accept",
        &[],
        Some(FORM),
        body.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    let session = r
        .cookies
        .iter()
        .find(|c| c.starts_with("tracon_session="))
        .expect("a cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let r = send(
        &laptop,
        "GET",
        "/api/node",
        &[("cookie", &session), ("origin", NODE_ORIGIN)],
        None,
        String::new(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = send(
        &laptop,
        "POST",
        "/auth/mesh/accept",
        &[],
        Some(FORM),
        body.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("already used"), "{}", r.text);

    // Home's word for one node is no use on another.
    let other = node(&"c".repeat(64), "https://other.example.org", false);
    let fresh = send(
        &home,
        "GET",
        &path,
        &[("cookie", &cookie)],
        None,
        String::new(),
    )
    .await;
    let r = send(
        &other,
        "POST",
        "/auth/mesh/accept",
        &[],
        Some(FORM),
        posted(&fresh.text),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("another node"), "{}", r.text);

    // Nor is a word the pinned operator key did not sign.
    let forged = posted(&fresh.text).replace("sig_hex%22%3A%22", "sig_hex%22%3A%2200");
    let r = send(
        &laptop,
        "POST",
        "/auth/mesh/accept",
        &[],
        Some(FORM),
        forged,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn only_home_signs_the_operator_in_elsewhere() {
    state::isolate();
    let (signing, _) = tracon::policy::bundle::generate_key();
    tracon::policy::bundle::write_key(&signing).unwrap();
    let laptop = node(&node_id(), NODE_ORIGIN, false);
    let cookie = signed_in(&laptop.store);
    let path = format!("/auth/mesh/sign-in?target={}", home_id());
    let r = send(
        &laptop,
        "GET",
        &path,
        &[("cookie", &cookie)],
        None,
        String::new(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    // And home itself offers no other home's sign-in.
    let home = node(&home_id(), HOME_ORIGIN, true);
    let access = send(&home, "GET", "/api/admin/access", &[], None, String::new()).await;
    let access: serde_json::Value = serde_json::from_str(&access.text).unwrap();
    assert!(access["home_sign_in"].is_null());
}
