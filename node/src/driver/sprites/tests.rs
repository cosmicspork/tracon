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
        "[runtime.sprites]\ncredential = \"sprites\"\ndial = \"out\"\n\
         node_address = \"1.1.1.1:7443\"\nlisten = \"127.0.0.1:0\"\n{extra}\n"
    );
    Arc::new(Config::from_toml(&text, std::path::Path::new("node.toml")).unwrap())
}

fn driver_with(stub: &Stub, cfg: &Arc<Config>, token: &str) -> SpritesDriver {
    driver_of(stub, cfg, token, "0.80.0", false)
}

/// A driver whose build is release `version` as published, or not.
fn driver_of(
    stub: &Stub,
    cfg: &Arc<Config>,
    token: &str,
    version: &str,
    published: bool,
) -> SpritesDriver {
    SpritesDriver::with(
        cfg,
        Options {
            token: Arc::new(FixedToken(Token::new(token))),
            api: stub.url.clone(),
            release_url: format!("{}/releases", stub.url),
            version: version.into(),
            published,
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
            published: true,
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
    let text = "[runtime.sprites]\ncredential = \"sprites\"\ndial = \"out\"\n\
                listen = \"127.0.0.1:0\"\n";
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
        "[runtime.sprites]\ncredential = \"sprites\"\ndial = \"out\"\nrelay = true\n\
         listen = \"127.0.0.1:0\"\n[mesh.sandbox_relay]\nenabled = true\ntarget = \"127.0.0.1:0\"\n",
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
    stub.add(&own("h-over"), "running", 8);
    stub.add("tracon-ffffffff-h-other", "running", 7);
    let open = ["tracon-h-open".to_string(), "tracon-h-never".to_string()]
        .into_iter()
        .collect();
    let closed = ["tracon-h-over".to_string()].into_iter().collect();
    let mut held = d.held(&open, &closed).await.unwrap();
    held.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        held,
        [
            crate::driver::HeldSandbox {
                name: own("h-gone"),
                for_session: None,
                closed_session: None,
                created_ms: Some(6),
            },
            crate::driver::HeldSandbox {
                name: own("h-open"),
                for_session: Some("tracon-h-open".into()),
                closed_session: None,
                created_ms: Some(5),
            },
            crate::driver::HeldSandbox {
                name: own("h-over"),
                for_session: None,
                closed_session: Some("tracon-h-over".into()),
                created_ms: Some(8),
            },
        ]
    );
    d.remove(&own("h-over")).await.unwrap();
    d.remove(&own("h-gone")).await.unwrap();
    d.remove(&own("h-gone")).await.unwrap();
    assert_eq!(
        stub.names(),
        [own("h-open"), "tracon-ffffffff-h-other".to_string()]
    );
}

// ---- Dialling in (`dial = "in"`, the default) ----

/// A linux/amd64 bundle as a release unpacks one, in a directory the test
/// keeps.
fn bundle_dir() -> tempfile::TempDir {
    use sha2::Digest as _;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("bin")).unwrap();
    let supervisor = b"#!/bin/sh\necho the supervisor\n".repeat(1000);
    std::fs::write(dir.path().join("bin/tracon-sandbox"), &supervisor).unwrap();
    let manifest = json!({
        "schema": 1,
        "version": "0.80.0",
        "arch": "amd64",
        "components": {
            "tracon-sandbox": {
                "path": "bin/tracon-sandbox",
                "version": "0.80.0",
                "sha256": hex::encode(sha2::Sha256::digest(&supervisor)),
            }
        }
    });
    std::fs::write(dir.path().join("manifest.json"), manifest.to_string()).unwrap();
    dir
}

/// A node that connects in to its sprites, giving them the bundle at
/// `bundle`.
fn config_in(bundle: &std::path::Path, extra: &str) -> Arc<Config> {
    let text = format!(
        "[sandbox]\nbundle = {:?}\n[runtime.sprites]\ncredential = \"sprites\"\n{extra}\n",
        bundle.display().to_string()
    );
    Arc::new(Config::from_toml(&text, std::path::Path::new("node.toml")).unwrap())
}

