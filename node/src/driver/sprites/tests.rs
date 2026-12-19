//! The driver against the stand-in API (`stub`): what it sends, in what
//! order, and what it makes of what comes back.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tracon_sandbox::carrier::Dial;
use tracon_sandbox::inside;
use tracon_sandbox::tls::CertPin;

use super::api::{FixedToken, Token};
use super::stub::{Stub, STUB_TOKEN};
use super::*;
use crate::provider::{Bootstrap, Resources, Shape};
use crate::runner::{Mount, RunKind, RunLabels};

const NODE: &str = "1234abcdef00112233";

fn config(extra: &str) -> Arc<Config> {
    let text = format!(
        "[runtime.sprites]\ncredential = \"sprites\"\nnode_address = \"1.1.1.1:7443\"\n\
         listen = \"127.0.0.1:0\"\n{extra}\n"
    );
    Arc::new(Config::from_toml(&text, std::path::Path::new("node.toml")).unwrap())
}

fn driver_with(stub: &Stub, cfg: &Arc<Config>, token: &str) -> SpritesDriver {
    SpritesDriver::with(
        cfg,
        Options {
            token: Arc::new(FixedToken(Token::new(token))),
            api: stub.url.clone(),
            release_url: format!("{}/releases", stub.url),
            version: "0.80.0".into(),
            node_id: Some(NODE.into()),
            backoff: Duration::from_millis(5),
            meter: Some(Arc::new(crate::store::Store::open_in_memory().unwrap())),
        },
    )
}

fn driver(stub: &Stub, cfg: &Arc<Config>) -> SpritesDriver {
    driver_with(stub, cfg, STUB_TOKEN)
}

fn bootstrap(token: &str) -> Bootstrap {
    Bootstrap {
        run: "tracon-h-s1:run".into(),
        cert_pin: crate::runner::protocol::node_server()
            .unwrap()
            .pin()
            .to_string(),
        token: token.into(),
    }
}

async fn create(d: &SpritesDriver, name: &str, boot: &Bootstrap) -> Result<Handle, ProviderError> {
    let mounts = [
        Mount::at("tracon-workspace-w1", "", "/work", false),
        Mount::at("c", "", "/cache", false),
    ];
    d.create(&CreateSpec {
        harness: "claude",
        name: Some(name),
        image: "ghcr.io/cosmicspork/tracon-sandbox-base@sha256:aa",
        resources: &Resources::default(),
        mounts: &mounts,
        bootstrap: boot,
        labels: &RunLabels::of(RunKind::Session),
        shape: Shape::Session,
    })
    .await
}

fn own(name: &str) -> String {
    format!("tracon-1234abcd-{name}")
}

#[test]
fn a_sprite_is_named_for_the_node_and_the_run() {
    let cfg = config("");
    let d = SpritesDriver::with(
        &cfg,
        Options {
            token: Arc::new(FixedToken(Token::new("t"))),
            api: "http://127.0.0.1:1".into(),
            release_url: "http://127.0.0.1:1".into(),
            version: "0.80.0".into(),
            node_id: Some(NODE.into()),
            backoff: Duration::from_millis(1),
            meter: None,
        },
    );
    assert_eq!(d.own_prefix().unwrap(), "tracon-1234abcd-");
    assert_eq!(d.sprite_name("tracon-h-abc").unwrap(), own("h-abc"));
    // Not a sprite's name as it stands: a digest of it.
    let long = format!("tracon-h-{}", "a".repeat(80));
    let named = d.sprite_name(&long).unwrap();
    assert!(
        named.starts_with("tracon-1234abcd-x") && named.len() == 33,
        "{named}"
    );
    assert_eq!(d.sprite_name(&long).unwrap(), named);
    assert!(d
        .sprite_name("tracon-h-A--b")
        .unwrap()
        .starts_with("tracon-1234abcd-x"));
    // A handle it gave is kept as it is.
    assert_eq!(d.named(&Handle(own("h-abc"))).unwrap(), own("h-abc"));
}

