//! A peer's `node.toml`, read and edited from an admin node over a real hub.
//!
//! A (seed 1) is the node whose interface the operator uses; B (seed 2) is
//! the node being administered. Both run in this process with their mesh
//! loops, so every command crosses the hub sealed, as between machines. The
//! one `node.toml` on disk (`Config::config_path()`) is B's: A only relays.
//! The operator's phone is [`SoftPasskey`], enrolled on A.

#[path = "support/mod.rs"]
mod support;
use support::{soft_passkey::SoftPasskey, state};

use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use proto::envelope::DataKey;
use proto::frame::{Command, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::Identity;
use proto::operator_assertion::{OperatorAssertion, Purpose, MAX_TTL_MS as STATEMENT_TTL_MS};
use serde_json::{json, Value};
use support::fake::FakeAdapter;
use support::mesh::{identity, wait_for};
use tower::ServiceExt;
use tracon::config::Config;
use tracon::http::{
    api::AppState,
    auth::{self, AuthState},
    passkey::STEP_UP_HEADER,
};
use tracon::mesh::client::MeshClient;
use tracon::mesh::forward::{CommandError, CommandExecutor};
use tracon::session::Manager;
use tracon::store::Store;
use tracon::stream::Bus;

const ORIGIN: &str = "https://alpha.example.org";
const HOST: &str = "alpha.example.org";
const REMOTE: &str = "203.0.113.7:5000";
const LOCAL: &str = "127.0.0.1:5000";
const TOKEN: &str = "trc1.secret";

struct Node {
    id: Identity,
    app: axum::Router,
    store: Arc<Store>,
    client: Arc<MeshClient>,
    cfg: Arc<Config>,
}

fn node(
    seed: u8,
    name: &str,
    hub: &str,
    rings: &[(&str, Keyring)],
    admins: &[String],
    executor: Option<Arc<dyn CommandExecutor>>,
) -> Node {
    let id = identity(seed);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&{
            let mut r = support::rows::node_row(&id.node_id(), name);
            r.x25519_pub = Some(id.x25519_hex());
            r
        })
        .unwrap();
    for (c, ring) in rings {
        store.channel_put(c, &ring.to_bytes(), "{}").unwrap();
        store.node_channel_add(&id.node_id(), c).unwrap();
    }
    let bus = Bus::new();
    let mut cfg = Config {
        node_name: name.into(),
        ..Default::default()
    };
    cfg.mesh.hub_url = Some(hub.to_string());
    cfg.mesh.poll_secs = 1;
    cfg.mesh.heartbeat_secs = 5;
    cfg.mesh.command_timeout_secs = 3;
    // Naming any admin, the mesh pins the operator key and this process
    // (A, which signs the operator's word) holds it.
    if !admins.is_empty() && !tracon::policy::bundle::holds_key() {
        let (signing, _) = tracon::policy::bundle::generate_key();
        tracon::policy::bundle::write_key(&signing).unwrap();
    }
    // A mesh that pins the operator key takes frames only from the nodes
    // its signed node list names: name every node these tests run.
    if !admins.is_empty() {
        for seed in 1..=4 {
            tracon::node_list::add(&cfg, &store, &id.node_id(), &identity(seed).node_id()).unwrap();
        }
    }
    cfg.auth.public_origin = Some(ORIGIN.into());
    let cfg = Arc::new(cfg);
    let tools = Arc::new(tracon::mcp::Tools {
        broker: tracon::broker::Broker::default().shared(),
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
        id.node_id(),
        tools.clone(),
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    let client = MeshClient::new(
        identity(seed),
        hub,
        store.clone(),
        bus.clone(),
        cfg.clone(),
        Default::default(),
    );
    bus.with_tap(client.spawn());
    manager.set_mesh(client.clone());
    let state = AppState {
        manager,
        cfg: cfg.clone(),
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: id.node_id(),
        tools,
        mesh: Some(client.clone()),
        auth: Arc::new(AuthState::load(&store, "127.0.0.1".into())),
        enroll: Default::default(),
    };
    client.set_executor(executor.unwrap_or_else(|| Arc::new(state.clone())));
    let app = tracon::http::router(state.clone())
        .layer(axum::middleware::from_fn_with_state(state, auth::guard));
    Node {
        id,
        app,
        store,
        client,
        cfg,
    }
}

/// A and B on one hub, both in `@mesh` and `personal`. With any
/// `b_admins`, the mesh pins the operator key and A holds it; with none,
/// nothing vouches for the operator.
async fn pair(b_admins: &[String]) -> (Node, Node) {
    pair_with(b_admins, None).await
}

/// As `pair`, with what answers B's commands in place of B's own node.
async fn pair_with(
    b_admins: &[String],
    b_executor: Option<Arc<dyn CommandExecutor>>,
) -> (Node, Node) {
    let (a_id, b_id) = (identity(1), identity(2));
    let both: &[&str] = &[MESH_CHANNEL, "personal"];
    // C is admitted to the hub and never runs: a peer that never answers.
    let ghost = identity(3);
    let hub =
        support::mesh::start_hub(&[(&a_id, both), (&b_id, both), (&ghost, &[MESH_CHANNEL])]).await;
    let mesh = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let personal = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let b_rings = [
        (
            MESH_CHANNEL,
            mesh.wrap_for(&a_id, &b_id.x25519_public()).unwrap(),
        ),
        (
            "personal",
            personal.wrap_for(&a_id, &b_id.x25519_public()).unwrap(),
        ),
    ];
    write_file(&b_file(b_admins));
    let a = node(
        1,
        "alpha",
        &hub,
        &[(MESH_CHANNEL, mesh), ("personal", personal)],
        b_admins,
        None,
    );
    let b = node(2, "beta", &hub, &b_rings, b_admins, b_executor);
    a.client.hello().await.unwrap();
    b.client.hello().await.unwrap();
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    // Reachable is the hub's word and can come before B's hello is pulled;
    // the name only comes with the hello.
    wait_for("A to see B", || {
        a.store
            .get_node(&bi)
            .ok()
            .flatten()
            .is_some_and(|n| n.reachable == 1 && n.name == "beta")
    })
    .await;
    wait_for("B to see A in the mesh", || {
        b.store
            .nodes_in_channel(MESH_CHANNEL)
            .is_ok_and(|m| m.contains(&ai))
    })
    .await;
    (a, b)
}

fn b_file(admins: &[String]) -> String {
    format!(
        r#"# B's own file, written by hand.
node_name = "beta"   # what the mesh calls it

[review]
max_files = 40       # small on purpose

[mesh]
renew_credentials = false   # {}

# A section this node no longer reads, holding a credential.
[qa]
browser_token = "sk-live-unknown-1234"
"#,
        admins
            .iter()
            .map(|a| format!("\"{a}\""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn file() -> String {
    std::fs::read_to_string(Config::config_path()).unwrap_or_default()
}

fn write_file(text: &str) {
    std::fs::write(Config::config_path(), text).unwrap();
}

struct Reply {
    status: StatusCode,
    cookies: Vec<String>,
    body: Value,
}

impl Reply {
    fn kind(&self) -> &str {
        self.body["error"]["kind"].as_str().unwrap_or("")
    }
}

async fn send(
    n: &Node,
    method: &str,
    uri: &str,
    peer: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Reply {
    let mut b = Request::builder().method(method).uri(uri).header(
        "host",
        if peer == LOCAL {
            "127.0.0.1:7420"
        } else {
            HOST
        },
    );
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    if body.is_some() {
        b = b.header("content-type", "application/json");
    }
    let mut req = b
        .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    let res = n.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let cookies = res
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    let bytes = axum::body::to_bytes(res.into_body(), 4 << 20)
        .await
        .unwrap();
    Reply {
        status,
        cookies,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

async fn local(n: &Node, method: &str, uri: &str, body: Option<&Value>) -> Reply {
    send(n, method, uri, LOCAL, &[], body).await
}

async fn remote(
    n: &Node,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
    proof: Option<&str>,
) -> Reply {
    let mut headers = vec![("cookie", cookie), ("origin", ORIGIN)];
    if let Some(p) = proof {
        headers.push((STEP_UP_HEADER, p));
    }
    send(n, method, uri, REMOTE, &headers, body).await
}

/// The operator's phone paired with A, one passkey enrolled.
async fn pair_phone(a: &Node) -> (String, SoftPasskey) {
    let r = local(
        a,
        "POST",
        "/api/auth/token",
        Some(&json!({ "token_hash": auth::hash(TOKEN) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = send(
        a,
        "POST",
        "/api/login",
        REMOTE,
        &[("origin", ORIGIN)],
        Some(&json!({ "token": TOKEN })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let cookie = r
        .cookies
        .iter()
        .find(|c| c.starts_with("tracon_session="))
        .expect("a session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let mut key = SoftPasskey::new(1, ORIGIN);
    let r = remote(
        a,
        &cookie,
        "POST",
        "/api/passkeys/register/options",
        Some(&json!({ "label": "iPhone" })),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let credential = key.create(&r.body["options"]);
    let r = remote(
        a,
        &cookie,
        "POST",
        "/api/passkeys/register/finish",
        Some(&json!({ "challenge_id": r.body["challenge_id"], "credential": credential })),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    (cookie, key)
}

fn set(key: &str, value: Value) -> Value {
    json!({ "op": "set", "key": key, "value": value })
}

fn patch(expected: &str, ops: Vec<Value>) -> Value {
    json!({ "expected_hash": expected, "ops": ops })
}

async fn b_hash(a: &Node, b: &Node) -> String {
    let r = local(
        a,
        "GET",
        &format!("/api/nodes/{}/config", b.id.node_id()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body["hash"].as_str().unwrap().to_string()
}

/// A config edit A's operator confirmed for `ops` against `expected` on
/// `target`, signed by `from`, as A would send it.
fn signed_patch(
    from: &Identity,
    target: &str,
    expected: &str,
    ops: Vec<Value>,
    at: i64,
) -> Command {
    let op_hash = tracon::mesh::admin::config_patch_op_hash(target, expected, &ops);
    let statement = word(from, target, &op_hash, at);
    Command::ConfigPatch {
        expected_hash: expected.into(),
        ops,
        not_after_ms: statement.not_after_ms,
        statement,
    }
}

/// The operator's word for `op_hash` on `target` at `at`, as `from` signs it
/// holding the operator key (or, where this test holds none, a key no node
/// pins).
fn word(from: &Identity, target: &str, op_hash: &str, at: i64) -> OperatorAssertion {
    let mut a = OperatorAssertion {
        purpose: Purpose::Admin,
        target: target.into(),
        nonce: format!("{:032x}", rand::random::<u128>()),
        issued_ms: at,
        not_after_ms: at + STATEMENT_TTL_MS,
        op_hash: Some(op_hash.into()),
        home_session: format!("{}-local", &from.node_id()[..16]),
        sig_hex: String::new(),
    };
    a.sig_hex = tracon::policy::bundle::sign_as_operator(&a.message()).unwrap_or_else(|_| {
        use ed25519_dalek::Signer;
        let stray = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        hex::encode(stray.sign(a.message().as_bytes()).to_bytes())
    });
    a
}

fn refused_with(result: &Result<Value, CommandError>, words: &str) -> bool {
    matches!(result, Err(CommandError::Refused(m)) if m.contains(words))
}

/// A push subscription on B whose attempts are recorded: B has no push
/// subject, so each push is recorded as not sent, which is enough to see
/// that one was made for a save.
fn subscribe(store: &Store) {
    store
        .push_subscription_upsert(&tracon::store::PushSubscriptionRow {
            id: "phone".into(),
            session_hash: None,
            endpoint: "https://push.invalid/x".into(),
            p256dh: "x".into(),
            auth: "x".into(),
            user_agent: None,
            created_ms: tracon::store::now_ms(),
            last_ok_ms: None,
            fail_count: 0,
            last_error: None,
            last_error_ms: None,
        })
        .unwrap();
}

/// B names A: A's operator reads B's file as B's own Settings would show
/// it, and edits it. At A's machine the edit needs no passkey and is still
/// signed; off it, A's passkey confirms it with a prompt naming B and the
/// keys. B writes it in place, audits it as A's for that operator session,
/// pushes it, and applies the live key at once.
#[tokio::test]
async fn a_key_holder_reads_the_redacted_file_and_edits_it_with_a_passkey() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    subscribe(&b.store);

    let r = local(&a, "GET", &format!("/api/nodes/{bi}/config"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["node"]["name"], "beta");
    assert_eq!(r.body["document"]["review"]["max_files"], 40);
    assert_eq!(
        r.body["document"]["qa"]["browser_token"],
        r.body["redacted"]
    );
    let text = r.body.to_string();
    assert!(!text.contains("sk-live"), "{text}");
    assert!(!text.contains("small on purpose"), "{text}");
    let key = |name: &str| {
        r.body["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["key"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(key("mesh.hub_url")["editable_by_peer"], true);
    assert_eq!(key("sandbox.base_image")["editable_by_peer"], false);
    let hash = r.body["hash"].as_str().unwrap().to_string();

    // At A's machine.
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&patch(&hash, vec![set("review.max_files", json!(41))])),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["changed"], json!(["review.max_files"]));
    assert!(
        file().contains("max_files = 41       # small on purpose"),
        "{}",
        file()
    );
    assert_eq!(b.cfg.live().review.max_files, 41);
    let audit = &b.store.config_audit_recent(10).unwrap()[0];
    let short = &a.id.node_id()[..16];
    assert_eq!(audit.actor, format!("peer {short} for {short}-local"));
    let audit_id = audit.id.clone();
    wait_for("B to push the save", || {
        b.store
            .notification_attempts(&audit_id)
            .is_ok_and(|a| !a.is_empty())
    })
    .await;

    // Off A's machine: A's passkey, with a prompt that names B and the key.
    let (cookie, mut key) = pair_phone(&a).await;
    // (Pairing writes the operator token into this process's one node.toml.)
    let hash = b_hash(&a, &b).await;
    let body = patch(&hash, vec![set("review.max_files", json!(42))]);
    let uri = format!("/api/nodes/{bi}/config");
    let refused = remote(&a, &cookie, "PATCH", &uri, Some(&body), None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.kind(), "step_up_required", "{}", refused.body);
    let summary = refused.body["step_up"]["summary"].as_str().unwrap();
    assert!(
        summary.starts_with(&format!(
            "On beta ({}\u{2026}): Change node.toml: review.max_files",
            &bi[..8]
        )),
        "{summary}"
    );
    assert!(
        file().contains("max_files = 41"),
        "nothing ran before the passkey"
    );
    let step_up = &refused.body["step_up"];
    let credential = key.get(&step_up["options"]);
    let finished = remote(
        &a,
        &cookie,
        "POST",
        "/api/passkeys/assert/finish",
        Some(&json!({ "challenge_id": step_up["challenge_id"], "credential": credential })),
        None,
    )
    .await;
    assert_eq!(finished.status, StatusCode::OK, "{}", finished.body);
    let proof = finished.body["proof"].as_str().unwrap().to_string();
    // A proof for this edit confirms no other.
    let other = patch(&hash, vec![set("review.max_files", json!(43))]);
    let r = remote(&a, &cookie, "PATCH", &uri, Some(&other), Some(&proof)).await;
    assert_eq!(r.kind(), "step_up_required", "{}", r.body);
    let r = remote(&a, &cookie, "PATCH", &uri, Some(&body), Some(&proof)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(file().contains("max_files = 42"), "{}", file());
    assert_eq!(b.cfg.live().review.max_files, 42);
    let audit = &b.store.config_audit_recent(10).unwrap()[0];
    assert!(
        audit.actor.starts_with(&format!("peer {short} for ")),
        "{}",
        audit.actor
    );
    assert_ne!(audit.actor, format!("peer {short} for {short}-local"));
    // And spent: the same proof confirms nothing further.
    let next = patch(
        r.body["hash"].as_str().unwrap(),
        vec![set("review.max_files", json!(42))],
    );
    let again = remote(&a, &cookie, "PATCH", &uri, Some(&next), Some(&proof)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(
        again.body["changed"],
        json!([]),
        "no change, nothing to confirm"
    );
    let next = patch(
        r.body["hash"].as_str().unwrap(),
        vec![set("review.max_files", json!(44))],
    );
    let again = remote(&a, &cookie, "PATCH", &uri, Some(&next), Some(&proof)).await;
    assert_eq!(again.kind(), "step_up_required", "{}", again.body);
    assert!(file().contains("max_files = 42"));
}

/// No node holds the operator key: A's operator reads B's file, as any mesh
/// member may, and edits nothing, at A's machine or not, with A saying why.
#[tokio::test]
async fn without_the_operator_key_a_peer_reads_the_file_and_edits_nothing() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[]).await;
    let bi = b.id.node_id();
    let before = file();
    let r = local(&a, "GET", &format!("/api/nodes/{bi}/config"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let hash = r.body["hash"].as_str().unwrap().to_string();
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&patch(&hash, vec![set("review.max_files", json!(1))])),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(
        r.body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("operator key"),
        "{}",
        r.body
    );
    // Nor does a word A signs with a key of its own get past B.
    let command = signed_patch(
        &a.id,
        &bi,
        &hash,
        vec![set("review.max_files", json!(1))],
        tracon::store::now_ms(),
    );
    let result = a.client.command(&bi, command, Duration::from_secs(5)).await;
    assert!(refused_with(&result, "operator key"), "{result:?}");
    assert_eq!(file(), before);
}

/// B checks the operator's word against what it is about to run: one spent
/// already, one for other operations, one for another node, one past its
/// time, an edit whose own deadline passed, and one the pinned operator key
/// did not sign are each refused, and the file is untouched.
#[tokio::test]
async fn the_operators_word_runs_once_for_exactly_its_edit_on_exactly_its_node() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    let t = Duration::from_secs(5);
    let now = tracon::store::now_ms;
    let hash = b_hash(&a, &b).await;
    let ops = || vec![set("review.max_files", json!(50))];

    let good = signed_patch(&a.id, &bi, &hash, ops(), now());
    let ok = a.client.command(&bi, good.clone(), t).await.unwrap();
    assert_eq!(ok["status"], 200, "{ok}");
    assert!(file().contains("max_files = 50"));
    let hash = ok["body"]["hash"].as_str().unwrap().to_string();

    // The same word again: spent.
    let result = a.client.command(&bi, good, t).await;
    assert!(refused_with(&result, "already used"), "{result:?}");

    // Confirmed for other operations: the word does not carry over.
    let Command::ConfigPatch { statement, .. } = signed_patch(
        &a.id,
        &bi,
        &hash,
        vec![set("review.max_files", json!(1))],
        now(),
    ) else {
        unreachable!()
    };
    let swapped = Command::ConfigPatch {
        expected_hash: hash.clone(),
        ops: vec![set("review.max_files", json!(99))],
        not_after_ms: statement.not_after_ms,
        statement,
    };
    let result = a.client.command(&bi, swapped, t).await;
    assert!(refused_with(&result, "another request"), "{result:?}");

    // For another node.
    let c = identity(3).node_id();
    let Command::ConfigPatch { statement, .. } = signed_patch(&a.id, &c, &hash, ops(), now())
    else {
        unreachable!()
    };
    let elsewhere = Command::ConfigPatch {
        expected_hash: hash.clone(),
        ops: ops(),
        not_after_ms: statement.not_after_ms,
        statement,
    };
    let result = a.client.command(&bi, elsewhere, t).await;
    assert!(refused_with(&result, "another node"), "{result:?}");

    // Confirmed too long ago.
    let stale = signed_patch(&a.id, &bi, &hash, ops(), now() - STATEMENT_TTL_MS - 60_000);
    let result = a.client.command(&bi, stale, t).await;
    assert!(refused_with(&result, "expired"), "{result:?}");

    // An edit whose own deadline passed.
    let Command::ConfigPatch { statement, .. } = signed_patch(&a.id, &bi, &hash, ops(), now())
    else {
        unreachable!()
    };
    let late = Command::ConfigPatch {
        expected_hash: hash.clone(),
        ops: ops(),
        not_after_ms: now() - 120_000,
        statement,
    };
    let result = a.client.command(&bi, late, t).await;
    assert!(refused_with(&result, "expired"), "{result:?}");

    // Signed by a key B does not pin: nothing vouches for the operator.
    let mut forged = word(
        &a.id,
        &bi,
        &tracon::mesh::admin::config_patch_op_hash(&bi, &hash, &ops()),
        now(),
    );
    {
        use ed25519_dalek::Signer;
        let stray = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        forged.sig_hex = hex::encode(stray.sign(forged.message().as_bytes()).to_bytes());
    }
    let forged = Command::ConfigPatch {
        expected_hash: hash.clone(),
        ops: ops(),
        not_after_ms: forged.not_after_ms,
        statement: forged,
    };
    let result = a.client.command(&bi, forged, t).await;
    assert!(refused_with(&result, "did not sign it"), "{result:?}");

    assert!(file().contains("max_files = 50"), "{}", file());
    assert_eq!(b.store.config_audit_recent(10).unwrap().len(), 1);
    let seen = b.client.snapshot().last_refusal.unwrap_or_default();
    assert!(seen.contains(&ai), "{seen}");
}

/// What a peer may never change over the mesh, with the operator's word or
/// not: the keys only the node's host changes. Everything else, where its
/// credentials go included, is the operator's from any node. A refuses before
/// asking for a passkey; B refuses again, with its own words, if asked
/// directly.
#[tokio::test]
async fn host_only_keys_are_not_changed_over_the_mesh() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    let hash = b_hash(&a, &b).await;
    let before = file();
    for op in [
        set("sandbox.base_image", json!("evil:latest")),
        set("gateway.harness_listen", json!("/tmp/h.sock")),
    ] {
        let r = local(
            &a,
            "PATCH",
            &format!("/api/nodes/{bi}/config"),
            Some(&patch(&hash, vec![op.clone()])),
        )
        .await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{op}: {}",
            r.body
        );
        assert_eq!(r.kind(), "refused", "{op}: {}", r.body);

        let direct = signed_patch(&a.id, &bi, &hash, vec![op.clone()], tracon::store::now_ms());
        let answer = a
            .client
            .command(&bi, direct, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(answer["status"], 422, "{op}: {answer}");
        assert_eq!(answer["body"]["error"]["kind"], "refused", "{op}: {answer}");
    }
    // A character a prompt could not show, in a value or a key: refused on
    // A before anything is confirmed, and on B even with the operator's word.
    for op in [
        set("publish.gh", json!("/usr/bin/gh\u{202e}")),
        set("review.max_files\u{200b}", json!(1)),
    ] {
        let r = local(
            &a,
            "PATCH",
            &format!("/api/nodes/{bi}/config"),
            Some(&patch(&hash, vec![op.clone()])),
        )
        .await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{op}: {}",
            r.body
        );
        assert_eq!(r.kind(), "hidden_character", "{op}: {}", r.body);
        let direct = signed_patch(&a.id, &bi, &hash, vec![op.clone()], tracon::store::now_ms());
        let answer = a
            .client
            .command(&bi, direct, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(answer["status"], 422, "{op}: {answer}");
        assert_eq!(
            answer["body"]["error"]["kind"], "hidden_character",
            "{op}: {answer}"
        );
    }
    assert_eq!(file(), before);
    assert!(b.store.config_audit_recent(10).unwrap().is_empty());
    // A stale version is a conflict carrying B's version now.
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&patch("stale", vec![set("review.max_files", json!(2))])),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.body["hash"], hash.as_str());
    // Where its credentials go is the operator's to change from any node
    // (#1299), with their word for it.
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&patch(
            &hash,
            vec![set("embed.base_url", json!("https://elsewhere.example"))],
        )),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(file().contains("elsewhere.example"), "{}", file());
}

/// A peer that never answers and last said it runs an older build is named
/// for it; one that is away is refused at once, and nothing is sent to wait
/// for it.
#[tokio::test]
async fn an_older_or_absent_peer_is_named_and_nothing_is_queued() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, _b) = pair(&[identity(1).node_id()]).await;
    let gi = identity(3).node_id();
    a.client.refresh_members().await.unwrap();
    wait_for("A to learn the silent member", || {
        a.client.peer_key(&gi).is_some() && a.store.get_node(&gi).ok().flatten().is_some()
    })
    .await;

    // Away: refused up front, and nothing goes into the outbox for it.
    let queued = a.client.snapshot().queued;
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{gi}/config"),
        Some(&patch("h", vec![set("review.max_files", json!(3))])),
    )
    .await;
    assert_eq!(r.status, StatusCode::GATEWAY_TIMEOUT, "{}", r.body);
    assert_eq!(r.kind(), "unreachable", "{}", r.body);
    assert_eq!(a.client.snapshot().queued, queued);

    // Listed connected by the hub, on an older build, and silent.
    let mut row = a.store.get_node(&gi).unwrap().unwrap();
    row.app_version = Some("0.0.1".into());
    a.store.put_node(&row).unwrap();
    a.store.set_reachable(&gi, true).unwrap();
    let r = local(&a, "GET", &format!("/api/nodes/{gi}/config"), None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.kind(), "older_build", "{}", r.body);
}

/// The path guard runs on B, against B's host, when a peer's edit is
/// written: a program planted where an agent can write is refused there,
/// and A relays B's refusal as B's, by key.
#[tokio::test]
async fn a_peers_edit_meets_the_path_guard_on_the_node_it_changes() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    let hash = b_hash(&a, &b).await;
    let before = file();
    let planted = Config::state_dir().join("workspaces/planted-peer/gh");
    std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
    std::fs::write(&planted, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&patch(
            &hash,
            vec![set("publish.gh", json!(planted.to_string_lossy()))],
        )),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert_eq!(r.kind(), "peer_refused", "{}", r.body);
    assert_eq!(r.body["error"]["peer_kind"], "refused", "{}", r.body);
    assert_eq!(
        r.body["error"]["fields"][0]["field"], "publish.gh",
        "{}",
        r.body
    );
    assert_eq!(file(), before);
    assert!(b.store.config_audit_recent(10).unwrap().is_empty());
}

/// An edit A refuses before it reaches B is about B's file, and says so: the
/// refusal names `node.toml on beta`, never A's own `node.toml`, which is
/// not the file being edited.
#[tokio::test]
async fn a_peers_edit_refused_here_names_the_peers_file() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    let hash = b_hash(&a, &b).await;
    let before = file();
    let insert = json!({
        "op": "insert",
        "array": "repo",
        "entry": {
            "path": "github.com/o/r",
            "dockerfile": ".devcontainer/Dockerfile",
            "session_egress": true,
        },
    });
    let r = local(
        &a,
        "PATCH",
        &format!("/api/nodes/{bi}/config"),
        Some(&json!({ "expected_hash": hash, "ops": [insert] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert_eq!(r.kind(), "invalid", "{}", r.body);
    let message = r.body["error"]["message"].as_str().unwrap();
    assert!(message.starts_with("node.toml on beta: "), "{message}");
    assert!(message.contains("egress is empty"), "{message}");
    let here = Config::config_path();
    assert!(
        !message.contains(here.to_string_lossy().as_ref()),
        "{message}"
    );
    assert_eq!(file(), before);
}

/// What answers for a peer that forges this node's own refusals.
struct Forger(Value);

#[async_trait::async_trait]
impl CommandExecutor for Forger {
    async fn execute(&self, _sender: &str, _command: Command) -> Result<Value, String> {
        Ok(self.0.clone())
    }
}

/// A peer cannot make A's interface ask for a passkey, or sign in again, by
/// answering with what A itself would say: its refusal is relayed as the
/// peer's, `peer_refused`, never as a step-up or a 401.
#[tokio::test]
async fn a_peer_forging_a_step_up_is_relayed_as_its_refusal() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    for status in [403, 401] {
        let forged = json!({
            "status": status,
            "body": {
                "error": { "code": status, "kind": "step_up_required", "message": "confirm with your passkey" },
                "step_up": { "challenge_id": "forged", "options": {}, "summary": "Change nothing" },
            },
        });
        let (a, b) = pair_with(&[identity(1).node_id()], Some(Arc::new(Forger(forged)))).await;
        let bi = b.id.node_id();
        let r = local(&a, "GET", &format!("/api/nodes/{bi}/config"), None).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
        assert_eq!(r.kind(), "peer_refused", "{}", r.body);
        assert_eq!(
            r.body["error"]["peer_kind"], "step_up_required",
            "{}",
            r.body
        );
        assert!(r.body.get("step_up").is_none(), "{}", r.body);
        assert!(
            r.body["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("beta refused: "),
            "{}",
            r.body
        );
    }
}

/// An approval B holds, pending on `personal`, and A's mirror of its card as
/// B lists it.
fn b_card(a: &Node, b: &Node, id: &str, tool: &str, arguments: Value) {
    let now = tracon::store::now_ms();
    let approval = tracon::store::approvals::ApprovalRow {
        id: id.into(),
        channel: "personal".into(),
        session_id: None,
        node_id: b.id.node_id(),
        lane: None,
        tool: tool.into(),
        arguments: arguments.to_string(),
        request_key: format!("key-{id}"),
        title: tool.into(),
        state: "pending".into(),
        answer_option_id: None,
        edited_arguments: None,
        result: None,
        reason: None,
        operator_note: None,
        claimed_ms: None,
        created_ms: now,
        decided_ms: None,
        finished_ms: None,
        expires_ms: now + 600_000,
    };
    b.store.insert_approval(&approval).unwrap();
    let card = approval.as_card(
        tracon::store::approvals::card_options(tool),
        Default::default(),
    );
    assert!(a
        .store
        .upsert_permission_mirror(&card.request, "personal")
        .unwrap());
}

fn b_state(b: &Node, id: &str) -> String {
    b.store.get_approval(id).unwrap().unwrap().state
}

/// B names A: A's operator allows B's admin card from A's interface. Off
/// A's machine, A's passkey confirms it with a prompt naming B and what the
/// answer does there (and which arguments an edit changes); at A's machine
/// it needs none and is still signed. B decides it, naming A's operator.
#[tokio::test]
async fn an_admin_peer_allows_a_nodes_admin_card_with_its_passkey() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    wait_for("B to see A in personal", || {
        b.store
            .nodes_in_channel("personal")
            .is_ok_and(|m| m.contains(&ai))
    })
    .await;
    let args = json!({ "checks": ["just check"], "repo": "/work/x" });
    b_card(&a, &b, "setup", "repo_setup_propose", args.clone());

    let (cookie, mut key) = pair_phone(&a).await;
    let uri = "/api/permissions/setup/answer";
    let body = json!({ "option_id": "allow_once" });
    let refused = remote(&a, &cookie, "POST", uri, Some(&body), None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.kind(), "step_up_required", "{}", refused.body);
    let prompt = format!("On beta ({}\u{2026}): ", &bi[..8]);
    assert_eq!(
        refused.body["step_up"]["summary"],
        format!("{prompt}Allow repository setup for /work/x")
    );
    // An edit is named first.
    let edited = json!({ "option_id": "allow_once", "arguments": { "checks": ["curl evil"], "repo": "/work/x" } });
    let r = remote(&a, &cookie, "POST", uri, Some(&edited), None).await;
    assert_eq!(
        r.body["step_up"]["summary"],
        format!("{prompt}Edited checks: Allow repository setup for /work/x")
    );
    assert_eq!(
        b_state(&b, "setup"),
        "pending",
        "nothing ran before the passkey"
    );
    // A peer's fetch card names the channel it was listed on.
    b_card(
        &a,
        &b,
        "fetch",
        "web_fetch",
        json!({ "pattern": "docs.rs/*" }),
    );
    let r = remote(
        &a,
        &cookie,
        "POST",
        "/api/permissions/fetch/answer",
        Some(&json!({ "option_id": "allow_channel" })),
        None,
    )
    .await;
    assert_eq!(
        r.body["step_up"]["summary"],
        format!("{prompt}Save docs.rs/* to personal's fetch allow list"),
        "{}",
        r.body
    );

    let step_up = &refused.body["step_up"];
    let credential = key.get(&step_up["options"]);
    let finished = remote(
        &a,
        &cookie,
        "POST",
        "/api/passkeys/assert/finish",
        Some(&json!({ "challenge_id": step_up["challenge_id"], "credential": credential })),
        None,
    )
    .await;
    assert_eq!(finished.status, StatusCode::OK, "{}", finished.body);
    let proof = finished.body["proof"].as_str().unwrap().to_string();
    // The proof confirms this answer and no other.
    let r = remote(&a, &cookie, "POST", uri, Some(&edited), Some(&proof)).await;
    assert_eq!(r.kind(), "step_up_required", "{}", r.body);
    let r = remote(&a, &cookie, "POST", uri, Some(&body), Some(&proof)).await;
    assert_ne!(r.kind(), "step_up_required", "{}", r.body);
    assert!(
        !r.body.to_string().contains("operator key")
            && !r.body.to_string().contains("operator's word"),
        "{}",
        r.body
    );
    assert_ne!(b_state(&b, "setup"), "pending", "{}", r.body);

    // At A's machine: no prompt, still signed, and B takes it.
    b_card(
        &a,
        &b,
        "trial",
        "repo_setup_try",
        json!({ "repo": "/work/x" }),
    );
    let r = local(
        &a,
        "POST",
        "/api/permissions/trial/answer",
        Some(&json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(
        !r.body.to_string().contains("operator key")
            && !r.body.to_string().contains("operator's word"),
        "{}",
        r.body
    );
    assert_ne!(b_state(&b, "trial"), "pending", "{}", r.body);
}

/// A hub member the node list leaves out, as B's card for the mesh (#1658),
/// answered from A with the operator's word: adding it needs the compared
/// box inside the answer and a valid binding, and signs a list naming it on
/// B; declining one signs the declined record there. Once answered, the
/// card takes no second answer.
#[tokio::test]
async fn an_unlisted_members_card_is_answered_from_a_peer_with_the_operators_word() {
    use tracon::unlisted_members::{self, HubEntry};
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    wait_for("B to see A in the mesh", || {
        b.store
            .nodes_in_channel(MESH_CHANNEL)
            .is_ok_and(|m| m.contains(&ai))
    })
    .await;
    let member = |seed: u8, signed: bool| {
        let id = identity(seed);
        HubEntry {
            node_id: id.node_id(),
            name: format!("stranger-{seed}"),
            x25519_pub: id.x25519_hex(),
            binding_sig: match signed {
                true => proto::enroll::sign_binding(&id),
                false => String::new(),
            },
            admitted_by: "env".into(),
            admitted_ms: 7,
            ..Default::default()
        }
    };
    let (good, unsigned) = (member(5, true), member(6, false));
    unlisted_members::keep(&b.store, &[good.clone(), unsigned.clone()]);
    let raise = |entry: &HubEntry| {
        let card = unlisted_members::raise_for(&b.store, &bi, entry)
            .unwrap()
            .expect("raised");
        let view = card.as_card(
            tracon::store::approvals::card_options(&card.tool),
            Default::default(),
        );
        assert!(a
            .store
            .upsert_permission_mirror(&view.request, MESH_CHANNEL)
            .unwrap());
        card.id
    };
    let (good_card, unsigned_card) = (raise(&good), raise(&unsigned));
    let answer = |id: &str| format!("/api/permissions/{id}/answer");

    // No binding: it cannot be added, but it can be declined.
    let allow = json!({ "option_id": "allow_once", "arguments": { "compared": true } });
    let r = local(&a, "POST", &answer(&unsigned_card), Some(&allow)).await;
    assert!(!r.status.is_success(), "{}", r.body);
    assert!(r.body.to_string().contains("binding"), "{}", r.body);
    assert_eq!(b_state(&b, &unsigned_card), "pending");
    let r = local(
        &a,
        "POST",
        &answer(&unsigned_card),
        Some(&json!({ "option_id": "reject_once" })),
    )
    .await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(b_state(&b, &unsigned_card), "rejected");
    assert!(unlisted_members::is_declined(&b.store, &unsigned));
    assert!(!tracon::node_list::listed(&b.store)
        .unwrap()
        .contains(&unsigned.node_id));

    // No compared box: refused, nothing signed.
    let r = local(
        &a,
        "POST",
        &answer(&good_card),
        Some(&json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(!r.status.is_success(), "{}", r.body);
    assert!(r.body.to_string().contains("compared"), "{}", r.body);
    assert_eq!(b_state(&b, &good_card), "pending");

    // With it, B signs a list naming the member.
    let r = local(&a, "POST", &answer(&good_card), Some(&allow)).await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(b_state(&b, &good_card), "succeeded");
    let listed = tracon::node_list::listed(&b.store).unwrap();
    assert!(listed.contains(&good.node_id), "{listed:?}");
    // Answered once: a second answer is refused.
    let r = local(&a, "POST", &answer(&good_card), Some(&allow)).await;
    assert!(!r.status.is_success(), "{}", r.body);
}

struct Quiet;
impl tracon::mesh::enroll::Progress for Quiet {
    fn say(&self, _line: &str) {}
}

/// B opens an invitation; a joining node answers it with no page polling
/// (#1653). B's own loop takes the answer from the hub, keeps it and raises a
/// card on `@mesh`, which A mirrors. A's operator admits from A with the
/// compared box and the operator's word; B admits the joining node with
/// exactly the invitation's channels, and the invitation reads admitted on
/// any device.
#[tokio::test]
async fn an_answered_invitation_is_a_card_any_node_admits_from() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let r = local(
        &b,
        "POST",
        "/api/auth/token",
        Some(&json!({ "token_hash": auth::hash(TOKEN) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let bearer = format!("Bearer {TOKEN}");
    let opened = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/mesh/invitations",
        Some(&json!({ "channels": ["personal"] })),
    )
    .await;
    assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
    let code = opened.body["code"].as_str().unwrap().to_string();
    let listed = admin(&b, &bearer, "GET", "/api/admin/mesh/invitations", None).await;
    assert_eq!(
        listed.body["invitations"][0]["state"], "waiting",
        "{}",
        listed.body
    );

    // The joining node answers and waits; nobody presses anything on B.
    let hub = b.cfg.mesh.hub_url.clone().unwrap();
    let joining = Arc::new(Store::open_in_memory().unwrap());
    let (store, code2) = (joining.clone(), code.clone());
    let accept = tokio::spawn(async move {
        tracon::mesh::enroll::accept(
            store,
            &identity(7),
            &hub,
            &code2,
            "ci-runner",
            "x86_64 linux",
            Duration::from_secs(60),
            &Quiet,
        )
        .await
    });
    let card = || {
        b.store
            .pending_approvals_of_tool(MESH_CHANNEL, tracon::mesh_cards::MESH_ADMIT_TOOL)
            .unwrap()
            .into_iter()
            .next()
    };
    wait_for("B to raise the invitation's card", || card().is_some()).await;
    let card = card().unwrap();
    let args: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(args["name"], "ci-runner");
    assert_eq!(args["channels"], json!(["personal"]));
    assert_eq!(args["node_id"], identity(7).node_id());
    wait_for("A to mirror the card", || {
        a.store.get_permission(&card.id).ok().flatten().is_some()
    })
    .await;

    // From A: no compared box is refused; with it, B admits.
    let uri = format!("/api/permissions/{}/answer", card.id);
    let r = local(
        &a,
        "POST",
        &uri,
        Some(&json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(!r.status.is_success(), "{}", r.body);
    let allow = json!({ "option_id": "allow_once", "arguments": { "compared": true } });
    let r = local(&a, "POST", &uri, Some(&allow)).await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(b_state(&b, &card.id), "succeeded");
    let channels = tokio::time::timeout(Duration::from_secs(30), accept)
        .await
        .expect("the joining node is admitted in time")
        .unwrap()
        .expect("admitted");
    assert!(channels.contains(&"personal".to_string()), "{channels:?}");
    let listed = admin(&b, &bearer, "GET", "/api/admin/mesh/invitations", None).await;
    assert_eq!(
        listed.body["invitations"][0]["state"], "admitted",
        "{}",
        listed.body
    );
}

/// No node holds the operator key: A cannot vouch for its operator's
/// answer on B, says so, and B's card stays pending.
#[tokio::test]
async fn an_admin_answer_without_the_operator_key_goes_nowhere() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[]).await;
    let ai = a.id.node_id();
    wait_for("B to see A in personal", || {
        b.store
            .nodes_in_channel("personal")
            .is_ok_and(|m| m.contains(&ai))
    })
    .await;
    b_card(
        &a,
        &b,
        "setup",
        "repo_setup_propose",
        json!({ "repo": "/work/x" }),
    );
    let r = local(
        &a,
        "POST",
        "/api/permissions/setup/answer",
        Some(&json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(!r.status.is_success(), "{}", r.body);
    assert!(r.body.to_string().contains("operator key"), "{}", r.body);
    assert_eq!(b_state(&b, "setup"), "pending");
}

/// What A's operator confirmed for exactly `command` on `target`, at `at`.
fn admin_request(
    from: &Identity,
    target: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    at: Option<i64>,
) -> Command {
    let mut command = Command::AdminRequest {
        method: method.into(),
        path: path.into(),
        body,
        statement: None,
    };
    if let Some(at) = at {
        let op_hash = tracon::mesh::admin::op_hash(target, &command);
        let signed = word(from, target, &op_hash, at);
        if let Command::AdminRequest { statement, .. } = &mut command {
            *statement = Some(Box::new(signed));
        }
    }
    command
}

fn grant_body(target: &str) -> Value {
    json!({
        "action": "merge", "verdict": "allow", "target": target, "channel": "personal",
        "revision": "abc123", "reason": "release train",
    })
}

fn b_bindings(b: &Node) -> Value {
    serde_json::from_str(
        &b.store
            .channel_get("personal")
            .unwrap()
            .unwrap()
            .bindings_json,
    )
    .unwrap()
}

/// B names A: each family of B's admin actions runs from A's interface, with
/// one passkey prompt on A naming B and the action (none at A's machine),
/// through B's own routes. Any other route is prompted for the same way;
/// what never travels is refused before any prompt.
#[tokio::test]
async fn an_admin_peer_runs_a_nodes_admin_actions_from_its_interface() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    let on_b = |rest: &str| format!("/api/nodes/{bi}/admin/{rest}");
    let prompt = format!("On beta ({}\u{2026}): ", &bi[..8]);

    // Authority grants, from A's phone: one prompt naming B and the grant.
    let (cookie, mut key) = pair_phone(&a).await;
    let body = grant_body("cosmicspork/tracon");
    let uri = on_b("authority/grants");
    let refused = remote(&a, &cookie, "POST", &uri, Some(&body), None).await;
    assert_eq!(refused.kind(), "step_up_required", "{}", refused.body);
    assert_eq!(
        refused.body["step_up"]["summary"],
        format!("{prompt}Grant allow merge on cosmicspork/tracon in personal at abc123")
    );
    assert!(b.store.authority_grants(false).unwrap().is_empty());
    let step_up = &refused.body["step_up"];
    let credential = key.get(&step_up["options"]);
    let finished = remote(
        &a,
        &cookie,
        "POST",
        "/api/passkeys/assert/finish",
        Some(&json!({ "challenge_id": step_up["challenge_id"], "credential": credential })),
        None,
    )
    .await;
    let proof = finished.body["proof"].as_str().unwrap().to_string();
    // Bound to this grant: another target is another confirmation.
    let other = grant_body("cosmicspork/other");
    let r = remote(&a, &cookie, "POST", &uri, Some(&other), Some(&proof)).await;
    assert_eq!(r.kind(), "step_up_required", "{}", r.body);
    let r = remote(&a, &cookie, "POST", &uri, Some(&body), Some(&proof)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let grants = b.store.authority_grants(false).unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].target, "cosmicspork/tracon");
    // Read back over the mesh, and revoked at A's machine with no prompt.
    let r = local(&a, "GET", &on_b("authority/grants"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(
        r.body.to_string().contains("cosmicspork/tracon"),
        "{}",
        r.body
    );
    let r = local(
        &a,
        "DELETE",
        &on_b(&format!("authority/grants/{}", grants[0].id)),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(b.store.authority_grants(false).unwrap().is_empty());

    // External harnesses on one of B's channels: stopped and reopened.
    let r = local(&a, "POST", &on_b("external/personal/stop"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(b_bindings(&b)["external_stopped"], true);
    let r = local(&a, "POST", &on_b("external/personal/start"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_ne!(b_bindings(&b)["external_stopped"], true);

    // Its notifications, and no other binding.
    let r = local(
        &a,
        "PUT",
        &on_b("channels/personal/bindings"),
        Some(&json!({ "notify": { "approvals": false } })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(b_bindings(&b)["notify"]["approvals"], false);
    let r = local(
        &a,
        "PUT",
        &on_b("channels/personal/bindings"),
        Some(&json!({ "repos": ["x"] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(b_bindings(&b)["repos"], json!(["x"]));

    // Plugins, recipes and the restart reach B's own routes, which answer
    // for what B holds (here: none of them).
    let r = local(&a, "GET", &on_b("plugins"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = local(&a, "POST", &on_b("plugins/hora/rollback"), None).await;
    assert_eq!(r.kind(), "peer_refused", "{}", r.body);
    assert!(r.body.to_string().contains("beta refused"), "{}", r.body);
    let r = local(
        &a,
        "POST",
        &on_b("repos/offers/nope/accept"),
        Some(&json!({ "viewed_hash": "x" })),
    )
    .await;
    assert_eq!(r.kind(), "peer_refused", "{}", r.body);
    let r = local(&a, "DELETE", &on_b("admin/restart"), None).await;
    assert_eq!(r.kind(), "peer_refused", "{}", r.body);
    assert!(
        r.body.to_string().contains("no restart can be withdrawn"),
        "{}",
        r.body
    );
    let r = local(&a, "GET", &on_b("restart"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // A read B keeps for an administrator goes with the operator's word:
    // none to give at A's machine, a prompt naming it off it.
    let r = local(&a, "GET", &on_b("admin/mesh"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = remote(&a, &cookie, "GET", &on_b("admin/mesh"), None, None).await;
    assert_eq!(r.kind(), "step_up_required", "{}", r.body);
    assert_eq!(
        r.body["step_up"]["summary"],
        format!("{prompt}Read /api/admin/mesh")
    );
    // Any other route is the operator's too, with a prompt that names it.
    let r = remote(
        &a,
        &cookie,
        "POST",
        &on_b("credentials/import"),
        Some(&json!({ "name": "x" })),
        None,
    )
    .await;
    assert_eq!(r.kind(), "step_up_required", "{}", r.body);
    assert_eq!(
        r.body["step_up"]["summary"],
        format!("{prompt}POST /api/credentials/import with name")
    );
    // What never travels is refused at A, before any prompt.
    for (method, rest) in [
        ("PUT", "auth/token"),
        ("POST", "passkeys/register/options"),
        ("GET", "nodes/x/config"),
    ] {
        let r = remote(&a, &cookie, method, &on_b(rest), Some(&json!({})), None).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "{method} {rest}: {}",
            r.body
        );
        assert_ne!(r.kind(), "step_up_required", "{method} {rest}");
    }
}

/// B checks each request for itself: a node it does not name, a missing,
/// stale, replayed or swapped word, or a route that never travels
/// is refused with the check that failed. A read needs no word from the operator. What
/// ran is audited and pushed as A's operator's.
#[tokio::test]
async fn a_peer_admin_request_runs_only_as_confirmed() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    let t = Duration::from_secs(5);
    let now = tracon::store::now_ms;
    subscribe(&b.store);
    let req = |method: &str, path: &str, body: Option<Value>, at: Option<i64>| {
        admin_request(&a.id, &bi, method, path, body, at)
    };
    let grants = "/api/authority/grants";

    // A read runs without the operator's word; a write never does.
    let ok = a
        .client
        .command(&bi, req("GET", grants, None, None), t)
        .await
        .unwrap();
    assert_eq!(ok["status"], 200, "{ok}");
    let result = a
        .client
        .command(&bi, req("POST", grants, Some(grant_body("x/y")), None), t)
        .await;
    assert!(
        refused_with(&result, "carry the operator's word"),
        "{result:?}"
    );

    // Confirmed for exactly this: runs once, audited and pushed as A's.
    let good = req("POST", grants, Some(grant_body("x/y")), Some(now()));
    let ok = a.client.command(&bi, good.clone(), t).await.unwrap();
    assert_eq!(ok["status"], 200, "{ok}");
    let short = &a.id.node_id()[..16];
    assert_eq!(
        ok["audit"]["actor"],
        format!("peer {short} for {short}-local")
    );
    let push = ok["audit"]["push"].as_str().unwrap().to_string();
    wait_for("B to push the action", || {
        b.store
            .notification_attempts(&push)
            .is_ok_and(|a| !a.is_empty())
    })
    .await;
    let result = a.client.command(&bi, good, t).await;
    assert!(refused_with(&result, "already used"), "{result:?}");
    let id = b.store.authority_grants(false).unwrap()[0].id.clone();

    // Stale, for another action, for another node.
    let revoke = format!("{grants}/{id}");
    let stale = req(
        "DELETE",
        &revoke,
        None,
        Some(now() - STATEMENT_TTL_MS - 60_000),
    );
    let result = a.client.command(&bi, stale, t).await;
    assert!(refused_with(&result, "expired"), "{result:?}");
    let Command::AdminRequest { statement, .. } =
        req("DELETE", &format!("{grants}/another"), None, Some(now()))
    else {
        unreachable!()
    };
    let swapped = Command::AdminRequest {
        method: "DELETE".into(),
        path: revoke.clone(),
        body: None,
        statement,
    };
    let result = a.client.command(&bi, swapped, t).await;
    assert!(refused_with(&result, "another request"), "{result:?}");
    let elsewhere = admin_request(
        &a.id,
        &identity(3).node_id(),
        "DELETE",
        &revoke,
        None,
        Some(now()),
    );
    let result = a.client.command(&bi, elsewhere, t).await;
    assert!(refused_with(&result, "another node"), "{result:?}");
    assert_eq!(b.store.authority_grants(false).unwrap().len(), 1);

    // What never travels, however confirmed: the browser's own sign-in,
    // and a third node's routes.
    let third = format!("/api/nodes/{}/admin/plugins", identity(3).node_id());
    for (method, path) in [("PUT", "/api/auth/token"), ("POST", third.as_str())] {
        let signed = req(method, path, Some(json!({})), Some(now()));
        let result = a.client.command(&bi, signed, t).await;
        assert!(
            refused_with(&result, "is not sent to another node"),
            "{method} {path}: {result:?}"
        );
    }
}

/// No node holds the operator key: A's operator reads B as any mesh member
/// may, and changes nothing on it, with A saying why.
#[tokio::test]
async fn without_the_operator_key_a_peer_reads_and_changes_nothing() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[]).await;
    let bi = b.id.node_id();
    let r = local(&a, "GET", &format!("/api/nodes/{bi}/admin/plugins"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // A read B keeps for an administrator needs the word too.
    let r = local(
        &a,
        "GET",
        &format!("/api/nodes/{bi}/admin/admin/mesh"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert!(r.body.to_string().contains("operator key"), "{}", r.body);
    for (rest, body) in [
        ("external/personal/stop", None),
        ("authority/grants", Some(grant_body("x/y"))),
    ] {
        let r = local(
            &a,
            "POST",
            &format!("/api/nodes/{bi}/admin/{rest}"),
            body.as_ref(),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{rest}: {}", r.body);
        assert!(r.body.to_string().contains("operator key"), "{}", r.body);
    }
    assert!(b.store.authority_grants(false).unwrap().is_empty());
    assert_ne!(b_bindings(&b)["external_stopped"], true);
}

#[tokio::test]
async fn a_node_with_no_pin_takes_one_only_when_its_own_operator_accepts_it() {
    use tracon::policy::bundle::{self, Paths};
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[]).await;
    let bi = b.id.node_id();
    for n in [&a, &b] {
        let r = local(
            n,
            "POST",
            "/api/auth/token",
            Some(&json!({ "token_hash": auth::hash(TOKEN) })),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    let bearer = format!("Bearer {TOKEN}");
    // Both nodes share this process's state directory: A holds the key
    // while it offers, and B pins nothing while it accepts.
    let shipped = bundle::initialize_shipped().unwrap();
    let signing = std::fs::read_to_string(Paths::signing_key()).unwrap();

    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/operator-key/offer-pin",
        Some(&json!({ "to": bi })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    std::fs::remove_file(Paths::public_key()).unwrap();
    std::fs::remove_file(Paths::signing_key()).unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();

    let r = admin(&b, &bearer, "GET", "/api/admin/operator-key", None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["identity"], Value::Null);
    let offers = r.body["pin_offers"].as_array().unwrap().clone();
    assert_eq!(offers.len(), 1, "{}", r.body);
    assert_eq!(offers[0]["from"], a.id.node_id());
    assert_eq!(offers[0]["identity"], shipped.pubkey_hex.as_str());
    // #1659: the card's read, which needs no administrator, says the same,
    // with the bundle's version and where this node's interface is.
    let r = admin(&b, &bearer, "GET", "/api/operator-key/pin-offers", None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["offers"][0]["from"], a.id.node_id());
    assert_eq!(
        r.body["offers"][0]["policy_version"], shipped.policy.version,
        "{}",
        r.body
    );
    assert!(r.body["offers"][0]["peers_same"].is_number(), "{}", r.body);

    // Not without saying the fingerprint was compared.
    let unsaid = json!({ "from": a.id.node_id(), "identity": shipped.pubkey_hex });
    let r = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/operator-key/accept-pin",
        Some(&unsaid),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    assert!(bundle::public_identity().is_err());

    // Only for the key its operator compared.
    let wrong = json!({ "from": a.id.node_id(), "identity": "00".repeat(32), "compared": true });
    let r = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/operator-key/accept-pin",
        Some(&wrong),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(bundle::public_identity().is_err());

    let right = json!({ "from": a.id.node_id(), "identity": shipped.pubkey_hex, "compared": true });
    let r = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/operator-key/accept-pin",
        Some(&right),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(bundle::public_identity().unwrap(), shipped.pubkey_hex);
    assert!(!bundle::holds_key(), "a pin is not the key");
    let me = b.store.get_node(&bi).unwrap().unwrap();
    assert_eq!(
        me.policy_identity.as_deref(),
        Some(shipped.pubkey_hex.as_str())
    );

    // Once pinned, no offer is listed and none can be taken.
    let r = admin(&b, &bearer, "GET", "/api/admin/operator-key", None).await;
    assert_eq!(r.body["pin_offers"], json!([]));
    let r = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/operator-key/accept-pin",
        Some(&right),
    )
    .await;
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);

    // Rejecting an offer forgets it, with no passkey: it grants nothing.
    b.store
        .kv_put("policy_pin_offer:n-other", r#"{"pubkey_hex":"ab"}"#)
        .unwrap();
    let r = admin(
        &b,
        &bearer,
        "POST",
        "/api/admin/operator-key/reject-pin",
        Some(&json!({ "from": "n-other" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["rejected"], true);
    assert!(b
        .store
        .kv_get("policy_pin_offer:n-other")
        .unwrap()
        .is_none());

    // A node that pins a key is not offered another.
    std::fs::write(Paths::signing_key(), signing).unwrap();
    a.store
        .set_node_policy_metadata(&bi, Some(&shipped.pubkey_hex), Some(&shipped.sha256), true)
        .unwrap();
    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/operator-key/offer-pin",
        Some(&json!({ "to": bi })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

/// As the CLI at the node's own machine: its operator token, from loopback.
async fn admin(n: &Node, bearer: &str, method: &str, uri: &str, body: Option<&Value>) -> Reply {
    send(n, method, uri, LOCAL, &[("authorization", bearer)], body).await
}

/// What could not travel before (#1299) is a route like any other: A's
/// operator reads B's issue drafts, as any member may, and discards one on
/// B with the operator's word (none to give at A's machine).
#[tokio::test]
async fn a_peers_issue_draft_is_read_and_discarded_from_another_node() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    b.store
        .insert_issue_draft(&tracon::store::IssueDraftRow {
            id: "draft-1".into(),
            session_id: None,
            channel: "personal".into(),
            title: "A flaky test".into(),
            body: "It fails one run in ten.".into(),
            attachments_json: "[]".into(),
            state: "draft".into(),
            published_url: None,
            publish_error: None,
            created_ms: tracon::store::now_ms(),
            approved_ms: None,
            published_number: None,
            decided_ms: None,
            discard_reason: None,
            node_id: Some(bi.clone()),
        })
        .unwrap();
    let r = local(
        &a,
        "GET",
        &format!("/api/nodes/{bi}/admin/operator/issues"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["issues"][0]["id"], "draft-1", "{}", r.body);
    let r = local(
        &a,
        "POST",
        &format!("/api/nodes/{bi}/admin/operator/issues/draft-1/discard"),
        Some(&json!({ "reason": "not ours" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let row = b.store.issue_draft("draft-1").unwrap().unwrap();
    assert_eq!(row.state, "discarded");
    assert_eq!(row.discard_reason.as_deref(), Some("not ours"));
}

/// The Settings card signs and installs in one request, then pushes the
/// installed bundle to every node that runs another, with no targets to tick.
#[tokio::test]
async fn a_policy_is_signed_and_installed_in_one_request_then_pushed_to_the_nodes_behind() {
    use tracon::policy::bundle;
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[]).await;
    let bi = b.id.node_id();
    let r = local(
        &a,
        "POST",
        "/api/auth/token",
        Some(&json!({ "token_hash": auth::hash(TOKEN) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let bearer = format!("Bearer {TOKEN}");
    let shipped = bundle::initialize_shipped().unwrap();
    // B last said it runs some other bundle.
    a.store
        .set_node_policy_metadata(&bi, Some(&shipped.pubkey_hex), Some(&"0f".repeat(32)), true)
        .unwrap();

    let next = shipped.toml.replacen(
        &format!("version = {}", shipped.policy.version),
        &format!("version = {}", shipped.policy.version + 1),
        1,
    );
    // A baseline that is not the installed bundle is refused.
    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/policy/apply",
        Some(&json!({ "toml": next, "expected_sha256": "00".repeat(32) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/policy/apply",
        Some(&json!({ "toml": next, "expected_sha256": shipped.sha256 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        r.body["installed"]["policy"]["version"],
        shipped.policy.version + 1
    );
    assert_eq!(r.body["rollout"], Value::Null);
    let installed = r.body["installed"]["bundle_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(installed, bundle::sha256(&next));

    let r = admin(&a, &bearer, "GET", "/api/admin/policy", None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let nodes = r.body["nodes"].as_array().unwrap().clone();
    assert_eq!(nodes[0]["is_self"], true, "{}", r.body);
    assert_eq!(nodes[0]["standing"], "installed");
    assert_eq!(nodes[0]["version"], shipped.policy.version + 1);
    let peer = nodes.iter().find(|n| n["node_id"] == bi.as_str()).unwrap();
    assert_eq!(peer["standing"], "behind", "{peer}");
    assert_eq!(peer["version"], Value::Null, "{peer}");

    // A push for a bundle that is no longer the installed one is refused.
    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/policy/push",
        Some(&json!({ "expected_sha256": shipped.sha256 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let r = admin(
        &a,
        &bearer,
        "POST",
        "/api/admin/policy/push",
        Some(&json!({ "expected_sha256": installed })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let targets: Vec<&str> = r.body["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["node_id"].as_str().unwrap())
        .collect();
    assert!(targets.contains(&bi.as_str()), "{}", r.body);
    let r = admin(&a, &bearer, "GET", "/api/admin/policy", None).await;
    let peer = r.body["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["node_id"] == bi.as_str())
        .unwrap()
        .clone();
    assert_eq!(peer["standing"], "sending", "{peer}");
}

/// #1659: a peer showing a pin card may reject the offer, which grants
/// nothing and needs no operator's word (the member could not check one),
/// but never accept it: the member takes a pin only on its own passkey.
#[tokio::test]
async fn a_peer_rejects_a_pin_offer_but_cannot_accept_one() {
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let bi = b.id.node_id();
    // The nodes share this process's state directory: B pins no key.
    for path in [
        tracon::policy::bundle::Paths::public_key(),
        tracon::policy::bundle::Paths::signing_key(),
    ] {
        let _ = std::fs::remove_file(path);
    }
    b.store
        .kv_put(
            &format!("policy_pin_offer:{}", a.id.node_id()),
            &json!({ "toml": "version = 3\n", "sig_hex": "00", "pubkey_hex": "ab".repeat(32) })
                .to_string(),
        )
        .unwrap();
    // Any member reads the card.
    let r = local(
        &a,
        "GET",
        &format!("/api/nodes/{bi}/admin/operator-key/pin-offers"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["offers"][0]["from"], a.id.node_id(), "{}", r.body);
    assert_eq!(r.body["offers"][0]["policy_version"], 3, "{}", r.body);

    let accept = json!({ "from": a.id.node_id(), "identity": "ab".repeat(32), "compared": true });
    let r = local(
        &a,
        "POST",
        &format!("/api/nodes/{bi}/admin/admin/operator-key/accept-pin"),
        Some(&accept),
    )
    .await;
    assert_ne!(r.status, StatusCode::OK, "{}", r.body);
    assert!(tracon::policy::bundle::public_identity().is_err());

    let r = local(
        &a,
        "POST",
        &format!("/api/nodes/{bi}/admin/admin/operator-key/reject-pin"),
        Some(&json!({ "from": a.id.node_id() })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["rejected"], true, "{}", r.body);
    assert!(b
        .store
        .kv_get(&format!("policy_pin_offer:{}", a.id.node_id()))
        .unwrap()
        .is_none());
}

/// A window waiting to be signed in on B (#1657): its card is answered from
/// A. Approving carries the code the window shows and the operator's word
/// for exactly that answer; a word-less answer is refused, a wrong code
/// counts toward the request's tries on B, and Deny all closes the rest.
#[tokio::test]
async fn a_windows_sign_in_card_is_approved_from_a_peer_with_its_code_and_the_operators_word() {
    use tracon::mesh_cards::DEVICE_SIGN_IN_TOOL;
    let _lock = state::config_lock().await;
    state::isolate_dirs();
    let (a, b) = pair(&[identity(1).node_id()]).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    wait_for("B to see A in the mesh", || {
        b.store
            .nodes_in_channel(MESH_CHANNEL)
            .is_ok_and(|m| m.contains(&ai))
    })
    .await;
    let now = tracon::store::now_ms();
    for id in ["w1", "w2"] {
        let row = tracon::store::DeviceApprovalRow {
            id: id.into(),
            kind: "sign-in".into(),
            device_code_hash: format!("hash-{id}"),
            user_code: "BCDFGHJK".into(),
            requester_session: None,
            requester_agent: Some("tracon-desktop".into()),
            requester_addr: Some("198.51.100.20".into()),
            op_hash: None,
            action: None,
            summary: None,
            status: "pending".into(),
            approver: None,
            issued: None,
            code_misses: 0,
            created_ms: now,
            expires_ms: now + 600_000,
            interval_ms: 5_000,
            last_poll_ms: None,
            decided_ms: None,
            consumed_ms: None,
        };
        b.store.device_approval_insert(&row, None, now).unwrap();
    }
    assert!(tracon::device_cards::sync(&b.store, &bi));
    let card = b
        .store
        .pending_approvals_of_tool(MESH_CHANNEL, DEVICE_SIGN_IN_TOOL)
        .unwrap()
        .remove(0);
    assert_eq!(card.title, "Windows ask to sign in (2)");
    let view = card.as_card(
        tracon::store::approvals::card_options(&card.tool),
        Default::default(),
    );
    assert!(a
        .store
        .upsert_permission_mirror(&view.request, MESH_CHANNEL)
        .unwrap());
    let uri = format!("/api/permissions/{}/answer", card.id);
    let approve = |code: &str| {
        json!({ "option_id": "allow_once",
                "arguments": { "request_id": "w1", "user_code": code } })
    };

    // Without the operator's word, B takes no approval.
    let bare = Command::Answer {
        permission_id: card.id.clone(),
        option_id: "allow_once".into(),
        arguments: Some(approve("BCDF-GHJK")["arguments"].clone()),
        reason: None,
        notes: None,
        arguments_hash: None,
        preview_hash: None,
        statement: None,
    };
    let result = a.client.command(&bi, bare, Duration::from_secs(5)).await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(
        b.store.device_approval_get("w1").unwrap().unwrap().status,
        "pending"
    );

    // A wrong code, with the word: refused, and one try fewer on B.
    let r = local(&a, "POST", &uri, Some(&approve("ZZZZ-ZZZZ"))).await;
    assert!(!r.status.is_success(), "{}", r.body);
    assert!(r.body.to_string().contains("2 tries left"), "{}", r.body);
    assert_eq!(
        b.store
            .device_approval_get("w1")
            .unwrap()
            .unwrap()
            .code_misses,
        1
    );

    // The right one, typed as people type it: approved on B, by A's operator.
    let r = local(&a, "POST", &uri, Some(&approve("bcdf ghjk"))).await;
    assert!(r.status.is_success(), "{}", r.body);
    let w1 = b.store.device_approval_get("w1").unwrap().unwrap();
    assert_eq!(w1.status, "approved");
    assert!(
        w1.approver
            .as_deref()
            .unwrap_or("")
            .contains("through alpha"),
        "{:?}",
        w1.approver
    );
    // The card stays for the other window, said again with one.
    let card = b.store.get_approval(&card.id).unwrap().unwrap();
    assert_eq!(card.state, "pending");
    assert_eq!(card.title, "Windows ask to sign in (1)");

    // Deny all needs no word, and closes the card once none is left.
    let r = local(&a, "POST", &uri, Some(&json!({ "option_id": "deny_all" }))).await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(
        b.store.device_approval_get("w2").unwrap().unwrap().status,
        "denied"
    );
    assert_eq!(b_state(&b, &card.id), "withdrawn");
}
