//! Where a session runs once DigitalOcean is on: a node whose own boundary
//! is not verified asks the operator (an approval card) rather than moving
//! the session; a node at its local limit overflows to DigitalOcean on its
//! own; client work is never sent there. The DigitalOcean runtime here is
//! the provider around a stand-in for its API (`support::do_api`), and the
//! harness is the fake adapter, so what is under test is the decision, the
//! card and what the session records.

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
use tracon::provider::digitalocean::listener::DoListener;
use tracon::provider::digitalocean::runtime::{self, DoRuntime};
use tracon::provider::digitalocean::templates::{Source, TemplateState};
use tracon::provider::digitalocean::{ClientSource, HubRelay, Owner, Settings};
use tracon::provider::requirements::{DoMode, RepoPlacement};
use tracon::provider::room::Fit;
use tracon::runner::local::LocalBackend;
use tracon::runner::{Mount, Runner};
use tracon::session::{Manager, OperatorAnswer};
use tracon::store::approvals::PLACE_TOOL;
use tracon::store::{now_ms, NodeRow, Store};
use tracon::stream::Bus;

use support::do_api::FakeDo;
use support::fake::NamedFake;

const IMAGE: &str =
    "ghcr.io/example/tracon-do-sandbox@sha256:1111111111111111222222222222222222222222222222222222222222222222";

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
struct PodmanLike(LocalBackend, Option<Fit>);

/// The room the next node's machine reports, as Apple's and Podman's do
/// (`provider::room`): taken by the next `node_with`.
static MACHINE_ROOM: std::sync::Mutex<Option<Fit>> = std::sync::Mutex::new(None);