/// The whole start, as the live API was seen to take it: made with
/// auto-idle off and no labels, the bundle fetched and checked as root,
/// the network closed to the node's address alone and read back, and only
/// then the token sent in and the supervisor started as a service.
#[tokio::test]
async fn a_start_makes_the_sprite_the_way_the_api_takes_it() {
    let stub = Stub::start().await;
    let cfg = config("memory = \"2G\"\ncpu = 1");
    let d = driver(&stub, &cfg);
    let handle = create(&d, "tracon-h-s1", &bootstrap("run-token-1"))
        .await
        .unwrap();
    assert_eq!(handle.0, own("h-s1"));

    let seen = stub.seen();
    assert!(seen
        .iter()
        .all(|s| s.authorized && s.version.as_deref() == Some(api::API_VERSION)));
    let order: Vec<String> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path.replace(&own("h-s1"), "S")))
        .collect();
    assert_eq!(
        order,
        [
            "DELETE /v1/sprites/S",
            "POST /v1/sprites",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/policy/network",
            "GET /v1/sprites/S/policy/network",
            "POST /v1/sprites/S/start",
            "POST /v1/sprites/S/exec",
            "PUT /v1/sprites/S/services/tracon-sandbox",
        ]
    );
    let made = &seen[1].body;
    assert_eq!(made["name"], own("h-s1"));
    assert_eq!(made["start"], true);
    assert_eq!(made["config"]["auto_idle"], false);
    assert_eq!(made["config"]["max_cpus"], 1);
    assert_eq!(made["config"]["max_ram_gb"], 2);
    assert_eq!(
        made["config"]["image_url"],
        "ghcr.io/cosmicspork/tracon-sandbox-base@sha256:aa"
    );
    assert!(made.get("labels").is_none());

    let install = &seen[3].body;
    assert_eq!(install["user"], "root");
    assert_eq!(
        install["env"]["TRACON_BUNDLE_URL"],
        format!(
            "{}/releases/v0.80.0/tracon-bundle-0.80.0-amd64.tar.gz",
            stub.url
        )
    );
    assert_eq!(install["env"]["TRACON_BUNDLE_SHA256"], "ab".repeat(32));
    assert!(install["env"].get("TRACON_TOKEN").is_none());

    // Address rules only: never a domain rule.
    let policy = &seen[4].body;
    assert_eq!(
        policy,
        &json!({"rules": [{"address": "1.1.1.1", "protocol": "tcp", "port": 7443}]})
    );

    let prepare = &seen[7].body;
    assert_eq!(prepare["user"], "root");
    assert_eq!(prepare["env"]["TRACON_TOKEN"], "run-token-1");
    assert_eq!(prepare["env"]["TRACON_UID"], "1001");
    assert_eq!(
        prepare["env"]["TRACON_DIRS"],
        "/home/harness\n/work\n/cache"
    );

    let service = &stub.sprite(&own("h-s1")).unwrap().services["tracon-sandbox"];
    assert_eq!(service["restart"], "never");
    assert_eq!(
        service["process"]["argv"],
        json!(["/opt/tracon/bin/tracon-sandbox"])
    );
    let env = &service["process"]["env"];
    assert_eq!(env["TRACON_SANDBOX_ADDR"], "1.1.1.1:7443");
    assert_eq!(env["TRACON_SANDBOX_SERVER_NAME"], "tracon-node");
    assert_eq!(env["TRACON_SANDBOX_TOKEN_FILE"], "/run/tracon/token");
    assert!(!service.to_string().contains("run-token-1"));
}