/// The whole start, connecting in: the network closed to everything and
/// read back before anything else goes in, the bundle written in and its
/// digest checked inside before anything from it runs, and only then the
/// token and the supervisor, listening, with nothing of the node's to
/// dial.
#[tokio::test]
async fn a_sprite_connected_in_to_is_closed_before_anything_goes_in() {
    let stub = Stub::start().await;
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver(&stub, &cfg);
    let handle = create(&d, "tracon-h-i1", &bootstrap("run-token-in"))
        .await
        .unwrap();
    assert_eq!(handle.0, own("h-i1"));
    let seen = stub.seen();
    let order: Vec<String> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path.replace(&own("h-i1"), "S")))
        .collect();
    assert_eq!(
        order,
        [
            "DELETE /v1/sprites/S",
            "POST /v1/sprites",
            "POST /v1/sprites/S/policy/network",
            "GET /v1/sprites/S/policy/network",
            "POST /v1/sprites/S/start",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "PUT /v1/sprites/S/fs/write",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "PUT /v1/sprites/S/services/tracon-sandbox",
        ]
    );
    assert_eq!(
        seen[2].body,
        json!({"rules": [{"domain": "*", "action": "deny"}]})
    );
    // Nothing secret before the policy was read back.
    for before in &seen[..4] {
        assert!(!before.body.to_string().contains("run-token-in"));
    }
    assert!(seen[6].body["argv"][2]
        .as_str()
        .unwrap()
        .contains("docker.sock"));
    assert!(seen[7].query.contains("part-00000"), "{}", seen[7].query);

    // The digest the install checked is the packed bundle's, which the
    // stand-in joined from what was written.
    let packed = d.packed().await.unwrap();
    let install = &seen[8].body;
    assert_eq!(install["user"], "root");
    assert_eq!(install["env"]["TRACON_BUNDLE_SHA256"], packed.sha256);
    assert_eq!(install["env"]["TRACON_BUNDLE_PARTS"], "1");
    assert!(install["env"].get("TRACON_TOKEN").is_none());
    let sprite = stub.sprite(&own("h-i1")).unwrap();
    assert_eq!(sprite.installed.as_deref(), Some(packed.sha256.as_str()));

    let prepare = &seen[9].body;
    assert_eq!(prepare["env"]["TRACON_TOKEN"], "run-token-in");
    assert_eq!(prepare["env"]["TRACON_HOSTS"], "");

    let service = &sprite.services["tracon-sandbox"];
    let env = &service["process"]["env"];
    assert_eq!(env["TRACON_SANDBOX_LISTEN"], opener::SOCKET);
    assert_eq!(env["TRACON_SANDBOX_TOKEN_FILE"], "/run/tracon/token");
    for dial in [
        "TRACON_SANDBOX_ADDR",
        "TRACON_SANDBOX_RELAY",
        "TRACON_SANDBOX_SERVER_NAME",
        "TRACON_SANDBOX_NO_PROXY",
    ] {
        assert!(env.get(dial).is_none(), "{dial}: {env}");
    }
    assert!(!service.to_string().contains("run-token-in"));
    // The node listens for nothing.
    assert!(d.listening_on().is_none());
}

