//! Standing a node up through the interface: the boundary, channels,
//! credentials, and the configuration — and the line between what any client
//! may do and what is done at the node itself.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use support::fake::FakeAdapter;
use tracon::{
    broker::Broker,
    config::Config,
    http::{
        api::AppState,
        auth::{self, AuthState},
    },
    mcp::Tools,
    session::Manager,
    store::Store,
    stream::Bus,
};

const LOCAL: &str = "127.0.0.1:5000";
const REMOTE: &str = "203.0.113.7:5000";

struct Node {
    app: axum::Router,
    store: Arc<Store>,
    manager: Manager,
    broker: tracon::broker::SharedBroker,
}

/// The router with the guard layered on, as `serve` builds it.
fn node() -> Node {
    node_with(Config::default())
}

fn node_with(cfg: Config) -> Node {
    node_as(cfg, "n1")
}

/// This state directory's own identity, which a CLI run here checks the node
/// it changes against: a node it reaches must be the one whose state it is.
fn this_node_id() -> String {
    state::isolate();
    tracon::mesh::identity::load_or_generate()
        .unwrap()
        .0
        .node_id()
}

/// The node a CLI on this state directory changes: under its identity.
fn this_node() -> Node {
    node_as(Config::default(), &this_node_id())
}

fn node_as(cfg: Config, node_id: &str) -> Node {
    node_on(cfg, node_id, Arc::new(tracon::runner::local::LocalBackend))
}

fn node_on(cfg: Config, node_id: &str, backend: Arc<dyn tracon::boundary::Backend>) -> Node {
    // Before anything can reach the credential store or node.toml.
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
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
        node_id.into(),
        tools.clone(),
        Default::default(),
        backend,
    );
    let state_manager = manager.clone();
    let broker = tools.broker.clone();
    let state = AppState {
        manager,
        cfg,
        adapter: Arc::new(FakeAdapter {
            tx: Arc::new(tokio::sync::Mutex::new(None)),
            tokens: Arc::new(tokio::sync::Mutex::new(0)),
        }),
        node_id: node_id.into(),
        tools,
        mesh: None,
        auth: Arc::new(AuthState::load(&store, "127.0.0.1".into())),
        enroll: Default::default(),
    };
    let app = tracon::http::router(state.clone())
        .layer(axum::middleware::from_fn_with_state(state, auth::guard));
    Node {
        app,
        store,
        manager: state_manager,
        broker,
    }
}

/// One request, with a peer address the guard and the extractor can read.
async fn call(
    n: &Node,
    method: &str,
    uri: &str,
    peer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:7420");
    if body.is_some() {
        b = b.header("content-type", "application/json");
    }
    let mut req = b
        .body(match body {
            Some(v) => Body::from(v.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    if let Some(p) = peer {
        let addr: SocketAddr = p.parse().unwrap();
        req.extensions_mut().insert(ConnectInfo(addr));
    }
    let res = n.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// `node.toml`'s version as `GET /api/config` gives it, which a save names.
async fn config_hash(n: &Node) -> String {
    let (s, v) = call(n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["hash"].as_str().unwrap().to_string()
}

/// `node.toml`'s version as the repository list gives it, which a save names.
async fn repos_hash(n: &Node) -> String {
    let (s, v) = call(n, "GET", "/api/repos/environments", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["hash"]
        .as_str()
        .expect("the list carries the file's hash")
        .to_string()
}

#[tokio::test]
async fn a_channel_is_created_named_and_idempotent() {
    let n = node();
    let (s, v) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "work" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["created"], json!(true));

    // Again: still there, and it says it did not mint a second key.
    let (s, v) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "work" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["created"], json!(false));

    let (s, v) = call(&n, "GET", "/api/channels", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        v.as_array()
            .is_some_and(|a| a.iter().any(|c| c["name"] == "work"))
            || v["channels"]
                .as_array()
                .is_some_and(|a| a.iter().any(|c| c["name"] == "work")),
        "created channel is not listed: {v}"
    );
}

#[tokio::test]
async fn a_channel_name_the_protocol_refuses_is_refused_here() {
    let n = node();
    let (s, v) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "Not A Channel" })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test]
async fn credentials_import_by_paste_and_only_their_names_come_back() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let toml = r#"
[credentials.gh]
channels = ["personal"]
[credentials.gh.env]
GH_TOKEN = "sh-not-a-real-token"
"#;
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["imported"], json!(["gh"]));
    // The response names it and nothing more.
    assert!(!v.to_string().contains("not-a-real-token"));

    // And the list keeps that promise too.
    let (s, v) = call(&n, "GET", "/api/credentials", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    let text = v.to_string();
    assert!(text.contains("gh"), "{text}");
    assert!(
        !text.contains("not-a-real-token"),
        "a value escaped: {text}"
    );
}

/// A state directory of the test's own, for a CLI run with no node to reach.
/// That CLI reads the whole sealed file and writes it back, and every test in
/// this binary shares the one under `state::isolate`: run there, it would
/// undo what a parallel test sealed, or have its own work undone.
fn private_state(name: &str) -> std::path::PathBuf {
    state::scratch(&format!("{name}-state"))
}

/// `tracon credential import` with a node running here hands the file to
/// it, so the node brokers the new copy at once rather than the one it read
/// at start; with none running it seals the store itself.
#[tokio::test]
async fn a_cli_import_reaches_the_running_node() {
    use std::os::unix::fs::PermissionsExt;
    let _credentials = state::credentials_lock().await;
    let n = this_node();
    let dir = state::scratch("a_cli_import_reaches_the_running_node");
    let own = private_state("a_cli_import_reaches_the_running_node");
    let file = dir.join("credentials.toml");
    std::fs::write(
        &file,
        "[credentials.nova]\nchannels = [\"personal\"]\n\
         [credentials.nova.env]\nNOVA_KEY = \"not-a-real-key\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let import = || {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"));
        cmd.args(["credential", "import"])
            .arg(&file)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN");
        cmd
    };

    // Nothing answers yet: the store is sealed here.
    let out = import()
        .env("TRACON_STATE_DIR", &own)
        .env("TRACON_CONFIG_DIR", &own)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("sealed into"), "{stdout}");
    let (_, v) = call(&n, "GET", "/api/credentials", Some(LOCAL), None).await;
    assert!(!v.to_string().contains("nova"), "{v}");

    let app = n.app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let out = import().output().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("imported into the running node"),
        "{stdout}"
    );
    let (_, v) = call(&n, "GET", "/api/credentials", Some(LOCAL), None).await;
    assert!(v.to_string().contains("nova"), "{v}");
    server.abort();
}

/// The sealed file as a restarted node would read it.
fn sealed() -> Broker {
    let key = tracon::mesh::identity::load_or_generate()
        .unwrap()
        .0
        .credential_store_key();
    Broker::load(&key).unwrap()
}

/// `tracon credential rm` with a node running here removes the credential
/// through it, so the node stops brokering it at once rather than at its
/// next restart; with none running it removes it from the store itself.
/// Either way the file loses it too, so a restart cannot bring it back, and
/// the line names the nodes owed a revoke.
#[tokio::test]
async fn a_cli_rm_reaches_the_running_node() {
    use std::os::unix::fs::PermissionsExt;
    let _credentials = state::credentials_lock().await;
    let n = this_node();
    let own = private_state("a_cli_rm_reaches_the_running_node");
    let toml = format!(
        "[credentials.vega]\nchannels = [\"personal\"]\n\
         nodes = [\"{}\", \"peer-b\"]\n\
         [credentials.vega.env]\nVEGA_KEY = \"not-a-real-key\"\n",
        this_node_id()
    );
    let seal = || async {
        let (s, v) = call(
            &n,
            "POST",
            "/api/credentials/import",
            Some(LOCAL),
            Some(json!({ "toml": toml })),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let tracon = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"));
        cmd.args(args)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN");
        cmd
    };
    let here = |args: &[&str]| {
        let mut cmd = tracon(args);
        cmd.env("TRACON_STATE_DIR", &own)
            .env("TRACON_CONFIG_DIR", &own);
        cmd
    };
    let rm = || tracon(&["credential", "rm", "vega"]).output();

    // Nothing answers yet: the store is opened here.
    // Not `credentials.toml`: in a state directory that name is the old
    // plaintext store, which the CLI would seal and rename from under us.
    let file = state::scratch("a_cli_rm_reaches_the_running_node").join("vega.toml");
    std::fs::write(&file, &toml).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let out = here(&["credential", "import", file.to_str().unwrap()])
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = here(&["credential", "rm", "vega"]).output().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("running node"), "{stdout}");
    assert!(stdout.contains("removed vega"), "{stdout}");
    assert!(stdout.contains("a revoke is pending for"), "{stdout}");
    assert!(stdout.contains("peer-b"), "{stdout}");
    // Recorded for the node to send when it next runs.
    let out = here(&["credential", "revokes"]).output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("vega"), "{stdout}");
    assert!(
        stdout.contains(&format!("{:<24} pending", "peer-b")),
        "{stdout}"
    );
    // A revoke for a peer that has left the mesh can be cancelled by the id
    // the listing shows, and is gone from it.
    let short = stdout
        .split("(revoke ")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .unwrap()
        .to_string();
    let out = here(&["credential", "revokes", "--cancel", &short])
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("cancelled revoke"),
        "{stdout}"
    );
    let out = here(&["credential", "revokes"]).output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("no credential revokes"), "{stdout}");
    let out = here(&["credential", "revokes", "--cancel", &short])
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let out = here(&["credential", "ls"]).output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && !stdout.contains("vega"), "{stdout}");

    seal().await;
    let app = n.app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let out = rm().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("removed vega from the running node"),
        "{stdout}"
    );
    assert!(
        stdout.contains("a revoke is pending for peer-b (queued at the hub"),
        "{stdout}"
    );
    let (_, v) = call(&n, "GET", "/api/credentials", Some(LOCAL), None).await;
    assert!(!v.to_string().contains("vega"), "{v}");
    assert!(sealed().get("vega").is_none());

    // A second removal finds nothing, and says so.
    let out = rm().await.unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no credential named vega"), "{stderr}");
    server.abort();
}