/// Every process in a sprite inherits its supervisor's environment, the
/// service's, and a sprite has none of the node's own: the harness's home
/// and proxies are there, and its `NO_PROXY` keeps the gateway at loopback
/// direct under a session's egress grant, which sets only the proxy
/// variables. The supervisor dials the hub directly all the same.
#[tokio::test]
async fn the_harness_in_a_sprite_reaches_the_gateway_directly() {
    let stub = Stub::start().await;
    let cfg = config("");
    let d = driver(&stub, &cfg);
    create(&d, "tracon-h-s1", &bootstrap("run-token-1"))
        .await
        .unwrap();
    let service = &stub.sprite(&own("h-s1")).unwrap().services["tracon-sandbox"];
    let env: std::collections::BTreeMap<String, String> = service["process"]["env"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    let gateway = cfg.gateway.forward_port;
    assert_eq!(env["HOME"], crate::sandbox_images::HOME);
    assert_eq!(
        env["CLAUDE_CONFIG_DIR"],
        format!("{}/.claude", crate::sandbox_images::HOME)
    );
    assert_eq!(
        env["HTTPS_PROXY"],
        format!("http://{GATEWAY_HOST}:{}", cfg.gateway.proxy_port)
    );

    // The harness as a session starts it: under an egress grant.
    let grant = crate::boundary::EgressGrant::new(
        d.egress_server().unwrap(),
        "session".into(),
        "secret".into(),
        || {},
    );
    let mut harness = env.clone();
    harness.extend(grant.env().iter().cloned());
    assert_eq!(harness["HTTPS_PROXY"], grant.url());
    for name in ["NO_PROXY", "no_proxy"] {
        assert!(
            tracon_sandbox::carrier::websocket::bypasses(&harness[name], GATEWAY_HOST, gateway),
            "{name} {:?}",
            harness[name]
        );
    }

    let relay = tracon_sandbox::carrier::websocket::RelayUrl::from_env(
        "wss://hub.example.com/v0/relay/connect",
        |name| env.get(name).cloned(),
    )
    .unwrap();
    assert_eq!(relay.proxy(), None);
}

#[tokio::test]
async fn the_sprite_that_dials_back_is_the_run_and_the_user_is_held() {
    let stub = Stub::start().await;
    let me = std::fs::metadata("/proc/self").map(|m| {
        use std::os::unix::fs::MetadataExt as _;
        (m.uid(), m.gid())
    });
    let (uid, gid) = me.unwrap();
    stub.with(|inner| inner.uid = (uid, gid));
    let cfg = config("");
    let d = driver(&stub, &cfg);
    let server = crate::runner::protocol::node_server().unwrap();
    let run = "tracon-h-s2:run";
    let token = server.tokens().issue(run.to_string());
    let boot = Bootstrap {
        run: run.into(),
        cert_pin: server.pin().to_string(),
        token: token.clone(),
    };
    let handle = create(&d, "tracon-h-s2", &boot).await.unwrap();
    // The sprite's supervisor, as its service would run it, dialling the
    // node's listener.
    let listen = d.listening_on().unwrap();
    let pin = CertPin::parse(&boot.cert_pin).unwrap();
    let supervisor = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _ = runtime.block_on(inside::run(inside::Config::new(
            Dial::Tcp(listen.to_string()),
            pin,
            token,
        )));
        runtime.shutdown_timeout(Duration::from_secs(1));
    });
    let conn = d
        .connect(&handle, &server, Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(conn.run(), run);
    assert!(d
        .connect(&handle, &server, Duration::from_secs(1))
        .await
        .is_err());
    d.reattach(&handle, &server, &conn).await.unwrap();
    d.destroy(&handle).await.unwrap();
    drop(conn);
    server.tokens().revoke(run);
    let _ = supervisor;
}

#[tokio::test]
async fn a_sprite_that_never_dials_is_named_with_where_it_dials() {
    let stub = Stub::start().await;
    let cfg = config("");
    let d = driver(&stub, &cfg);
    let server = crate::runner::protocol::node_server().unwrap();
    let handle = create(&d, "tracon-h-s3", &bootstrap("t3")).await.unwrap();
    let Err(error) = d
        .connect(&handle, &server, Duration::from_millis(200))
        .await
    else {
        panic!("connected");
    };
    let error = error.to_string();
    assert!(
        error.contains("did not connect to the node within"),
        "{error}"
    );
    assert!(error.contains("1.1.1.1:7443"), "{error}");
    assert!(error.contains("runtime.sprites.listen"), "{error}");
}

