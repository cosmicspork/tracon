//! Where a session runs: on the node's own runtime when its boundary is
//! verified, has room and meets what the session's repository and channel
//! require, and otherwise nowhere, with why. The harness is the fake
//! adapter, so what is under test is the decision and what the session
//! records.

#![cfg(target_os = "linux")]

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use tracon::adapter::{
    AdapterError, HarnessAdapter, HarnessEvent, HarnessHandle, LaunchSpec, ModelOption,
    ProtocolSupport,
};
use tracon::boundary::{Backend, BoundaryError, BoundaryReport};
use tracon::broker::Broker;
use tracon::config::{Config, Provider, SHAPE_ANTHROPIC};
use tracon::http::api::AppState;
use tracon::provider::capabilities::{Dns, Route};
use tracon::provider::requirements::{RepoPlacement, Requirements};
use tracon::runner::local::LocalBackend;
use tracon::runner::{Mount, Runner};
use tracon::session::Manager;
use tracon::store::{now_ms, NodeRow, Store};
use tracon::stream::Bus;

use support::fake::NamedFake;

const BROKER: &str = r#"
    [credentials.key]
    kind = "api_key"
    provider = "anthropic-key"
    channels = ["personal"]
    [credentials.key.env]
    API_KEY = "k"
"#;

/// The node's own runtime as placement sees Podman: no sandbox runs, the
/// fake adapter never spawns.
struct PodmanLike(LocalBackend);

#[async_trait]
impl Backend for PodmanLike {
    fn kind(&self) -> &'static str {
        "podman"
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        Some(&tracon::driver::podman::DESCRIBED)
    }
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        self.0.setup(cfg, rebuild).await
    }
    async fn check_all(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
        BoundaryReport { checks: Vec::new() }
    }
    fn runner(&self, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        self.0.runner(extra_mounts)
    }
    fn runner_for(&self, harness_id: &str, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        self.0.runner_for(harness_id, extra_mounts)
    }
    async fn import_volume(&self, v: &str, s: &std::path::Path) -> Result<(), BoundaryError> {
        self.0.import_volume(v, s).await
    }
    async fn export_volume(&self, v: &str, d: &std::path::Path) -> Result<(), BoundaryError> {
        self.0.export_volume(v, d).await
    }
    async fn export_workspace(&self, v: &str, d: &std::path::Path) -> Result<(), BoundaryError> {
        self.0.export_workspace(v, d).await
    }
    async fn clone_volume(&self, s: &str, d: &str) -> Result<(), BoundaryError> {
        self.0.clone_volume(s, d).await
    }
    fn harness_host(&self) -> String {
        self.0.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        self.0.reconcile(names).await
    }
}

/// The fake harness, each launch of which runs until the test ends: the
/// fake alone keeps only its latest harness, and one that exits frees its
/// session's slot, which a count of the slots must not depend on.
struct Lasting {
    fake: NamedFake,
    held: std::sync::Mutex<Vec<tokio::sync::mpsc::Sender<HarnessEvent>>>,
}

#[async_trait]
impl HarnessAdapter for Lasting {
    fn id(&self) -> &'static str {
        self.fake.id()
    }
    fn pinned_version(&self) -> &str {
        self.fake.pinned_version()
    }
    fn protocol(&self) -> ProtocolSupport {
        self.fake.protocol()
    }
    async fn probe_models(
        &self,
        r: &dyn Runner,
        wiring: &tracon::gateway::model::Wiring,
    ) -> Result<Vec<ModelOption>, AdapterError> {
        self.fake.probe_models(r, wiring).await
    }
    async fn launch(
        &self,
        r: &dyn Runner,
        spec: LaunchSpec,
    ) -> Result<
        (
            Box<dyn HarnessHandle>,
            tokio::sync::mpsc::Receiver<HarnessEvent>,
        ),
        AdapterError,
    > {
        let launched = self.fake.launch(r, spec).await?;
        if let Some(tx) = self.fake.inner.tx.lock().await.clone() {
            self.held.lock().unwrap().push(tx);
        }
        Ok(launched)
    }
}