/// Removing the credential a provider uses goes the way a disconnect does:
/// the providers frame says so at once, the file loses it, and the answer
/// names the other node owed a revoke.
#[tokio::test]
async fn removing_a_provider_credential_publishes_the_provider_as_disconnected() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let key = tracon::mesh::identity::load_or_generate()
        .unwrap()
        .0
        .credential_store_key();
    let providers = tracon::providers::Providers::new(
        Arc::new(Config::default()),
        n.broker.clone(),
        key,
        "n1".into(),
        n.manager.bus().clone(),
    );
    n.manager.set_providers(providers.clone());
    let toml = "[credentials.openai]\nkind = \"api_key\"\nprovider = \"openai\"\n\
                channels = [\"personal\"]\nnodes = [\"n1\", \"peer-b\"]\n\
                [credentials.openai.env]\nAPI_KEY = \"not-a-real-key\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let state = |p: &tracon::providers::Providers| {
        p.list_private()
            .into_iter()
            .find(|value| value["name"] == "openai")
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state(&providers), "connected");

    let mut frames = n.manager.bus().subscribe();
    let (s, v) = call(&n, "DELETE", "/api/credentials/openai", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["removed"], "openai");
    // The other node is owed a revoke; with no hub here it waits, pending.
    assert_eq!(v["revoke"]["pending"], json!(["peer-b"]), "{v}");
    assert_eq!(v["revoke"]["confirmed"], json!([]), "{v}");
    let published = std::iter::from_fn(|| frames.try_recv().ok()).find_map(|frame| match frame {
        tracon::stream::Frame::Providers { providers } => Some(providers),
        _ => None,
    });
    let published = published.expect("a providers frame");
    let openai = published.iter().find(|p| p["name"] == "openai").unwrap();
    assert_eq!(openai["state"], "disconnected");
    assert_eq!(state(&providers), "disconnected");
    assert!(sealed().get("openai").is_none());
}

/// Review of #608, must-fix 1: this node holds a copy of peer-b's sign-in,
/// as a share from peer-b leaves it. Removing it here drops this node's
/// copy and owes no one a revoke, so peer-b's own credential and every
/// other holder's copy stay; the answer names peer-b.
#[tokio::test]
async fn removing_a_copy_another_node_shared_revokes_nothing_elsewhere() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let toml = "[credentials.glab]\nchannels = [\"personal\"]\n\
                nodes = [\"peer-b\", \"n1\", \"peer-c\"]\n\
                grant_id = \"0190-b\"\ngrant_origin = \"peer-b\"\n\
                [credentials.glab.env]\nGLAB_TOKEN = \"not-a-real-token\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(&n, "DELETE", "/api/credentials/glab", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["revoke"], json!(null), "{v}");
    assert_eq!(v["origin"], "peer-b", "{v}");
    let (s, v) = call(&n, "GET", "/api/credentials/revokes", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!([]), "{v}");
    assert!(sealed().get("glab").is_none());
    assert!(sealed().tombstone("glab").is_some());
}

/// Third review of #608, should-fix 2: a copy node-a shared before origins
/// were recorded lists node-a first and names no sign-in or origin. It came
/// by handoff, as such a copy does, and is node-a's, so removing it here
/// sends nothing and names node-a, as a share of it would.
#[tokio::test]
async fn removing_a_legacy_copy_revokes_nothing_and_names_its_first_node() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let legacy = tracon::broker::Credential {
        channels: vec!["personal".into()],
        nodes: vec!["node-a".into(), "n1".into()],
        ..Default::default()
    };
    {
        let key = tracon::mesh::identity::load_or_generate()
            .unwrap()
            .0
            .credential_store_key();
        let mut broker = n.broker.write().unwrap();
        broker.put("glab", legacy);
        broker.save(&key).unwrap();
    }
    assert_eq!(sealed().get("glab").unwrap().origin(), Some("node-a"));
    let (s, v) = call(&n, "DELETE", "/api/credentials/glab", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["revoke"], json!(null), "{v}");
    assert_eq!(v["origin"], "node-a", "{v}");
    let (s, v) = call(&n, "GET", "/api/credentials/revokes", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!([]), "{v}");
}

/// Fourth review of #608, should-fix 2: an import is the operator putting
/// the credential here, so it is this node's whichever node its `nodes`
/// lists first. Removing it owes peer-a a revoke and names no other origin,
/// and it is this node's to share.
#[tokio::test]
async fn an_import_is_this_nodes_whichever_node_it_lists_first() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let toml = "[credentials.glab]\nchannels = [\"personal\"]\n\
                nodes = [\"peer-a\", \"n1\"]\n\
                [credentials.glab.env]\nGLAB_TOKEN = \"not-a-real-token\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let held = sealed().get("glab").unwrap().clone();
    assert_eq!(held.grant_origin.as_deref(), Some("n1"));
    assert_eq!(held.shared_from("n1"), None);
    let (records, _) = sealed().records_in("n1", "personal");
    assert_eq!(records.len(), 1);

    // Without a hub there is nobody to share with, but the refusal is that,
    // not that the credential is another node's.
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/glab/share",
        Some(LOCAL),
        Some(json!({ "to": "peer-a" })),
    )
    .await;
    assert!(!v.to_string().contains("sign-in"), "{s} {v}");

    let (s, v) = call(&n, "DELETE", "/api/credentials/glab", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["origin"], json!(null), "{v}");
    assert_eq!(v["revoke"]["pending"], json!(["peer-a"]), "{v}");
}

/// Fourth review of #608, nit 3: the offline CLI's import over a credential
/// this node shared warns in one plain line, naming the holder.
#[tokio::test]
async fn an_offline_import_over_a_shared_credential_warns_naming_its_holders() {
    use std::os::unix::fs::PermissionsExt;
    let _n = node();
    let own = private_state("an_offline_import_over_a_shared_credential_warns");
    let dir = state::scratch("an_offline_import_over_a_shared_credential_warns");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let import = |toml: &str| {
        let file = dir.join("glab.toml");
        std::fs::write(&file, toml).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"));
        cmd.args(["credential", "import"])
            .arg(&file)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN")
            .env("TRACON_STATE_DIR", &own)
            .env("TRACON_CONFIG_DIR", &own);
        cmd
    };
    let out = import(
        "[credentials.glab]\nchannels = [\"personal\"]\nnodes = [\"peer-d\"]\n\
         [credentials.glab.env]\nGLAB_TOKEN = \"not-a-real-token\"\n",
    )
    .output()
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = import(
        "[credentials.glab]\nchannels = [\"personal\"]\n\
         [credentials.glab.env]\nGLAB_TOKEN = \"another-unreal-token\"\n",
    )
    .output()
    .await
    .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        stderr.trim_end(),
        "warning: glab replaced a credential shared with peer-d; they keep the old value \
         until `tracon credential share` sends this one, and `tracon credential rm glab` \
         still revokes their copies"
    );
    drop(listener);
}

/// Third review of #608, should-fix 3: this node shared `glab` to peer-d,
/// then a rotated token is imported from a file that lists no nodes. The
/// answer names peer-d as still holding a copy, and removing `glab` sends
/// peer-d a revoke its copy goes with.
#[tokio::test]
async fn importing_over_a_shared_credential_keeps_the_holders_a_revoke_reaches() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let shared = "[credentials.glab]\nchannels = [\"personal\"]\n\
                  nodes = [\"n1\", \"peer-d\"]\n\
                  grant_id = \"0190-n1\"\ngrant_origin = \"n1\"\n\
                  [credentials.glab.env]\nGLAB_TOKEN = \"not-a-real-token\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": shared })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["shared"], json!({}), "{v}");
    let held = sealed().get("glab").unwrap().clone();
    let mut peer_d = tracon::broker::Broker::default();
    let rows = tracon::broker::Broker::handoff_rows(&[("glab".into(), held)]);
    assert_eq!(
        peer_d.apply_records("peer-d", "n1", "personal", &rows),
        ["glab"]
    );

    let rotated = "[credentials.glab]\nchannels = [\"personal\"]\n\
                   [credentials.glab.env]\nGLAB_TOKEN = \"another-unreal-token\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": rotated })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["shared"], json!({ "glab": ["peer-d"] }), "{v}");

    let (s, v) = call(&n, "DELETE", "/api/credentials/glab", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["revoke"]["pending"], json!(["peer-d"]), "{v}");
    let grant = v["revoke"]["targets"][0]["grant_id"]
        .as_str()
        .map(str::to_string);
    assert!(grant.is_some(), "{v}");
    assert_eq!(
        peer_d.apply_revoke("n1", "glab", grant.as_deref(), 0),
        tracon::broker::Revoked::Dropped
    );
}