/// A bundle that arrives otherwise than it was sent is never unpacked, and
/// the sprite goes before the run's token is sent.
#[tokio::test]
async fn a_bundle_that_arrives_otherwise_is_never_run() {
    let stub = Stub::start().await;
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver(&stub, &cfg);
    stub.queue("/fs/write", 200, None, "{}");
    // The queued answer stands for a write that did not land: the install
    // finds a part missing.
    let error = create(&d, "tracon-h-i2", &bootstrap("secret-in"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("0 of 1 parts arrived"), "{error}");
    assert!(stub.names().is_empty(), "{:?}", stub.names());
    assert!(stub.calls("/services/").is_empty());
    assert!(!stub
        .seen()
        .iter()
        .any(|s| s.body.to_string().contains("secret-in")));

    // One whose bytes changed on the way fails its digest.
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver(&stub, &cfg);
    let packed = d.packed().await.unwrap();
    stub.with(|inner| {
        inner.exec_fails.push((
            "TRACON_BUNDLE_PARTS".into(),
            1,
            "bundle.tar.gz: FAILED".into(),
        ))
    });
    let error = create(&d, "tracon-h-i3", &bootstrap("secret-in"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("FAILED"), "{error}");
    assert!(stub.names().is_empty());
    assert!(!packed.sha256.is_empty());
}

/// Dialling in, a policy that reads back as anything but the one deny rule
/// removes the sprite before the bundle or the token goes in; and no
/// policy is ever set empty, which would open the sprite's network.
#[tokio::test]
async fn a_deny_rule_read_back_otherwise_removes_the_sprite_and_none_is_ever_empty() {
    let stub = Stub::start().await;
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver(&stub, &cfg);
    stub.with(|inner| {
        inner.extra_rule = Some(json!({"domain": "*.github.com", "action": "allow"}))
    });
    let error = create(&d, "tracon-h-i4", &bootstrap("secret-in"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("network policy read back as"), "{error}");
    assert!(error.contains("deny every domain"), "{error}");
    assert!(stub.names().is_empty());
    assert!(stub.calls("/fs/write").is_empty());
    assert!(!stub
        .seen()
        .iter()
        .any(|s| s.body.to_string().contains("secret-in")));

    // A deny rule with anything more is not the deny rule.
    assert!(
        api::PolicyRule::read(json!({"domain": "*", "action": "deny", "methods": ["GET"]}))
            .is_err()
    );
    assert_eq!(
        api::PolicyRule::read(json!({"action": "deny", "domain": "*"})),
        Ok(api::PolicyRule::DenyAll)
    );

    stub.add(&own("h-e"), "running", 1);
    let before = stub.calls("/policy/network").len();
    let error = d.api().set_policy(&own("h-e"), &[]).await.unwrap_err();
    assert!(error.to_string().contains("never set"), "{error}");
    assert_eq!(stub.calls("/policy/network").len(), before);
}

/// The opener: its stream is the exec's stdin and stdout; a connection
/// that ends without the command's exit has its session killed; and while
/// the sprite is put away nothing is opened, since an exec would start it.
#[tokio::test]
async fn the_opener_kills_what_it_leaves_and_opens_nothing_while_put_away() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tracon_sandbox::node::Opener as _;
    let stub = Stub::start().await;
    let d = driver(&stub, &config(""));
    stub.add(&own("h-o"), "running", 1);
    let opener = opener::SpritesOpener::new(d.api().clone(), &own("h-o"), bootstrap::SUPERVISOR);
    let mut stream = opener.open().await.unwrap();
    stream.write_all(b"hello").await.unwrap();
    let mut back = [0u8; 5];
    stream.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"hello");
    let execs = stub.with(|inner| inner.ws_execs.clone());
    assert_eq!(
        execs[0].argv,
        ["/opt/tracon/bin/tracon-sandbox", "relay", opener::SOCKET]
    );
    let query = &stub.calls("/exec")[0];
    assert_eq!(query.method, "GET");
    assert!(query.authorized);
    assert!(!query.query.contains(STUB_TOKEN));

    // The node's side ends it without the command's exit: the session is
    // killed rather than left holding a slot and keeping the sprite awake.
    opener.ended();
    let killed = async {
        loop {
            if !stub.with(|inner| inner.killed.is_empty()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), killed)
        .await
        .expect("the session was killed");
    assert_eq!(
        stub.with(|inner| inner.killed.clone()),
        [format!("{}/{}", own("h-o"), execs[0].id)]
    );
    drop(stream);

    // One whose stdin ends and that exits by itself is not killed.
    let mut stream = opener.open().await.unwrap();
    stream.shutdown().await.unwrap();
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(stub.with(|inner| inner.killed.len()), 1);

    // Put away: what is open is killed at once, and nothing opens.
    let _held = opener.open().await.unwrap();
    opener.suspend().await;
    assert_eq!(stub.with(|inner| inner.killed.len()), 2);
    let opened = stub.with(|inner| inner.ws_execs.len());
    let Err(refused) = opener.open().await else {
        panic!("opened while put away");
    };
    assert!(refused.to_string().contains("put away"), "{refused}");
    assert_eq!(stub.with(|inner| inner.ws_execs.len()), opened);
    opener.resume();
    let _again = opener.open().await.unwrap();
    assert_eq!(stub.with(|inner| inner.ws_execs.len()), opened + 1);
    opener.close().await;
    assert_eq!(stub.with(|inner| inner.killed.len()), 3);
    assert!(opener.open().await.is_err());
}

/// The node connects in, through the exec's relay, to the supervisor
/// listening in the sprite: the run is its own, a connection the node
/// loses is replaced at once, put away opens nothing until it is brought
/// back, and removal kills what is open.
#[tokio::test]
async fn the_node_connects_in_and_takes_the_sprite_back() {
    let stub = Stub::start().await;
    let me = std::fs::metadata("/proc/self").map(|m| {
        use std::os::unix::fs::MetadataExt as _;
        (m.uid(), m.gid())
    });
    let (uid, gid) = me.unwrap();
    let socket_dir = tempfile::tempdir().unwrap();
    let socket = socket_dir.path().join("sb.sock");
    stub.with(|inner| {
        inner.uid = (uid, gid);
        inner.relay_to = Some(socket.clone());
    });
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver(&stub, &cfg);
    let server = crate::runner::protocol::node_server().unwrap();
    let run = "tracon-h-i5:run";
    let token = server.tokens().issue(run.to_string());
    let boot = Bootstrap {
        run: run.into(),
        cert_pin: server.pin().to_string(),
        token: token.clone(),
    };
    let handle = create(&d, "tracon-h-i5", &boot).await.unwrap();
    // The sprite's supervisor, as its service runs it: listening.
    let pin = CertPin::parse(&boot.cert_pin).unwrap();
    let listen = socket.clone();
    let stop = tokio_util::sync::CancellationToken::new();
    let stopping = stop.clone();
    let supervisor = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            tokio::select! {
                _ = inside::run(inside::Config::new(Dial::Listen(listen), pin, token)) => {}
                _ = stopping.cancelled() => {}
            }
        });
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
    let opened = |stub: &Stub| stub.with(|inner| inner.ws_execs.len());
    let first = opened(&stub);

    // The exec carrying it is killed: the node connects in again.
    let id = stub.with(|inner| inner.ws_execs.last().unwrap().id.clone());
    d.api().kill_exec(&handle.0, &id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if opened(&stub) > first && conn.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the node connected in again");
    assert!(conn.connected().await);

    // Put away as the runner does: held, then suspended.
    let away = Driver::put_away(&d).unwrap();
    conn.hold(true);
    away.put_away(&handle).await.unwrap();
    assert_eq!(d.status(&handle).await.unwrap(), Status::Paused);
    let while_away = opened(&stub);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(opened(&stub), while_away, "nothing opened while put away");
    assert_eq!(
        stub.sprite(&handle.0).unwrap().status,
        "suspended",
        "nothing woke it"
    );
    away.bring_back(&handle).await.unwrap();
    conn.hold(false);
    let back = tokio::time::timeout(Duration::from_secs(20), conn.connected())
        .await
        .expect("brought back in time");
    assert!(back);
    assert!(opened(&stub) > while_away);
    let execs = stub.with(|inner| inner.ws_execs.clone());
    assert!(execs.iter().all(|e| e.found == "running"), "{execs:?}");

    d.destroy(&handle).await.unwrap();
    assert!(stub.names().is_empty());
    assert!(stub.with(|inner| inner.ws_execs.iter().all(|e| !e.open)));
    drop(conn);
    server.tokens().revoke(run);
    stop.cancel();
    let _ = supervisor.join();
}

/// What a node that connects in says of its sprites: the route is the
/// node's alone, with no resolver, and observe says so only while the one
/// deny rule reads back.
#[tokio::test]
async fn connecting_in_the_route_is_the_nodes_while_the_deny_rule_holds() {
    let stub = Stub::start().await;
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let caps = DESCRIBED.capabilities_in(&cfg);
    assert_eq!((caps.route, caps.dns), (Route::NodeOnly, Dns::None));
    let d = driver(&stub, &cfg);
    assert!(d.probe_refused().is_none());
    assert!(d.checked_by_serving_node().is_none());
    let handle = create(&d, "tracon-h-i6", &bootstrap("t6")).await.unwrap();
    let observed = d.observe(&handle).await.unwrap();
    let caps = observed.isolation.unwrap();
    assert_eq!((caps.route, caps.dns), (Route::NodeOnly, Dns::None));
    assert!(observed.network.unwrap().destinations.is_empty());

    stub.with(|inner| inner.extra_rule = Some(json!({"domain": "example.com", "action": "allow"})));
    let caps = d.observe(&handle).await.unwrap().isolation.unwrap();
    assert_eq!(caps.route, Route::Unverified);

    // The check names the bundle each sprite is given; the deep check
    // probes a sprite under the deny rule and removes it.
    stub.with(|inner| inner.extra_rule = None);
    let report = d.check(&cfg, true).await;
    assert!(report.checks.iter().all(|c| c.ok), "{report:?}");
    assert!(
        report.checks[0]
            .detail
            .contains("connects in to each sprite"),
        "{}",
        report.checks[0].detail
    );
    let isolated = report
        .checks
        .iter()
        .find(|c| c.id == CheckId::NetworkIsolated)
        .unwrap();
    assert!(
        isolated.detail.contains("denying every domain"),
        "{}",
        isolated.detail
    );
    let probe = stub
        .seen()
        .into_iter()
        .rfind(|s| s.method == "POST" && s.path.ends_with("/policy/network"))
        .unwrap();
    assert_eq!(
        probe.body,
        json!({"rules": [{"domain": "*", "action": "deny"}]})
    );
    assert_eq!(stub.names(), [own("h-i6")]);
}

// ---- Dialling in with this release's own bundle: the sprite fetches it ----

/// A node that connects in to its sprites and gives them this release's
/// bundle (no `[sandbox] bundle`).
fn config_release(extra: &str) -> Arc<Config> {
    let text = format!("[runtime.sprites]\ncredential = \"sprites\"\n{extra}\n");
    Arc::new(Config::from_toml(&text, std::path::Path::new("node.toml")).unwrap())
}

/// Release `version`'s linux/amd64 archive, as a release publishes it,
/// served by the stand-in with its `.sha256`: its digest.
fn publish(stub: &Stub, version: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let (tarball, _) =
        crate::bundle::tests::tarball(dir.path(), version, "amd64", crate::bundle::tests::FILES);
    let bytes = std::fs::read(&tarball).unwrap();
    let digest = crate::bundle::sha256_file(&tarball).unwrap();
    let name = tarball.file_name().unwrap().to_string_lossy().to_string();
    stub.with(|inner| {
        inner.release_files.insert(name, bytes);
        inner.bundle_sha256 = digest.clone();
    });
    digest
}

fn order_of(stub: &Stub, sprite: &str) -> Vec<String> {
    stub.seen()
        .iter()
        .map(|s| format!("{} {}", s.method, s.path.replace(sprite, "S")))
        .collect()
}

/// The script each exec ran, by the name `bundle_execs` gives it, or its
/// first line.
fn scripts(stub: &Stub) -> Vec<String> {
    stub.calls("/exec")
        .iter()
        .filter(|s| s.method == "POST")
        .map(|s| match s.body["argv"][2].as_str().unwrap_or_default() {
            bootstrap::FETCH => "FETCH".to_string(),
            bootstrap::UNPACK => "UNPACK".to_string(),
            deliver::INSTALL => "WRITE-IN".to_string(),
            bootstrap::WHO => "WHO".to_string(),
            bootstrap::SOCKETS => "SOCKETS".to_string(),
            bootstrap::PREPARE => "PREPARE".to_string(),
            other => other.lines().next().unwrap_or_default().to_string(),
        })
        .collect()
}

/// What `f` logged.
async fn logged<T>(f: impl std::future::Future<Output = T>) -> (T, String) {
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(log.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let out = f.await;
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    (out, text)
}

/// Running this release's own bundle, the sprite fetches the release's
/// archive itself while its network is still open, with nothing of the
/// node's in it; the deny rule is set and read back; and only then is the
/// archive checked against the release's digest (read by the node, not the
/// sprite) and unpacked, and the token sent. Nothing is written in.
#[tokio::test]
async fn a_sprite_fetches_this_releases_bundle_before_it_is_closed() {
    let stub = Stub::start().await;
    let digest = publish(&stub, "0.81.1");
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.1", true);
    let (made, log) = logged(create(&d, "tracon-h-f1", &bootstrap("run-token-f"))).await;
    made.unwrap();
    assert_eq!(
        order_of(&stub, &own("h-f1")),
        [
            "DELETE /v1/sprites/S",
            "POST /v1/sprites",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/policy/network",
            "GET /v1/sprites/S/policy/network",
            "POST /v1/sprites/S/start",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "POST /v1/sprites/S/exec",
            "PUT /v1/sprites/S/services/tracon-sandbox",
        ]
    );
    assert_eq!(
        scripts(&stub),
        ["FETCH", "WHO", "SOCKETS", "UNPACK", "PREPARE"]
    );
    let seen = stub.seen();
    // Nothing of the node's before the deny rule reads back: the fetch is
    // given the release's URL and digest, as root, and nothing else.
    for before in &seen[..5] {
        assert!(!before.body.to_string().contains("run-token-f"));
    }
    let fetch = &seen[2].body;
    assert_eq!(fetch["user"], "root");
    let env = fetch["env"].as_object().unwrap();
    let mut keys: Vec<&String> = env.keys().collect();
    keys.sort();
    assert_eq!(keys, ["TRACON_BUNDLE_SHA256", "TRACON_BUNDLE_URL"]);
    assert_eq!(
        env["TRACON_BUNDLE_URL"],
        format!(
            "{}/releases/v0.81.1/tracon-bundle-0.81.1-amd64.tar.gz",
            stub.url
        )
    );
    assert_eq!(env["TRACON_BUNDLE_SHA256"], digest);
    assert_eq!(
        seen[3].body,
        json!({"rules": [{"domain": "*", "action": "deny"}]})
    );
    let unpack = &seen[8].body;
    assert_eq!(unpack["user"], "root");
    assert_eq!(unpack["env"]["TRACON_BUNDLE_SHA256"], digest);
    assert_eq!(unpack["env"]["TRACON_BUNDLE_VERSION"], "0.81.1");
    assert!(unpack["env"].get("TRACON_TOKEN").is_none());
    assert_eq!(seen[9].body["env"]["TRACON_TOKEN"], "run-token-f");

    let sprite = stub.sprite(&own("h-f1")).unwrap();
    assert_eq!(sprite.bundle_execs, ["fetch open", "unpack closed"]);
    assert_eq!(sprite.installed.as_deref(), Some(digest.as_str()));
    assert!(sprite.files.is_empty(), "{:?}", sprite.files.keys());
    assert!(stub.calls("/fs/write").is_empty());
    assert!(!log.contains("writes"), "{log}");
}

/// Fetched before it was closed, a sprite whose policy then reads back
/// otherwise is removed: nothing from the archive ran, and nothing secret
/// went in.
#[tokio::test]
async fn a_fetched_bundle_never_runs_in_a_sprite_whose_policy_reads_back_otherwise() {
    let stub = Stub::start().await;
    publish(&stub, "0.81.2");
    stub.with(|inner| {
        inner.extra_rule = Some(json!({"domain": "*.github.com", "action": "allow"}))
    });
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.2", true);
    let error = create(&d, "tracon-h-f2", &bootstrap("secret-f"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("network policy read back as"), "{error}");
    assert!(stub.names().is_empty());
    assert_eq!(scripts(&stub), ["FETCH"]);
    assert!(stub.calls("/services/").is_empty());
    assert!(!stub
        .seen()
        .iter()
        .any(|s| s.body.to_string().contains("secret-f")));
}

/// Where the sprite cannot fetch the release's archive, the node writes its
/// own in once the sprite is closed, saying why.
#[tokio::test]
async fn a_fetch_that_fails_falls_back_to_writing_the_bundle_in() {
    let stub = Stub::start().await;
    publish(&stub, "0.81.3");
    stub.with(|inner| {
        inner.exec_fails.push((
            "echo fetched".into(),
            6,
            "curl: (6) Could not resolve host".into(),
        ))
    });
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.3", true);
    let (made, log) = logged(create(&d, "tracon-h-f3", &bootstrap("t-f3"))).await;
    made.unwrap();
    assert_eq!(
        scripts(&stub),
        ["FETCH", "WHO", "SOCKETS", "WRITE-IN", "PREPARE"]
    );
    let sprite = stub.sprite(&own("h-f3")).unwrap();
    assert_eq!(sprite.bundle_execs, ["fetch open", "write-in closed"]);
    let packed = d.packed().await.unwrap();
    assert_eq!(sprite.installed.as_deref(), Some(packed.sha256.as_str()));
    assert!(
        log.contains("the sprite could not fetch this release's harness bundle")
            && log.contains("Could not resolve host"),
        "{log}"
    );
}

/// An archive that reaches the sprite otherwise than the release published
/// it fails its digest there and is removed unopened; the node writes its
/// own in.
#[tokio::test]
async fn a_fetched_bundle_that_does_not_match_is_never_unpacked() {
    let stub = Stub::start().await;
    let digest = publish(&stub, "0.81.4");
    stub.with(|inner| inner.fetch_corrupt = true);
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.4", true);
    let (made, log) = logged(create(&d, "tracon-h-f4", &bootstrap("t-f4"))).await;
    made.unwrap();
    assert_eq!(
        scripts(&stub),
        ["FETCH", "WHO", "SOCKETS", "WRITE-IN", "PREPARE"]
    );
    let sprite = stub.sprite(&own("h-f4")).unwrap();
    let packed = d.packed().await.unwrap();
    assert_ne!(packed.sha256, digest);
    assert_eq!(sprite.installed.as_deref(), Some(packed.sha256.as_str()));
    assert!(sprite.files.is_empty());
    assert!(log.contains("does not match its digest"), "{log}");
}

/// What the sprite fetched is checked again once it is closed: an archive
/// changed since its fetch is not unpacked, and the node writes its own in.
#[tokio::test]
async fn a_fetched_bundle_changed_before_it_is_unpacked_is_not_unpacked() {
    let stub = Stub::start().await;
    publish(&stub, "0.81.5");
    stub.with(|inner| inner.fetch_tamper = true);
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.5", true);
    let (made, log) = logged(create(&d, "tracon-h-f5", &bootstrap("t-f5"))).await;
    made.unwrap();
    assert_eq!(
        scripts(&stub),
        ["FETCH", "WHO", "SOCKETS", "UNPACK", "WRITE-IN", "PREPARE"]
    );
    let sprite = stub.sprite(&own("h-f5")).unwrap();
    assert_eq!(
        sprite.bundle_execs,
        ["fetch open", "unpack closed", "write-in closed"]
    );
    let packed = d.packed().await.unwrap();
    assert_eq!(sprite.installed.as_deref(), Some(packed.sha256.as_str()));
    assert!(
        log.contains("did not check out once it was closed") && log.contains("FAILED"),
        "{log}"
    );
}

/// No fetch at all, each with a line saying why: `[sandbox] bundle` names
/// the bundle sprites run; an unreleased build carries the version of a
/// release whose bundle need not be its own; and a release with no digest
/// to check against.
#[tokio::test]
async fn the_node_writes_its_bundle_in_where_the_release_is_not_its_own() {
    // `[sandbox] bundle`, on a published build.
    let stub = Stub::start().await;
    publish(&stub, "0.80.0");
    let bundle = bundle_dir();
    let cfg = config_in(bundle.path(), "");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.80.0", true);
    let (made, log) = logged(create(&d, "tracon-h-n1", &bootstrap("t-n1"))).await;
    made.unwrap();
    assert_eq!(scripts(&stub), ["WHO", "SOCKETS", "WRITE-IN", "PREPARE"]);
    assert!(log.contains("[sandbox] bundle is set"), "{log}");
    assert_eq!(log.matches("writes the harness bundle").count(), 1, "{log}");

    // An unreleased build, its release published.
    let stub = Stub::start().await;
    publish(&stub, "0.81.6");
    let cfg = config_release("");
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.6", false);
    assert!(d
        .not_fetched()
        .unwrap()
        .contains("not the published 0.81.6 build"));
    let (made, log) = logged(create(&d, "tracon-h-n2", &bootstrap("t-n2"))).await;
    made.unwrap();
    assert_eq!(scripts(&stub), ["WHO", "SOCKETS", "WRITE-IN", "PREPARE"]);
    assert!(log.contains("not the published 0.81.6 build"), "{log}");
    // The policy is still set and read back before anything goes in.
    assert_eq!(
        order_of(&stub, &own("h-n2"))[2..5],
        [
            "POST /v1/sprites/S/policy/network",
            "GET /v1/sprites/S/policy/network",
            "POST /v1/sprites/S/start",
        ]
    );

    // A release with no `.sha256`: the node's own bundle, already fetched
    // and checked, is written in.
    let stub = Stub::start().await;
    publish(&stub, "0.81.7");
    let cfg = config_release("");
    driver_of(&stub, &cfg, STUB_TOKEN, "0.81.7", true)
        .given()
        .await
        .unwrap();
    stub.with(|inner| inner.unpublished = true);
    let d = driver_of(&stub, &cfg, STUB_TOKEN, "0.81.7", true);
    let (made, log) = logged(create(&d, "tracon-h-n3", &bootstrap("t-n3"))).await;
    made.unwrap();
    assert_eq!(scripts(&stub), ["WHO", "SOCKETS", "WRITE-IN", "PREPARE"]);
    assert!(log.contains("has no digest to check"), "{log}");
}