fn node_row(ready: bool) -> NodeRow {
    NodeRow {
        id: "n1".into(),
        name: "test".into(),
        state: if ready { "ready" } else { "refused" }.into(),
        failed_check: (!ready).then(|| "network_isolated".into()),
        failed_detail: (!ready).then(|| "the gateway container is not running".into()),
        harness_id: "claude".into(),
        harness_pinned: "1.0.0".into(),
        harness_found: Some("1.0.0".into()),
        models_json: None,
        checked_at_ms: Some(now_ms()),
        is_self: 1,
        x25519_pub: None,
        last_seen_ms: None,
        reachable: 1,
        providers_json: None,
        app_version: None,
        wire_contract: None,
        policy_identity: None,
        policy_sha256: None,
        policy_receipt_v1: None,
        harnesses_json: None,
        runtimes_json: None,
        holds_operator_key: None,
        transfer_version: None,
    }
}

struct Node {
    app: axum::Router,
    store: Arc<Store>,
    manager: Manager,
}

fn repo(owner: &str) -> String {
    state::managed_clone(owner);
    format!("github.com/{owner}/repo")
}

async fn node(client_repo: &str, local_limit: u32) -> Node {
    node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = Some(local_limit);
    })
    .await
}

/// [`node`], with `adjust` applied to its configuration last.
async fn node_with(client_repo: &str, adjust: impl FnOnce(&mut Config)) -> Node {
    node_on(client_repo, adjust, |_| None).await
}