#[async_trait]
impl Backend for PodmanLike {
    fn kind(&self) -> &'static str {
        "podman"
    }
    async fn room(&self, _figure: Option<u64>) -> Option<Result<Fit, String>> {
        self.1.map(Ok)
    }
    fn holds_every_start_to_room(&self) -> bool {
        self.1.is_some()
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
    fn harness_home(&self) -> String {
        self.0.harness_home()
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
    tools: Arc<tracon::mcp::Tools>,
    manager: Manager,
}

fn repo(owner: &str) -> String {
    state::managed_clone(owner);
    format!("github.com/{owner}/repo")
}

async fn node(fake: &FakeDo, client_repo: &str, local_limit: u32) -> Node {
    node_with(fake, client_repo, |cfg| {
        cfg.placement.local_limit = Some(local_limit);
    })
    .await
}

/// [`node`], with `adjust` applied to its configuration last.
async fn node_with(fake: &FakeDo, client_repo: &str, adjust: impl FnOnce(&mut Config)) -> Node {
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.put_node(&node_row(false)).unwrap();
    let mut cfg = Config::default();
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
    cfg.placement.digitalocean = DoMode::Overflow;
    cfg.placement.repo.push(RepoPlacement {
        path: client_repo.into(),
        client: true,
        ..RepoPlacement::default()
    });
    cfg.digitalocean = Settings {
        credential: "do".into(),
        api_url: fake.url.clone(),
        image: IMAGE.into(),
        listen: "127.0.0.1:0".into(),
        node_addr: "127.0.0.1:443".into(),
        max_sessions: 16,
        ..Settings::default()
    };
    adjust(&mut cfg);
    let cfg = Arc::new(cfg);

    let owner = Owner::new("tracon", "n1");
    fake.api.lock().unwrap().put_template(
        &format!("{}-1111111111111111", owner.template_stem()),
        "TEMPLATE_STATUS_READY",
    );
    let listener = DoListener::bind(
        "127.0.0.1:0".parse().unwrap(),
        tracon::runner::protocol::node_server().unwrap(),
    )
    .await
    .unwrap();
    let client: ClientSource = {
        let fake = fake.clone();
        Arc::new(move || Ok(fake.client()))
    };
    let do_runtime = DoRuntime::with(
        client,
        cfg.digitalocean.clone(),
        Source::Given(IMAGE.into()),
        owner,
        "tracon-gw".into(),
        listener,
        HubRelay::none(),
    )
    .unwrap();
    assert!(matches!(
        do_runtime.ensure_template(IMAGE).await,
        TemplateState::Ready { .. }
    ));
    // The runtime is the process's: a second node here finds the first's,
    // around the same stand-in.
    runtime::install(do_runtime);
    assert!(runtime::global().is_some());
    assert_eq!(
        runtime::enabled(&cfg),
        cfg.placement.digitalocean != DoMode::Off
    );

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
        Arc::new(PodmanLike(
            LocalBackend,
            MACHINE_ROOM.lock().unwrap().take(),
        )),
    );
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
        tools: tools.clone(),
        mesh: None,
        auth: Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    });
    Node {
        app,
        store,
        tools,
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
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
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

    /// Every prompt the session's turns were given, in order.
    fn prompts(&self, id: &str) -> Vec<String> {
        self.store
            .events_after(id, 0, 1000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "user_prompt")
            .map(|e| e.payload["text"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    async fn card(&self, id: &str) -> tracon::store::approvals::ApprovalRow {
        for _ in 0..500 {
            if let Some(card) = self
                .store
                .approvals_of_session(id)
                .unwrap()
                .into_iter()
                .find(|a| a.tool == PLACE_TOOL)
            {
                return card;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no placement card for {id}");
    }

    async fn answer(&self, card: &str, option: &str) {
        self.tools
            .answer_approval(
                card,
                OperatorAnswer {
                    option_id: option.into(),
                    arguments: None,
                    reason: Some("not on DigitalOcean today".into()),
                    notes: None,
                    arguments_hash: None,
                    preview_hash: None,
                    by: Some("operator (test)".into()),
                    statement: None,
                },
            )
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn placement_asks_overflows_and_keeps_client_work_home() {
    state::isolate();
    let fake = FakeDo::start().await;
    let client_repo = repo("placement-client");
    let client_path =
        tracon::forge::managed_root(&Config::state_dir()).join("github.com/placement-client/repo");
    let node = node(&fake, &client_path.to_string_lossy(), 1).await;

    // The node's boundary is not verified: the session is made, and its
    // operator is asked whether to run it on DigitalOcean instead.
    let asked = node.start(&repo("placement-ask")).await;
    let event = node.event(&asked, "placement", 0).await;
    assert_eq!(event["decision"], "ask", "{event}");
    assert_eq!(event["offer"], "digitalocean");
    assert!(
        event["reason"]
            .as_str()
            .unwrap()
            .contains("the gateway container is not running"),
        "{event}"
    );
    let card = node.card(&asked).await;
    assert_eq!(card.state, "pending");
    let args: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(args["session"], asked.as_str());
    assert_eq!(args["provider"], "digitalocean");
    // An edit is refused: the card runs this session where it asked.
    let edited = node
        .tools
        .answer_approval(
            &card.id,
            OperatorAnswer {
                option_id: "allow_once".into(),
                arguments: Some(json!({"session": "another"})),
                reason: None,
                notes: None,
                arguments_hash: None,
                preview_hash: None,
                by: None,
                statement: None,
            },
        )
        .await;
    assert!(edited.is_err());
    node.answer(&card.id, "allow_once").await;
    let placed = node.event(&asked, "placement", 1).await;
    assert_eq!(placed["decision"], "place", "{placed}");
    assert_eq!(placed["provider"], "digitalocean");
    assert_eq!(placed["approval_id"], card.id.as_str());
    node.event(&asked, "session_started", 0).await;
    let settled = node.store.get_approval(&card.id).unwrap().unwrap();
    assert_eq!(settled.state, "succeeded");
    // The card was the node's question, used by the start: once the
    // session's turn ends, it is not brought back as a decision the agent
    // was waiting on (#975), at that idle point or the backstop's next.
    node.manager
        .prompt(&asked, "do the work".into())
        .await
        .unwrap();
    node.event(&asked, "turn_end", 0).await;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let prompts = node.prompts(&asked);
        assert_eq!(prompts, ["do the work"], "{prompts:?}");
        assert!(!prompts
            .iter()
            .any(|p| p.contains("The operator has decided") || p.contains(&card.id)));
    }
    let row = node.store.get_session(&asked).unwrap().unwrap();
    assert_eq!(row.state, "running", "{row:?}");

    // Refused: the session ends, and says why.
    let declined = node.start(&repo("placement-decline")).await;
    let card = node.card(&declined).await;
    node.answer(&card.id, "reject_once").await;
    let row = node.settled(&declined).await;
    assert_ne!(row.state, "running");
    assert!(
        row.last_error
            .as_deref()
            .unwrap_or("")
            .contains("not run on digitalocean"),
        "{row:?}"
    );

    // Verified again: the first session runs here, the one past
    // `local_limit` overflows on the node's own say. The session on
    // DigitalOcean does not count against the local limit.
    node.store.put_node(&node_row(true)).unwrap();
    let local = node.start(&repo("placement-local")).await;
    let here = node.event(&local, "placement", 0).await;
    assert_eq!(here["decision"], "place", "{here}");
    assert_eq!(here["provider"], "podman");
    node.event(&local, "session_started", 0).await;
    let over = node.start(&repo("placement-over")).await;
    let there = node.event(&over, "placement", 0).await;
    assert_eq!(there["decision"], "place", "{there}");
    assert_eq!(there["provider"], "digitalocean");
    assert!(node.store.approvals_of_session(&over).unwrap().is_empty());
    node.event(&over, "session_started", 0).await;

    // Client work: with this node's boundary unverified again, it is
    // refused rather than offered to DigitalOcean, whose resolver is open.
    // (At its local limit it is refused the same way: `session::placing`.)
    node.store.put_node(&node_row(false)).unwrap();
    let client = node.start(&client_repo).await;
    let refused = node.event(&client, "placement", 0).await;
    assert_eq!(refused["decision"], "refuse", "{refused}");
    assert_eq!(refused["client"], true);
    let reason = refused["reason"].as_str().unwrap();
    assert!(reason.contains("dns is provider-open"), "{refused}");
    assert!(
        reason.contains("the gateway container is not running"),
        "{refused}"
    );
    assert!(node.store.approvals_of_session(&client).unwrap().is_empty());
    let row = node.settled(&client).await;
    assert!(
        row.last_error
            .as_deref()
            .unwrap_or("")
            .contains("no sandbox provider can take this session"),
        "{row:?}"
    );

    // Settings' capability view: the node's own runtime, then DigitalOcean
    // as placement sees it now.
    let res = node
        .app
        .clone()
        .oneshot(
            Request::post("/api/boundary/check")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let checked: Value = serde_json::from_slice(&body).unwrap();
    let providers = checked["providers"].as_array().unwrap();
    assert_eq!(providers[0]["provider"], "podman", "{checked}");
    let there = &providers[1];
    assert_eq!(there["provider"], "digitalocean", "{checked}");
    assert_eq!(there["elsewhere"]["placement"], "overflow");
    assert_eq!(there["elsewhere"]["reach"], "address");
    assert_eq!(there["elsewhere"]["healthy"], there["verified"]);
    assert!(there["lines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["capability"] == "dns" && l["value"] == "provider-open"));

    chosen_runtimes(&fake, &client_path.to_string_lossy()).await;
    held_to_what_the_repository_needs(&fake, &client_path.to_string_lossy()).await;
    burst_at_the_local_limit(&fake, &client_path.to_string_lossy()).await;
    full_without_digitalocean(&fake, &client_path.to_string_lossy()).await;
    short_of_memory(&fake, &client_path.to_string_lossy()).await;
}

/// A start that names its runtime (`execute_on`, #1280) runs there or is
/// refused with why: never another runtime, and never a card, since the
/// operator already chose. Every session records where it runs.
async fn chosen_runtimes(fake: &FakeDo, client_repo: &str) {
    let node = node_with(fake, client_repo, |cfg| {
        cfg.placement.local_limit = None;
    })
    .await;
    let offered = node.manager.offered_runtimes();
    let names: Vec<(&str, &str, bool)> = offered
        .iter()
        .map(|r| (r.runtime.as_str(), r.tier.as_str(), r.default))
        .collect();
    assert_eq!(
        names,
        [
            ("podman", "container", true),
            ("digitalocean", "microvm", false)
        ]
    );

    // Unverified here: chosen DigitalOcean runs there with no card...
    let (status, body) = node
        .start_with(&repo("chosen-do"), json!({"execute_on": "digitalocean"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sent = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&sent, "placement", 0).await;
    assert_eq!(placed["decision"], "place", "{placed}");
    assert_eq!(placed["provider"], "digitalocean");
    assert_eq!(placed["chosen"], "digitalocean");
    node.event(&sent, "session_started", 0).await;
    assert!(node.store.approvals_of_session(&sent).unwrap().is_empty());
    let row = node.store.get_session(&sent).unwrap().unwrap();
    assert_eq!(row.runs_on.as_deref(), Some("digitalocean"));
    assert_eq!(row.runs_on_tier.as_deref(), Some("microvm"));

    // ...and chosen Podman is refused, not asked about or sent elsewhere.
    let (status, body) = node
        .start_with(
            &repo("chosen-podman-refused"),
            json!({"execute_on": "podman"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let refused = body["id"].as_str().unwrap().to_string();
    let decision = node.event(&refused, "placement", 0).await;
    assert_eq!(decision["decision"], "refuse", "{decision}");
    let row = node.settled(&refused).await;
    assert_ne!(row.state, "running");
    let error = row.last_error.unwrap_or_default();
    assert!(error.contains("podman was chosen"), "{error}");
    assert!(error.contains("not verified"), "{error}");
    assert!(node
        .store
        .approvals_of_session(&refused)
        .unwrap()
        .is_empty());

    // Verified: chosen Podman runs here, and so does a start that names
    // nothing, both recorded.
    node.store.put_node(&node_row(true)).unwrap();
    let (status, body) = node
        .start_with(&repo("chosen-podman"), json!({"execute_on": "podman"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let here = body["id"].as_str().unwrap().to_string();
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
    // the start, in words.
    let (status, body) = node
        .start_with(&repo("chosen-k8s"), json!({"execute_on": "kubernetes"}))
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    let said = body["error"]["message"].as_str().unwrap_or_default();
    assert!(said.contains("does not offer kubernetes"), "{body}");
    let (status, body) = node
        .start_with(&repo("chosen-bogus"), json!({"execute_on": "lambda"}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("no runtime is called"), "{body}");

    // A peer is asked only for a runtime its hello advertised: one that
    // advertises none predates the choice and would not honour it.
    use tracon::provider::ProviderKind;
    node.store.ensure_peer_node("n2").unwrap();
    let old = node
        .manager
        .check_runtime_choice(Some("n2"), Some(ProviderKind::DigitalOcean))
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
        .check_runtime_choice(Some("n2"), Some(ProviderKind::DigitalOcean))
        .unwrap_err()
        .to_string();
    assert!(
        unoffered.contains("home does not offer digitalocean; it offers kubernetes"),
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
}

/// A repository whose entry says what it needs (#1281): a runtime that
/// gives less is refused with the figure and its key, a start that chose
/// nothing goes to one that fits, and a peer is held to what its hello said.
async fn held_to_what_the_repository_needs(fake: &FakeDo, client_repo: &str) {
    let node = node_with(fake, client_repo, |cfg| {
        cfg.placement.local_limit = None;
        cfg.runtime.podman.memory = "2G".into();
        cfg.runtime.podman.cpu = Some(2.0);
        cfg.repo.push(tracon::config::Repo {
            path: "github.com/needy/repo".into(),
            needs_memory: "6G".into(),
            ..Default::default()
        });
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let offered = node.manager.offered_runtimes();
    assert_eq!(offered[0].runtime, "podman");
    assert_eq!(offered[0].memory_bytes, Some(2 << 30));
    assert_eq!(offered[0].cpu, Some(2.0));
    assert!(offered[0].limits);
    assert!(offered[1].sized_to_fit, "DigitalOcean sizes to the need");

    let (status, body) = node
        .start_with(&repo("needy"), json!({"execute_on": "podman"}))
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    let said = body["error"]["message"].as_str().unwrap_or_default();
    assert!(said.contains("needs 6 GB (`needs_memory`)"), "{body}");
    assert!(
        said.contains("gets 2 GB (`runtime.podman.memory`)"),
        "{body}"
    );

    // Choosing nothing: Podman is passed over for DigitalOcean.
    let (status, body) = node.start_with(&repo("needy"), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sent = body["id"].as_str().unwrap().to_string();
    let placed = node.event(&sent, "placement", 0).await;
    assert_eq!(placed["provider"], "digitalocean", "{placed}");
    assert_eq!(placed["chosen"], "digitalocean", "{placed}");

    // A repository that says nothing is not held.
    let (status, body) = node
        .start_with(&repo("roomy"), json!({"execute_on": "podman"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // What the composer reads.
    let response = node
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/repos/needs?repo=github.com/needy/repo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let needs: Value = serde_json::from_slice(&bytes).unwrap();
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

/// A runtime's `max_sessions` holds with DigitalOcean off and no
/// requirement in play, where `[placement] local_limit` was never read:
/// one session more than it allows is refused, not started (#1282).
async fn full_without_digitalocean(fake: &FakeDo, client_repo: &str) {
    let node = node_with(fake, client_repo, |cfg| {
        cfg.placement.digitalocean = DoMode::Off;
        cfg.placement.local_limit = None;
        cfg.runtime.podman.max_sessions = Some(1);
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

/// A machine short of memory for a session and its check refuses the start
/// with no `max_sessions` and no DigitalOcean, saying the figures; with
/// DigitalOcean on overflow, the session goes there instead.
async fn short_of_memory(fake: &FakeDo, client_repo: &str) {
    const GI: u64 = 1 << 30;
    let short = Fit {
        what: "a session and its checks",
        memory_key: "runtime.podman.memory",
        reserve_key: "runtime.podman.reserve_memory",
        ..tracon::provider::room::machine_fit(3 * GI, GI / 2, 0, 4 * GI)
    };
    *MACHINE_ROOM.lock().unwrap() = Some(short);
    let node = node_with(fake, client_repo, |cfg| {
        cfg.placement.digitalocean = DoMode::Off;
        cfg.placement.local_limit = None;
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let refused = node.start(&repo("placement-short-1")).await;
    let placed = node.event(&refused, "placement", 0).await;
    assert_eq!(placed["decision"], "refuse", "{placed}");
    let said = placed.to_string();
    assert!(said.contains("short of memory"), "{placed}");
    assert!(said.contains("runtime.podman.reserve_memory"), "{placed}");
    let row = node.settled(&refused).await;
    assert_ne!(row.state, "running", "{row:?}");

    *MACHINE_ROOM.lock().unwrap() = Some(short);
    let node = node_with(fake, client_repo, |cfg| {
        cfg.placement.local_limit = None;
    })
    .await;
    node.store.put_node(&node_row(true)).unwrap();
    let moved = node.start(&repo("placement-short-2")).await;
    let placed = node.event(&moved, "placement", 0).await;
    assert_eq!(placed["decision"], "place", "{placed}");
    assert_eq!(placed["provider"], "digitalocean", "{placed}");
    node.event(&moved, "session_started", 0).await;
}

/// `local_limit` counts sessions placed here and still starting: a burst of
/// starts takes exactly the free slots and overflows the rest, and a start
/// that fails after its placement frees its slot. (Run inside the test
/// above: the DigitalOcean runtime is the process's.)
async fn burst_at_the_local_limit(fake: &FakeDo, client_repo: &str) {
    let node = node(fake, client_repo, 2).await;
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
    let mut providers = Vec::new();
    for id in &ids {
        let placed = node.event(id, "placement", 0).await;
        assert_eq!(placed["decision"], "place", "{placed}");
        providers.push(placed["provider"].as_str().unwrap().to_string());
    }
    providers.sort();
    assert_eq!(
        providers,
        ["digitalocean", "digitalocean", "podman", "podman"],
        "two run here, the rest overflow"
    );
    for id in &ids {
        node.event(id, "session_started", 0).await;
    }
}