/// `import` is a static route beside `/api/credentials/{name}`; a
/// credential that happens to carry the name is still removable.
#[tokio::test]
async fn a_credential_named_import_can_be_removed() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let toml = "[credentials.import]\nchannels = [\"personal\"]\n\
                [credentials.import.env]\nIMPORT_KEY = \"not-a-real-key\"\n";
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(&n, "DELETE", "/api/credentials/import", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["removed"], "import");
    let (s, _) = call(&n, "DELETE", "/api/credentials/import", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(sealed().get("import").is_none());
}

#[tokio::test]
async fn forge_tokens_are_write_only_replaceable_and_removable() {
    let _credentials = state::credentials_lock().await;
    let n = node();
    let (status, value) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "work" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");

    let legacy = r#"
[credentials.gh]
kind = "env"
channels = ["work"]
nodes = ["n1", "n2"]
[credentials.gh.env]
GITHUB_TOKEN = "legacy-secret"
GH_HOST = "github.example"
"#;
    let (status, value) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": legacy })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");

    for (forge, name, canonical, alias, token) in [
        ("github", "gh", "GH_TOKEN", "GITHUB_TOKEN", "github-secret"),
        (
            "gitlab",
            "glab",
            "GITLAB_TOKEN",
            "GLAB_TOKEN",
            "gitlab-secret",
        ),
    ] {
        let (status, value) = call(
            &n,
            "PUT",
            &format!("/api/credentials/forge/{forge}"),
            Some(LOCAL),
            Some(json!({ "token": format!("  {token}  "), "channels": ["work", "work"] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["saved"], name);
        assert!(!value.to_string().contains(token));

        let (status, listed) = call(&n, "GET", "/api/credentials", Some(LOCAL), None).await;
        assert_eq!(status, StatusCode::OK);
        let summary = listed["credentials"]
            .as_array()
            .unwrap()
            .iter()
            .find(|credential| credential["name"] == name)
            .unwrap();
        assert_eq!(summary["channels"], json!(["work"]));
        assert!(summary["env_keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| key == canonical));
        assert!(!summary["env_keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| key == alias));
        assert!(!listed.to_string().contains(token));
        if forge == "github" {
            assert_eq!(summary["nodes"], json!(["n1", "n2"]));
            assert!(summary["env_keys"]
                .as_array()
                .unwrap()
                .iter()
                .any(|key| key == "GH_HOST"));
        }

        let (status, removed) = call(
            &n,
            "DELETE",
            &format!("/api/credentials/forge/{forge}"),
            Some(LOCAL),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{removed}");
        assert_eq!(removed["removed"], name);
        let (status, value) = call(
            &n,
            "DELETE",
            &format!("/api/credentials/forge/{forge}"),
            Some(LOCAL),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
    }

    let (_, channels) = call(&n, "GET", "/api/channels", Some(LOCAL), None).await;
    assert!(channels
        .as_array()
        .unwrap()
        .iter()
        .any(|channel| channel["name"] == "work"));
}

#[tokio::test]
async fn forge_token_routes_reject_aliases_unknown_fields_and_invalid_channels() {
    let n = node();
    for forge in ["gh", "glab", "bitbucket"] {
        let (status, _) = call(
            &n,
            "PUT",
            &format!("/api/credentials/forge/{forge}"),
            Some(LOCAL),
            Some(json!({ "token": "secret", "channels": ["work"] })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (status, _) = call(
        &n,
        "PUT",
        "/api/credentials/forge/github",
        Some(LOCAL),
        Some(json!({ "token": "secret", "channels": ["work"], "extra": true })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    for body in [
        json!({ "token": "  ", "channels": ["work"] }),
        json!({ "token": "secret", "channels": [] }),
        json!({ "token": "secret", "channels": ["@mesh"] }),
        json!({ "token": "secret", "channels": ["missing"] }),
    ] {
        let (status, _) = call(
            &n,
            "PUT",
            "/api/credentials/forge/github",
            Some(LOCAL),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
#[tokio::test]
async fn nonsense_toml_is_refused_rather_than_stored() {
    let n = node();
    let (s, _) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": "this is not toml = = =" })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    // Valid TOML carrying no credentials is not an import either.
    let (s, _) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": "[something_else]\nkey = 1\n" })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn the_config_is_readable_and_carries_no_secrets() {
    let n = node();
    let (s, v) = call(&n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["harness"]["id"].is_string());
    assert!(v["running"]["harness_id"].is_string());
    // An allowlist, asserted as one: a new section here is a decision, not an
    // accident, and the broker's secrets are not settings.
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "document",
            "effective",
            "external",
            "gateway",
            "harness",
            "hash",
            "keys",
            "migrations",
            "node_name",
            "pending_restart",
            "providers",
            "publish",
            "readonly",
            "redacted",
            "review",
            "running",
            "running_hash",
            "session",
            "supervision",
            "toml",
        ]
    );
    // A provider entry is its catalogue and its context, never a value: the
    // credential is named, not shown.
    let anthropic = &v["providers"]["anthropic"];
    assert_eq!(anthropic["credential"], "anthropic");
    assert!(anthropic["models"].is_array());
    assert!(anthropic.get("key").is_none() && anthropic.get("token").is_none());
}

/// A node with no token answers only its own machine, so a write from
/// elsewhere never reaches the handler. With a token, a write is an admin
/// action confirmed with a passkey (`tests/remote_config.rs`).
#[tokio::test]
async fn without_a_token_writing_the_config_is_refused_off_the_machine() {
    let n = node();
    let patch = json!({ "session": { "budget_tokens": 5_000_000 } });

    let (s, v) = call(&n, "PUT", "/api/config", Some(REMOTE), Some(patch.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");

    // No peer address at all is remote: the extractor fails closed.
    let (s, _) = call(&n, "PUT", "/api/config", None, Some(patch)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

/// The onboarding path a custom/API-key provider takes: seal the credential
/// first, then register the provider naming it. Every case shares one node so
/// the sequence — and the duplicate/bad-shape refusals against what the first
/// call actually created — runs in order; `config_lock` keeps it that way
/// against any other test writing the same `node.toml` (one file per test
/// binary; see `support/state.rs`).
#[tokio::test]
async fn provider_creation_seals_a_credential_first_then_registers_the_provider() {
    let _guard = state::config_lock().await;
    let _credentials = state::credentials_lock().await;
    let n = node();

    let toml = r#"
[credentials.openrouter]
kind = "api_key"
channels = ["work"]
env = { API_KEY = "sk-or-not-a-real-key" }
"#;
    let (s, v) = call(
        &n,
        "POST",
        "/api/credentials/import",
        Some(LOCAL),
        Some(json!({ "toml": toml })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["imported"], json!(["openrouter"]));

    // Success: a new provider, on a host not yet in the allowlist.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "openrouter",
            "upstream": "https://openrouter.ai/api/v1",
            "shape": "openai",
            "credential": "openrouter",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["created"], json!("openrouter"));
    assert_eq!(v["restart_required"], json!(true));

    let (s, v) = call(&n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    let openrouter = &v["providers"]["openrouter"];
    assert_eq!(openrouter["credential"], "openrouter");
    // Without the `/v1` the gateway adds itself.
    assert_eq!(openrouter["upstream"], "https://openrouter.ai/api");
    assert_eq!(openrouter["shape"], "openai");
    // Added to the egress allowlist automatically, as an anchored, escaped
    // literal — not the operator's own hand-authored pattern syntax.
    let allow_hosts = v["gateway"]["allow_hosts"].as_array().unwrap();
    assert!(
        allow_hosts.iter().any(|h| h == r"^openrouter\.ai$"),
        "{allow_hosts:?}"
    );

    // Duplicate name: refused, and the existing entry is untouched.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "anthropic",
            "upstream": "https://api.anthropic.com",
            "shape": "anthropic",
            "credential": "anthropic",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");

    // A built-in the file does not name is the operator's to take over:
    // `openai` is always listed, and this is how it gets its key and upstream.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "openai",
            "upstream": "https://api.openai.com/v1",
            "shape": "openai",
            "credential": "openai",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = call(&n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(
        v["providers"]["openai"]["upstream"],
        "https://api.openai.com"
    );
    // Once written, it is the operator's own and not taken over again.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "openai",
            "upstream": "https://elsewhere.example.com",
            "shape": "openai",
            "credential": "openai",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");

    // Bad shape: refused before anything is written.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "sketchy",
            "upstream": "https://sketchy.example.com",
            "shape": "not-a-real-shape",
            "credential": "openrouter",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let (s, v) = call(&n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["providers"].get("sketchy").is_none());

    // A host already on the allowlist is not appended a second time.
    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(json!({
            "name": "openai-eu",
            "upstream": "https://api.openai.com",
            "shape": "openai",
            "credential": "openrouter",
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(&n, "GET", "/api/config", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    let allow_hosts = v["gateway"]["allow_hosts"].as_array().unwrap();
    let openai_entries = allow_hosts
        .iter()
        .filter(|h| h.as_str() == Some(r"^api\.openai\.com$"))
        .count();
    assert_eq!(openai_entries, 1, "{allow_hosts:?}");
}

/// The same for the sibling endpoint: adding a provider decides what the
/// gateway forwards to and dials.
#[tokio::test]
async fn without_a_token_provider_creation_is_refused_off_the_machine() {
    let n = node();
    let body = json!({
        "name": "openrouter",
        "upstream": "https://openrouter.ai/api/v1",
        "shape": "openai",
        "credential": "openrouter",
    });

    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(REMOTE),
        Some(body.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");

    // No peer address at all is remote: the extractor fails closed.
    let (s, _) = call(&n, "POST", "/api/providers", None, Some(body)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

/// Without a token the mesh routes answer only the machine; with one, the
/// writes are admin actions (`tests/remote_config.rs`).
#[tokio::test]
async fn without_a_token_the_mesh_routes_answer_only_the_machine() {
    let n = node();
    for (method, uri, body) in [
        (
            "POST",
            "/api/mesh/init",
            Some(json!({ "home_url": "https://mesh.example.org" })),
        ),
        (
            "POST",
            "/api/mesh/enroll",
            Some(json!({ "invitation": "https://hub.example.com/enroll#abc" })),
        ),
        ("GET", "/api/mesh/enroll", None),
        ("POST", "/api/mesh/unpair", None),
    ] {
        let (s, v) = call(&n, method, uri, Some(REMOTE), body).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri} answered {s}: {v}");
    }
}

#[tokio::test]
async fn mesh_urls_are_validated_before_configuration_changes() {
    let n = node();
    for home_url in [
        "http://hub.example.com",
        "http://2130706433",
        "http://127.1",
        "ftp://hub.example.com",
        "https://user@hub.example.com",
        "https://hub.example.com/path?token=secret",
        "https://hub.example.com/#fragment",
    ] {
        let (status, body) = call(
            &n,
            "POST",
            "/api/mesh/init",
            Some(LOCAL),
            Some(json!({ "home_url": home_url })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{home_url}: {body}"
        );
        assert!(n
            .store
            .channel_get(proto::frame::MESH_CHANNEL)
            .unwrap()
            .is_none());
    }

    for invitation in [
        "http://hub.example.com/#enroll=7KQ4M2XA",
        "https://user@hub.example.com/#enroll=7KQ4M2XA",
        "https://hub.example.com/path?token=secret/#enroll=7KQ4M2XA",
    ] {
        let (status, body) = call(
            &n,
            "POST",
            "/api/mesh/enroll",
            Some(LOCAL),
            Some(json!({ "invitation": invitation })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{invitation}: {body}"
        );
        assert!(n
            .store
            .channel_get(proto::frame::MESH_CHANNEL)
            .unwrap()
            .is_none());
    }
}

/// A save through Settings goes through the one audited edit path: the row
/// names who and which keys, and saving the same values again writes nothing.
#[tokio::test]
async fn a_settings_save_is_audited_and_a_repeat_writes_nothing() {
    let _guard = state::config_lock().await;
    let n = node();
    let current = Config::try_load().unwrap().review.max_files;
    let next = if current == 41 { 42 } else { 41 };
    // A save names the version it was decided against.
    let (s, v) = call(
        &n,
        "PUT",
        "/api/config",
        Some(LOCAL),
        Some(json!({ "review": { "max_files": next } })),
    )
    .await;
    assert_eq!(s, StatusCode::PRECONDITION_REQUIRED, "{v}");
    let read = config_hash(&n).await;
    let patch = json!({ "review": { "max_files": next }, "expected_hash": read });
    let (s, v) = call(&n, "PUT", "/api/config", Some(LOCAL), Some(patch.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_ne!(v["hash"], json!(read));
    assert_eq!(v["changed"], json!(["review.max_files"]));
    // A review limit applies to the running node at once.
    assert_eq!(v["restart_required"], false);
    let rows = n.store.config_audit_recent(10).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].actor, "Settings");
    assert_eq!(rows[0].changes[0]["key"], "review.max_files");
    assert_eq!(rows[0].changes[0]["after"], next);
    assert_eq!(Config::try_load().unwrap().review.max_files, next);

    // The same save from the same read is now stale: it is not applied
    // over a version it was not decided against.
    let (s, v) = call(&n, "PUT", "/api/config", Some(LOCAL), Some(patch)).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let patch = json!({ "review": { "max_files": next }, "expected_hash": config_hash(&n).await });
    let (s, v) = call(&n, "PUT", "/api/config", Some(LOCAL), Some(patch)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["changed"], json!([]));
    assert_eq!(v["restart_required"], false);
    assert_eq!(n.store.config_audit_recent(10).unwrap().len(), 1);
}

#[tokio::test]
async fn an_unknown_setting_is_refused_rather_than_dropped() {
    // The save names the version it read, so another test's write between
    // the read and the save would be refused as a conflict first.
    let _guard = state::config_lock().await;
    let n = node();
    let (s, v) = call(
        &n,
        "PUT",
        "/api/config",
        Some(LOCAL),
        Some(json!({
            "mesh": { "hub_url": "https://elsewhere.example.com" },
            "expected_hash": config_hash(&n).await,
        })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("mesh"));
}

#[tokio::test]
async fn the_node_payload_says_whether_this_client_may_configure_it() {
    let n = node();
    let (s, v) = call(&n, "GET", "/api/node", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["loopback"], json!(true));
}

/// A build of unreleased code carries the release's version, so the node
/// says which build it is, and which interface it embeds, beside it.
#[tokio::test]
async fn the_node_says_which_build_it_and_its_interface_are() {
    let n = node();
    let (_, v) = call(&n, "GET", "/api/node", Some(LOCAL), None).await;
    let build = tracon::build_info::build();
    assert_eq!(v["application_build"], json!(build));
    assert!(v.get("interface_build").is_some(), "{v}");
    let (_, health) = call(&n, "GET", "/api/health", Some(LOCAL), None).await;
    assert_eq!(health["version"], json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(health["build"], json!(build));
}

/// The interface names a runtime by what its driver says, so a session or a
/// peer that names one this node does not run still reads right.
#[tokio::test]
async fn the_node_lists_every_runtime_its_build_carries() {
    let n = node();
    let (_, v) = call(&n, "GET", "/api/node", Some(LOCAL), None).await;
    let known = v["known_runtimes"].as_array().expect("known_runtimes");
    let names: Vec<_> = known
        .iter()
        .map(|r| r["runtime"].as_str().unwrap())
        .collect();
    assert_eq!(names, tracon::driver::registry::names());
    let apple = known.iter().find(|r| r["runtime"] == "apple").unwrap();
    assert_eq!(apple["title"], json!("Apple container"));
    assert_eq!(apple["tier"], json!("microvm"));
}

fn session_on(id: &str, channel: &str, state: &str) -> tracon::store::SessionRow {
    tracon::store::SessionRow {
        id: id.into(),
        node_id: "n1".into(),
        channel: channel.into(),
        work_item_id: None,
        repo_path: "/src/p".into(),
        worktree_path: None,
        branch: format!("feat/{id}"),
        harness_id: "fake".into(),
        harness_version: "1.0.0".into(),
        harness_agent: None,
        harness_found: None,
        harness_protocol: None,
        harness_session_id: None,
        container_name: None,
        model: "m/a".into(),
        project_id: None,
        phase: "execute".into(),
        policy_version: None,
        review_id: None,
        budget_tokens: 1000,
        tokens_used: 0,
        cost_usd: None,
        context_used: None,
        context_size: None,
        state: state.into(),
        end_reason: None,
        last_error: None,
        turn_active: 0,
        draft: None,
        draft_updated_ms: None,
        created_ms: 1,
        started_mono_ms: None,
        ended_mono_ms: None,
        updated_ms: 1,
        archived_ms: None,
        legacy_ms: None,
        parent_session: None,
        continued_from: None,
        forked_from: None,
        manifest_digest: None,
        open_turn_tokens: 0,
        runs_on: None,
        runs_on_tier: None,
        started_by: None,
        held_on: None,
        sandbox_paused_ms: None,
        paused_for: None,
        origin: None,
        request_id: None,
    }
}

/// Deleting a channel is forgetting it here: only once archived, only once
/// nothing is still running on it, and what ran stays in history.
#[tokio::test]
async fn an_archived_channel_can_be_deleted_and_a_live_one_cannot() {
    let n = node();
    for name in ["old", "busy"] {
        let (s, v) = call(
            &n,
            "POST",
            "/api/channels",
            Some(LOCAL),
            Some(json!({ "name": name })),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }

    // Not archived: refused, and told what to do first.
    let (s, v) = call(&n, "DELETE", "/api/channels/old", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("archive"));

    for name in ["old", "busy"] {
        let (s, _) = call(
            &n,
            "PUT",
            &format!("/api/channels/{name}/bindings"),
            Some(LOCAL),
            Some(json!({ "archived": 1 })),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    n.store.ensure_peer_node("n1").unwrap();
    n.store
        .insert_session(&session_on("s-done", "old", "closed"))
        .unwrap();
    n.store
        .insert_session(&session_on("s-live", "busy", "waiting_on_you"))
        .unwrap();

    // A session that has not ended keeps its channel.
    let (s, v) = call(&n, "DELETE", "/api/channels/busy", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not ended"));

    // An ended one does not.
    let (s, v) = call(&n, "DELETE", "/api/channels/old", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["deleted"], "old");
    let (_, channels) = call(&n, "GET", "/api/channels", Some(LOCAL), None).await;
    let names: Vec<&str> = channels
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"old"), "{channels}");
    assert!(names.contains(&"busy"), "{channels}");
    // The session that ran on it is still there to read.
    assert!(n.store.get_session("s-done").unwrap().is_some());

    // Gone is gone; the mesh channel was never deletable.
    let (s, _) = call(&n, "DELETE", "/api/channels/old", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(&n, "DELETE", "/api/channels/@mesh", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Unpairing forgets the hub URL and nothing else: the mesh channel stays so
/// the next join is a join, and a node with no hub answers that too.
#[tokio::test]
async fn unpairing_clears_the_hub_and_keeps_the_mesh_channel() {
    // Asserts what actually landed in `node.toml`, one file for the whole
    // binary; see `config_lock`'s doc comment.
    let _guard = state::config_lock().await;
    let n = node();
    let (s, _) = call(&n, "POST", "/api/mesh/unpair", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);

    // The first node is its mesh's home: it makes the channel, and dials no
    // hub but its own.
    let (s, v) = call(
        &n,
        "POST",
        "/api/mesh/init",
        Some(LOCAL),
        Some(json!({ "home_url": "https://mesh.example.org/" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mesh = Config::try_load().unwrap().mesh;
    assert!(mesh.home);
    assert_eq!(mesh.home_url.as_deref(), Some("https://mesh.example.org"));
    assert_eq!(mesh.hub_url, None);

    tracon::config::edit(
        &n.store,
        &[tracon::config::Op::set(
            tracon::config::KeyPath::keys(&["mesh", "hub_url"]),
            "https://hub.example.com",
        )],
        None,
        "a test",
    )
    .unwrap();

    let (s, v) = call(&n, "POST", "/api/mesh/unpair", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["unpaired"], "https://hub.example.com");
    assert_eq!(v["restart_required"], true);
    assert!(Config::try_load().unwrap().mesh.hub_url.is_none());
    assert!(n
        .store
        .channel_get(proto::frame::MESH_CHANNEL)
        .unwrap()
        .is_some());

    // Already unpaired: nothing to do, and no restart owed for it.
    let (s, v) = call(&n, "POST", "/api/mesh/unpair", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["restart_required"], false);
}

#[tokio::test]
async fn channel_distribution_failure_is_visible_without_losing_the_local_change() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let unavailable_hub = tokio::spawn(async move {
        axum::serve(
            listener,
            axum::Router::new().fallback(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        )
        .await
        .unwrap();
    });
    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(format!("http://{address}"));
    let n = node_with(cfg);
    let (status, created) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "personal" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");

    let (status, result) = call(
        &n,
        "PUT",
        "/api/channels/personal/bindings",
        Some(LOCAL),
        Some(json!({ "notify.enabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["delivery"]["state"], "failed", "{result}");
    assert!(result["delivery"]["handed_to"].is_null(), "{result}");
    assert!(result["delivery"]["error"].as_str().is_some());
    let (_, channels) = call(&n, "GET", "/api/channels", Some(LOCAL), None).await;
    let personal = channels
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "personal")
        .unwrap();
    assert_eq!(personal["bindings"]["notify"]["enabled"], false);
    unavailable_hub.abort();
}

/// Connecting a provider or changing what it serves names at least one open
/// channel this node holds; the refusal comes before any provider is asked.
#[tokio::test]
async fn provider_channels_must_be_open_channels_this_node_holds() {
    let n = node();
    for name in ["work", "old"] {
        let (s, v) = call(
            &n,
            "POST",
            "/api/channels",
            Some(LOCAL),
            Some(json!({ "name": name })),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let (s, _) = call(
        &n,
        "PUT",
        "/api/channels/old/bindings",
        Some(LOCAL),
        Some(json!({ "archived": 1 })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    for channels in [
        json!([]),
        json!(["@mesh"]),
        json!(["missing"]),
        json!(["old"]),
        json!(["work", "old"]),
    ] {
        for (method, uri) in [
            ("PUT", "/api/providers/anthropic/channels"),
            ("POST", "/api/providers/anthropic/connect"),
            ("POST", "/api/nodes/n1/providers/anthropic/connect"),
        ] {
            let (s, v) = call(
                &n,
                method,
                uri,
                Some(LOCAL),
                Some(json!({ "channels": channels })),
            )
            .await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{method} {uri} {channels}: {v}");
        }
    }
    // An acceptable choice reaches the providers, which this node lacks.
    let (s, v) = call(
        &n,
        "PUT",
        "/api/providers/anthropic/channels",
        Some(LOCAL),
        Some(json!({ "channels": ["work", "work"] })),
    )
    .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
}

/// A provider key is checked like a forge token before it reaches the
/// providers: something to seal, open channels this node holds, and nothing
/// the body does not define.
#[tokio::test]
async fn a_provider_key_needs_a_key_and_open_channels() {
    let n = node();
    let (s, v) = call(
        &n,
        "POST",
        "/api/channels",
        Some(LOCAL),
        Some(json!({ "name": "work" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    for body in [
        json!({ "key": "  ", "channels": ["work"] }),
        json!({ "key": "sk", "channels": [] }),
        json!({ "key": "sk", "channels": ["@mesh"] }),
        json!({ "key": "sk", "channels": ["missing"] }),
    ] {
        let (s, v) = call(
            &n,
            "PUT",
            "/api/providers/openai/key",
            Some(LOCAL),
            Some(body.clone()),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}: {v}");
    }
    let (s, _) = call(
        &n,
        "PUT",
        "/api/providers/openai/key",
        Some(LOCAL),
        Some(json!({ "key": "sk", "channels": ["work"], "extra": true })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = call(
        &n,
        "PUT",
        "/api/providers/openai/key",
        Some(LOCAL),
        Some(json!({ "key": "sk", "channels": ["work"] })),
    )
    .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
}

/// Held by every test here that removes runtime storage: they share the
/// state directory, and each one's sweep would take the other's volumes.
static SWEEPING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Runtime storage is swept by owner: what an archived or vanished session
/// left goes, what an open one holds stays, and nothing is removed until
/// asked — and only at the node.
#[tokio::test]
async fn storage_is_swept_by_owner_and_only_removed_when_asked() {
    let _sweeping = SWEEPING.lock().await;
    let n = node();
    let tag = uuid::Uuid::now_v7().simple().to_string();
    let open = format!("open{tag}");
    let archived = format!("archived{tag}");
    n.store.ensure_peer_node("n1").unwrap();
    n.store
        .insert_session(&session_on(&open, "personal", "running"))
        .unwrap();
    n.store
        .insert_session(&session_on(&archived, "personal", "closed"))
        .unwrap();
    n.store.set_session_archived(&archived, Some(1)).unwrap();

    let state_dir = tracon::config::Config::state_dir();
    let runtime = state_dir.join("local-runtime");
    let volumes = [
        format!("tracon-scratch-{open}"),
        format!("tracon-scratch-{archived}"),
        format!("tracon-scratch-gone{tag}"),
        format!("tracon-workspace-{open}"),
        format!("tracon-check-done{tag}"),
        format!("tracon-cache-{tag}"),
        format!("tracon-provider-x{tag}"),
        format!("tracon-unknown-{tag}"),
    ];
    for volume in &volumes {
        std::fs::create_dir_all(runtime.join(volume)).unwrap();
    }
    for dir in [format!("sessions/{open}"), format!("sessions/{archived}")] {
        std::fs::create_dir_all(state_dir.join(dir)).unwrap();
    }

    let (s, _) = call(&n, "POST", "/api/maintenance/storage", Some(REMOTE), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, v) = call(&n, "POST", "/api/maintenance/storage", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let verdict = |v: &Value, name: &str| -> bool {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("{name} not listed: {v}"))["remove"]
            .as_bool()
            .unwrap()
    };
    let expected = [
        (volumes[0].as_str(), false),
        (volumes[1].as_str(), true),
        (volumes[2].as_str(), true),
        (volumes[3].as_str(), false),
        (volumes[4].as_str(), true),
        (volumes[5].as_str(), false),
        (volumes[6].as_str(), true),
        (volumes[7].as_str(), false),
    ];
    for (name, remove) in expected {
        assert_eq!(verdict(&v, name), remove, "{name}");
    }
    assert!(!verdict(&v, &format!("sessions/{open}")));
    assert!(verdict(&v, &format!("sessions/{archived}")));
    // A preview removes nothing.
    assert!(volumes.iter().all(|volume| runtime.join(volume).exists()));

    let (s, v) = call(
        &n,
        "POST",
        "/api/maintenance/storage",
        Some(LOCAL),
        Some(json!({ "apply": true, "caches": true })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["applied"], json!(true));
    for (name, remove) in expected {
        let caches_now = name.starts_with("tracon-cache-");
        assert_eq!(!runtime.join(name).exists(), remove || caches_now, "{name}");
    }
    assert!(state_dir.join(format!("sessions/{open}")).exists());
    assert!(!state_dir.join(format!("sessions/{archived}")).exists());
}

/// `LocalBackend`, with every volume made long ago: the day a fresh
/// workspace is kept for would otherwise outlast the test.
struct Aged(tracon::runner::local::LocalBackend);

#[async_trait::async_trait]
impl tracon::boundary::Backend for Aged {
    fn kind(&self) -> &'static str {
        self.0.kind()
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        self.0.describe()
    }
    async fn setup(
        &self,
        cfg: &Config,
        rebuild: bool,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> tracon::boundary::BoundaryReport {
        self.0.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<tracon::runner::Mount>) -> Arc<dyn tracon::runner::Runner> {
        self.0.runner(extra)
    }
    fn runner_for(
        &self,
        harness_id: &str,
        extra: Vec<tracon::runner::Mount>,
    ) -> Arc<dyn tracon::runner::Runner> {
        self.0.runner_for(harness_id, extra)
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.export_volume(volume, destination).await
    }
    fn harness_host(&self) -> String {
        self.0.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        self.0.reconcile(names).await
    }
    async fn list_volumes(
        &self,
    ) -> Result<Vec<tracon::boundary::VolumeInfo>, tracon::boundary::BoundaryError> {
        let mut volumes = self.0.list_volumes().await?;
        for volume in &mut volumes {
            volume.created_ms = Some(0);
        }
        Ok(volumes)
    }
    async fn remove_volume(&self, volume: &str) -> Result<(), tracon::boundary::BoundaryError> {
        self.0.remove_volume(volume).await
    }
}

/// With `[gc]` set, the node archives its own ended sessions once they are
/// old enough and frees their storage on its timer, with no `tracon gc
/// --apply`: a young or live session, a peer's, and a workspace an open
/// session shares all stay. A sweep asked for meanwhile is told one runs.
#[tokio::test]
async fn a_scheduled_sweep_archives_old_ended_sessions_and_frees_their_storage() {
    let _sweeping = SWEEPING.lock().await;
    let cfg = Config {
        gc: tracon::config::Gc {
            every_secs: 1,
            archive_ended_after_secs: Some(3600),
            caches: false,
            builder: false,
        },
        ..Default::default()
    };
    let n = node_on(
        cfg.clone(),
        "n1",
        Arc::new(Aged(tracon::runner::local::LocalBackend)),
    );
    n.store.ensure_peer_node("n1").unwrap();
    n.store.ensure_peer_node("n2").unwrap();
    let tag = uuid::Uuid::now_v7().simple().to_string();
    let hours_ago = tracon::store::now_ms() - 2 * 3_600_000;
    let id = |name: &str| format!("{name}{tag}");
    let shared = format!("workspace://review-{tag}");
    let sessions = [
        (id("old"), "closed", hours_ago, "/src/p", "n1"),
        (
            id("young"),
            "closed",
            tracon::store::now_ms(),
            "/src/p",
            "n1",
        ),
        (id("live"), "running", hours_ago, "/src/p", "n1"),
        (id("reviewdone"), "closed", hours_ago, shared.as_str(), "n1"),
        (
            id("reviewopen"),
            "running",
            hours_ago,
            shared.as_str(),
            "n1",
        ),
        (id("peer"), "closed", hours_ago, "/src/p", "n2"),
    ];
    for (session, state, updated_ms, repo_path, node_id) in &sessions {
        let mut row = session_on(session, "personal", state);
        row.updated_ms = *updated_ms;
        row.repo_path = repo_path.to_string();
        row.node_id = node_id.to_string();
        n.store.insert_session(&row).unwrap();
    }

    let state_dir = tracon::config::Config::state_dir();
    let runtime = state_dir.join("local-runtime");
    let gone = [
        format!("tracon-workspace-{}", id("old")),
        format!("tracon-scratch-{}", id("old")),
        format!("tracon-scratch-{}", id("reviewdone")),
    ];
    let kept = [
        format!("tracon-workspace-{}", id("young")),
        format!("tracon-scratch-{}", id("young")),
        format!("tracon-workspace-{}", id("live")),
        format!("tracon-scratch-{}", id("live")),
        format!("tracon-workspace-review-{tag}"),
        format!("tracon-scratch-{}", id("reviewopen")),
    ];
    for volume in gone.iter().chain(&kept) {
        std::fs::create_dir_all(runtime.join(volume)).unwrap();
    }
    for session in [id("old"), id("young")] {
        std::fs::create_dir_all(state_dir.join("sessions").join(session)).unwrap();
    }

    // One sweep at a time: one asked for by hand while another runs is
    // refused rather than run beside it.
    {
        let _running = tracon::gc_schedule::lock().lock().await;
        let (s, v) = call(
            &n,
            "POST",
            "/api/maintenance/storage",
            Some(LOCAL),
            Some(json!({ "apply": true })),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "{v}");
        assert!(v.to_string().contains("a sweep is running"), "{v}");
    }

    let schedule = tracon::gc_schedule::Schedule::with(
        std::time::Duration::ZERO,
        std::time::Duration::from_millis(10),
    );
    let timer = tokio::spawn(schedule.run(n.manager.clone(), Arc::new(cfg)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let last = loop {
        if let Some(last) = tracon::gc_schedule::status().last {
            break last;
        }
        assert!(std::time::Instant::now() < deadline, "no scheduled run");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    timer.abort();
    let _ = timer.await;

    assert_eq!(last.error, None);
    assert_eq!(last.archived, 2, "{last:?}");
    assert!(last.failures.is_empty(), "{last:?}");
    let archived = |session: &str| n.store.get_session(session).unwrap().unwrap().archived_ms;
    assert!(archived(&id("old")).is_some());
    assert!(archived(&id("reviewdone")).is_some());
    for session in [id("young"), id("live"), id("reviewopen"), id("peer")] {
        assert_eq!(archived(&session), None, "{session}");
    }
    for volume in &gone {
        assert!(!runtime.join(volume).exists(), "{volume} is still there");
    }
    for volume in &kept {
        assert!(runtime.join(volume).exists(), "{volume} was removed");
    }
    assert!(!state_dir.join("sessions").join(id("old")).exists());
    assert!(state_dir.join("sessions").join(id("young")).exists());

    // Settings and `tracon gc` say when it ran.
    let (s, v) = call(&n, "GET", "/api/maintenance/storage", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["scheduled"]["last"]["archived"], json!(2));
    assert!(
        v["scheduled_line"]
            .as_str()
            .unwrap()
            .starts_with("last automatic sweep"),
        "{v}"
    );
}

/// The repository table is readable with what each repository was built into,
/// and a build is asked for from this machine only. A runtime that cannot
/// build says so rather than accepting a build it will never run.
#[tokio::test]
async fn repository_environments_are_listed_and_built_only_from_this_machine() {
    let cfg = Config {
        repo: vec![
            tracon::config::Repo {
                path: "/src/app".into(),
                dockerfile: Some(".devcontainer/Dockerfile".into()),
                ..Default::default()
            },
            tracon::config::Repo {
                path: "owner/notes".into(),
                checks: Some(Vec::new()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let n = node_with(cfg);
    let build = n
        .store
        .start_repo_image(&tracon::store::RepoImageStart {
            repo_path: "/src/app",
            kind: tracon::repo_image::BASE,
            recipe_hash: "r1",
            source_ref: "origin/main",
            source_commit: "c1",
            parent_image: "",
        })
        .unwrap();
    n.store
        .finish_repo_image(
            &build,
            Ok("localhost/tracon-repo-app@sha256:abc"),
            "built",
            &["just check".to_string()],
        )
        .unwrap();

    let (s, v) = call(&n, "GET", "/api/repos/environments", Some(LOCAL), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["can_build"], json!(false));
    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0]["entry"]["dockerfile"],
        json!(".devcontainer/Dockerfile")
    );
    assert_eq!(entries[0]["builds"][0]["status"], json!("ready"));
    assert_eq!(entries[0]["builds"][0]["warnings"], json!(["just check"]));
    assert_eq!(entries[1]["builds"], json!([]));

    let body = json!({ "repo": "/src/app" });
    let (s, _) = call(
        &n,
        "POST",
        "/api/repos/environments/build",
        Some(REMOTE),
        Some(body.clone()),
    )
    .await;
    assert_ne!(s, StatusCode::OK);
    for (repo, why) in [
        ("/definitely/not/here", "not a directory"),
        ("owner/unknown", "no managed clone"),
        // A forge identity is cloned for a build only once an entry that
        // builds matches it, so nothing is fetched for one no entry names.
        (
            "github.com/owner/unknown",
            "no [[repo]] entry with a dockerfile or build steps matches",
        ),
    ] {
        let (s, v) = call(
            &n,
            "POST",
            "/api/repos/environments/build",
            Some(LOCAL),
            Some(json!({ "repo": repo })),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert!(v.to_string().contains(why), "{v}");
    }
}

/// A command whose reader has gone (`tracon work ls | head`) ends the way
/// other tools do, by the signal, not with a panic on stderr.
#[cfg(unix)]
#[test]
fn a_command_whose_output_is_cut_off_ends_without_a_panic() {
    use std::os::unix::process::ExitStatusExt;
    let dir = state::scratch("a_command_whose_output_is_cut_off");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
        .args(["credential", "ls"])
        .env("TRACON_STATE_DIR", &dir)
        .env("TRACON_CONFIG_DIR", &dir)
        .stdout(writer)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.signal(), Some(libc::SIGPIPE), "{:?}", out.status);
}

/// `tracon repo set` and `tracon repo rm` save through the same handler the
/// settings page does, naming the version they read as the save requires.
#[tokio::test]
async fn the_repo_commands_save_against_the_version_they_read() {
    let _guard = state::config_lock().await;
    let n = this_node();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = n.app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let tracon = |args: &[&str]| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
            .args(args)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN")
            .output()
    };

    let out = tracon(&[
        "repo",
        "set",
        "/src/app",
        "--dockerfile",
        ".devcontainer/Dockerfile",
        "--context",
        ".",
        "--prepare",
        "composer install",
        "--prepare-credential",
        "nova",
        "--prepare-credential",
        "registry",
    ])
    .await
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let file = Config::try_load().unwrap();
    assert_eq!(file.repo.len(), 1);
    assert_eq!(file.repo[0].context.as_deref(), Some("."));
    assert_eq!(file.repo[0].prepare_credentials, ["nova", "registry"]);

    // One empty value clears the list and leaves the rest of the entry.
    let out = tracon(&["repo", "set", "/src/app", "--prepare-credential", ""])
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let file = Config::try_load().unwrap();
    assert!(file.repo[0].prepare_credentials.is_empty());
    assert_eq!(file.repo[0].prepare, ["composer install"]);

    let out = tracon(&["repo", "rm", "/src/app"]).await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(Config::try_load().unwrap().repo.is_empty());
    server.abort();
}

/// `tracon repo set` sets, clears and refuses `also_read`, `needs_memory`
/// and `needs_cpu` like any other key (#1389).
#[tokio::test]
async fn repo_set_takes_also_read_and_what_a_session_needs() {
    let _guard = state::config_lock().await;
    let n = this_node();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = n.app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let tracon = |args: &[&str]| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
            .args(args)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN")
            .output()
    };
    let ok = |out: &std::process::Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        )
    };

    let out = tracon(&[
        "repo",
        "set",
        "/src/app",
        "--also-read",
        "github.com/acme/lib",
        "--also-read",
        "github.com/acme/docs",
        "--needs-memory",
        "6G",
        "--needs-cpu",
        "1.5",
    ])
    .await
    .unwrap();
    ok(&out);
    let file = Config::try_load().unwrap();
    assert_eq!(
        file.repo[0].also_read,
        ["github.com/acme/lib", "github.com/acme/docs"]
    );
    assert_eq!(file.repo[0].needs_memory, "6G");
    assert_eq!(file.repo[0].needs_cpu, Some(1.5));

    // Invalid values are refused, and nothing changes.
    for (flag, value, says) in [
        ("--needs-memory", "lots", "needs_memory"),
        ("--needs-cpu", "two", "--needs-cpu"),
        ("--needs-cpu", "0", "needs_cpu"),
        ("--also-read", "lib", "forge identity"),
    ] {
        let out = tracon(&["repo", "set", "/src/app", flag, value])
            .await
            .unwrap();
        assert!(!out.status.success(), "{flag} {value}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(says), "{flag} {value}: {err}");
    }
    assert_eq!(Config::try_load().unwrap().repo[0].needs_memory, "6G");

    // An empty value clears each.
    let out = tracon(&[
        "repo",
        "set",
        "/src/app",
        "--also-read",
        "",
        "--needs-memory",
        "",
        "--needs-cpu",
        "",
    ])
    .await
    .unwrap();
    ok(&out);
    let file = Config::try_load().unwrap();
    assert!(file.repo[0].also_read.is_empty());
    assert!(file.repo[0].needs_memory.is_empty());
    assert_eq!(file.repo[0].needs_cpu, None);
    let out = tracon(&["repo", "rm", "/src/app"]).await.unwrap();
    ok(&out);
    server.abort();
}

/// `tracon repo set --build` with a realistic recipe (three steps, about
/// 900 characters) moves an entry off its Dockerfile in one save: the
/// confirmation's line shows a list that long cut short rather than
/// refusing it as too large.
#[tokio::test]
async fn a_realistic_build_list_is_saved_in_one_repo_set() {
    let _guard = state::config_lock().await;
    let n = this_node();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = n.app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let tracon = |args: Vec<&str>| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
            .args(args)
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN")
            .output()
    };
    // Build steps stand on the stock base, which only sandbox images run.
    let path = "github.com/cosmicspork/tracon";
    std::fs::write(
        Config::config_path(),
        format!("[runtime.podman]\nsandbox_protocol = true\nsandbox_images = true\n\n[[repo]]\npath = \"{path}\"\ndockerfile = \"Dockerfile\"\n"),
    )
    .unwrap();

    let steps = [
        "apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev ca-certificates curl git jq unzip xz-utils uidmap fuse-overlayfs slirp4netns && rm -rf /var/lib/apt/lists/* && update-ca-certificates && git config --system --add safe.directory /work",
        "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.91.0 --component clippy,rustfmt && . \"$HOME/.cargo/env\" && rustup target add x86_64-unknown-linux-gnu && cargo install --locked cargo-nextest just && cargo --version && rustc --version",
        "curl -fsSL https://bun.sh/install | BUN_INSTALL=/usr/local bash -s bun-v1.3.2 && ln -sf /usr/local/bin/bun /usr/local/bin/bunx && bun --version && mkdir -p /opt/tracon/spa && cd /opt/tracon/spa && printf '{}' > package.json && bun install || true && echo bun is ready for the interface build, its type check and its tests in every session",
    ];
    assert!(steps.iter().map(|s| s.len()).sum::<usize>() > 850);
    let mut args = vec!["repo", "set", path];
    for step in steps {
        args.extend(["--build", step]);
    }
    let out = tracon(args).await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let file = Config::try_load().unwrap();
    assert_eq!(file.repo.len(), 1);
    assert_eq!(file.repo[0].build, steps);
    assert_eq!(file.repo[0].dockerfile, None);
    server.abort();
}

/// A 401 from an administrator route tells the CLI user to set
/// `TRACON_TOKEN`, and that the node's own machine is not enough; with a
/// token set, that it was refused (#1392).
#[tokio::test]
async fn an_admin_401_says_to_set_tracon_token() {
    let app = axum::Router::new().route(
        "/api/admin/operator-key",
        axum::routing::get(|| async {
            (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({
                    "error": {
                        "code": 401,
                        "kind": "unauthorized",
                        "message": "administrator authentication required; sign in with the operator token",
                    },
                })),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let run = |token: Option<&str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"));
        cmd.args(["operator", "key", "status"])
            .env("TRACON_URL", &url)
            .env_remove("TRACON_TOKEN");
        if let Some(token) = token {
            cmd.env("TRACON_TOKEN", token);
        }
        cmd.output()
    };
    let out = run(None).await.unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("set TRACON_TOKEN"), "{err}");
    assert!(err.contains("even on the node's own machine"), "{err}");
    assert!(err.contains("tracon auth issue"), "{err}");

    let out = run(Some("wrong")).await.unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("refused the token in TRACON_TOKEN"), "{err}");
    assert!(!err.contains("even on the node's own machine"), "{err}");
    server.abort();
}

/// A save refused because `node.toml` changed after the command read it is
/// reported as that, once: the change was decided against the file as it
/// was, so the command does not quietly read again and overwrite.
#[tokio::test]
async fn a_repo_save_against_a_changed_file_is_reported_and_not_retried() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let puts = Arc::new(AtomicUsize::new(0));
    let counted = puts.clone();
    let id = this_node_id();
    let app = axum::Router::new()
        .route(
            "/api/node",
            axum::routing::get(move || async move { axum::Json(json!({ "id": id })) }),
        )
        .route(
            "/api/repos/environments",
            axum::routing::get(|| async { axum::Json(json!({ "entries": [], "hash": "read" })) })
                .put(move || async move {
                    counted.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::CONFLICT,
                        axum::Json(json!({
                            "error": { "code": 409, "kind": "conflict", "message": "stale" },
                            "hash": "now",
                        })),
                    )
                }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
        .args(["repo", "set", "/src/app", "--image", "img@sha256:00"])
        .env("TRACON_URL", &url)
        .env_remove("TRACON_TOKEN")
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("node.toml changed since this command read it"),
        "{stderr}"
    );
    assert_eq!(puts.load(Ordering::SeqCst), 1);
    server.abort();
}

/// The table is saved from this machine, written to `node.toml`, and in
/// effect at once: a restart would end every session to change one
/// repository's environment. A table the node could not honour is refused
/// whole and changes nothing.
#[tokio::test]
async fn the_repository_table_is_saved_whole_and_applies_without_a_restart() {
    let _guard = state::config_lock().await;
    let n = node();
    let entries = json!({ "entries": [
        { "path": "/src/app", "dockerfile": ".devcontainer/Dockerfile",
          "checks": ["just check"], "prepare": ["cargo fetch --locked"],
          "egress": ["crates"], "session_egress": true },
        { "path": "owner/notes", "checks": [], "prepare": [], "egress": [] },
    ]});

    let (s, _) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(REMOTE),
        Some(entries.clone()),
    )
    .await;
    assert_ne!(s, StatusCode::OK);

    // A save names the version it was read from: without one it is
    // refused, and with a stale one it is a conflict that says what is
    // there now.
    let (s, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(entries.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::PRECONDITION_REQUIRED, "{v}");
    let hash = repos_hash(&n).await;
    let mut stale = entries.clone();
    stale["expected_hash"] = json!("0".repeat(64));
    let (s, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(stale),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["hash"], json!(hash), "{v}");
    assert_eq!(repos_hash(&n).await, hash, "a refused save writes nothing");

    let mut entries = entries;
    entries["expected_hash"] = json!(hash);
    let (s, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(entries.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["changed"], json!(true), "{v}");
    assert_eq!(v["restart_required"], json!(false), "{v}");
    assert_ne!(v["hash"], json!(hash), "{v}");
    // A second save from the same read is now stale.
    let (s, _) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(entries.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    entries["expected_hash"] = json!(repos_hash(&n).await);

    // The running node resolves against it already, and the file agrees.
    let (_, v) = call(&n, "GET", "/api/repos/environments", Some(LOCAL), None).await;
    let listed = v["entries"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["entry"]["session_egress"], json!(true));
    assert_eq!(listed[1]["entry"]["checks"], json!([]));
    assert!(v["presets"].to_string().contains("registry.npmjs.org"));
    let file = Config::try_load().unwrap();
    assert_eq!(file.repo.len(), 2);
    assert_eq!(file.repo[0].egress, ["crates"]);
    assert_eq!(file.repo[1].checks.as_deref(), Some(&[][..]));

    // Saving the same table again changes nothing.
    let (_, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(entries),
    )
    .await;
    assert_eq!(v["changed"], json!(false), "{v}");

    for (bad, why) in [
        (
            json!({ "path": "/src/app", "image": "localhost/tc:latest" }),
            "pinned",
        ),
        (
            json!({ "path": "/src/app", "image": "a@sha256:0000000000000000000000000000000000000000000000000000000000000000", "dockerfile": "Dockerfile" }),
            "both",
        ),
        (
            json!({ "path": "/src/app", "egress": ["https://crates.io"] }),
            "neither a preset",
        ),
        (
            json!({ "path": "/src/app", "session_egress": true }),
            "egress is empty",
        ),
    ] {
        let (s, v) = call(
            &n,
            "PUT",
            "/api/repos/environments",
            Some(LOCAL),
            Some(json!({ "entries": [bad], "expected_hash": repos_hash(&n).await })),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
        assert!(v.to_string().contains(why), "{v}");
    }
    assert_eq!(Config::try_load().unwrap().repo.len(), 2);
}

/// An entry's `commits` and `style` are not edited where the table is, but
/// the table is saved whole: what the list hands a client has to come back
/// to `node.toml` unchanged when the client sends it back.
#[tokio::test]
async fn saving_the_repository_table_keeps_commits_and_style() {
    let _guard = state::config_lock().await;
    let n = node();
    let entries = json!({ "entries": [
        { "path": "github.com/owner/app", "prepare": [], "egress": [],
          "commits": "keep",
          "style": { "conventional": true, "max_subject": 72 } },
        { "path": "/src/plain", "prepare": [], "egress": [] },
    ]});
    let mut entries = entries;
    entries["expected_hash"] = json!(repos_hash(&n).await);
    let (s, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(entries),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let written = || {
        let text = std::fs::read_to_string(Config::config_path()).unwrap();
        let doc: toml::Table = toml::from_str(&text).unwrap();
        let repo = doc["repo"].as_array().unwrap()[0].clone();
        (text, repo)
    };
    let (text, repo) = written();
    assert_eq!(repo["commits"].as_str(), Some("keep"), "{text}");
    assert_eq!(
        repo["style"]["conventional"].as_bool(),
        Some(true),
        "{text}"
    );
    assert_eq!(
        repo["style"]["max_subject"].as_integer(),
        Some(72),
        "{text}"
    );

    // What the list says is what a client sends back, and it changes nothing.
    let (_, v) = call(&n, "GET", "/api/repos/environments", Some(LOCAL), None).await;
    let listed: Vec<Value> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["entry"].clone())
        .collect();
    assert_eq!(listed[0]["commits"], json!("keep"));
    assert_eq!(
        listed[0]["style"],
        json!({ "conventional": true, "max_subject": 72 })
    );
    let (s, v) = call(
        &n,
        "PUT",
        "/api/repos/environments",
        Some(LOCAL),
        Some(json!({ "entries": listed, "expected_hash": repos_hash(&n).await })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["changed"], json!(false));
    let (text, repo) = written();
    assert_eq!(repo["commits"].as_str(), Some("keep"), "{text}");
    assert_eq!(
        repo["style"]["max_subject"].as_integer(),
        Some(72),
        "{text}"
    );
    let file = Config::try_load().unwrap();
    assert_eq!(file.repo[0].commits, Some(tracon::config::Commits::Keep));
    assert_eq!(
        file.repo[0].style,
        Some(tracon::review::prose::Style {
            conventional: true,
            max_subject: 72,
            ..Default::default()
        })
    );
}

/// Local server is in Labs: its routes answer nothing while it is off. On,
/// a server is checked at a typed URL, and one saved under it is found by
/// that URL again.
#[tokio::test]
async fn a_local_server_is_checked_only_with_the_labs_flag_on() {
    let _guard = state::config_lock().await;
    let n = node();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let models = r#"{"object":"list","data":[{"id":"llama3:8b"}]}"#;
    let app = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(move || async move { models }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let check = json!({ "upstream": format!("{base}/v1/"), "model": "llama3:8b" });

    for uri in [
        "/api/local-server/find",
        "/api/local-server/check",
        "/api/local-server/embeds",
    ] {
        let (s, v) = call(&n, "POST", uri, Some(LOCAL), Some(check.clone())).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
        assert!(v.to_string().contains("Labs"), "{v}");
    }

    let (s, v) = call(
        &n,
        "PUT",
        "/api/labs/local-server",
        Some(LOCAL),
        Some(json!({ "on": true })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = call(
        &n,
        "POST",
        "/api/local-server/check",
        Some(LOCAL),
        Some(check.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["upstream"], base.as_str());
    assert_eq!(v["models"], json!([{ "id": "llama3:8b", "context": null }]));
    assert_eq!(v["error"], Value::Null);
    assert_eq!(v["provider"], Value::Null);
    assert_eq!(v["name"], "local");

    let (s, v) = call(
        &n,
        "POST",
        "/api/providers",
        Some(LOCAL),
        Some(
            json!({ "name": "local", "upstream": format!("{base}/v1"), "shape": "openai",
                     "credential": "local" }),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = call(
        &n,
        "POST",
        "/api/local-server/check",
        Some(LOCAL),
        Some(check),
    )
    .await;
    assert_eq!(v["provider"], "local", "{v}");
    assert_eq!(v["name"], "local-2", "{v}");

    let (s, _) = call(
        &n,
        "POST",
        "/api/local-server/check",
        Some(LOCAL),
        Some(json!({ "upstream": "not a url" })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}