/// [`node_with`], running on the backends `backends` gives, where it gives
/// some.
async fn node_on(
    client_repo: &str,
    adjust: impl FnOnce(&mut Config),
    backends: impl FnOnce(&Arc<Config>) -> Option<tracon::boundary::Backends>,
) -> Node {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.put_node(&node_row(false)).unwrap();
    let mut cfg = Config::on("podman");
    cfg.harness.id = "claude".into();
    cfg.providers.clear();
    cfg.providers.insert(
        "anthropic-key".into(),
        Provider {
            credential: "key".into(),
            upstream: "https://example.com".into(),
            shape: SHAPE_ANTHROPIC.into(),
            login: None,
            price: None,
            models: Vec::new(),
            discover: true,
            models_defaulted: false,
        },
    );
    cfg.placement.repo.push(RepoPlacement {
        path: client_repo.into(),
        require: Requirements {
            route: Some(vec![Route::NodeOnly]),
            dns: Some(vec![Dns::None, Dns::Node]),
            ..Requirements::default()
        },
        ..RepoPlacement::default()
    });
    adjust(&mut cfg);
    let cfg = Arc::new(cfg);

    let broker: Broker = toml::from_str(BROKER).unwrap();
    let tools = Arc::new(tracon::mcp::Tools {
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
        Arc::new(PodmanLike(LocalBackend)),
    );
    let manager = match backends(&cfg) {
        Some(backends) => manager.with_backends(backends),
        None => manager,
    };
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    let app = tracon::http::router(AppState {
        manager: manager.clone(),
        cfg,
        adapter: Arc::new(Lasting {
            fake: NamedFake::new("claude"),
            held: Default::default(),
        }),
        node_id: "n1".into(),
        tools,
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    Node {
        app,
        store,
        manager,
    }
}

impl Node {
    async fn start(&self, repo: &str) -> String {
        let (status, body) = self.start_with(repo, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_str().unwrap().to_string()
    }

    /// `POST /api/sessions` for `repo`, with `extra`'s keys added.
    async fn start_with(&self, repo: &str, extra: Value) -> (StatusCode, Value) {
        let mut body =
            json!({"channel": "personal", "repo_path": repo, "model": "anthropic-key/claude-x"});
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            body[key] = value;
        }
        self.call("POST", "/api/sessions", Some(body)).await
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1");
        let request = match body {
            Some(body) => request
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    /// The `n`th event of `kind`, once there is one.
    async fn event(&self, id: &str, kind: &str, n: usize) -> Value {
        for _ in 0..500 {
            let found: Vec<Value> = self
                .store
                .events_after(id, 0, 500)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == kind)
                .map(|e| e.payload)
                .collect();
            if let Some(payload) = found.get(n) {
                return payload.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no {kind} #{n} for {id}");
    }

    /// The session's state once it has left `starting`.
    async fn settled(&self, id: &str) -> tracon::store::SessionRow {
        for _ in 0..500 {
            let row = self.store.get_session(id).unwrap().unwrap();
            if row.state != "starting" {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{id} never left starting");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_runs_here_or_is_refused() {
    state::isolate();
    repo("placement-client");
    let client_path =
        tracon::forge::managed_root(&Config::state_dir()).join("github.com/placement-client/repo");
    let node = node(&client_path.to_string_lossy(), 1).await;

    // The node's boundary is not verified: the start is refused, with why.
    let (status, body) = node
        .start_with(&repo("placement-unverified"), json!({}))
        .await;
    assert!(!status.is_success(), "{status} {body}");
    assert!(
        body.to_string()
            .contains("the gateway container is not running"),
        "{body}"
    );

    // Verified: the first session runs here; the one past `local_limit` is
    // refused, not sent anywhere.
    node.store.put_node(&node_row(true)).unwrap();
    let local = node.start(&repo("placement-local")).await;
    let here = node.event(&local, "placement", 0).await;
    assert_eq!(here["decision"], "place", "{here}");
    assert_eq!(here["provider"], "podman");
    node.event(&local, "session_started", 0).await;
    let over = node.start(&repo("placement-over")).await;
    let full = node.event(&over, "placement", 0).await;
    assert_eq!(full["decision"], "refuse", "{full}");
    assert!(node.store.approvals_of_session(&over).unwrap().is_empty());
    let row = node.settled(&over).await;
    assert_ne!(row.state, "running", "{row:?}");
    assert!(
        row.last_error
            .as_deref()
            .unwrap_or("")
            .contains("no sandbox provider can take this session"),
        "{row:?}"
    );

    // Settings' capability view: the node's own runtime, and nothing else.
    let (status, checked) = node.call("POST", "/api/boundary/check", None).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let providers = checked["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 1, "{checked}");
    assert_eq!(providers[0]["provider"], "podman", "{checked}");

    chosen_runtimes(&client_path.to_string_lossy()).await;
    held_to_what_the_repository_needs(&client_path.to_string_lossy()).await;
    burst_at_the_local_limit(&client_path.to_string_lossy()).await;
    full_at_max_sessions(&client_path.to_string_lossy()).await;
    never_short_of_memory(&client_path.to_string_lossy()).await;
    client_work_runs_here(&client_path.to_string_lossy()).await;
    a_session_an_older_node_ran_on_digitalocean_still_loads(&client_path.to_string_lossy()).await;
}

/// A start that names its runtime (`execute_on`, #1280) runs there or is
/// refused with why: never another runtime. Every session records where it
/// runs.
async fn chosen_runtimes(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = None;
    })
    .await;
    let offered = node.manager.offered_runtimes();
    let names: Vec<(&str, &str, bool)> = offered
        .iter()
        .map(|r| (r.runtime.as_str(), r.tier.as_str(), r.default))
        .collect();
    assert_eq!(names, [("podman", "container", true)]);

    // Unverified here: chosen Podman is refused.
    let (status, body) = node
        .start_with(
            &repo("chosen-podman-refused"),
            json!({"execute_on": "podman"}),
        )
        .await;
    assert!(!status.is_success(), "{status} {body}");

    // Verified: chosen Podman runs here, and so does a start that names
    // nothing, both recorded.
    node.store.put_node(&node_row(true)).unwrap();
    let (status, body) = node
        .start_with(&repo("chosen-podman"), json!({"execute_on": "podman"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let here = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&here, "placement", 0).await;
    assert_eq!(placed["decision"], "place", "{placed}");
    assert_eq!(placed["chosen"], "podman");
    node.event(&here, "session_started", 0).await;
    let row = node.store.get_session(&here).unwrap().unwrap();
    assert_eq!(row.runs_on.as_deref(), Some("podman"));
    assert_eq!(row.runs_on_tier.as_deref(), Some("container"));
    let (status, body) = node
        .start_with(&repo("chosen-none"), json!({"execute_on": ""}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let undecided = body["id"].as_str().unwrap().to_string();
    node.event(&undecided, "session_started", 0).await;
    let row = node.store.get_session(&undecided).unwrap().unwrap();
    assert_eq!(row.runs_on.as_deref(), Some("podman"));

    // A runtime this node does not offer, or none at all, is refused at
    // the start, in words. DigitalOcean is no runtime at all now.
    let (status, body) = node
        .start_with(&repo("chosen-k8s"), json!({"execute_on": "kubernetes"}))
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    let said = body["error"]["message"].as_str().unwrap_or_default();
    assert!(said.contains("does not offer kubernetes"), "{body}");
    for gone in ["digitalocean", "lambda"] {
        let (status, body) = node
            .start_with(&repo("chosen-gone"), json!({"execute_on": gone}))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(
            body.to_string().contains(&format!(
                "no runtime is called \\\"{gone}\\\"; name one of podman, apple, kubernetes or sprites"
            )),
            "{body}"
        );
    }

    // A peer is asked only for a runtime its hello advertised: one that
    // advertises none predates the choice and would not honour it.
    use tracon::provider::ProviderKind;
    node.store.ensure_peer_node("n2").unwrap();
    let old = node
        .manager
        .check_runtime_choice(Some("n2"), Some(ProviderKind::Apple))
        .unwrap_err()
        .to_string();
    assert!(
        old.contains("cannot be told where a session executes"),
        "{old}"
    );
    let mut peer = node_row(true);
    peer.id = "n2".into();
    peer.name = "home".into();
    peer.is_self = 0;
    peer.runtimes_json =
        Some(r#"[{"runtime":"kubernetes","tier":"container","default":true}]"#.into());
    node.store.put_node(&peer).unwrap();
    let unoffered = node
        .manager
        .check_runtime_choice(Some("n2"), Some(ProviderKind::Apple))
        .unwrap_err()
        .to_string();
    assert!(
        unoffered.contains("home does not offer apple; it offers kubernetes"),
        "{unoffered}"
    );
    node.manager
        .check_runtime_choice(Some("n2"), Some(ProviderKind::Kubernetes))
        .unwrap();
    node.manager.check_runtime_choice(Some("n2"), None).unwrap();
    // Its hello carries the list, and the mirror reads it back.
    let wire = peer.to_json();
    assert_eq!(wire["runtimes"][0]["runtime"], "kubernetes", "{wire}");
    let read = NodeRow::from_json(&wire).unwrap();
    assert_eq!(read.runtimes(), peer.runtimes());
    // A peer that still advertises DigitalOcean from an older build: the
    // entry is read past, and the rest of its list stands.
    peer.runtimes_json = Some(
        r#"[{"runtime":"kubernetes","tier":"container","default":true},{"runtime":"digitalocean","tier":"microvm","default":false,"sized_to_fit":true}]"#
            .into(),
    );
    node.store.put_node(&peer).unwrap();
    node.manager
        .check_runtime_choice(Some("n2"), Some(ProviderKind::Kubernetes))
        .unwrap();
}

/// A repository whose entry says what it needs (#1281): a runtime that
/// gives less is refused with the figure and its key, whether it was chosen
/// or not, and a peer is held to what its hello said.
async fn held_to_what_the_repository_needs(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = None;
        cfg.runtime.common_mut("podman").memory = "2G".into();
        cfg.runtime.common_mut("podman").cpu = Some(2.0);
        cfg.repo.push(tracon::config::Repo {
            path: "github.com/needy/repo".into(),
            needs_memory: "6G".into(),
            ..Default::default()
        });
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let offered = node.manager.offered_runtimes();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].runtime, "podman");
    assert_eq!(offered[0].memory_bytes, Some(2 << 30));
    assert_eq!(offered[0].cpu, Some(2.0));
    assert!(offered[0].limits);

    for chosen in [json!({"execute_on": "podman"}), json!({})] {
        let (status, body) = node.start_with(&repo("needy"), chosen).await;
        assert!(status.is_client_error(), "{status} {body}");
        let said = body["error"]["message"].as_str().unwrap_or_default();
        assert!(said.contains("needs 6 GB (`needs_memory`)"), "{body}");
        assert!(
            said.contains("gets 2 GB (`runtime.podman.memory`)"),
            "{body}"
        );
    }

    // A repository that says nothing is not held.
    let (status, body) = node
        .start_with(&repo("roomy"), json!({"execute_on": "podman"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // What the composer reads.
    let (_, needs) = node
        .call("GET", "/api/repos/needs?repo=github.com/needy/repo", None)
        .await;
    assert_eq!(needs["memory_bytes"], json!(6u64 << 30), "{needs}");
    assert_eq!(needs["cpu"], Value::Null, "{needs}");

    // A peer: held to the figures its hello gave, and not when it gave none.
    let mut peer = node_row(true);
    peer.id = "n3".into();
    peer.name = "home".into();
    peer.is_self = 0;
    peer.runtimes_json = Some(
        r#"[{"runtime":"kubernetes","tier":"container","default":true,"memory_bytes":2147483648,"limits":true}]"#
            .into(),
    );
    node.store.put_node(&peer).unwrap();
    let needy = repo("needy");
    let short = node
        .manager
        .fit_needs(Some("n3"), &needy, None)
        .unwrap_err()
        .to_string();
    assert!(
        short.contains("home's Kubernetes runtime gets 2 GB"),
        "{short}"
    );
    peer.runtimes_json =
        Some(r#"[{"runtime":"kubernetes","tier":"container","default":true}]"#.into());
    node.store.put_node(&peer).unwrap();
    assert_eq!(
        node.manager.fit_needs(Some("n3"), &needy, None).unwrap(),
        None
    );
}

/// A runtime's `max_sessions` holds with no requirement in play, where
/// `[placement] local_limit` was never read: one session more than it
/// allows is refused, not started (#1282).
async fn full_at_max_sessions(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = None;
        cfg.runtime.common_mut("podman").max_sessions = Some(1);
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let first = node.start(&repo("placement-max-1")).await;
    node.event(&first, "session_started", 0).await;
    let second = node.start(&repo("placement-max-2")).await;
    let placed = node.event(&second, "placement", 0).await;
    assert_eq!(placed["decision"], "refuse", "{placed}");
    let row = node.settled(&second).await;
    assert_ne!(row.state, "running", "{row:?}");
}

/// This node's own machine is never measured (#1581): with no
/// `max_sessions`, a session starts here however little memory the machine
/// has, and placement is not asked.
async fn never_short_of_memory(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = None;
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let started = node.start(&repo("placement-machine-1")).await;
    node.event(&started, "session_started", 0).await;
    let events = node.store.events_after(&started, 0, 500).unwrap();
    assert!(
        !events.iter().any(|event| event.kind == "placement"),
        "{events:?}"
    );
}

/// `local_limit` counts sessions placed here and still starting: a burst of
/// starts takes exactly the free slots and the rest are refused, and a
/// start that fails after its placement frees its slot.
async fn burst_at_the_local_limit(client_repo: &str) {
    let node = node(client_repo, 2).await;
    node.store.put_node(&node_row(true)).unwrap();

    // A launch manifest that fetches over the network is refused, after
    // the session was placed: it fails starting, holding a slot until then.
    let broken = tracon::manifest::SkillEntry {
        name: "fetched".into(),
        description: "fetched at launch".into(),
        source: "https://example.com/skill.git".into(),
        digest: String::new(),
        warnings: vec!["runs scripts".into()],
        files: Vec::new(),
    };
    node.store.manifest_put_skill("personal", &broken).unwrap();
    let failed = node.start(&repo("placement-burst-fails")).await;
    let placed = node.event(&failed, "placement", 0).await;
    assert_eq!(placed["provider"], "podman", "{placed}");
    let row = node.settled(&failed).await;
    assert_ne!(row.state, "running", "{row:?}");
    assert!(node
        .store
        .manifest_remove("personal", "skill", "fetched")
        .unwrap());

    let repos: Vec<String> = (0..4)
        .map(|n| repo(&format!("placement-burst-{n}")))
        .collect();
    let (a, b, c, d) = tokio::join!(
        node.start(&repos[0]),
        node.start(&repos[1]),
        node.start(&repos[2]),
        node.start(&repos[3]),
    );
    let ids = [a, b, c, d];
    let mut decisions = Vec::new();
    for id in &ids {
        let placed = node.event(id, "placement", 0).await;
        decisions.push(placed["decision"].as_str().unwrap().to_string());
    }
    decisions.sort();
    assert_eq!(
        decisions,
        ["place", "place", "refuse", "refuse"],
        "two run here, the rest are refused"
    );
}

/// Work held to the node (route node-only, no open resolver) runs on the
/// node's own runtime, which keeps its resolver to the node.
async fn client_work_runs_here(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = Some(4);
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let client = node.start("github.com/placement-client/repo").await;
    let placed = node.event(&client, "placement", 0).await;
    assert_eq!(placed["decision"], "place", "{placed}");
    assert_eq!(placed["provider"], "podman");
    assert_eq!(placed["requirements"]["route"], json!(["node-only"]));
    assert_eq!(placed["requirements"]["dns"], json!(["none", "node"]));
    assert!(placed.get("client").is_none(), "{placed}");
}

/// A session an older node ran on DigitalOcean is kept as it was recorded:
/// its row and its placement event load and are shown, and a start that
/// names DigitalOcean is refused, naming the runtimes there are.
async fn a_session_an_older_node_ran_on_digitalocean_still_loads(client_repo: &str) {
    let node = node_with(client_repo, |cfg| {
        cfg.runtime.common_mut("podman").max_sessions = None;
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let id = node.start(&repo("placement-older")).await;
    node.event(&id, "session_started", 0).await;
    node.store
        .set_session_runs_on(&id, "digitalocean", "microvm")
        .unwrap();
    node.store
        .append_event(&tracon::store::NewEvent {
            session_id: id.clone(),
            work_item_id: None,
            kind: "placement".into(),
            ref_id: None,
            payload: json!({
                "decision": "ask",
                "offer": "digitalocean",
                "reason": "the gateway container is not running",
                "forbid_digitalocean": false,
            }),
            at_ms: now_ms(),
            mono_ms: 0,
        })
        .unwrap();
    let row = node.store.get_session(&id).unwrap().unwrap();
    assert_eq!(row.runs_on.as_deref(), Some("digitalocean"));
    assert_eq!(row.runs_on_tier.as_deref(), Some("microvm"));
    let (status, shown) = node.call("GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["session"]["runs_on"], "digitalocean", "{shown}");
    let (status, events) = node
        .call("GET", &format!("/api/sessions/{id}/events"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{events}");
    assert!(
        events.to_string().contains("\"offer\":\"digitalocean\""),
        "{events}"
    );
}

/// One of a node's several runtimes, as placement sees it: no sandbox runs,
/// the fake adapter never spawns.
struct Like(&'static tracon::provider::described::Described);

#[async_trait]
impl Backend for Like {
    fn kind(&self) -> &'static str {
        self.0.kind.as_str()
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        Some(self.0)
    }
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        LocalBackend.setup(cfg, rebuild).await
    }
    async fn check_all(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
        BoundaryReport { checks: Vec::new() }
    }
    fn runner(&self, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner(extra_mounts)
    }
    fn runner_for(&self, harness_id: &str, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner_for(harness_id, extra_mounts)
    }
    async fn import_volume(&self, v: &str, s: &std::path::Path) -> Result<(), BoundaryError> {
        LocalBackend.import_volume(v, s).await
    }
    async fn export_volume(&self, v: &str, d: &std::path::Path) -> Result<(), BoundaryError> {
        LocalBackend.export_volume(v, d).await
    }
    async fn export_workspace(&self, v: &str, d: &std::path::Path) -> Result<(), BoundaryError> {
        LocalBackend.export_workspace(v, d).await
    }
    async fn clone_volume(&self, s: &str, d: &str) -> Result<(), BoundaryError> {
        LocalBackend.clone_volume(s, d).await
    }
    fn harness_host(&self) -> String {
        LocalBackend.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        LocalBackend.reconcile(names).await
    }
}

/// A node declaring Podman then Kubernetes (`kinds`, in the file's order),
/// each with `max_sessions = 1` unless `adjust` says otherwise; both
/// verified unless `health` says one is not.
async fn several(
    client_repo: &str,
    kinds: &[&'static tracon::provider::described::Described],
    health: &[(&str, bool)],
    adjust: impl FnOnce(&mut Config),
) -> Node {
    let names: Vec<&str> = kinds.iter().map(|kind| kind.kind.as_str()).collect();
    let node = node_on(
        client_repo,
        |cfg| {
            cfg.runtime = Default::default();
            for name in &names {
                cfg.runtime.also_mut(name).max_sessions = Some(1);
            }
            adjust(cfg);
        },
        |cfg| {
            let backends = kinds
                .iter()
                .map(|kind| Arc::new(Like(kind)) as Arc<dyn Backend>)
                .collect();
            Some(tracon::boundary::Backends::new(backends, Some(cfg.clone())))
        },
    )
    .await;
    let mut row = node_row(true);
    let runtimes: Vec<Value> = names
        .iter()
        .map(|name| {
            let ready = health
                .iter()
                .find(|(n, _)| n == name)
                .is_none_or(|(_, ok)| *ok);
            json!({
                "runtime": name, "tier": "container", "default": false,
                "ready": ready,
                "not_ready": (!ready).then_some(format!("{name}: the runtime does not answer")),
            })
        })
        .collect();
    row.runtimes_json = Some(Value::Array(runtimes).to_string());
    node.store.put_node(&row).unwrap();
    node
}

/// A node with several runtimes tries them in the order `[placement] order`
/// gives (a channel's own first), else the order the tables are declared
/// in: the first verified, with room and meeting what the session requires
/// takes it, the next takes what it cannot, and a session every runtime that
/// could run it is full for waits for the first of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_runtimes_are_tried_in_order() {
    use tracon::driver::{apple, kubernetes, podman};
    state::isolate();
    repo("order-client");
    let client = tracon::forge::managed_root(&Config::state_dir())
        .join("github.com/order-client/repo")
        .to_string_lossy()
        .to_string();
    let both = [&podman::DESCRIBED, &kubernetes::DESCRIBED];

    // Order unset: the declared order; the first full, the next takes it;
    // both full, the third waits for the first.
    let node = several(&client, &both, &[], |_| {}).await;
    let names: Vec<String> = node
        .manager
        .offered_runtimes()
        .into_iter()
        .map(|r| format!("{}{}", r.runtime, if r.default { "*" } else { "" }))
        .collect();
    assert_eq!(names, ["podman*", "kubernetes"]);
    let first = node.start(&repo("order-unset-1")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "podman", "{placed}");
    assert_eq!(placed["order"], json!(["podman", "kubernetes"]), "{placed}");
    node.event(&first, "session_started", 0).await;
    let second = node.start(&repo("order-unset-2")).await;
    let placed = node.event(&second, "placement", 0).await;
    assert_eq!(placed["provider"], "kubernetes", "{placed}");
    node.event(&second, "session_started", 0).await;
    let row = node.store.get_session(&second).unwrap().unwrap();
    assert_eq!(row.runs_on.as_deref(), Some("kubernetes"));
    let third = node.start(&repo("order-unset-3")).await;
    let placed = node.event(&third, "placement", 0).await;
    assert_eq!(placed["decision"], "refuse", "{placed}");
    assert_eq!(placed["waits_for"], "podman", "{placed}");
    node.settled(&third).await;

    // An explicit order: Kubernetes first.
    let node = several(&client, &both, &[], |cfg| {
        cfg.placement.order = vec!["kubernetes".into(), "podman".into()];
    })
    .await;
    let first = node.start(&repo("order-explicit")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "kubernetes", "{placed}");
    assert_eq!(placed["order"], json!(["kubernetes", "podman"]), "{placed}");

    // Kubernetes first but not verified: it overflows to Podman.
    let node = several(&client, &both, &[("kubernetes", false)], |cfg| {
        cfg.placement.order = vec!["kubernetes".into(), "podman".into()];
    })
    .await;
    let first = node.start(&repo("order-unhealthy")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "podman", "{placed}");

    // A channel's own order, in place of the node's.
    let node = several(&client, &both, &[], |cfg| {
        cfg.placement.channel.insert(
            "personal".into(),
            tracon::provider::requirements::ChannelPlacement {
                order: vec!["kubernetes".into(), "podman".into()],
                ..Default::default()
            },
        );
    })
    .await;
    let first = node.start(&repo("order-channel")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "kubernetes", "{placed}");

    // A runtime named for the session skips the order.
    let node = several(&client, &both, &[], |_| {}).await;
    let (status, body) = node
        .start_with(&repo("order-chosen"), json!({"execute_on": "kubernetes"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let chosen = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&chosen, "placement", 0).await;
    assert_eq!(placed["provider"], "kubernetes", "{placed}");
    assert_eq!(placed["chosen"], "kubernetes", "{placed}");

    // The first short of what the channel requires: the next takes it.
    let node = several(
        &client,
        &[&apple::DESCRIBED, &podman::DESCRIBED],
        &[],
        |cfg| {
            cfg.placement.channel.insert(
                "personal".into(),
                tracon::provider::requirements::ChannelPlacement {
                    require: tracon::provider::requirements::Requirements {
                        tier: Some(vec![tracon::provider::capabilities::Tier::Container]),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
        },
    )
    .await;
    let first = node.start(&repo("order-unsuitable")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "podman", "{placed}");

    // Each runtime's checks, named, and its capabilities beside them.
    let node = several(&client, &both, &[], |_| {}).await;
    let (status, checked) = node.call("POST", "/api/boundary/check", None).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let providers: Vec<&str> = checked["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["provider"].as_str().unwrap())
        .collect();
    assert_eq!(providers, ["podman", "kubernetes"], "{checked}");
}

/// A billed runtime (`Facts::billed`: Fly Sprites) is overflowed to like
/// any other until the day's infrastructure spend reaches `[spend]
/// infra_usd_per_day`; then it is passed over, and a session that named it
/// is refused with the spend's reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_billed_runtime_takes_overflow_until_the_days_spend_is_reached() {
    use tracon::driver::{podman, sprites};
    state::isolate();
    repo("billed-client");
    let client = tracon::forge::managed_root(&Config::state_dir())
        .join("github.com/billed-client/repo")
        .to_string_lossy()
        .to_string();
    let kinds = [&podman::DESCRIBED, &sprites::DESCRIBED];
    let budget = |cfg: &mut Config| {
        cfg.runtime.also_mut("sprites").max_sessions = Some(5);
        cfg.spend.infra_usd_per_day = Some(1.0);
    };
    let node = several(&client, &kinds, &[], budget).await;

    let first = node.start(&repo("billed-1")).await;
    let placed = node.event(&first, "placement", 0).await;
    assert_eq!(placed["provider"], "podman", "{placed}");
    node.event(&first, "session_started", 0).await;
    let second = node.start(&repo("billed-2")).await;
    let placed = node.event(&second, "placement", 0).await;
    assert_eq!(placed["provider"], "sprites", "{placed}");
    node.event(&second, "session_started", 0).await;

    // A sprite running today at a price that has spent the day's dollar.
    let now = now_ms();
    node.store
        .sandbox_started(&tracon::store::SandboxUsage {
            sandbox_id: "tracon-1234abcd-h-x@1".into(),
            provider: "sprites".into(),
            kind: "session".into(),
            price_per_hour_usd: Some(1_000_000.0),
            started_ms: now - 1_000,
            ..Default::default()
        })
        .unwrap();
    let third = node.start(&repo("billed-3")).await;
    let placed = node.event(&third, "placement", 0).await;
    assert_eq!(placed["decision"], "refuse", "{placed}");
    // Podman is full: what the session waits for is room there.
    assert_eq!(placed["waits_for"], "podman", "{placed}");
    let over = placed["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == "sprites")
        .unwrap();
    assert!(
        over["over_budget"]
            .as_str()
            .unwrap()
            .contains("reached [spend] infra_usd_per_day $1.00"),
        "{placed}"
    );
    node.settled(&third).await;

    // Named, past the spend: refused in its words, never run elsewhere.
    let (_, body) = node
        .start_with(&repo("billed-chosen"), json!({"execute_on": "sprites"}))
        .await;
    let chosen = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&chosen, "placement", 0).await;
    assert_eq!(placed["decision"], "refuse", "{placed}");
    assert!(
        placed["reason"]
            .as_str()
            .unwrap()
            .starts_with("sprites was chosen and cannot take it: it is billed and today's"),
        "{placed}"
    );

    // Named, under the spend: it runs there.
    let node = several(&client, &kinds, &[], budget).await;
    let (status, body) = node
        .start_with(&repo("billed-chosen-2"), json!({"execute_on": "sprites"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let chosen = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&chosen, "placement", 0).await;
    assert_eq!(placed["provider"], "sprites", "{placed}");
    assert_eq!(placed["chosen"], "sprites", "{placed}");
}
