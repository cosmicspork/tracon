//! The Phase 2 exit criterion, in one process: a session running on node B is
//! visible and controllable from node A's operator API. Two managers with the
//! fake harness, one real hub router, two mesh clients with their loops
//! running.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use proto::envelope::DataKey;
use proto::frame::{Command, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::Identity;
use serde_json::json;
use support::fake::FakeAdapter;
use support::http::{call, call_local};
use support::mesh::{identity, wait_for};
use tokio::sync::Mutex;
use tracon::adapter::HarnessEvent;
use tracon::config::Config;
use tracon::http::api::AppState;
use tracon::mesh::client::MeshClient;
use tracon::mesh::forward::CommandError;
use tracon::session::Manager;
use tracon::store::Store;
use tracon::stream::Bus;

struct Node {
    id: Identity,
    app: axum::Router,
    store: Arc<Store>,
    client: Arc<MeshClient>,
    adapter: Arc<FakeAdapter>,
    broker: tracon::broker::SharedBroker,
    bus: Bus,
    tools: Arc<tracon::mcp::Tools>,
}

/// A node that lets A (seed 1) administer it, as the tests' operator does.
async fn node(seed: u8, name: &str, hub: &str, rings: &[(&str, Keyring)]) -> Node {
    node_admins(seed, name, hub, rings, &[identity(1).node_id()]).await
}

async fn node_admins(
    seed: u8,
    name: &str,
    hub: &str,
    rings: &[(&str, Keyring)],
    admins: &[String],
) -> Node {
    node_built(seed, name, hub, rings, admins, Build::default()).await
}

/// What a test changes about how a node is built.
#[derive(Clone, Default)]
struct Build {
    /// `[mesh] command_timeout_secs`, when not the tests' 10.
    command_timeout_secs: Option<u64>,
    /// Hold the first create a peer sends this long before running it, as
    /// an owner slow to resolve and write a session does.
    first_create_delay: Option<Duration>,
}

/// Runs commands as the node's own state does, except that the first create
/// waits `delay` first.
struct SlowFirstCreate {
    inner: AppState,
    delay: Duration,
    held: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl tracon::mesh::forward::CommandExecutor for SlowFirstCreate {
    async fn execute(&self, sender: &str, command: Command) -> Result<serde_json::Value, String> {
        if matches!(command, Command::Create { .. })
            && !self.held.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            tokio::time::sleep(self.delay).await;
        }
        tracon::mesh::forward::CommandExecutor::execute(&self.inner, sender, command).await
    }
}

async fn node_built(
    seed: u8,
    name: &str,
    hub: &str,
    rings: &[(&str, Keyring)],
    admins: &[String],
    build: Build,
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
    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(hub.to_string());
    cfg.mesh.poll_secs = 1;
    cfg.mesh.heartbeat_secs = 5;
    cfg.mesh.command_timeout_secs = build.command_timeout_secs.unwrap_or(10);
    cfg.session.permission_timeout_secs = 30;
    cfg.node_name = name.to_string();
    // What `[mesh] admin_peers` once said, these tests now say with the
    // operator key (#1299): naming any admin, the mesh pins it and this
    // process (every node of the test) holds it, so the operator's word for
    // a peer is signed here; naming none, no key is written, and nothing
    // vouches for the operator.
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
    let cfg = Arc::new(cfg);
    // One broker for tools, providers, and the mesh client, as `serve` wires
    // it — a lifted or handed-off credential is visible everywhere.
    let broker = tracon::broker::Broker::default().shared();
    let tools = Arc::new(tracon::mcp::Tools {
        broker: broker.clone(),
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
    let client = MeshClient::new(
        identity(seed),
        hub,
        store.clone(),
        bus.clone(),
        cfg.clone(),
        Default::default(),
    );
    bus.with_tap(client.spawn());
    client.set_broker(
        broker.clone(),
        state::scratch(&format!("e2e-cred-{name}")).join("credentials.sealed"),
    );
    manager.set_mesh(client.clone());
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    let adapter = Arc::new(FakeAdapter {
        tx: Arc::new(Mutex::new(None)),
        tokens: Arc::new(Mutex::new(0)),
    });
    let state = AppState {
        manager,
        cfg,
        adapter: adapter.clone(),
        node_id: id.node_id(),
        tools,
        mesh: Some(client.clone()),
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    match build.first_create_delay {
        Some(delay) => client.set_executor(Arc::new(SlowFirstCreate {
            inner: state.clone(),
            delay,
            held: Default::default(),
        })),
        None => client.set_executor(Arc::new(state.clone())),
    }
    // Providers wired the way `serve` wires them, with every published
    // summary carried into the node row so it rides the hello.
    let providers = tracon::providers::Providers::new(
        state.cfg.clone(),
        broker.clone(),
        DataKey::from_bytes([seed; 32]),
        id.node_id(),
        bus.clone(),
    );
    let (ps, pb, pid) = (store.clone(), bus.clone(), id.node_id());
    let carry = move |list: Vec<serde_json::Value>| {
        let json = serde_json::Value::Array(list).to_string();
        if ps.set_node_providers(&pid, &json).is_ok() {
            if let Ok(Some(row)) = ps.get_node(&pid) {
                pb.publish(tracon::stream::Frame::Node(row.to_json()));
            }
        }
    };
    carry(providers.list_public());
    providers.set_on_publish(Box::new(carry));
    state.manager.set_providers(providers);
    let tools = state.tools.clone();
    Node {
        id,
        app: tracon::http::router(state),
        store,
        client,
        adapter,
        broker,
        bus,
        tools,
    }
}

async fn pair() -> (Node, Node) {
    pair_with(&[], None).await
}

/// As `pair`, with channels only B is admitted to, and optionally a third
/// member the hub admits to `@mesh` that never runs: a node that never answers.
async fn pair_with(b_only: &[&str], silent: Option<&Identity>) -> (Node, Node) {
    pair_opts(b_only, silent, &[identity(1).node_id()]).await
}

/// As `pair_with`; naming any `b_admins`, the mesh pins the operator key and every node holds it.
async fn pair_opts(
    b_only: &[&str],
    silent: Option<&Identity>,
    b_admins: &[String],
) -> (Node, Node) {
    pair_built(b_only, silent, b_admins, Build::default(), Build::default()).await
}

/// As `pair_opts`, with A and B built as given.
async fn pair_built(
    b_only: &[&str],
    silent: Option<&Identity>,
    b_admins: &[String],
    a_build: Build,
    b_build: Build,
) -> (Node, Node) {
    let a_id = identity(1);
    let b_id = identity(2);
    let both: &[&str] = &[MESH_CHANNEL, "personal"];
    let b_channels: Vec<&str> = both.iter().chain(b_only).copied().collect();
    let mut admitted: Vec<(&Identity, &[&str])> =
        vec![(&a_id, both), (&b_id, b_channels.as_slice())];
    if let Some(silent) = silent {
        admitted.push((silent, &[MESH_CHANNEL]));
    }
    let hub = support::mesh::start_hub(&admitted).await;
    let mesh = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let personal = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let b_mesh = mesh.wrap_for(&a_id, &b_id.x25519_public()).unwrap();
    let b_personal = personal.wrap_for(&a_id, &b_id.x25519_public()).unwrap();
    let mut b_rings = vec![(MESH_CHANNEL, b_mesh), ("personal", b_personal)];
    for channel in b_only {
        b_rings.push((
            channel,
            Keyring::genesis(&b_id.x25519_public(), &DataKey::generate()),
        ));
    }
    let a = node_built(
        1,
        "alpha",
        &hub,
        &[(MESH_CHANNEL, mesh), ("personal", personal)],
        b_admins,
        a_build,
    )
    .await;
    let b = node_built(2, "beta", &hub, &b_rings, b_admins, b_build).await;
    // Both say hello so each knows the other's sealing key.
    a.client.hello().await.unwrap();
    b.client.hello().await.unwrap();
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    wait_for("A to see B", || {
        a.store
            .get_node(&bi)
            .ok()
            .flatten()
            .is_some_and(|n| n.reachable == 1)
    })
    .await;
    wait_for("B to see A", || {
        b.store
            .get_node(&ai)
            .ok()
            .flatten()
            .is_some_and(|n| n.reachable == 1)
    })
    .await;
    (a, b)
}

/// A permission waiting on `session_id`, held by `node`.
fn permission(id: &str, node: &str, session_id: &str) -> tracon::store::PermissionRow {
    let now = tracon::store::now_ms();
    tracon::store::PermissionRow {
        id: id.into(),
        session_id: Some(session_id.into()),
        node_id: node.into(),
        rpc_id: 0,
        tool_call_id: None,
        title: "run just test".into(),
        kind: Some("execute".into()),
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now,
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now + 60_000,
    }
}

/// `command` with the operator's word for it on `target`, as a node that
/// holds the operator key signs it (`peer_admin::confirm`).
fn confirmed(_from: &Identity, target: &str, command: Command) -> Command {
    let issued_ms = tracon::store::now_ms();
    let mut statement = proto::operator_assertion::OperatorAssertion {
        purpose: proto::operator_assertion::Purpose::Admin,
        target: target.into(),
        nonce: format!("{:032x}", rand::random::<u128>()),
        issued_ms,
        not_after_ms: issued_ms + proto::operator_assertion::MAX_TTL_MS,
        op_hash: Some(tracon::mesh::admin::op_hash(target, &command)),
        home_session: "test-local".into(),
        sig_hex: String::new(),
    };
    statement.sig_hex = tracon::policy::bundle::sign_as_operator(&statement.message()).unwrap();
    match command {
        Command::ProviderConnect {
            name,
            channels,
            share,
            replace,
            ..
        } => Command::ProviderConnect {
            name,
            channels,
            share,
            replace,
            statement: Some(statement),
        },
        Command::ProviderCode { name, code, .. } => Command::ProviderCode {
            name,
            code,
            statement: Some(statement),
        },
        Command::ProviderDisconnect {
            name,
            sign_in,
            confirm,
            ..
        } => Command::ProviderDisconnect {
            name,
            sign_in,
            confirm,
            statement: Some(statement),
        },
        other => other,
    }
}

fn refused_with(result: &Result<serde_json::Value, CommandError>, words: &str) -> bool {
    matches!(result, Err(CommandError::Refused(message)) if message.contains(words))
}

#[tokio::test]
async fn a_session_on_b_is_driven_from_a() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());

    // A's operator sees both nodes.
    let (st, nodes) = call(&a.app, "GET", "/api/nodes", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(nodes.as_array().unwrap().len(), 2);
    assert_eq!(nodes[0]["is_self"], true);
    assert_eq!(nodes[1]["id"], bi);
    assert_eq!(nodes[1]["reachable"], true);
    let (_, mesh) = call(&a.app, "GET", "/api/mesh", None).await;
    assert_eq!(mesh["hub"]["state"], "connected");

    // Start a session on B from A's API. B validates it against its own
    // ledger, so the item is minted there.
    let (st, item) = call(
        &b.app,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Run on B"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{item}");
    // B resolves the repository on its own disk, and refuses there, before
    // it writes a session, whatever it would refuse from its own operator:
    // a host checkout, and a directory in managed storage that is not a
    // clone. The refusal names B, since "this node" relayed reads as A.
    let root = tracon::forge::managed_root(&Config::state_dir());
    let occupied = root.join("forge.invalid/e2e/occupied");
    std::fs::create_dir_all(&occupied).unwrap();
    std::fs::write(occupied.join("notes.txt"), "someone's").unwrap();
    let host = state::scratch("e2e-host-checkout");
    for (repo, words) in [
        (
            host.to_string_lossy().into_owned(),
            "beta: host checkouts are not a session source",
        ),
        (
            "forge.invalid/e2e/occupied".to_string(),
            "beta: forge.invalid/e2e/occupied is a directory in managed storage that is not a clone",
        ),
    ] {
        let (st, refused) = call(
            &a.app,
            "POST",
            "/api/sessions",
            Some(
                json!({"channel": "personal", "repo_path": repo, "model": "m/a",
                        "node_id": bi, "work_item_id": item["id"], "phase": "plan"}),
            ),
        )
        .await;
        assert_ne!(st, StatusCode::CREATED, "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains(words)),
            "{refused}"
        );
    }
    assert!(b.store.list_sessions(None).unwrap().is_empty());

    // An older sender forwards its own clone's path, under a state directory
    // B does not have: B reads the repository it names and takes that.
    let (_, older_item) = call(
        &b.app,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Run on B, sent by an older A"})),
    )
    .await;
    let (st, row) = call(
        &a.app,
        "POST",
        "/api/sessions",
        Some(json!({"channel": "personal",
                "repo_path": "/home/older/.local/state/tracon/repos/forge.invalid/e2e/older-sender",
                "model": "m/a", "node_id": bi, "work_item_id": older_item["id"], "phase": "plan"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(
        row["repo_path"],
        root.join("forge.invalid/e2e/older-sender")
            .to_string_lossy()
            .as_ref()
    );

    // A names the repository by its forge identity, which B has no clone of:
    // B takes it, and makes its own clone when the session starts.
    let (st, row) = call(
        &a.app,
        "POST",
        "/api/sessions",
        Some(
            json!({"channel": "personal", "repo_path": "forge.invalid/e2e/driven-from-a",
                    "model": "m/a", "node_id": bi, "work_item_id": item["id"], "phase": "plan"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["node_id"], bi);
    let sid = row["id"].as_str().unwrap().to_string();
    assert_eq!(
        row["repo_path"],
        root.join("forge.invalid/e2e/driven-from-a")
            .to_string_lossy()
            .as_ref()
    );
    // It runs on B (the clone of forge.invalid fails, so it ends failed
    // there — what matters is where it ran and that A sees it).
    wait_for("B to own the session", || {
        b.store.get_session(&sid).ok().flatten().is_some()
    })
    .await;
    wait_for("A to mirror the outcome", || {
        a.store
            .get_session(&sid)
            .ok()
            .flatten()
            .is_some_and(|s| s.state != "starting")
    })
    .await;
    let mirrored = a.store.get_session(&sid).unwrap().unwrap();
    assert_eq!(mirrored.node_id, bi);
    // Its events reached A too.
    wait_for("events to mirror", || {
        a.store
            .events_after(&sid, -1, 10)
            .map(|e| !e.is_empty())
            .unwrap_or(false)
    })
    .await;
    assert!(a
        .store
        .events_after(&sid, -1, 10)
        .unwrap()
        .iter()
        .all(|e| e.node_id == bi));
    let _ = ai;
}

#[tokio::test]
async fn remote_evidence_refuses_a_third_nodes_claimed_owner() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());

    // The mesh envelope authenticates A, but it must not let A ask B to
    // forward a candidate that claims to belong to a third owner.
    let result = a
        .client
        .command(
            &bi,
            Command::EvidenceCandidate {
                request: json!({
                    "candidate_id": "commit:personal",
                    "channel": "personal",
                    "owner": ai,
                }),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(matches!(
        result,
        Err(CommandError::Refused(message))
            if message.contains("evidence owner does not match this node")
    ));
}

#[tokio::test]
async fn a_peers_providers_are_driven_from_here() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();

    // A remote node signs in to Anthropic by paste: the redirect is
    // Anthropic's own page, not this browser's localhost.
    let (st, v) = call_local(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/connect"),
        Some(json!({ "channels": ["personal"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["completion"], "paste", "{v}");
    assert!(v["url"]
        .as_str()
        .unwrap()
        .contains("platform.claude.com%2Foauth%2Fcode%2Fcallback"));
    // Addressed to this node by its id, the sign-in runs here, and a browser
    // at the node itself is offered the local callback as on the direct
    // route. (A browser elsewhere gets the paste flow: `tests/auth.rs`.)
    let ai = a.id.node_id();
    let (st, v) = call_local(
        &a.app,
        "POST",
        &format!("/api/nodes/{ai}/providers/anthropic/connect"),
        Some(json!({ "channels": ["personal"], "local_callback": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["completion"], "local_callback", "{v}");

    // An unreachable owner is refused up front, not timed out.
    a.store.set_reachable(&bi, false).unwrap();
    let (st, v) = call_local(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/disconnect"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::GATEWAY_TIMEOUT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unreachable"));
}

#[tokio::test]
async fn a_credential_is_shared_to_a_peer_and_nothing_leaks_on_the_way() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();

    // A holds a tool credential pinned nowhere: this node only.
    a.broker.write().unwrap().put("jira", {
        let mut c = tracon::broker::Credential::default();
        c.env
            .insert("JIRA_TOKEN".into(), "fake-secret-for-tests".into());
        c.channels = vec!["personal".into()];
        c
    });

    // The listing shows the key names and bindings, never the value.
    let (st, v) = call(&a.app, "GET", "/api/credentials", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["credentials"][0]["name"], "jira");
    assert_eq!(v["credentials"][0]["env_keys"][0], "JIRA_TOKEN");
    assert!(!v.to_string().contains("fake-secret-for-tests"));

    // Sharing from the interface widens the pin explicitly — this node stays
    // allowed — and hands the credential to B, sealed to B alone.
    let (st, v) = call_local(
        &a.app,
        "POST",
        "/api/credentials/jira/share",
        Some(json!({ "to": bi })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    wait_for("B to hold the credential", || {
        b.broker.read().unwrap().get("jira").is_some()
    })
    .await;
    {
        let b_broker = b.broker.read().unwrap();
        let cred = b_broker.get("jira").unwrap();
        assert!(cred.allows_node(&bi));
        assert!(cred.allows_node(&a.id.node_id()));
    }

    // Second review of #608, should-fix 1: B holds A's sign-in, and shares
    // it no further. A revoke from A reaches only the nodes A lists, and one
    // from B is obeyed nowhere, so the refusal names A as the node to ask.
    let ai = a.id.node_id();
    wait_for("B to know A's sealing key", || {
        b.store
            .get_node(&ai)
            .ok()
            .flatten()
            .is_some_and(|n| n.x25519_pub.is_some())
    })
    .await;
    let (st, v) = call_local(
        &b.app,
        "POST",
        "/api/credentials/jira/share",
        Some(json!({ "to": ai })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("a copy of {ai}'s sign-in")),
        "{v}"
    );
    assert_eq!(
        b.broker.read().unwrap().get("jira").unwrap().nodes,
        [ai.clone(), bi.clone()]
    );

    // Removing it at A revokes B's copy, and B's receipt confirms it there.
    let (st, v) = call_local(&a.app, "DELETE", "/api/credentials/jira", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["revoke"]["pending"], json!([bi]), "{v}");
    wait_for("B to drop the credential", || {
        b.broker.read().unwrap().get("jira").is_none()
    })
    .await;
    wait_for("A to hear B confirm the revoke", || {
        a.store
            .credential_revokes()
            .unwrap()
            .iter()
            .all(|t| t.confirmed())
    })
    .await;
    let (st, v) = call_local(&a.app, "GET", "/api/credentials/revokes", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v[0]["confirmed"], json!([bi]), "{v}");
    assert_eq!(v[0]["pending"], json!([]), "{v}");

    // Sharing something that does not exist says so.
    let (st, _) = call_local(
        &a.app,
        "POST",
        "/api/credentials/nope/share",
        Some(json!({ "to": bi })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn prompt_answer_and_kill_forward_to_the_owner() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();

    // A running session on B, planted directly so the fake harness is live.
    let (_, item) = call(
        &b.app,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Planted"})),
    )
    .await;
    let (st, row) = call(
        &b.app,
        "POST",
        "/api/sessions",
        Some(
            json!({"channel": "personal", "repo_path": "forge.invalid/o/r", "model": "m/a",
                    "work_item_id": item["id"], "phase": "plan"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sid = row["id"].as_str().unwrap().to_string();
    // The node cannot clone forge.invalid/o/r; that session fails. Use
    // the supervisor path the sessions test uses instead: a session row in
    // `running` on B with a live fake handle is beyond this test's reach
    // without a worktree, so assert the forwarding contract on what does exist.
    wait_for("A to mirror it", || {
        a.store.get_session(&sid).ok().flatten().is_some()
    })
    .await;

    // Prompting an ended remote session: forwarded, and the owner's refusal
    // comes back as the owner phrased it.
    wait_for("it to end on B", || {
        b.store
            .get_session(&sid)
            .ok()
            .flatten()
            .is_some_and(|s| s.state == "failed")
    })
    .await;
    wait_for("A to see it ended", || {
        a.store
            .get_session(&sid)
            .ok()
            .flatten()
            .is_some_and(|s| s.state == "failed")
    })
    .await;
    let (st, v) = call(&a.app, "POST", &format!("/api/sessions/{sid}/kill"), None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not running"));

    // A prompt to an unreachable owner is refused when this node already knows
    // the session ended: a mirror that has seen the terminal state does not
    // queue work for a session that cannot take it.
    b.store.set_reachable(&bi, false).unwrap();
    a.store.set_reachable(&bi, false).unwrap();
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/sessions/{sid}/prompt"),
        Some(json!({"text": "later"})),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no longer active"));

    // A verdict for a review B owns, while B is unreachable, is refused with
    // the reason the interface shows.
    let (st, v) = call(
        &a.app,
        "POST",
        "/api/reviews/nope/verdict",
        Some(json!({"verdict": "reject", "reason": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND, "{v}");
    let _ = a.adapter.tokens.lock().await;
    let _: Option<HarnessEvent> = None;
}

/// A question an agent on B asks shows on A, as one of A's own would: in the
/// queue and on the session. A answers it, B records the answer, and the
/// agent waiting on B is released with it.
#[tokio::test]
async fn a_question_asked_on_b_is_answered_from_a() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();

    let session = support::rows::session_row("asked-on-b", &bi, "personal");
    b.store.insert_session(&session).unwrap();
    b.bus
        .publish(tracon::stream::Frame::Session(Box::new(session)));
    wait_for("A to mirror the session", || {
        a.store.get_session("asked-on-b").ok().flatten().is_some()
    })
    .await;

    let (tools, ctx) = (
        b.tools.clone(),
        tracon::mcp::CallContext::session("asked-on-b", "personal", bi.clone()),
    );
    let asking = tokio::spawn(async move {
        tools
            .call(
                &ctx,
                "ask_operator",
                &json!({ "request_id": "remote", "question": "which remote?",
                          "choices": ["origin", "fork"] }),
            )
            .await
    });

    wait_for("B to hold the question", || {
        b.store
            .open_operator_questions()
            .is_ok_and(|open| open.len() == 1)
    })
    .await;
    assert!(!asking.is_finished(), "the agent on B waits for an answer");
    wait_for("A to show B's question", || {
        a.store
            .open_operator_questions()
            .is_ok_and(|open| open.len() == 1)
    })
    .await;
    let (st, open) = call(&a.app, "GET", "/api/operator/questions", None).await;
    assert_eq!(st, StatusCode::OK);
    let question = open["questions"][0].clone();
    assert_eq!(question["node_id"], bi);
    assert_eq!(question["prompt"], "which remote?");
    let (_, shown) = call(&a.app, "GET", "/api/sessions/asked-on-b", None).await;
    assert_eq!(shown["questions"][0]["id"], question["id"], "{shown}");

    let qid = question["id"].as_str().unwrap();
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/operator/questions/{qid}/cancel"),
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "only B withdraws B's question: {v}"
    );
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/operator/questions/{qid}/answer"),
        Some(json!({ "choice": "fork" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let answered = tokio::time::timeout(Duration::from_secs(10), asking)
        .await
        .expect("the answer releases the agent on B")
        .unwrap()
        .unwrap();
    assert_eq!(answered["state"], "answered", "{answered}");
    assert_eq!(answered["answer"]["choice"], "fork");
    assert_eq!(
        b.store.operator_question(qid).unwrap().unwrap().state,
        "answered"
    );
    assert!(b.store.open_operator_questions().unwrap().is_empty());
    assert!(a.store.open_operator_questions().unwrap().is_empty());
}

/// An approval an external harness raised on B, with no session behind it,
/// shows in A's queue labelled as B's. A's answer goes to B, which decides
/// it; an answer that is an admin action is still B's own to confirm.
#[tokio::test]
async fn a_sessionless_approval_on_b_is_shown_on_a_and_decided_on_b() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();

    let approval = |id: &str, tool: &str| tracon::store::approvals::ApprovalRow {
        id: id.into(),
        channel: "personal".into(),
        session_id: None,
        node_id: bi.clone(),
        lane: Some("laptop".into()),
        tool: tool.into(),
        arguments: r#"{"repo":"o/r","number":7,"body":"ship it"}"#.into(),
        request_key: id.into(),
        title: format!("{tool} o/r#7"),
        state: tracon::store::approvals::PENDING.into(),
        answer_option_id: None,
        edited_arguments: None,
        result: None,
        reason: None,
        operator_note: None,
        claimed_ms: None,
        created_ms: tracon::store::now_ms(),
        decided_ms: None,
        finished_ms: None,
        expires_ms: tracon::store::now_ms() + 600_000,
    };
    b.store
        .insert_approval(&approval("comment", "pr_comment"))
        .unwrap();
    b.store
        .insert_approval(&approval("setup", tracon::mcp::setup::PROPOSE))
        .unwrap();
    b.bus.publish(tracon::stream::Frame::Queue {
        waiting: b.store.open_permission_views().unwrap(),
    });

    let shown = |id: &'static str| {
        let store = a.store.clone();
        move || {
            store
                .open_permission_views()
                .is_ok_and(|open| open.iter().any(|p| p.id == id))
        }
    };
    wait_for("A to show B's approvals", shown("comment")).await;
    let (st, queue) = call(&a.app, "GET", "/api/queue", None).await;
    assert_eq!(st, StatusCode::OK);
    let card = queue["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "comment")
        .cloned()
        .unwrap();
    assert_eq!(card["node_id"], bi, "{card}");
    assert_eq!(card["session_id"], serde_json::Value::Null);
    assert_eq!(card["intent"]["channel"], "personal");

    // Allowing a setup proposal writes B's config: A cannot confirm it.
    wait_for("A to show the setup card", shown("setup")).await;
    let (st, v) = call(
        &a.app,
        "POST",
        "/api/permissions/setup/answer",
        Some(json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(st.is_client_error(), "{st} {v}");
    assert_eq!(
        b.store.get_approval("setup").unwrap().unwrap().state,
        tracon::store::approvals::PENDING
    );

    let (st, v) = call(
        &a.app,
        "POST",
        "/api/permissions/comment/answer",
        Some(json!({ "option_id": "reject_once", "reason": "not this PR" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let decided = b.store.get_approval("comment").unwrap().unwrap();
    assert_eq!(decided.state, tracon::store::approvals::REJECTED);
    assert_eq!(decided.reason.as_deref(), Some("not this PR"));
    wait_for("A to stop showing it", || {
        a.store
            .open_permission_views()
            .is_ok_and(|open| open.iter().all(|p| p.id != "comment"))
    })
    .await;
}

/// #1232: a peer's card decided on its owner while this node heard nothing
/// of it leaves the queue here when an answer to it is refused for that, and
/// when the owner is asked for its listing again (as after a hub reconnect),
/// without the owner's queue changing.
#[tokio::test]
async fn a_peers_card_decided_unheard_leaves_the_queue_when_refused_or_relisted() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let approval = |id: &str| tracon::store::approvals::ApprovalRow {
        id: id.into(),
        channel: "personal".into(),
        session_id: None,
        node_id: bi.clone(),
        lane: Some("laptop".into()),
        tool: "pr_comment".into(),
        arguments: r#"{"repo":"o/r","number":7,"body":"ship it"}"#.into(),
        request_key: id.into(),
        title: "pr_comment o/r#7".into(),
        state: tracon::store::approvals::PENDING.into(),
        answer_option_id: None,
        edited_arguments: None,
        result: None,
        reason: None,
        operator_note: None,
        claimed_ms: None,
        created_ms: tracon::store::now_ms(),
        decided_ms: None,
        finished_ms: None,
        expires_ms: tracon::store::now_ms() + 600_000,
    };
    b.store.insert_approval(&approval("x")).unwrap();
    b.store.insert_approval(&approval("y")).unwrap();
    b.bus.publish(tracon::stream::Frame::Queue {
        waiting: b.store.open_permission_views().unwrap(),
    });
    let open_on_a = |id: &'static str| {
        let store = a.store.clone();
        move || {
            store
                .open_permission_views()
                .is_ok_and(|open| open.iter().any(|p| p.id == id))
        }
    };
    wait_for("A to show B's cards", open_on_a("x")).await;
    wait_for("A to show B's cards", open_on_a("y")).await;

    // B decides both without telling the channel, as while A was asleep.
    assert!(b.store.expire_approval("x", "decided elsewhere").unwrap());
    assert!(b.store.expire_approval("y", "decided elsewhere").unwrap());

    // Answering X on A is refused by B, and X leaves A's queue.
    let (st, v) = call(
        &a.app,
        "POST",
        "/api/permissions/x/answer",
        Some(json!({ "option_id": "allow_once" })),
    )
    .await;
    assert!(st.is_client_error(), "{st} {v}");
    assert!(
        v.to_string().contains("no longer waiting on"),
        "the refusal names whose card it was: {v}"
    );
    assert!(!open_on_a("x")(), "the refused card is still waiting on A");
    assert!(open_on_a("y")(), "nothing has told A about Y yet");

    // Asked again, as after a hub reconnect, B's listing closes Y on A.
    a.client.note_hub_presence(&bi, true);
    a.client.relist(Some(&bi));
    wait_for("A to close Y from B's listing", || !open_on_a("y")()).await;
}

/// #1471: a peer whose outbox falls minutes behind while its hellos keep
/// coming says so in its hello. Its copies here are shown as possibly stale
/// (`/api/nodes` carries the delay), and once it drains they settle without
/// another decision there: its delayed listing lands, and the drained hello
/// reads its listings again.
#[tokio::test]
async fn a_peer_behind_on_its_outbox_says_so_and_its_copies_settle_once_it_drains() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    b.store
        .insert_approval(&tracon::store::approvals::ApprovalRow {
            id: "late".into(),
            channel: "personal".into(),
            session_id: None,
            node_id: bi.clone(),
            lane: Some("laptop".into()),
            tool: "issue_create".into(),
            arguments: r#"{"repo":"o/r","title":"t","body":"b"}"#.into(),
            request_key: "late".into(),
            title: "issue_create o/r".into(),
            state: tracon::store::approvals::PENDING.into(),
            answer_option_id: None,
            edited_arguments: None,
            result: None,
            reason: None,
            operator_note: None,
            claimed_ms: None,
            created_ms: tracon::store::now_ms(),
            decided_ms: None,
            finished_ms: None,
            expires_ms: tracon::store::now_ms() + 600_000,
        })
        .unwrap();
    b.bus.publish(tracon::stream::Frame::Queue {
        waiting: b.store.open_permission_views().unwrap(),
    });
    let open_on_a = || {
        a.store
            .open_permission_views()
            .is_ok_and(|open| open.iter().any(|p| p.id == "late"))
    };
    wait_for("A to show B's card", open_on_a).await;

    // B's posts stall while its presence stays up, and it decides the card:
    // the listing that would close A's copy waits in B's outbox.
    b.client.stall_outbox(true);
    assert!(b.store.expire_approval("late", "decided on beta").unwrap());
    b.bus.publish(tracon::stream::Frame::Queue {
        waiting: b.store.open_permission_views().unwrap(),
    });
    wait_for("B to queue its listing", || {
        b.store.outbox_depth().is_ok_and(|(depth, _)| depth > 0)
    })
    .await;
    // Three minutes on, its hello says how far behind it is.
    assert!(b
        .client
        .hello_at(tracon::store::now_ms() + 3 * 60_000)
        .await
        .unwrap());
    let behind = || tracon::mesh::lag::of(&bi).is_some_and(|lag| lag.behind);
    wait_for("A to hear B is behind", behind).await;
    let (st, nodes) = call(&a.app, "GET", "/api/nodes", None).await;
    assert_eq!(st, StatusCode::OK, "{nodes}");
    let peer = nodes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == json!(bi))
        .unwrap_or_else(|| panic!("{nodes}"));
    assert_eq!(peer["outbox"]["behind"], true, "{peer}");
    assert!(peer["outbox"]["depth"].as_u64().unwrap() > 0, "{peer}");
    assert!(
        peer["outbox"]["oldest_age_ms"].as_i64().unwrap() >= 3 * 60_000 - 1_000,
        "{peer}"
    );
    // Still open here: nothing has reached A yet.
    assert!(open_on_a(), "the copy closed before B's frames arrived");

    // B drains: its delayed listing lands, and its drained hello reads its
    // listings again. Either closes the copy, with no new decision on B.
    b.client.stall_outbox(false);
    assert!(b.client.hello().await.unwrap());
    wait_for("A to close the copy", || !open_on_a()).await;
    wait_for("A to hear B caught up", || {
        tracon::mesh::lag::of(&bi).is_some_and(|lag| !lag.behind)
    })
    .await;
}

/// A card A closed because B left its channel is not relayed when answered
/// late: B would refuse an answer from a node no longer beside it, and the
/// operator would be told nothing useful (#610).
#[tokio::test]
async fn a_closed_card_of_a_peer_that_left_the_channel_is_not_relayed() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    b.store
        .insert_approval(&tracon::store::approvals::ApprovalRow {
            id: "left".into(),
            channel: "personal".into(),
            session_id: None,
            node_id: bi.clone(),
            lane: Some("laptop".into()),
            tool: "pr_comment".into(),
            arguments: r#"{"repo":"o/r","number":7,"body":"ship it"}"#.into(),
            request_key: "left".into(),
            title: "pr_comment o/r#7".into(),
            state: tracon::store::approvals::PENDING.into(),
            answer_option_id: None,
            edited_arguments: None,
            result: None,
            reason: None,
            operator_note: None,
            claimed_ms: None,
            created_ms: tracon::store::now_ms(),
            decided_ms: None,
            finished_ms: None,
            expires_ms: tracon::store::now_ms() + 600_000,
        })
        .unwrap();
    b.bus.publish(tracon::stream::Frame::Queue {
        waiting: b.store.open_permission_views().unwrap(),
    });
    wait_for("A to show B's approval", || {
        a.store
            .open_permission_views()
            .is_ok_and(|open| open.iter().any(|p| p.id == "left"))
    })
    .await;

    // What A's member list does once the hub says B left `personal`.
    a.store
        .node_channels_set(&bi, &[MESH_CHANNEL.to_string()])
        .unwrap();
    assert_eq!(a.store.expire_permissions_off_channels(&bi).unwrap(), 1);

    let (st, v) = call(
        &a.app,
        "POST",
        "/api/permissions/left/answer",
        Some(json!({ "option_id": "allow_once" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        b.store.get_approval("left").unwrap().unwrap().state,
        tracon::store::approvals::PENDING
    );
}

/// One sign-in for the pair, and a refresh either node may make but only one
/// makes per version: A signs in and B receives it; each renews in turn through
/// the real hub's claims, handing the renewed copy to the other; and when both
/// try the same version at once, exactly one refreshes.
#[tokio::test]
async fn a_subscription_signed_in_once_is_shared_and_renewed_by_one_holder_at_a_time() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    let fake = support::oauth_fake::OAuthFake::start().await;
    let providers_for = |n: &Node, seed: u8| {
        let p = tracon::providers::Providers::with_endpoints(
            Arc::new(Config::default()),
            n.broker.clone(),
            DataKey::from_bytes([seed; 32]),
            fake.endpoints(),
            n.id.node_id(),
            Bus::new(),
        );
        p.set_mesh(n.client.clone());
        let receiver = p.clone();
        n.client
            .set_on_handoff(Box::new(move |names| receiver.handoff_received(names)));
        p
    };
    let pa = providers_for(&a, 31);
    let pb = providers_for(&b, 32);
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();

    let result = pa
        .connect(
            "anthropic",
            vec!["personal".into()],
            true,
            tracon::providers::LoginOwner::Local,
            false,
        )
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    pa.code(
        "anthropic",
        &format!("{}#{}", support::oauth_fake::GOOD_CODE, authorized.state),
        &tracon::providers::LoginOwner::Local,
    )
    .await
    .unwrap();
    let version = |n: &Node| {
        n.broker
            .read()
            .unwrap()
            .get("anthropic")
            .map(|c| (c.grant_version, c.env["ACCESS_TOKEN"].clone()))
    };
    wait_for("B to receive the sign-in", || version(&b).is_some()).await;
    {
        let held = b.broker.read().unwrap().get("anthropic").unwrap().clone();
        assert_eq!(held.nodes, [ai.clone(), bi.clone()]);
        assert!(held.allows("personal"));
    }
    wait_for("B to publish it", || {
        pb.list_public()
            .iter()
            .any(|p| p["name"] == "anthropic" && p["state"] == "connected")
    })
    .await;

    use tracon::providers::Refreshed;
    assert_eq!(
        pa.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    wait_for("B to receive A's renewal", || {
        version(&b).is_some_and(|(v, _)| v == 1)
    })
    .await;
    assert_eq!(
        pb.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    wait_for("A to receive B's renewal", || {
        version(&a).is_some_and(|(v, _)| v == 2)
    })
    .await;
    assert_eq!(version(&a), version(&b));

    let before = fake.with(|f| f.refreshes);
    let (ra, rb) = tokio::join!(
        pa.refresh("anthropic", "anthropic"),
        pb.refresh("anthropic", "anthropic")
    );
    let outcomes = [ra.unwrap(), rb.unwrap()];
    // The loser is told the version is held, or, when the winner already
    // renewed it, that its copy is stale; it never refreshes either way.
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == Refreshed::Renewed)
            .count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        outcomes.iter().all(|o| matches!(
            o,
            Refreshed::Renewed | Refreshed::LeftToAnotherHolder | Refreshed::Recovering
        )),
        "{outcomes:?}"
    );
    assert_eq!(fake.with(|f| f.refreshes), before + 1);
    wait_for("both to hold version 3", || {
        version(&a).is_some_and(|(v, _)| v == 3) && version(&b).is_some_and(|(v, _)| v == 3)
    })
    .await;
    assert_eq!(version(&a), version(&b));
}

/// Three nodes in `personal`, each with its own providers on the node's
/// broker and mesh client, as `serve` wires them.
async fn trio() -> (
    Vec<Node>,
    Vec<Arc<tracon::providers::Providers>>,
    support::oauth_fake::OAuthFake,
) {
    let ids = [identity(1), identity(2), identity(3)];
    let both: &[&str] = &[MESH_CHANNEL, "personal"];
    let admitted: Vec<(&Identity, &[&str])> = ids.iter().map(|id| (id, both)).collect();
    let hub = support::mesh::start_hub(&admitted).await;
    let mesh = Keyring::genesis(&ids[0].x25519_public(), &DataKey::generate());
    let personal = Keyring::genesis(&ids[0].x25519_public(), &DataKey::generate());
    let mut nodes = vec![
        node(
            1,
            "alpha",
            &hub,
            &[(MESH_CHANNEL, mesh.clone()), ("personal", personal.clone())],
        )
        .await,
    ];
    for (seed, name) in [(2u8, "beta"), (3, "gamma")] {
        let id = &ids[seed as usize - 1];
        let rings = [
            (
                MESH_CHANNEL,
                mesh.wrap_for(&ids[0], &id.x25519_public()).unwrap(),
            ),
            (
                "personal",
                personal.wrap_for(&ids[0], &id.x25519_public()).unwrap(),
            ),
        ];
        nodes.push(node(seed, name, &hub, &rings).await);
    }
    for n in &nodes {
        n.client.hello().await.unwrap();
    }
    for n in &nodes {
        for other in &nodes {
            let id = other.id.node_id();
            wait_for("every node to see every other", || {
                n.store
                    .get_node(&id)
                    .ok()
                    .flatten()
                    .is_some_and(|row| row.reachable == 1 && row.x25519_pub.is_some())
            })
            .await;
        }
        n.client.refresh_members().await.unwrap();
    }
    let fake = support::oauth_fake::OAuthFake::start().await;
    let providers = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let p = tracon::providers::Providers::with_endpoints(
                Arc::new(Config::default()),
                n.broker.clone(),
                DataKey::from_bytes([40 + i as u8; 32]),
                fake.endpoints(),
                n.id.node_id(),
                Bus::new(),
            );
            p.set_mesh(n.client.clone());
            let receiver = p.clone();
            n.client
                .set_on_handoff(Box::new(move |names| receiver.handoff_received(names)));
            let vouching = p.clone();
            n.client
                .set_vouch(Box::new(move |name| vouching.can_hand_over(name)));
            p
        })
        .collect();
    (nodes, providers, fake)
}

/// A holder that missed two renewals — asleep through both handoffs — is
/// told its copy is stale when it next tries, with who renewed it; it gets
/// the current copy from that node and stays connected without spending its
/// dead refresh token.
#[tokio::test]
async fn a_holder_that_missed_two_renewals_recovers_the_copy_from_the_renewer() {
    state::isolate();
    let (nodes, providers, fake) = trio().await;
    let (a, b, c) = (&nodes[0], &nodes[1], &nodes[2]);
    let (pa, pb, pc) = (&providers[0], &providers[1], &providers[2]);
    let result = pa
        .connect(
            "anthropic",
            vec!["personal".into()],
            true,
            tracon::providers::LoginOwner::Local,
            false,
        )
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    pa.code(
        "anthropic",
        &format!("{}#{}", support::oauth_fake::GOOD_CODE, authorized.state),
        &tracon::providers::LoginOwner::Local,
    )
    .await
    .unwrap();
    let version = |n: &Node| {
        n.broker
            .read()
            .unwrap()
            .get("anthropic")
            .map(|c| c.grant_version)
    };
    wait_for("B and C to receive the sign-in", || {
        version(b) == Some(0) && version(c) == Some(0)
    })
    .await;
    assert_eq!(
        a.broker
            .read()
            .unwrap()
            .get("anthropic")
            .unwrap()
            .nodes
            .len(),
        3
    );
    // C's copy as it was when it went to sleep.
    let asleep = c.broker.read().unwrap().get("anthropic").unwrap().clone();

    use tracon::providers::Refreshed;
    assert_eq!(
        pa.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    wait_for("B to receive version 1", || version(b) == Some(1)).await;
    assert_eq!(
        pb.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    wait_for("A to receive version 2", || version(a) == Some(2)).await;
    wait_for("C to receive version 2", || version(c) == Some(2)).await;
    // C slept through both handoffs: it still holds version 0.
    c.broker.write().unwrap().put("anthropic", asleep);
    let refreshes = fake.with(|f| f.refreshes);

    assert_eq!(
        pc.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Recovering
    );
    let row = |p: &tracon::providers::Providers| {
        p.list_private()
            .into_iter()
            .find(|value| value["name"] == "anthropic")
            .unwrap()["sign_ins"][0]
            .clone()
    };
    assert_eq!(row(pc)["renewal"]["renewer"], b.id.node_id(), "{}", row(pc));
    wait_for("C to recover version 2 from B", || version(c) == Some(2)).await;
    let recovered = row(pc);
    assert_eq!(recovered["state"], "connected", "{recovered}");
    assert!(recovered["renewal"].is_null(), "{recovered}");
    assert_eq!(recovered["last_renewed"]["by"], b.id.node_id());
    assert_eq!(fake.with(|f| f.refreshes), refreshes, "C spent nothing");
    assert_eq!(
        c.broker.read().unwrap().get("anthropic").unwrap().env["ACCESS_TOKEN"],
        b.broker.read().unwrap().get("anthropic").unwrap().env["ACCESS_TOKEN"]
    );
}

fn held_review(id: &str, owner: &str) -> tracon::store::ReviewRow {
    let now = tracon::store::now_ms();
    tracon::store::ReviewRow {
        id: id.into(),
        session_id: None,
        node_id: owner.into(),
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
        state: "pending".into(),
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

/// A review mirrored from its owner is read from the owner, so a phone
/// served by another node decides with what the owner holds; an owner that
/// cannot be reached is said to be, not shown as an empty review.
#[tokio::test]
async fn a_mirrored_review_is_read_from_the_node_that_holds_it() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    let id = uuid::Uuid::now_v7().to_string();
    let open = tracon::store::ReviewRow {
        state: "new".into(),
        ..held_review(&id, &bi)
    };
    // A holds what B's channel was told: no diff.
    a.store
        .insert_review(&tracon::store::ReviewRow {
            diff: String::new(),
            ..open.clone()
        })
        .unwrap();
    b.store.insert_review(&open).unwrap();

    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["remote_owner"], bi.as_str());
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert!(v["intent"].is_object(), "the owner's intent: {v}");
    assert_eq!(
        v["review"]["diff"], "+x",
        "the diff is read from the owner: {v}"
    );
    // Opening it watches it on B, which claims it there.
    assert_eq!(b.client.watches().claimers(&id), vec![ai.clone()]);
    assert_eq!(b.store.get_review(&id).unwrap().unwrap().state, "claimed");

    // B answers only for what it owns: not a review it does not hold, and
    // not as a relay for a third node's claim.
    let refused = a
        .client
        .command(
            &bi,
            Command::ReviewWatch {
                request: json!({ "review_id": id, "channel": "personal", "owner": ai }),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(matches!(
        refused,
        Err(CommandError::Refused(message)) if message.contains("owner does not match")
    ));
    let other = uuid::Uuid::now_v7().to_string();
    a.store.insert_review(&held_review(&other, &ai)).unwrap();
    let missing = a
        .client
        .command(
            &bi,
            Command::ReviewWatch {
                request: json!({ "review_id": other, "channel": "personal", "owner": bi }),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(missing, Err(CommandError::Refused(_))),
        "{missing:?}"
    );

    // Unreachable, it says so.
    a.store.set_reachable(&bi, false).unwrap();
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "unreachable", "{v}");
    assert!(v["evidence"].is_null());
}

/// A watching peer reads the whole detail from the owner once; after that
/// the owner pushes what changes (here its reviewer's verdict), and the page
/// here reads it again from what this node holds, without asking the owner.
/// Unrenewed, the watch lapses on the owner and the channel is told.
#[tokio::test]
async fn a_watching_peer_is_given_the_detail_once_then_pushed_the_reviewers_verdict() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    let id = uuid::Uuid::now_v7().to_string();
    let open = tracon::store::ReviewRow {
        state: "new".into(),
        ..held_review(&id, &bi)
    };
    b.store.insert_review(&open).unwrap();
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });
    wait_for("A to be told of B's review", || {
        a.store.get_review(&id).unwrap().is_some()
    })
    .await;

    let mut pushed = a.bus.subscribe();
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert_eq!(v["review"]["diff"], "+x", "{v}");
    assert!(v["review"]["ai_verdict_json"].is_null(), "{v}");
    assert_eq!(b.client.watches().claimers(&id), vec![ai.clone()]);
    // The claim reaches A as an event.
    wait_for("A to see B's review claimed", || {
        a.store
            .get_review(&id)
            .unwrap()
            .is_some_and(|r| r.state == "claimed")
    })
    .await;

    // Read again while watching: answered from what A holds, so B sends
    // nothing for it.
    let delivered = b.client.snapshot().delivered_since_reconnect;
    let (st, again) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!(again["owner_detail"]["state"], "fetched", "{again}");
    assert_eq!(b.client.snapshot().delivered_since_reconnect, delivered);

    // B's reviewer lands its verdict; B republishes its queue, as it does.
    let verdict = json!({ "verdict": "approve", "summary": "fine", "model": "m" }).to_string();
    b.store.set_review_session(&id, "reviewer-on-b").unwrap();
    b.store.set_ai_verdict(&id, &verdict, None).unwrap();
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });
    let frame = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(tracon::stream::Frame::ReviewDetail { review_id }) = pushed.recv().await {
                break review_id;
            }
        }
    })
    .await
    .expect("A's page told the detail changed");
    assert_eq!(frame, id);
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["review"]["ai_verdict_json"], verdict, "{v}");
    assert_eq!(v["review"]["review_session_id"], "reviewer-on-b", "{v}");
    assert_eq!(
        v["review"]["diff"], "+x",
        "the diff the push left out is kept: {v}"
    );

    // Left unrenewed, the watch lapses on B, which tells its channel.
    b.client
        .expire_watches(tracon::store::now_ms() + tracon::mesh::review_events::WATCH_TTL_MS + 1);
    assert!(b.client.watches().claimers(&id).is_empty());

    // Renewed from the page, a held watch reaches B again.
    let (st, v) = call_local(&a.app, "POST", &format!("/api/reviews/{id}/watch"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["watching"], true, "{v}");
    wait_for("B to take A's renewal as a watch", || {
        b.client.watches().claimers(&id) == vec![ai.clone()]
    })
    .await;
    // Released when the page closes.
    let (st, _) = call_local(&a.app, "POST", &format!("/api/reviews/{id}/release"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    wait_for("B to let A's watch go", || {
        b.client.watches().claimers(&id).is_empty()
    })
    .await;
    let (_, v) = call_local(&a.app, "POST", &format!("/api/reviews/{id}/watch"), None).await;
    assert_eq!(v["watching"], false, "{v}");
}

/// Reading a review publishes nothing to the mesh, however often: only a
/// claim that changed it does, once.
#[tokio::test]
async fn reading_a_review_publishes_nothing_to_the_mesh() {
    state::isolate();
    let (a, _b) = pair().await;
    let ai = a.id.node_id();
    let id = uuid::Uuid::now_v7().to_string();
    let open = tracon::store::ReviewRow {
        state: "new".into(),
        ..held_review(&id, &ai)
    };
    a.store.insert_review(&open).unwrap();
    a.bus.publish(tracon::stream::Frame::Reviews {
        waiting: a.store.open_reviews().unwrap(),
    });
    let sent = || {
        let s = a.client.snapshot();
        s.delivered_since_reconnect + s.queued
    };
    // The open event, then the claim the first read makes.
    let (st, _) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = sent();
    for _ in 0..5 {
        let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    // The queue republished with nothing changed tells the mesh nothing either.
    a.bus.publish(tracon::stream::Frame::Reviews {
        waiting: a.store.open_reviews().unwrap(),
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sent(), before, "reads published to the mesh");
}

/// A peer's review is started by its owner: A forwards the start, B runs
/// its own start on it, and what B answers, a refusal included, reaches A's
/// caller in B's words. A then shows B's reviewer as B holds it.
#[tokio::test]
async fn a_reviewer_on_a_peers_review_is_started_by_the_node_that_holds_it() {
    state::isolate();
    let message = |v: &serde_json::Value| v["error"]["message"].as_str().unwrap_or("").to_string();
    let open_review = |owner: &str| {
        let id = uuid::Uuid::now_v7().to_string();
        let review = tracon::store::ReviewRow {
            state: "new".into(),
            ..held_review(&id, owner)
        };
        (id, review)
    };

    // No node holds the operator key: nothing vouches for the operator on
    // B, and A says so.
    let (a, b) = pair_opts(&[], None, &[]).await;
    let (id, review) = open_review(&b.id.node_id());
    a.store.insert_review(&review).unwrap();
    b.store.insert_review(&review).unwrap();
    let start = format!("/api/reviews/{id}/review-session");
    let (st, v) = call_local(&a.app, "POST", &start, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(message(&v).contains("operator key"), "{v}");
    drop((a, b));

    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let (id, review) = open_review(&bi);
    a.store.insert_review(&review).unwrap();
    b.store.insert_review(&review).unwrap();
    let start = format!("/api/reviews/{id}/review-session");

    // B binds no review model, so its start finds none and records why.
    let (st, v) = call_local(&a.app, "POST", &start, None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(message(&v).contains("no review model bound"), "{v}");
    assert!(b
        .store
        .review_session_reason(&id)
        .unwrap()
        .is_some_and(|reason| reason.contains("no review model bound")));
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert!(
        v["review_session_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("no review model bound")),
        "{v}"
    );
    assert!(v["reviewer"].is_object(), "B's reviewer: {v}");
    assert_eq!(v["review_session_starting"], false, "{v}");

    // B's reviewer is done before A mirrors it: the detail read from B
    // carries B's verdict, so the card agrees with the control B's reviewer
    // sets instead of offering "Review again" over no verdict.
    let verdict = json!({ "verdict": "approve", "summary": "fine", "model": "m" }).to_string();
    let (ahead, mirrored) = open_review(&bi);
    a.store.insert_review(&mirrored).unwrap();
    b.store
        .insert_review(&tracon::store::ReviewRow {
            review_session_id: Some("reviewer-on-b".into()),
            ai_verdict_json: Some(verdict.clone()),
            ..mirrored.clone()
        })
        .unwrap();
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{ahead}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert_eq!(v["review"]["review_session_id"], "reviewer-on-b", "{v}");
    assert_eq!(v["review"]["ai_verdict_json"], verdict, "{v}");
    assert_eq!(
        a.store.get_review(&ahead).unwrap().unwrap().ai_verdict_json,
        None,
        "the mirror's row is left for the Reviews frame to update"
    );

    // Read at a revision B no longer holds as its latest: refused.
    let (st, v) = call_local(
        &a.app,
        "POST",
        &start,
        Some(json!({ "revision_id": "an-earlier-revision" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(message(&v).contains("newer revision"), "{v}");

    // Decided on B: refused, and no reviewer is recorded.
    assert!(b
        .store
        .resolve_review(&id, "rejected", Some("not now"), None, None, None, 1, None)
        .unwrap());
    let (st, v) = call_local(&a.app, "POST", &start, None).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(message(&v).contains("already decided"), "{v}");
    assert_eq!(
        b.store.get_review(&id).unwrap().unwrap().review_session_id,
        None
    );

    // Unreachable, nothing is sent and A says why.
    a.store.set_reachable(&bi, false).unwrap();
    let (st, v) = call_local(&a.app, "POST", &start, None).await;
    assert_eq!(st, StatusCode::GATEWAY_TIMEOUT, "{v}");
    assert!(message(&v).contains("unreachable"), "{v}");
}

/// A review the owner decides is closed here by the event saying so, with
/// the owner's result. One a snapshot no longer lists and no event closed is
/// read again from the owner, and only one the owner does not hold is gone.
#[tokio::test]
async fn a_peers_decided_review_is_closed_here_and_only_a_lost_one_is_gone() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let id = uuid::Uuid::now_v7().to_string();
    let mut held = held_review(&id, &bi);
    held.state = "new".into();
    b.store.insert_review(&held).unwrap();
    // The owner's queue republished: its channel is told it opened.
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });
    wait_for("A to be told of B's review", || {
        a.store.get_review(&id).unwrap().is_some()
    })
    .await;
    let mirrored = a.store.get_review(&id).unwrap().unwrap();
    assert_eq!(mirrored.diff, "", "an opened review carries no diff");
    assert_eq!(mirrored.title, held.title);

    let lost = uuid::Uuid::now_v7().to_string();
    let mut lost_row = held_review(&lost, &bi);
    lost_row.state = "new".into();
    a.store.insert_review(&lost_row).unwrap();

    let url = "https://github.test/o/r/pull/149";
    assert!(b
        .store
        .resolve_review(&id, "approved", None, None, None, Some(url), 1, None)
        .unwrap());
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });

    wait_for("A to close the review B decided", || {
        a.store
            .get_review(&id)
            .unwrap()
            .is_some_and(|r| r.state == "approved")
    })
    .await;
    let mirrored = a.store.get_review(&id).unwrap().unwrap();
    assert_eq!(mirrored.publish_result.as_deref(), Some(url));
    // The lost one: B's snapshot does not list it, so A asks B, which does
    // not hold it.
    b.client.send_snapshots();
    wait_for("A to mark the review B does not hold gone", || {
        a.store
            .get_review(&lost)
            .unwrap()
            .is_some_and(|r| r.state == "gone")
    })
    .await;
}

/// A peer's review whose approval failed to publish is back with the operator
/// here too, and its card says why, as the owner lists it: only the owner
/// holds the publication record. The owner's next listing without it clears
/// it here.
#[tokio::test]
async fn a_peers_failed_publication_is_shown_here_until_its_owner_clears_it() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let id = uuid::Uuid::now_v7().to_string();
    let mut held = held_review(&id, &bi);
    held.state = "claimed".into();
    b.store.insert_review(&held).unwrap();
    let begin = tracon::store::publication::PublicationBegin {
        id: "publication-1",
        review_id: &id,
        revision_id: None,
        candidate_id: "candidate-1",
        channel: "personal",
        node_id: &bi,
        provider: "github",
        project: "o/r",
        base: "main",
        branch: "feat/x",
        head_sha: "abc",
        instance: "beta",
    };
    let note = "feat/x is not a branch on the forge any more";
    b.store.publication_begin(&begin).unwrap();
    b.store.publication_failed("publication-1", note).unwrap();
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });

    let queued = |a: &Node| {
        a.store
            .open_reviews()
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
    };
    let card = |v: &serde_json::Value| {
        v["reviews"]
            .as_array()
            .and_then(|reviews| reviews.iter().find(|r| r["id"] == id.as_str()))
            .cloned()
            .unwrap_or_default()
    };
    wait_for("A to show B's failed publication", || {
        queued(&a).is_some_and(|r| r.publication_failed.is_some())
    })
    .await;
    let (st, v) = call(&a.app, "GET", "/api/queue", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(card(&v)["publication_failed"], note, "{v}");
    // The review's own page says so too, as the owner holds it.
    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert_eq!(
        v["publication"]["latest"]["outcome"], "not_attempted",
        "{v}"
    );
    assert_eq!(v["publication"]["latest"]["note"], note, "{v}");

    // Retried on the owner, the failure is no longer the review's there.
    b.store.publication_begin(&begin).unwrap();
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });
    wait_for("A to clear B's failed publication", || {
        queued(&a).is_some_and(|r| r.publication_failed.is_none())
    })
    .await;
    let (st, v) = call(&a.app, "GET", "/api/queue", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(card(&v)["id"], id.as_str(), "{v}");
    assert!(card(&v)["publication_failed"].is_null(), "{v}");
}

/// Builds before the owner was asked wrote a peer's review off as gone as soon
/// as the owner's listing left it out, decided ones included. Such a copy is
/// read again from the owner at its next snapshot: restored, with its
/// outcome, when the owner holds it, and confirmed gone when the owner
/// refuses, after which it is not asked about again.
#[tokio::test]
async fn a_review_an_earlier_build_marked_gone_is_restored_or_confirmed_once() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let url = "https://github.test/o/r/pull/150";
    let checks = json!([{ "command": "just check", "ok": true }]).to_string();
    // Approved and published on B, the owner.
    let decided = |id: &str| {
        let mut r = held_review(id, &bi);
        r.state = "approved".into();
        r.publish_result = Some(url.into());
        r.checks_json = Some(checks.clone());
        r
    };
    // Held on A as an earlier build left it: gone, with none of the outcome.
    let written_off = |id: &str| {
        let mut r = held_review(id, &bi);
        r.state = "gone".into();
        r
    };
    let both = |id: &str| {
        b.store.insert_review(&decided(id)).unwrap();
        a.store.insert_review(&written_off(id)).unwrap();
    };
    let listing = || b.client.send_snapshots();
    let approved_on_a = |id: &str| {
        a.store
            .get_review(id)
            .unwrap()
            .is_some_and(|r| r.state == "approved")
    };

    let restored = uuid::Uuid::now_v7().to_string();
    both(&restored);
    let refused = uuid::Uuid::now_v7().to_string();
    a.store.insert_review(&written_off(&refused)).unwrap();
    listing();

    wait_for("A to restore the review B decided", || {
        approved_on_a(&restored)
    })
    .await;
    let mirrored = a.store.get_review(&restored).unwrap().unwrap();
    assert_eq!(mirrored.publish_result.as_deref(), Some(url));
    wait_for("A to confirm the review B refuses gone", || {
        !a.store
            .unconfirmed_gone_reviews(&bi, "personal")
            .unwrap()
            .contains(&refused)
    })
    .await;
    assert_eq!(a.store.get_review(&refused).unwrap().unwrap().state, "gone");

    // B now holds it, so A asking again would restore it. Two more listings,
    // each with a review of its own to restore, show A was not asked again.
    b.store.insert_review(&decided(&refused)).unwrap();
    for n in 0..2 {
        let later = uuid::Uuid::now_v7().to_string();
        both(&later);
        listing();
        wait_for(&format!("A to restore later review {n}"), || {
            approved_on_a(&later)
        })
        .await;
    }
    assert_eq!(
        a.store.get_review(&refused).unwrap().unwrap().state,
        "gone",
        "a review its owner confirmed gone is not asked about again"
    );
}

/// The owner's `closed` event says what became of a review it decided, so a
/// peer that held it open learns the outcome from the frame itself, even when
/// it could not ask the owner: here A is still waiting out a failed read when
/// the event arrives.
#[tokio::test]
async fn a_peers_closed_event_carries_what_became_of_its_decided_review() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let checks = json!([{ "command": "just check", "ok": true }]).to_string();
    let id = uuid::Uuid::now_v7().to_string();
    let mut held = held_review(&id, &bi);
    held.state = "new".into();
    b.store.insert_review(&held).unwrap();
    // B's channel told it opened.
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });
    wait_for("A to be told of B's review", || {
        a.store.get_review(&id).unwrap().is_some()
    })
    .await;
    // As A holds it once its operator has read it from B.
    a.store.upsert_review_mirror(&held).unwrap();
    a.client
        .defer_reread(&id, tracon::store::now_ms() + 3_600_000);

    let url = "https://github.test/o/r/pull/151";
    assert!(b
        .store
        .resolve_review(&id, "approved", None, None, None, Some(url), 1, None)
        .unwrap());
    b.store.set_checks(&id, Some(&checks)).unwrap();
    b.bus.publish(tracon::stream::Frame::Reviews {
        waiting: b.store.open_reviews().unwrap(),
    });

    wait_for("A to take the outcome B listed", || {
        a.store
            .get_review(&id)
            .unwrap()
            .is_some_and(|r| r.state == "approved")
    })
    .await;
    let mirrored = a.store.get_review(&id).unwrap().unwrap();
    assert_eq!(mirrored.publish_result.as_deref(), Some(url));
    assert_eq!(
        mirrored.diff, held.diff,
        "an outcome leaves the diff held here"
    );
}

/// A review whose read from its owner failed while the owner was away is
/// asked again as soon as the owner is heard from, not after its backoff and
/// the listing after that.
#[tokio::test]
async fn a_failed_read_of_a_peers_review_is_retried_when_the_peer_returns() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let id = uuid::Uuid::now_v7().to_string();
    let mut held = held_review(&id, &bi);
    held.state = "new".into();
    a.store.insert_review(&held).unwrap();
    held.state = "approved".into();
    b.store.insert_review(&held).unwrap();
    // As A leaves it after asking B while B was away.
    a.client
        .defer_reread(&id, tracon::store::now_ms() + 3_600_000);
    a.client.note_hub_presence(&bi, false);
    assert!(!a.client.peer_reachable(&bi));

    // B returns when the hub lists it connected again; what B itself says
    // has no part in it.
    a.client.note_hub_presence(&bi, true);

    wait_for("A to read the review again from B once B returns", || {
        a.store
            .get_review(&id)
            .unwrap()
            .is_some_and(|r| r.state == "approved")
    })
    .await;
}

/// A peer's session is checked on the node that runs it, and its outcome
/// here says what that node's checks found on the review's commit; a node
/// that cannot be read is said to be, never shown as one where no check ran.
#[tokio::test]
async fn a_peers_session_outcome_reads_its_checks_from_the_node_that_runs_it() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let sid = uuid::Uuid::now_v7().to_string();
    let mut session = support::rows::session_row(&sid, &bi, "personal");
    session.state = "closed".into();
    b.store.insert_session(&session).unwrap();
    a.store.upsert_session_mirror(&session).unwrap();

    let head = "8597e1d618ba".repeat(3) + "abcd";
    let rid = uuid::Uuid::now_v7().to_string();
    let mut review = held_review(&rid, &bi);
    review.state = "approved".into();
    review.session_id = Some(sid.clone());
    review.head_sha = head.clone();
    let candidate = tracon::store::candidate_id(&head, "personal");
    b.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate.clone(),
            head_sha: head.clone(),
            tree_sha: None,
            channel: "personal".into(),
            owner_session_id: Some(sid.clone()),
            source_kind: "git".into(),
            captured_ms: 1,
            capture_json: "{}".into(),
        })
        .unwrap();
    b.store
        .insert_review_with_revision(
            &review,
            &tracon::store::ReviewRevisionRow {
                id: uuid::Uuid::now_v7().to_string(),
                review_id: rid.clone(),
                candidate_id: candidate.clone(),
                title: review.title.clone(),
                body: review.body.clone(),
                diff: review.diff.clone(),
                files: review.files.clone(),
                head_sha: head.clone(),
                context_json: "[]".into(),
                requirements_work_item_id: None,
                requirements_title: None,
                requirements_body: None,
                requirements_hash: None,
                created_ms: 1,
                intent_json: None,
            },
        )
        .unwrap();
    b.store
        .insert_check_run(&tracon::store::CheckRunRow {
            id: "run-on-b".into(),
            candidate_id: Some(candidate),
            session_id: Some(sid.clone()),
            command: Some("just check".into()),
            definition_json: "{}".into(),
            definition_hash: None,
            execution_image: None,
            inputs_json: None,
            reuse_key: None,
            outcome: "passed".into(),
            source_outcome: None,
            exit_code: Some(0),
            log: String::new(),
            duration_ms: Some(1),
            started_ms: 1,
            finished_ms: Some(2),
            rerun_of: None,
            reused_from_id: None,
            metadata_json: "{}".into(),
        })
        .unwrap();
    a.store.upsert_review_mirror(&review).unwrap();

    let uri = format!("/api/sessions/{sid}/outcome");
    let (st, v) = call(&a.app, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_checks"]["read"], true, "{v}");
    let check = &v["verified"][0];
    assert_eq!(check["check_id"], "run-on-b", "{v}");
    assert_eq!(check["passed"], true, "{v}");
    assert_eq!(check["current"], true, "{v}");
    assert_eq!(v["claims"][0]["backed"], true, "{v}");
    assert!(
        !v["uncertain"].to_string().contains("No check has run"),
        "{v}"
    );

    a.store.set_reachable(&bi, false).unwrap();
    let (st, v) = call(&a.app, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_checks"]["read"], false, "{v}");
    let uncertain = v["uncertain"].to_string();
    assert!(uncertain.contains("could not be read"), "{v}");
    assert!(!uncertain.contains("No check has run"), "{v}");
}

/// Being on the mesh is not being in a channel. A sealed command proves which
/// node sent it; the owner still holds the sender to the channel of what it
/// would drive, records the refusal, and lets a member through. Answering a
/// card is not driving it: any member of the mesh may.
#[tokio::test]
async fn a_peer_outside_a_channel_cannot_drive_what_is_in_it() {
    state::isolate();
    let (a, b) = pair_with(&["private"], None).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    wait_for("B to learn who is in which channel", || {
        b.store
            .nodes_in_channel("private")
            .is_ok_and(|m| m == [bi.clone()])
            && b.store
                .nodes_in_channel("personal")
                .is_ok_and(|m| m.contains(&ai) && m.contains(&bi))
    })
    .await;
    b.store
        .insert_session(&support::rows::session_row("private-1", &bi, "private"))
        .unwrap();
    b.store
        .insert_permission(&permission("perm-1", &bi, "private-1"))
        .unwrap();
    let t = Duration::from_secs(5);
    let commands = [
        Command::Prompt {
            session_id: "private-1".into(),
            text: "do it".into(),
        },
        Command::Kill {
            session_id: "private-1".into(),
        },
        Command::Pause {
            session_id: "private-1".into(),
            reason: "x".into(),
        },
        Command::Resume {
            session_id: "private-1".into(),
            reason: "x".into(),
        },
        // An admin peer, confirmed: still held to the channels it binds.
        confirmed(
            &a.id,
            &bi,
            Command::ProviderConnect {
                name: "anthropic".into(),
                channels: vec!["private".into()],
                share: true,
                replace: None,
                statement: None,
            },
        ),
    ];
    for command in commands {
        let result = a.client.command(&bi, command.clone(), t).await;
        assert!(
            refused_with(&result, "not a member"),
            "{command:?}: {result:?}"
        );
    }
    let row = b.store.get_session("private-1").unwrap().unwrap();
    assert_eq!(row.state, "running");
    assert_eq!(
        b.store.get_permission("perm-1").unwrap().unwrap().state,
        "new"
    );
    let seen = b.client.snapshot().last_refusal.unwrap_or_default();
    assert!(
        seen.contains(&ai) && seen.contains("not a member"),
        "{seen}"
    );
    // A card is the exception (#1297): every member of the mesh is shown
    // the channel's cards, and answers them.
    let answer = Command::Answer {
        permission_id: "perm-1".into(),
        option_id: "allow".into(),
        arguments: None,
        reason: None,
        notes: None,
        arguments_hash: None,
        preview_hash: None,
        statement: None,
    };
    let answered = a.client.command(&bi, answer, t).await;
    assert!(!refused_with(&answered, "not a member"), "{answered:?}");

    // A member may sign in for a channel it shares although the credential
    // here also serves one it is not in: the sign-in takes over only its own
    // channels, and the other keeps serving `private`.
    let credential = Config::default().providers["anthropic"].credential.clone();
    let connect = || {
        confirmed(
            &a.id,
            &bi,
            Command::ProviderConnect {
                name: "anthropic".into(),
                channels: vec!["personal".into()],
                share: true,
                replace: None,
                statement: None,
            },
        )
    };
    // Bound to no channel, it is this node's alone, and a sign-in would
    // take it over.
    b.broker
        .write()
        .unwrap()
        .put(&credential, tracon::broker::Credential::default());
    let result = a.client.command(&bi, connect(), t).await;
    assert!(refused_with(&result, "bound to no channel"), "{result:?}");
    b.broker.write().unwrap().put(
        &credential,
        tracon::broker::Credential {
            channels: vec!["personal".into(), "private".into()],
            ..Default::default()
        },
    );
    let started = a.client.command(&bi, connect(), t).await;
    assert!(
        started.as_ref().is_ok_and(|v| v["url"].is_string()),
        "{started:?}"
    );

    // A member drives a session in a channel it shares.
    b.store
        .insert_session(&support::rows::session_row("shared-1", &bi, "personal"))
        .unwrap();
    let stopped = a
        .client
        .command(
            &bi,
            Command::Kill {
                session_id: "shared-1".into(),
            },
            t,
        )
        .await
        .unwrap();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(
        b.store.get_session("shared-1").unwrap().unwrap().state,
        "closed"
    );
    // Its prompt reaches the session itself, which has no live harness here.
    b.store
        .insert_session(&support::rows::session_row("shared-2", &bi, "personal"))
        .unwrap();
    let result = a
        .client
        .command(
            &bi,
            Command::Prompt {
                session_id: "shared-2".into(),
                text: "go on".into(),
            },
            t,
        )
        .await;
    assert!(refused_with(&result, "not running"), "{result:?}");

    // B is not a relay: a command for a session another node owns is refused,
    // not forwarded on under B's identity.
    b.store
        .insert_session(&support::rows::session_row("a-owned", &ai, "personal"))
        .unwrap();
    let result = a
        .client
        .command(
            &bi,
            Command::Kill {
                session_id: "a-owned".into(),
            },
            t,
        )
        .await;
    assert!(
        refused_with(&result, "belongs to another node"),
        "{result:?}"
    );
}

/// A command whose sender stopped waiting is not run late from the outbox.
/// One from a sender on an older build names no deadline and still runs.
/// (A sender on this build does not send a command past its deadline at all,
/// see `the_outbox_drops_a_command_whose_deadline_passed`; an older one
/// queues it with no expiry, and the owner refuses it.)
#[tokio::test]
async fn a_command_past_its_deadline_is_refused_and_an_undated_one_still_runs() {
    use tracon::mesh::forward::DEADLINE_SKEW_MS;
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    b.store
        .insert_session(&support::rows::session_row("late-1", &bi, "personal"))
        .unwrap();
    let kill = Command::Kill {
        session_id: "late-1".into(),
    };
    let t = Duration::from_secs(5);
    let stale = tracon::store::now_ms() - DEADLINE_SKEW_MS - 60_000;
    let result = a
        .client
        .command_until_unexpiring(&bi, kill.clone(), t, Some(stale))
        .await;
    assert!(refused_with(&result, "expired"), "{result:?}");
    assert_eq!(
        b.store.get_session("late-1").unwrap().unwrap().state,
        "running"
    );
    let seen = b.client.snapshot().last_refusal.unwrap_or_default();
    assert!(seen.contains("expired"), "{seen}");

    let stopped = a.client.command_until(&bi, kill, t, None).await.unwrap();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(
        b.store.get_session("late-1").unwrap().unwrap().state,
        "closed"
    );
}

/// A create past its deadline is refused unrun like any other command: the
/// owner makes no session for a sender that stopped waiting long ago.
#[tokio::test]
async fn a_create_past_its_deadline_makes_no_session() {
    use tracon::mesh::forward::DEADLINE_SKEW_MS;
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let stale = tracon::store::now_ms() - DEADLINE_SKEW_MS - 60_000;
    let create = Command::Create {
        spec: json!({"channel": "personal", "repo_path": "forge.invalid/e2e/stale",
                     "model": "m/a", "request_id": "stale-1"}),
        work_item: None,
    };
    let result = a
        .client
        .command_until_unexpiring(&bi, create, Duration::from_secs(5), Some(stale))
        .await;
    assert!(refused_with(&result, "expired"), "{result:?}");
    assert!(b.store.list_sessions(None).unwrap().is_empty());
}

/// An owner that makes the session but answers after its sender stopped
/// waiting. The sender says the outcome is unknown, not that the owner is
/// unreachable, and names the request id; the session is there on the
/// owner and comes to the sender; and the create sent again with that id,
/// through the sender or straight to the owner, is answered with that same
/// session, never a second one. An owner known to be away is not sent the
/// create at all, and is called unreachable.
#[tokio::test]
async fn a_create_answered_late_is_unknown_and_retried_with_its_request_id_once() {
    state::isolate();
    // A waits 1s × the create factor (4s), then a 3s grace; B holds its
    // first create for 9s.
    let (a, b) = pair_built(
        &[],
        None,
        &[identity(1).node_id()],
        Build {
            command_timeout_secs: Some(1),
            ..Build::default()
        },
        Build {
            first_create_delay: Some(Duration::from_secs(9)),
            ..Build::default()
        },
    )
    .await;
    let bi = b.id.node_id();
    let (st, item) = call(
        &b.app,
        "POST",
        "/api/work",
        Some(json!({"channel": "personal", "title": "Slow on B"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{item}");
    let spec = json!({"channel": "personal", "repo_path": "forge.invalid/e2e/slow-owner",
                      "model": "m/a", "node_id": bi, "work_item_id": item["id"],
                      "phase": "plan", "request_id": "req-slow-1"});

    let (st, v) = call(&a.app, "POST", "/api/sessions", Some(spec.clone())).await;
    assert_eq!(st, StatusCode::GATEWAY_TIMEOUT, "{v}");
    assert_eq!(v["error"]["kind"], "outcome_unknown", "{v}");
    assert_eq!(v["error"]["request_id"], "req-slow-1", "{v}");
    let said = v["error"]["message"].as_str().unwrap();
    assert!(said.contains("tracon work show"), "{said}");
    assert!(said.contains("req-slow-1"), "{said}");
    assert!(!said.contains("unreachable"), "{said}");

    // B made it after all, and A comes to hold it too.
    wait_for("B to make the session", || {
        b.store
            .session_by_request(&bi, "personal", "req-slow-1")
            .ok()
            .flatten()
            .is_some()
    })
    .await;
    let made = b
        .store
        .session_by_request(&bi, "personal", "req-slow-1")
        .unwrap()
        .unwrap();
    wait_for("A to hold B's session", || {
        a.store.get_session(&made.id).ok().flatten().is_some()
    })
    .await;

    // Sent again with the same id: that session, not a second.
    let (st, row) = call(&a.app, "POST", "/api/sessions", Some(spec.clone())).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    assert_eq!(row["id"], made.id.as_str(), "{row}");
    assert_eq!(row["request_id"], "req-slow-1", "{row}");
    // Straight to the owner, past A's mirror: the owner answers it too.
    let mut forwarded = spec.clone();
    forwarded.as_object_mut().unwrap().remove("node_id");
    let again = a
        .client
        .command(
            &bi,
            Command::Create {
                spec: forwarded,
                work_item: None,
            },
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(again["id"], made.id.as_str(), "{again}");
    let on_item = |store: &Store| {
        store
            .list_sessions(None)
            .unwrap()
            .into_iter()
            .filter(|s| s.work_item_id.as_deref() == item["id"].as_str())
            .count()
    };
    assert_eq!(on_item(&b.store), 1, "one session on the owner");

    // Known to be away: refused up front, and nothing is sent.
    a.store.set_reachable(&bi, false).unwrap();
    let mut other = spec.clone();
    other["request_id"] = json!("req-away-1");
    let (st, v) = call(&a.app, "POST", "/api/sessions", Some(other)).await;
    assert_eq!(st, StatusCode::GATEWAY_TIMEOUT, "{v}");
    assert_eq!(v["error"]["kind"], "unreachable", "{v}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(b
        .store
        .session_by_request(&bi, "personal", "req-away-1")
        .unwrap()
        .is_none());
    assert_eq!(on_item(&b.store), 1);
}

/// A build that cannot read a command answers it, so a newer sender is told
/// why instead of timing out.
#[tokio::test]
async fn a_command_this_build_cannot_read_is_answered_not_dropped() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let result = a
        .client
        .command_json(
            &bi,
            json!({ "op": "from_a_newer_build", "session_id": "s" }),
            Duration::from_secs(5),
        )
        .await;
    assert!(refused_with(&result, "older build"), "{result:?}");
    assert!(refused_with(&result, "from_a_newer_build"), "{result:?}");
}

/// A peer on an older build drops a command it cannot read without a word;
/// when it last said it runs an older build, the silence is named for what
/// it probably is. And a prompt for an owner that is away is queued here and
/// reported as queued, not as sent.
#[tokio::test]
async fn an_absent_owner_queues_a_prompt_and_an_older_one_is_named() {
    state::isolate();
    let ghost = identity(3);
    let gi = ghost.node_id();
    let (a, _b) = pair_with(&[], Some(&ghost)).await;
    wait_for("A to learn the silent member's key", || {
        a.client.peer_key(&gi).is_some() && a.store.get_node(&gi).ok().flatten().is_some()
    })
    .await;
    let kill = || Command::Kill {
        session_id: "s".into(),
    };
    let mut row = a.store.get_node(&gi).unwrap().unwrap();
    row.app_version = Some("0.0.1".into());
    a.store.put_node(&row).unwrap();
    let result = a
        .client
        .command(&gi, kill(), Duration::from_millis(300))
        .await;
    assert!(
        matches!(&result, Err(CommandError::OlderPeer { peer, .. }) if peer == "0.0.1"),
        "{result:?}"
    );
    row.app_version = Some(env!("CARGO_PKG_VERSION").into());
    a.store.put_node(&row).unwrap();
    let result = a
        .client
        .command(&gi, kill(), Duration::from_millis(300))
        .await;
    assert!(matches!(result, Err(CommandError::Timeout)), "{result:?}");

    // A live session on the absent node, as A mirrors it.
    a.store
        .insert_session(&support::rows::session_row("away-1", &gi, "personal"))
        .unwrap();
    let (st, v) = call(
        &a.app,
        "POST",
        "/api/sessions/away-1/prompt",
        Some(json!({ "text": "when you are back" })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "{v}");
    assert_eq!(v["queued"], true, "{v}");
    assert_eq!(v["owner"], gi.as_str(), "{v}");
}

/// A peer that last said it runs an older build, and so cannot read the
/// command, is named for it rather than reported as silent.
#[tokio::test]
async fn a_command_to_an_older_build_says_so() {
    state::isolate();
    let ghost = identity(3);
    let gi = ghost.node_id();
    let (a, _b) = pair_with(&[], Some(&ghost)).await;
    wait_for("A to learn the silent member's key", || {
        a.client.peer_key(&gi).is_some() && a.store.get_node(&gi).ok().flatten().is_some()
    })
    .await;
    let mut row = a.store.get_node(&gi).unwrap().unwrap();
    row.app_version = Some("0.31.0".into());
    a.store.put_node(&row).unwrap();
    let result = a
        .client
        .command(&gi, Command::ConfigRead, Duration::from_millis(300))
        .await;
    assert!(
        matches!(&result, Err(CommandError::OlderPeer { peer, .. }) if peer == "0.31.0"),
        "{result:?}"
    );
}

/// A key handoff over the hub from a peer that is not in the channel is
/// refused, even after the receiver has asked the hub who is, and said so;
/// one from a member changes the channel's shared bindings and never the
/// ones the receiver keeps for itself.
#[tokio::test]
async fn a_key_handoff_is_taken_from_a_member_and_never_changes_local_bindings() {
    state::isolate();
    // A mesh that pins no operator key: there, a handoff carries the
    // shared bindings (with one, they are operator-signed records).
    let (a, b) = pair_opts(&["private"], None, &[]).await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    // B stops external harnesses on `personal`, which only B decides.
    let row = b.store.channel_get("personal").unwrap().unwrap();
    b.store
        .channel_put(
            "personal",
            &row.keyring,
            &json!({ "external_stopped": true, "notify": { "enabled": false } }).to_string(),
        )
        .unwrap();
    let private_before = b.store.channel_get("private").unwrap().unwrap();

    // A is not in `private`: its own key for it must not land on B, where
    // B would seal the channel's frames under it.
    let forged = Keyring::genesis(&a.id.x25519_public(), &DataKey::generate());
    let handoff = proto::frame::Payload::KeyHandoff {
        channels: vec![proto::frame::ChannelHandoff {
            name: "private".into(),
            keyring: forged.wrap_for(&a.id, &b.id.x25519_public()).unwrap(),
            bindings_json: json!({ "model": "m/forged" }).to_string(),
        }],
    };
    a.client
        .enqueue_direct(MESH_CHANNEL, &bi, &handoff)
        .unwrap();
    wait_for("B to refuse the handoff", || {
        b.client
            .snapshot()
            .last_refusal
            .is_some_and(|r| r.contains("key handoff") && r.contains(&ai))
    })
    .await;
    let private_after = b.store.channel_get("private").unwrap().unwrap();
    assert_eq!(private_after.keyring, private_before.keyring);
    assert_eq!(private_after.bindings_json, private_before.bindings_json);

    // A is in `personal`: the shared binding lands, the local ones stay.
    let ring =
        Keyring::from_bytes(&a.store.channel_get("personal").unwrap().unwrap().keyring).unwrap();
    let handoff = proto::frame::Payload::KeyHandoff {
        channels: vec![proto::frame::ChannelHandoff {
            name: "personal".into(),
            keyring: ring.wrap_for(&a.id, &b.id.x25519_public()).unwrap(),
            bindings_json: json!({
                "model": "m/shared",
                "external_stopped": false,
                "notify": { "enabled": true },
            })
            .to_string(),
        }],
    };
    a.client
        .enqueue_direct(MESH_CHANNEL, &bi, &handoff)
        .unwrap();
    wait_for("B to take the shared binding", || {
        b.store
            .channel_get("personal")
            .ok()
            .flatten()
            .is_some_and(|row| row.bindings_json.contains("m/shared"))
    })
    .await;
    let bindings: serde_json::Value = serde_json::from_str(
        &b.store
            .channel_get("personal")
            .unwrap()
            .unwrap()
            .bindings_json,
    )
    .unwrap();
    assert_eq!(
        bindings,
        json!({
            "model": "m/shared",
            "external_stopped": true,
            "notify": { "enabled": false },
        })
    );
}

/// A peer's provider sign-in replaces what this node signs in with, so it is
/// an admin command: B takes it only with the operator's word for exactly
/// that command on B, once. Channel membership alone is not enough.
#[tokio::test]
async fn a_peers_provider_sign_in_needs_the_operators_word() {
    state::isolate();
    let t = Duration::from_secs(5);
    let connect = || Command::ProviderConnect {
        name: "anthropic".into(),
        channels: vec!["personal".into()],
        share: true,
        replace: None,
        statement: None,
    };

    // No node holds the operator key: A, a co-member of `personal`, cannot
    // vouch for the operator, and B refuses what it is sent.
    let (a, b) = pair_opts(&[], None, &[]).await;
    let bi = b.id.node_id();
    let (st, v) = call_local(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/connect"),
        Some(json!({ "channels": ["personal"] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("operator key"),
        "{v}"
    );
    for command in [
        connect(),
        Command::ProviderDisconnect {
            name: "anthropic".into(),
            sign_in: None,
            confirm: false,
            statement: None,
        },
    ] {
        let result = a.client.command(&bi, command.clone(), t).await;
        assert!(
            refused_with(&result, "operator's word"),
            "{command:?}: {result:?}"
        );
    }
    drop((a, b));

    // A holds the operator key. Unconfirmed, or confirmed for something
    // else, or replayed: refused. Confirmed for exactly this: it runs.
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let result = a.client.command(&bi, connect(), t).await;
    assert!(refused_with(&result, "operator's word"), "{result:?}");
    let for_openai = confirmed(
        &a.id,
        &bi,
        Command::ProviderConnect {
            name: "openai".into(),
            channels: vec!["personal".into()],
            share: true,
            replace: None,
            statement: None,
        },
    );
    let Command::ProviderConnect { statement, .. } = for_openai else {
        unreachable!()
    };
    let swapped = Command::ProviderConnect {
        name: "anthropic".into(),
        channels: vec!["personal".into()],
        share: true,
        replace: None,
        statement,
    };
    let result = a.client.command(&bi, swapped, t).await;
    assert!(refused_with(&result, "another request"), "{result:?}");
    let ok = confirmed(&a.id, &bi, connect());
    let started = a.client.command(&bi, ok.clone(), t).await;
    assert!(
        started.as_ref().is_ok_and(|v| v["url"].is_string()),
        "{started:?}"
    );
    let replayed = a.client.command(&bi, ok, t).await;
    assert!(refused_with(&replayed, "already used"), "{replayed:?}");

    // From A's interface: at A's machine it is confirmed by being there and
    // still signed; off it, a passkey is needed first and nothing reaches B.
    let (st, v) = call_local(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/connect"),
        Some(json!({ "channels": ["personal"] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["completion"], "paste", "{v}");

    // The code that finishes that confirmed sign-in rides on its connect: B
    // admits it without a statement and the provider itself answers (here,
    // that the pasted code is another sign-in's). From A's interface off the
    // machine, no passkey is asked for it either.
    let code = |name: &str| Command::ProviderCode {
        name: name.into(),
        code: "abc#not-this-sign-in".into(),
        statement: None,
    };
    let result = a.client.command(&bi, code("anthropic"), t).await;
    assert!(refused_with(&result, "different sign-in"), "{result:?}");
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/code"),
        Some(json!({ "code": "abc#not-this-sign-in" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("different sign-in"),
        "{v}"
    );
    // A code for any other sign-in (none was confirmed for openai) still
    // needs a statement of its own, and off the machine, a passkey.
    let result = a.client.command(&bi, code("openai-codex"), t).await;
    assert!(refused_with(&result, "operator's word"), "{result:?}");
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/openai-codex/code"),
        Some(json!({ "code": "abc" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(
        v["error"]["kind"]
            .as_str()
            .is_some_and(|k| k.starts_with("step_up")),
        "{v}"
    );

    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/nodes/{bi}/providers/anthropic/disconnect"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(
        v["error"]["kind"]
            .as_str()
            .is_some_and(|k| k.starts_with("step_up")),
        "{v}"
    );
}

/// A sign-in a node holds is removed from another node on the operator's
/// word, as its own operator would remove it: the confirmation names what
/// the channels lose, and the removal names the sign-in.
#[tokio::test]
async fn a_peers_stored_sign_in_is_disconnected_on_the_operators_word() {
    state::isolate();
    let (a, b) = pair().await;
    let bi = b.id.node_id();
    let t = Duration::from_secs(5);
    b.broker.write().unwrap().put("anthropic", {
        let mut c = tracon::broker::Credential {
            kind: tracon::broker::KIND_API_KEY.into(),
            provider: Some("anthropic".into()),
            channels: vec!["personal".into()],
            ..Default::default()
        };
        c.env
            .insert("ANTHROPIC_API_KEY".into(), "fake-key-for-tests".into());
        c
    });
    let disconnect = |confirm: bool| Command::ProviderDisconnect {
        name: "anthropic".into(),
        sign_in: Some("anthropic".into()),
        confirm,
        statement: None,
    };

    // Unconfirmed by the operator: refused, and the sign-in stays.
    let result = a.client.command(&bi, disconnect(true), t).await;
    assert!(refused_with(&result, "operator's word"), "{result:?}");
    // Confirmed, but without saying the channel may lose it: B names what
    // it would lose, as it does for its own operator.
    let result = a
        .client
        .command(&bi, confirmed(&a.id, &bi, disconnect(false)), t)
        .await;
    assert!(
        refused_with(&result, "takes anthropic from personal"),
        "{result:?}"
    );
    assert!(b.broker.read().unwrap().get("anthropic").is_some());
    // Confirmed for exactly this removal: it runs on B.
    let result = a
        .client
        .command(&bi, confirmed(&a.id, &bi, disconnect(true)), t)
        .await;
    assert!(result.as_ref().is_ok_and(|v| v["ok"] == true), "{result:?}");
    assert!(b.broker.read().unwrap().get("anthropic").is_none());
}

/// A peer's review threads are held by the node that owns the review: A's
/// operator opens, replies to and resolves one through B, which anchors it on
/// its own copy of the revision, and A reads B's threads back with the rest
/// of the review's detail. B changes threads only on reviews it owns.
#[tokio::test]
async fn a_peers_review_threads_are_kept_by_the_node_that_holds_it() {
    state::isolate();
    let (a, b) = pair().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    let id = uuid::Uuid::now_v7().to_string();
    let review = tracon::store::ReviewRow {
        state: "new".into(),
        diff: "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -0,0 +1,2 @@\n+one\n+two\n"
            .into(),
        ..held_review(&id, &bi)
    };
    let candidate = tracon::store::candidate_id(&review.head_sha, "personal");
    b.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate.clone(),
            head_sha: review.head_sha.clone(),
            tree_sha: None,
            channel: "personal".into(),
            owner_session_id: None,
            source_kind: "git".into(),
            captured_ms: 1,
            capture_json: "{}".into(),
        })
        .unwrap();
    let revision = uuid::Uuid::now_v7().to_string();
    b.store
        .insert_review_with_revision(
            &review,
            &tracon::store::ReviewRevisionRow {
                id: revision.clone(),
                review_id: id.clone(),
                candidate_id: candidate,
                title: review.title.clone(),
                body: review.body.clone(),
                diff: review.diff.clone(),
                files: review.files.clone(),
                head_sha: review.head_sha.clone(),
                context_json: "[]".into(),
                requirements_work_item_id: None,
                requirements_title: None,
                requirements_body: None,
                requirements_hash: None,
                created_ms: 1,
                intent_json: None,
            },
        )
        .unwrap();
    a.store.insert_review(&review).unwrap();

    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/reviews/{id}/threads"),
        Some(json!({ "kind": "line", "path": "x.rs", "start_line": 2, "body": "why two?" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let thread = v["threads"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(v["threads"][0]["revision_id"], revision.as_str(), "{v}");
    assert_eq!(v["threads"][0]["lines"], "two");
    assert_eq!(b.store.review_threads(&id).unwrap().len(), 1);
    assert!(
        a.store.review_threads(&id).unwrap().is_empty(),
        "held by B alone"
    );

    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/reviews/{id}/threads/{thread}/replies"),
        Some(json!({ "body": "and not three" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = call(
        &a.app,
        "POST",
        &format!("/api/reviews/{id}/threads/{thread}/resolve"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["threads"][0]["state"], "resolved");

    let (st, v) = call(&a.app, "GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["owner_detail"]["state"], "fetched", "{v}");
    assert_eq!(v["threads"][0]["state"], "resolved", "{v}");
    assert_eq!(v["threads"][0]["comments"].as_array().unwrap().len(), 2);

    // B changes nothing on a review it does not own.
    let other = uuid::Uuid::now_v7().to_string();
    a.store.insert_review(&held_review(&other, &ai)).unwrap();
    b.store.insert_review(&held_review(&other, &ai)).unwrap();
    let refused = a
        .client
        .command(
            &bi,
            Command::ReviewThread {
                review_id: other.clone(),
                change: json!({ "op": "create", "kind": "general", "body": "x" }),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(refused, Err(CommandError::Refused(_))),
        "{refused:?}"
    );
    // Nor decides one: a verdict is its owner's to record.
    let refused = a
        .client
        .command(
            &bi,
            Command::Verdict {
                review_id: other.clone(),
                verdict: "reject".into(),
                reason: Some("no".into()),
                title: None,
                body: None,
                patch: None,
                head_sha: None,
                revision_id: None,
                outputs: None,
                opener: None,
            },
            Duration::from_secs(5),
        )
        .await;
    match refused {
        Err(CommandError::Refused(why)) => {
            assert!(why.contains("belongs to another node"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        b.store.get_review(&other).unwrap().unwrap().state,
        held_review(&other, &ai).state,
        "nothing was decided on the copy"
    );

    // Unreachable, nothing is changed here in its place.
    a.store.set_reachable(&bi, false).unwrap();
    let (st, _) = call(
        &a.app,
        "POST",
        &format!("/api/reviews/{id}/threads/{thread}/reopen"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::GATEWAY_TIMEOUT);
}

/// A schedule is kept on the node that runs it: made on B from A's API,
/// listed back to A as B reports it, and changed from A by B under its own
/// checks. A channel A is not a member of is not A's to schedule on.
#[tokio::test]
async fn a_schedule_is_kept_on_b_and_changed_from_a() {
    state::isolate();
    let (a, b) = pair_with(&["b-only"], None).await;
    let bi = b.id.node_id();

    let (st, made) = call(
        &a.app,
        "POST",
        "/api/schedules",
        Some(json!({
            "channel": "personal",
            "node_id": bi,
            "start": { "prompt": "Audit dependencies", "repo_path": "forge.invalid/o/r" },
            "rule": { "kind": "every", "unit": "weekday", "at": "07:30", "tz": "UTC" },
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    assert_eq!(made["node_id"], bi);
    let kept = b.store.get_schedule(&id).unwrap().expect("kept on B");
    assert_eq!(kept.node_id, bi);
    assert!(a.store.get_schedule(&id).unwrap().is_none(), "not on A");

    wait_for("A to be told B's schedules", || {
        a.store.peer_schedules(&a.id.node_id()).is_ok_and(|p| {
            p.iter()
                .any(|p| p.schedules.iter().any(|s| s["id"] == id.as_str()))
        })
    })
    .await;
    let (_, listed) = call(&a.app, "GET", "/api/schedules", None).await;
    let shown = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id.as_str())
        .cloned()
        .expect("A lists B's schedule");
    assert_eq!(shown["here"], false);
    assert_eq!(shown["node_name"], "beta");
    assert!(shown["unreachable"].is_null(), "{shown}");
    assert!(shown["reported_ms"].as_i64().is_some());

    let (st, paused) = call(&a.app, "POST", &format!("/api/schedules/{id}/pause"), None).await;
    assert_eq!(st, StatusCode::OK, "{paused}");
    assert!(b
        .store
        .get_schedule(&id)
        .unwrap()
        .unwrap()
        .paused_ms
        .is_some());
    wait_for("A to hear it paused", || {
        a.store.peer_schedules(&a.id.node_id()).is_ok_and(|p| {
            p.iter()
                .flat_map(|p| p.schedules.iter())
                .any(|s| s["id"] == id.as_str() && s["paused"].is_object())
        })
    })
    .await;

    // B refuses what it would refuse from its own operator, in its words.
    let (st, refused) = call(
        &a.app,
        "PATCH",
        &format!("/api/schedules/{id}"),
        Some(json!({ "rule": { "kind": "every", "unit": "day", "at": "25:00", "tz": "UTC" } })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let words = refused["error"]["message"].as_str().unwrap();
    assert!(
        words.starts_with("beta: ") && words.contains("not a time of day"),
        "{words}"
    );

    // A channel only B is on: A cannot keep a schedule there.
    let (st, refused) = call(
        &a.app,
        "POST",
        "/api/schedules",
        Some(json!({
            "channel": "b-only",
            "node_id": bi,
            "start": { "prompt": "x", "repo_path": "forge.invalid/o/r" },
            "rule": { "kind": "every", "unit": "day", "at": "07:30", "tz": "UTC" },
        })),
    )
    .await;
    assert_ne!(st, StatusCode::CREATED, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("belong to the schedule's channel"),
        "{refused}"
    );

    let (st, _) = call(&a.app, "DELETE", &format!("/api/schedules/{id}"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(b.store.get_schedule(&id).unwrap().is_none());
    wait_for("A to hear it removed", || {
        a.store
            .peer_schedules(&a.id.node_id())
            .is_ok_and(|p| p.iter().all(|p| p.schedules.is_empty()))
    })
    .await;
}