/// A policy that reads back otherwise (a rule the node did not write) is
/// a boundary not held: the sprite goes before any token is sent.
#[tokio::test]
async fn a_policy_read_back_otherwise_removes_the_sprite_before_the_token() {
    let stub = Stub::start().await;
    stub.with(|inner| {
        inner.extra_rule = Some(json!({"domain": "*.github.com", "action": "allow"}))
    });
    let cfg = config("");
    let d = driver(&stub, &cfg);
    let error = create(&d, "tracon-h-s4", &bootstrap("secret-run-token"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("network policy read back as"), "{error}");
    assert!(stub.names().is_empty(), "{:?}", stub.names());
    assert!(stub.calls("/services/").is_empty());
    assert!(!stub
        .seen()
        .iter()
        .any(|s| s.body.to_string().contains("secret-run-token")));
}

#[tokio::test]
async fn a_runtime_socket_in_the_sprite_refuses_it() {
    let stub = Stub::start().await;
    stub.with(|inner| {
        inner.exec_fails.push((
            "docker.sock".into(),
            3,
            "a container runtime's socket is at /var/run/docker.sock".into(),
        ))
    });
    let cfg = config("");
    let d = driver(&stub, &cfg);
    let error = create(&d, "tracon-h-s5", &bootstrap("t5"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("/var/run/docker.sock"), "{error}");
    assert!(stub.names().is_empty());
}

#[tokio::test]
async fn a_spend_limit_is_set_or_the_sprite_is_refused() {
    let stub = Stub::start().await;
    let cfg = config("spend_limit_usd = 1.5");
    let d = driver(&stub, &cfg);
    create(&d, "tracon-h-s6", &bootstrap("t6")).await.unwrap();
    assert_eq!(stub.sprite(&own("h-s6")).unwrap().spend_cents, Some(150));

    stub.with(|inner| inner.refuse_spend_limit = true);
    let error = create(&d, "tracon-h-s7", &bootstrap("t7"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("runtime.sprites.spend_limit_usd could not be set"),
        "{error}"
    );
    assert!(stub.sprite(&own("h-s7")).is_none());
}

/// A token restricted to a name prefix may not choose an image: the
/// refusal says what to set, and `image = "sprites"` names none.
#[tokio::test]
async fn sprites_own_image_is_used_when_the_token_may_not_choose() {
    let stub = Stub::start().await;
    stub.with(|inner| inner.refuse_image = true);
    let d = driver(&stub, &config(""));
    let error = create(&d, "tracon-h-s8", &bootstrap("t8"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("runtime.sprites.image = \"sprites\""),
        "{error}"
    );

    let d = driver(&stub, &config("image = \"sprites\""));
    let handle = create(&d, "tracon-h-s8", &bootstrap("t8")).await.unwrap();
    let made = stub
        .seen()
        .into_iter()
        .rfind(|s| s.method == "POST" && s.path == "/v1/sprites")
        .unwrap();
    assert!(made.body["config"].get("image_url").is_none());
    // Not an image the node named: the observed identity, the promise the
    // checks and placement read, and what a session reports all say so.
    let observed = d.observe(&handle).await.unwrap();
    assert_eq!(
        observed.image.unwrap(),
        ImageIdentity::Provider {
            image: "sprites".into()
        }
    );
    assert_eq!(
        observed.isolation.unwrap().image_identity,
        ImageIdentityKind::Provider
    );
    let cfg = config("image = \"sprites\"");
    assert_eq!(
        DESCRIBED.capabilities_in(&cfg).image_identity,
        ImageIdentityKind::Provider
    );
    assert_eq!(
        d.own_image(),
        Some(("sprites".to_string(), SPRITES_IMAGE_SOURCE))
    );
    let required = crate::provider::requirements::Requirements {
        image_identity: Some(vec![ImageIdentityKind::Exact]),
        ..Default::default()
    };
    assert!(required.check(&DESCRIBED.capabilities_in(&cfg)).is_err());

    // The node's own base, by digest: exact, and nothing of the runtime's.
    let node_image = config("");
    assert_eq!(
        DESCRIBED.capabilities_in(&node_image).image_identity,
        ImageIdentityKind::Exact
    );
    assert!(required
        .check(&DESCRIBED.capabilities_in(&node_image))
        .is_ok());
    assert_eq!(driver(&stub, &node_image).own_image(), None);
    // Nor is a sprite a probe's to make: the running node's deep check is.
    assert!(d.probe_refused().unwrap().contains("check-boundary --deep"));
}

/// Where every sprite runs Sprites' own image, the base is pinned as
/// configured, its registry never asked for an image no sprite runs.
#[tokio::test]
async fn the_base_is_not_looked_up_for_sprites_own_image() {
    let stub = Stub::start().await;
    let mut cfg = (*config("image = \"sprites\"")).clone();
    cfg.sandbox.base_image = Some("registry.invalid/never/asked:1".into());
    let cfg = Arc::new(cfg);
    let d = driver(&stub, &cfg);
    crate::sandbox_images::unpin_for_test();
    assert!(d.converge(&cfg, false).await.unwrap());
    assert_eq!(
        crate::sandbox_images::active_base().as_deref(),
        Some(cfg.sandbox.base_image_ref().as_str())
    );
    crate::sandbox_images::unpin_for_test();
}

#[tokio::test]
async fn an_image_only_this_node_holds_is_refused() {
    let stub = Stub::start().await;
    let d = driver(&stub, &config(""));
    let mounts = [];
    let error = d
        .create(&CreateSpec {
            harness: "claude",
            name: Some("tracon-h-s9"),
            image: "localhost/tracon-repo-x:1",
            resources: &Resources::default(),
            mounts: &mounts,
            bootstrap: &bootstrap("t9"),
            labels: &RunLabels::of(RunKind::Session),
            shape: Shape::Session,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            ProviderError::Refused {
                reason: "unsuitable",
                ..
            }
        ),
        "{error}"
    );
    assert!(stub.calls("POST /v1/sprites").is_empty());
}

#[tokio::test]
async fn status_capacity_and_removal_read_only_this_nodes_sprites() {
    let stub = Stub::start().await;
    let cfg = config("max_sessions = 3");
    let d = driver(&stub, &cfg);
    stub.add(&own("h-a"), "running", 1);
    stub.add(&own("h-b"), "suspended", 1);
    stub.add(&own("h-c"), "cold", 1);
    stub.add("tracon-ffffffff-h-z", "running", 1);
    stub.add("other-h-z", "running", 1);
    for (name, status) in [
        ("h-a", Status::Running),
        ("h-b", Status::Paused),
        ("h-c", Status::Lost),
        ("h-gone", Status::Lost),
    ] {
        assert_eq!(
            d.status(&Handle(own(name))).await.unwrap(),
            status,
            "{name}"
        );
    }
    // A name the node gave, not yet a sprite's, reads the same.
    assert_eq!(
        d.status(&Handle("tracon-h-a".into())).await.unwrap(),
        Status::Running
    );
    assert_eq!(
        d.capacity().await.unwrap(),
        Capacity {
            running: 3,
            limit: Some(3)
        }
    );
    assert!(stub
        .calls("GET /v1/sprites")
        .iter()
        .any(|s| s.query.contains("prefix=tracon-1234abcd-")));
    d.destroy(&Handle(own("h-a"))).await.unwrap();
    d.destroy(&Handle(own("h-a"))).await.unwrap();
    // `reconcile` names the node's container name.
    d.reclaim(&["tracon-h-b".into()]).await;
    assert_eq!(
        stub.names(),
        [
            "other-h-z".to_string(),
            own("h-c"),
            "tracon-ffffffff-h-z".into()
        ]
    );
}

#[tokio::test]
async fn put_away_suspends_and_bring_back_resumes() {
    let stub = Stub::start().await;
    let d = driver(&stub, &config(""));
    stub.add(&own("h-p"), "running", 1);
    let handle = Handle(own("h-p"));
    let away = Driver::put_away(&d).unwrap();
    assert_eq!(
        away.keeps(),
        Kept::Everything {
            frees: Frees::CpuAndMemory
        }
    );
    away.put_away(&handle).await.unwrap();
    assert_eq!(d.status(&handle).await.unwrap(), Status::Paused);
    away.bring_back(&handle).await.unwrap();
    assert_eq!(d.status(&handle).await.unwrap(), Status::Running);

    // Stopped without its memory: not put away, so the session releases it.
    stub.with(|inner| inner.suspend_reason = Some("network_policy".into()));
    let error = away.put_away(&handle).await.unwrap_err().to_string();
    assert!(error.contains("without keeping its memory"), "{error}");
    assert!(error.contains("network_policy"), "{error}");
}

#[tokio::test]
async fn a_rate_limit_or_a_server_error_is_waited_out_where_it_is_safe() {
    let stub = Stub::start().await;
    let d = driver(&stub, &config(""));
    stub.add(&own("h-r"), "running", 1);
    stub.queue(
        "/v1/sprites",
        429,
        Some(0),
        r#"{"error":{"code":"rate_limited","message":"slow down"}}"#,
    );
    stub.queue("/v1/sprites", 503, None, "unavailable");
    assert_eq!(d.list_own().await.unwrap().len(), 1);
    assert_eq!(stub.calls("GET /v1/sprites").len(), 3);

    // A command is not run twice.
    stub.queue("/exec", 502, None, "bad gateway");
    let error = d
        .api()
        .exec(
            &own("h-r"),
            &Exec {
                argv: vec!["true".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(502));
    assert_eq!(stub.calls("/exec").len(), 1);

    // Past every attempt, the rate limit is the error.
    for _ in 0..4 {
        stub.queue(
            "/v1/sprites/",
            429,
            Some(0),
            r#"{"error":"rate_limited","code":"rate_limited"}"#,
        );
    }
    let error = d.status(&Handle(own("h-r"))).await.unwrap_err().to_string();
    assert!(error.contains("429 rate_limited"), "{error}");
}

/// A shared buffer the log is written into.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A refused token leaves the runtime unhealthy with a message that says
/// which credential to replace, and the token is in no error and no log
/// line, even where the API echoes it.
#[tokio::test]
async fn a_refused_token_is_named_by_its_credential_and_never_shown() {
    let stub = Stub::start().await;
    let wrong = "wrong-token-ZZZZ9999";
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(log.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let cfg = config("");
    let d = driver_with(&stub, &cfg, wrong);
    let report = d.check(&cfg, false).await;
    let runtime = &report.checks[0];
    assert!(!runtime.ok);
    assert!(runtime.detail.contains("401"), "{}", runtime.detail);
    assert!(
        runtime.detail.contains("credential sprites"),
        "{}",
        runtime.detail
    );
    assert!(report.checks[1..].iter().all(|c| !c.ok));

    // An API that echoes what it was sent, on an error and a retry.
    stub.with(|inner| inner.token = wrong.into());
    stub.queue(
        "/v1/sprites",
        500,
        None,
        &format!("{{\"error\":\"bad header Bearer {wrong}\"}}"),
    );
    stub.queue(
        "/v1/sprites",
        500,
        None,
        &format!("{{\"error\":\"bad header Bearer {wrong}\"}}"),
    );
    stub.queue(
        "/v1/sprites",
        500,
        None,
        &format!("{{\"error\":\"bad header Bearer {wrong}\"}}"),
    );
    stub.queue(
        "/v1/sprites",
        500,
        None,
        &format!("{{\"error\":\"bad header Bearer {wrong}\"}}"),
    );
    let error = d.list_own().await.unwrap_err().to_string();
    assert!(error.contains("bad header Bearer <token>"), "{error}");
    let errors = [error, runtime.detail.clone()];
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    for text in errors.iter().chain([&logged]) {
        assert!(!text.contains(wrong), "the token leaked: {text}");
    }
}

#[tokio::test]
async fn the_check_names_what_to_set() {
    let stub = Stub::start().await;
    let text = "[runtime.sprites]\ncredential = \"sprites\"\nlisten = \"127.0.0.1:0\"\n";
    let cfg = Arc::new(Config::from_toml(text, std::path::Path::new("node.toml")).unwrap());
    let d = driver(&stub, &cfg);
    let report = d.check(&cfg, false).await;
    assert!(!report.checks[0].ok);
    assert!(
        report.checks[0]
            .detail
            .starts_with("runtime.sprites.node_address is not set"),
        "{}",
        report.checks[0].detail
    );

    let cfg = config("");
    let d = driver(&stub, &cfg);
    stub.add(&own("h-a"), "running", 1);
    let report = d.check(&cfg, false).await;
    assert!(report.checks.iter().all(|c| c.ok), "{report:?}");
    assert!(
        report.checks[0].detail.contains("1 of this node's sprites"),
        "{}",
        report.checks[0].detail
    );
    assert!(
        report.checks[3].detail.contains("tcp 1.1.1.1:7443"),
        "{}",
        report.checks[3].detail
    );

    let cfg = config("relay = true");
    let mut changed = (*cfg).clone();
    table::settings_mut(&mut changed).node_address.clear();
    let cfg = Arc::new(changed);
    let report = driver(&stub, &cfg).check(&cfg, false).await;
    assert!(
        report.checks[0].detail.contains("[mesh.sandbox_relay]"),
        "{}",
        report.checks[0].detail
    );
}

#[tokio::test]
async fn the_deep_check_probes_a_sprite_and_removes_it() {
    let stub = Stub::start().await;
    let cfg = config("");
    let d = driver(&stub, &cfg);
    let report = d.check(&cfg, true).await;
    let egress = report
        .checks
        .iter()
        .find(|c| c.id == CheckId::Egress)
        .unwrap();
    assert!(egress.ok, "{}", egress.detail);
    assert!(stub.names().is_empty());
    let probe = stub
        .seen()
        .into_iter()
        .find(|s| s.method == "POST" && s.path == "/v1/sprites")
        .unwrap();
    assert!(probe.body["name"]
        .as_str()
        .unwrap()
        .starts_with("tracon-1234abcd-probe-"));

    stub.with(|inner| inner.exec_fails.push(("1.1.1.1".into(), 1, String::new())));
    let report = d.check(&cfg, true).await;
    let egress = report.checks.iter().find(|c| c.id == CheckId::Egress);
    let egress = egress.unwrap_or_else(|| panic!("{report:?}"));
    assert!(!egress.ok);
    assert!(stub.names().is_empty());
}

/// Through the hub relay with no address of the node's own, a sprite's
/// policy allows the hub's addresses, which a hub behind a CDN shares: the
/// route is not the node's alone, and nothing says it is.
#[test]
fn a_route_through_the_hubs_addresses_is_unverified() {
    let relayed = Config::from_toml(
        "[runtime.sprites]\ncredential = \"sprites\"\nrelay = true\nlisten = \"127.0.0.1:0\"\n\
         [mesh.sandbox_relay]\nenabled = true\ntarget = \"127.0.0.1:0\"\n",
        std::path::Path::new("node.toml"),
    )
    .unwrap();
    assert!(through_shared_addresses(table::settings(&relayed)));
    assert_eq!(DESCRIBED.capabilities_in(&relayed).route, Route::Unverified);
    let required = crate::provider::requirements::Requirements {
        route: Some(vec![Route::NodeOnly]),
        ..Default::default()
    };
    assert!(required
        .check(&DESCRIBED.capabilities_in(&relayed))
        .is_err());
    // The relay with an address of the node's own, or the address alone,
    // is the node's route.
    for direct in [config("relay = true"), config("")] {
        assert!(!through_shared_addresses(table::settings(&direct)));
        assert_eq!(DESCRIBED.capabilities_in(&direct).route, Route::NodeOnly);
        assert!(required.check(&DESCRIBED.capabilities_in(&direct)).is_ok());
    }
}

#[tokio::test]
async fn observe_reads_the_policy_back() {
    let stub = Stub::start().await;
    let d = driver(&stub, &config(""));
    let handle = create(&d, "tracon-h-o", &bootstrap("to")).await.unwrap();
    let observed = d.observe(&handle).await.unwrap();
    let caps = observed.isolation.unwrap();
    assert_eq!((caps.route, caps.dns), (Route::NodeOnly, Dns::None));
    assert_eq!(observed.network.unwrap().destinations, ["tcp 1.1.1.1:7443"]);
    assert_eq!(
        observed.image.unwrap(),
        ImageIdentity::Exact {
            digest: "ghcr.io/cosmicspork/tracon-sandbox-base@sha256:aa".into()
        }
    );

    stub.with(|inner| {
        inner.extra_rule = Some(json!({"address": "8.8.8.8", "protocol": "tcp", "port": 443}))
    });
    let caps = d.observe(&handle).await.unwrap().isolation.unwrap();
    assert_eq!(caps.route, Route::Unverified);
    let _: Value = Value::Null;
}

use crate::boundary::CheckId;

#[tokio::test]
async fn each_sprite_is_metered_from_its_start_until_it_is_gone() {
    let stub = Stub::start().await;
    let cfg = config("memory = \"4G\"\ncpu = 2");
    let d = driver(&stub, &cfg);
    let a = create(&d, "tracon-h-m1", &bootstrap("tok-a"))
        .await
        .unwrap();
    let b = create(&d, "tracon-h-m2", &bootstrap("tok-b"))
        .await
        .unwrap();
    let store = d.meter().unwrap();
    let running = store.running_sandboxes("sprites").unwrap();
    assert_eq!(running.len(), 2);
    for row in &running {
        assert_eq!(row.size.as_deref(), Some("2cpu-4gb"));
        assert_eq!(row.kind, "session");
        // 2 CPUs and 4 GB at Fly's listed rates.
        assert!((row.price_per_hour_usd.unwrap() - 0.1645).abs() < 1e-9);
    }
    d.destroy(&a).await.unwrap();
    // Removed behind the node's back: the next list ends it.
    stub.with(|inner| inner.sprites.remove(&b.0));
    tokio::time::sleep(Duration::from_millis(5)).await;
    d.capacity().await.unwrap();
    assert!(store.running_sandboxes("sprites").unwrap().is_empty());
    let mut ended: Vec<(String, String)> = store
        .sandboxes_between(0, None, None)
        .unwrap()
        .into_iter()
        .map(|r| (r.name.unwrap(), r.end_reason.unwrap()))
        .collect();
    ended.sort();
    assert_eq!(
        ended,
        [
            (own("h-m1"), "destroyed".to_string()),
            (own("h-m2"), "gone".to_string())
        ]
    );
}

#[tokio::test]
async fn gc_is_offered_this_nodes_sprites_with_the_session_each_is_for() {
    use crate::driver::Leftovers;
    let stub = Stub::start().await;
    let cfg = config("");
    let d = driver(&stub, &cfg);
    stub.add(&own("h-open"), "running", 5);
    stub.add(&own("h-gone"), "suspended", 6);
    stub.add("tracon-ffffffff-h-other", "running", 7);
    let open = ["tracon-h-open".to_string(), "tracon-h-never".to_string()]
        .into_iter()
        .collect();
    let mut held = d.held(&open).await.unwrap();
    held.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        held,
        [
            crate::driver::HeldSandbox {
                name: own("h-gone"),
                for_session: None,
                created_ms: Some(6),
            },
            crate::driver::HeldSandbox {
                name: own("h-open"),
                for_session: Some("tracon-h-open".into()),
                created_ms: Some(5),
            },
        ]
    );
    d.remove(&own("h-gone")).await.unwrap();
    d.remove(&own("h-gone")).await.unwrap();
    assert_eq!(
        stub.names(),
        [own("h-open"), "tracon-ffffffff-h-other".to_string()]
    );
}
