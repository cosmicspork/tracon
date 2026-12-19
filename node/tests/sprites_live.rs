//! The Sprites driver against the real Sprites API. Billed: a few cents.
//!
//! - Dialling out: one sprite made as a session's would be (bundle fetched
//!   and checked inside it, the network closed to one address and read
//!   back, the supervisor started as a service), suspended and resumed, and
//!   removed. Nothing dials back: the node address it is given is not this
//!   machine's, so the supervisor's dial is seen trying, not connecting.
//! - Connecting in: the deep check's probe sprite, then one sprite made as a
//!   session's would be (the network denied everything and read back, the
//!   bundle written in and checked, the supervisor listening), connected in
//!   to, its connection killed and taken back, put away and brought back
//!   with a command running in it throughout, and removed. Needs a
//!   linux/amd64 harness bundle whose supervisor has `relay`
//!   (`TRACON_SPRITES_BUNDLE`).
//! - Connecting in, running a published release's own bundle: one sprite
//!   that fetches the release's archive itself before its network is
//!   closed, and unpacks it only once the deny rule reads back, checked
//!   against the release's digest; nothing written in. The release is
//!   `TRACON_SPRITES_RELEASE` (default this crate's version), whose
//!   supervisor may predate connecting in, so the test stops at the
//!   installed bundle and does not connect.
//!
//! Runs only when asked for:
//!
//! ```sh
//! TRACON_SPRITES_TOKEN_FILE=<file holding a Sprites API token> \
//!   [TRACON_SPRITES_BUNDLE=<an unpacked linux/amd64 harness bundle>] \
//!   [TRACON_SPRITES_RELEASE=<a published release; default this crate's version>] \
//!   [TRACON_SPRITES_PREFIX=<resource prefix the token may name; default scrd13b>] \
//!   [TRACON_SPRITES_IMAGE=<runtime.sprites.image; default "sprites">] \
//!   [TRACON_SPRITES_AWAY_SECS=<how long the sprite connected in to is put away; default 20>] \
//!   cargo test -p tracon --test sprites_live -- --ignored --test-threads 1 --nocapture
//! ```
//!
//! The token is read from the file and never printed. Each sprite is named
//! `<prefix>-d13b0000-…`, and removed whether the test passes or not.

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use tracon::config::Config;
use tracon::driver::sprites::api::{Exec, FixedToken, Token};
use tracon::driver::sprites::{Options, SpritesDriver};
use tracon::driver::{CreateSpec, Driver as _};
use tracon::provider::{Bootstrap, Handle, Resources, Shape, Status};
use tracon::runner::{RunKind, RunLabels};
use tracon_sandbox::protocol::SpawnSpec;

const NODE: &str = "d13b0000aaaabbbbccccdddd";

fn token() -> Option<Token> {
    let path = std::env::var("TRACON_SPRITES_TOKEN_FILE").ok()?;
    let text = std::fs::read_to_string(path).expect("TRACON_SPRITES_TOKEN_FILE is readable");
    Some(Token::new(text.trim()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "billed; needs a Sprites token: run with TRACON_SPRITES_TOKEN_FILE"]
async fn a_sprite_is_made_suspended_resumed_and_removed() {
    let Some(token) = token() else {
        eprintln!("TRACON_SPRITES_TOKEN_FILE is not set; skipped");
        return;
    };
    let prefix = std::env::var("TRACON_SPRITES_PREFIX").unwrap_or_else(|_| "scrd13b".into());
    let image = std::env::var("TRACON_SPRITES_IMAGE").unwrap_or_else(|_| "sprites".into());
    support::state::isolate_dirs();
    let config = std::path::PathBuf::from(std::env::var_os("TRACON_CONFIG_DIR").unwrap());
    std::fs::write(
        config.join("node.toml"),
        format!(
            "[boundary]\nresource_prefix = \"{prefix}\"\n\n[runtime.sprites]\n\
             credential = \"sprites\"\ndial = \"out\"\nnode_address = \"1.1.1.1:7443\"\n\
             listen = \"127.0.0.1:0\"\nimage = \"{image}\"\nmemory = \"1G\"\ncpu = 1\n"
        ),
    )
    .unwrap();
    let cfg = Arc::new(Config::try_load().unwrap());
    let d = SpritesDriver::with(
        &cfg,
        Options {
            token: Arc::new(FixedToken(token)),
            api: "https://api.sprites.dev".into(),
            release_url: cfg.sandbox.release_url(),
            version: env!("CARGO_PKG_VERSION").into(),
            published: false,
            node_id: Some(NODE.into()),
            backoff: Duration::from_secs(1),
            meter: Some(Arc::new(tracon::store::Store::open_in_memory().unwrap())),
        },
    );
    // Deep: one probe sprite under the policy tries the way out, and goes.
    let report = d.check(&cfg, true).await;
    for check in &report.checks {
        eprintln!("check {}: {} {}", check.id.as_str(), check.ok, check.detail);
    }
    assert!(report.checks.iter().all(|c| c.ok));
    let before = d.capacity().await.unwrap().running;

    let server = tracon::runner::protocol::node_server().unwrap();
    let run = format!("{prefix}-h-live:run");
    let boot = Bootstrap {
        run: run.clone(),
        cert_pin: server.pin().to_string(),
        token: server.tokens().issue(run.clone()),
    };
    let name = format!(
        "{prefix}-h-live{}",
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let begun = Instant::now();
    let made = d
        .create(&CreateSpec {
            harness: "claude",
            name: Some(&name),
            image: &cfg.sandbox.base_image_ref(),
            resources: &Resources::default(),
            mounts: &[],
            bootstrap: &boot,
            labels: &RunLabels::of(RunKind::Session),
            shape: Shape::Session,
        })
        .await;
    let took = begun.elapsed();
    let handle = Handle(d.sprite_name(&name).unwrap());
    // The rest runs as a task of its own, so the sprite is removed however
    // it ends.
    let rest = tokio::spawn(exercise(d.clone(), handle.clone(), made, took, before));
    let ended = rest.await;
    d.destroy(&handle).await.unwrap();
    if let Err(error) = ended {
        std::panic::resume_unwind(error.into_panic());
    }
}

async fn exercise(
    d: SpritesDriver,
    handle: Handle,
    made: Result<Handle, tracon::provider::ProviderError>,
    took: Duration,
    before: u32,
) {
    let server = tracon::runner::protocol::node_server().unwrap();
    let made = made.unwrap();
    assert_eq!(made, handle);
    eprintln!("made {} in {took:?}", handle.0);
    assert_eq!(d.status(&handle).await.unwrap(), Status::Running);

    // The supervisor runs as the service, as the image's user, has read its
    // token (and so removed it), and is dialling the address it was given.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let seen = d
        .api()
        .exec(
            &handle.0,
            &Exec {
                argv: vec![
                    "sh".into(),
                    "-c".into(),
                    "ps -eo user,args | grep '[t]racon-sandbox'; ls -A /run/tracon; \
                     ls /opt/tracon/bin; id -un"
                        .into(),
                ],
                user: "root".into(),
                env: Vec::new(),
                timeout: Duration::from_secs(30),
            },
        )
        .await
        .unwrap();
    eprintln!("inside:\n{}", seen.stdout);
    assert!(
        seen.stdout.contains("/opt/tracon/bin/tracon-sandbox"),
        "{}",
        seen.stdout
    );
    assert!(!seen.stdout.contains("token\n"), "{}", seen.stdout);

    let observed = d.observe(&handle).await.unwrap();
    let network = observed.network.unwrap();
    eprintln!("policy: {:?}", network.destinations);
    assert_eq!(network.destinations, ["tcp 1.1.1.1:7443"]);
    let caps = observed.isolation.unwrap();
    assert_eq!(caps.route, tracon::provider::capabilities::Route::NodeOnly);

    let away = d.put_away().unwrap();
    let begun = Instant::now();
    away.put_away(&handle).await.unwrap();
    eprintln!("suspended in {:?}", begun.elapsed());
    assert_eq!(d.status(&handle).await.unwrap(), Status::Paused);
    let begun = Instant::now();
    away.bring_back(&handle).await.unwrap();
    eprintln!("resumed in {:?}", begun.elapsed());
    assert_eq!(d.status(&handle).await.unwrap(), Status::Running);

    // Nothing reachable dials back here.
    let Err(error) = d.connect(&handle, &server, Duration::from_secs(5)).await else {
        panic!("connected");
    };
    eprintln!("connect: {error}");

    d.destroy(&handle).await.unwrap();
    d.destroy(&handle).await.unwrap();
    assert_eq!(d.status(&handle).await.unwrap(), Status::Lost);
    // Listed as `deleting` for a moment, which is not counted.
    assert_eq!(d.capacity().await.unwrap().running, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "billed; needs a Sprites token and a bundle: run with TRACON_SPRITES_TOKEN_FILE and TRACON_SPRITES_BUNDLE"]
async fn a_sprite_connected_in_to_is_taken_back_put_away_and_brought_back() {
    let Some(token) = token() else {
        eprintln!("TRACON_SPRITES_TOKEN_FILE is not set; skipped");
        return;
    };
    let Some(bundle) = std::env::var_os("TRACON_SPRITES_BUNDLE") else {
        eprintln!("TRACON_SPRITES_BUNDLE is not set; skipped");
        return;
    };
    let prefix = std::env::var("TRACON_SPRITES_PREFIX").unwrap_or_else(|_| "scrd13b".into());
    let image = std::env::var("TRACON_SPRITES_IMAGE").unwrap_or_else(|_| "sprites".into());
    support::state::isolate_dirs();
    let config = std::path::PathBuf::from(std::env::var_os("TRACON_CONFIG_DIR").unwrap());
    std::fs::write(
        config.join("node.toml"),
        format!(
            "[boundary]\nresource_prefix = \"{prefix}\"\n\n[sandbox]\nbundle = {:?}\n\n\
             [runtime.sprites]\ncredential = \"sprites\"\nimage = \"{image}\"\n\
             memory = \"1G\"\ncpu = 1\n",
            std::path::PathBuf::from(bundle).display().to_string()
        ),
    )
    .unwrap();
    let cfg = Arc::new(Config::try_load().unwrap());
    let d = SpritesDriver::with(
        &cfg,
        Options {
            token: Arc::new(FixedToken(token)),
            api: "https://api.sprites.dev".into(),
            release_url: cfg.sandbox.release_url(),
            version: env!("CARGO_PKG_VERSION").into(),
            published: false,
            node_id: Some(NODE.into()),
            backoff: Duration::from_secs(1),
            meter: Some(Arc::new(tracon::store::Store::open_in_memory().unwrap())),
        },
    );
    let begun = Instant::now();
    let report = d.check(&cfg, true).await;
    for check in &report.checks {
        eprintln!("check {}: {} {}", check.id.as_str(), check.ok, check.detail);
    }
    eprintln!("checked (deep) in {:?}", begun.elapsed());
    assert!(report.checks.iter().all(|c| c.ok));

    let server = tracon::runner::protocol::node_server().unwrap();
    let run = format!("{prefix}-h-in:run");
    let boot = Bootstrap {
        run: run.clone(),
        cert_pin: server.pin().to_string(),
        token: server.tokens().issue(run.clone()),
    };
    let name = format!(
        "{prefix}-h-in{}",
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let begun = Instant::now();
    let made = d
        .create(&CreateSpec {
            harness: "claude",
            name: Some(&name),
            image: &cfg.sandbox.base_image_ref(),
            resources: &Resources::default(),
            mounts: &[],
            bootstrap: &boot,
            labels: &RunLabels::of(RunKind::Session),
            shape: Shape::Session,
        })
        .await;
    let took = begun.elapsed();
    let handle = Handle(d.sprite_name(&name).unwrap());
    let rest = tokio::spawn(connected_in(d.clone(), handle.clone(), made, took));
    let ended = rest.await;
    d.destroy(&handle).await.unwrap();
    server.tokens().revoke(&run);
    if let Err(error) = ended {
        std::panic::resume_unwind(error.into_panic());
    }
}

async fn root(d: &SpritesDriver, handle: &Handle, script: &str) -> String {
    let ran = d
        .api()
        .exec(
            &handle.0,
            &Exec {
                argv: vec!["sh".into(), "-c".into(), script.into()],
                user: "root".into(),
                env: Vec::new(),
                timeout: Duration::from_secs(30),
            },
        )
        .await
        .unwrap();
    format!("{}{}", ran.stdout, ran.stderr)
}

async fn ticks(conn: &tracon_sandbox::node::SandboxConn) -> u64 {
    let out = conn
        .spawn(SpawnSpec::new(["cat", "/tmp/ticks"]))
        .await
        .unwrap()
        .output()
        .await
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

async fn connected_in(
    d: SpritesDriver,
    handle: Handle,
    made: Result<Handle, tracon::provider::ProviderError>,
    took: Duration,
) {
    let server = tracon::runner::protocol::node_server().unwrap();
    let made = made.unwrap();
    assert_eq!(made, handle);
    eprintln!(
        "made {} in {took:?} (cold start, bundle written in)",
        handle.0
    );

    let begun = Instant::now();
    let conn = d
        .connect(&handle, &server, Duration::from_secs(60))
        .await
        .unwrap();
    eprintln!("connected in {:?}", begun.elapsed());

    // Inside, as root: the policy denies everything, nothing resolves and
    // nothing connects, and the token file is gone.
    let inside = root(
        &d,
        &handle,
        "getent hosts example.com && echo RESOLVED || echo no-resolve; \
         curl -s -m 5 -o /dev/null https://1.1.1.1/ && echo TLS-OK || echo no-tls; \
         curl -s -m 5 -o /dev/null https://api.github.com/ && echo NAME-OK || echo no-name; \
         ls -A /run/tracon; stat -c '%U %a' /opt/tracon /opt/tracon/bin/tracon-sandbox",
    )
    .await;
    eprintln!("inside:\n{inside}");
    assert!(
        inside.contains("no-resolve") && !inside.contains("RESOLVED"),
        "{inside}"
    );
    assert!(
        inside.contains("no-tls") && inside.contains("no-name"),
        "{inside}"
    );
    assert!(!inside.contains("token\n"), "{inside}");
    assert!(inside.contains("root 755"), "{inside}");
    let observed = d.observe(&handle).await.unwrap();
    let caps = observed.isolation.unwrap();
    eprintln!("route {}, dns {}", caps.route.as_str(), caps.dns.as_str());
    assert_eq!(caps.route, tracon::provider::capabilities::Route::NodeOnly);

    // A command that runs throughout.
    let _ticking = conn
        .spawn(SpawnSpec::new([
            "sh",
            "-c",
            "i=0; while true; do i=$((i+1)); echo $i > /tmp/ticks; sleep 1; done",
        ]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let first = ticks(&conn).await;
    assert!(first > 0);

    // The exec carrying the connection is killed, as when the node's link
    // to the API drops: the node connects in again and takes it back.
    let opener = d.opener(&handle).unwrap();
    let session = opener.session().unwrap();
    let begun = Instant::now();
    d.api().kill_exec(&handle.0, &session).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if opener.session().is_some_and(|s| s != session) && conn.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("connected in again");
    assert!(conn.connected().await);
    eprintln!("taken back in {:?}", begun.elapsed());
    let second = ticks(&conn).await;
    assert!(second > first, "{first} then {second}");

    // Put away as the runner does it, and brought back.
    let away = d.put_away().unwrap();
    conn.hold(true);
    let begun = Instant::now();
    away.put_away(&handle).await.unwrap();
    eprintln!("put away in {:?}", begun.elapsed());
    assert_eq!(d.status(&handle).await.unwrap(), Status::Paused);
    let opened = opener.gate().counts().0;
    // Longer than the supervisor's resume window (`TRACON_SPRITES_AWAY_SECS`)
    // shows a sprite's clock stops while it is away.
    let away_for = std::env::var("TRACON_SPRITES_AWAY_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    tokio::time::sleep(Duration::from_secs(away_for)).await;
    assert_eq!(
        opener.gate().counts().0,
        opened,
        "nothing opened while away"
    );
    assert_eq!(d.status(&handle).await.unwrap(), Status::Paused);
    let begun = Instant::now();
    away.bring_back(&handle).await.unwrap();
    let started = begun.elapsed();
    conn.hold(false);
    let back = tokio::time::timeout(Duration::from_secs(60), conn.connected())
        .await
        .expect("connected in after bringing it back");
    assert!(back);
    eprintln!(
        "brought back in {:?} (started in {started:?})",
        begun.elapsed()
    );
    let third = ticks(&conn).await;
    eprintln!("ticks {first}, {second}, {third}");
    assert!(third > second, "{second} then {third}");
    let ps = conn
        .spawn(SpawnSpec::new([
            "sh",
            "-c",
            "pgrep -fc 'echo \\$i' || true",
        ]))
        .await
        .unwrap()
        .output()
        .await
        .unwrap();
    eprintln!(
        "still running: {}",
        String::from_utf8_lossy(&ps.stdout).trim()
    );

    let (opens, kills) = opener.gate().counts();
    eprintln!("opens {opens}, kills {kills}");
    d.destroy(&handle).await.unwrap();
    d.destroy(&handle).await.unwrap();
    assert_eq!(d.status(&handle).await.unwrap(), Status::Lost);
}

/// A shared buffer the driver's log is written into.
#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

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

#[tokio::test]
#[ignore = "billed; needs a Sprites token: run with TRACON_SPRITES_TOKEN_FILE"]
async fn a_sprite_connected_in_to_fetches_the_release_bundle_before_it_is_closed() {
    let Some(token) = token() else {
        eprintln!("TRACON_SPRITES_TOKEN_FILE is not set; skipped");
        return;
    };
    let prefix = std::env::var("TRACON_SPRITES_PREFIX").unwrap_or_else(|_| "scrd13b".into());
    let image = std::env::var("TRACON_SPRITES_IMAGE").unwrap_or_else(|_| "sprites".into());
    let release = std::env::var("TRACON_SPRITES_RELEASE")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    support::state::isolate_dirs();
    let config = std::path::PathBuf::from(std::env::var_os("TRACON_CONFIG_DIR").unwrap());
    std::fs::write(
        config.join("node.toml"),
        format!(
            "[boundary]\nresource_prefix = \"{prefix}\"\n\n[runtime.sprites]\n\
             credential = \"sprites\"\nimage = \"{image}\"\nmemory = \"1G\"\ncpu = 1\n"
        ),
    )
    .unwrap();
    let cfg = Arc::new(Config::try_load().unwrap());
    let d = SpritesDriver::with(
        &cfg,
        Options {
            token: Arc::new(FixedToken(token)),
            api: "https://api.sprites.dev".into(),
            release_url: cfg.sandbox.release_url(),
            version: release.clone(),
            published: true,
            node_id: Some(NODE.into()),
            backoff: Duration::from_secs(1),
            meter: Some(Arc::new(tracon::store::Store::open_in_memory().unwrap())),
        },
    );
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(log.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let server = tracon::runner::protocol::node_server().unwrap();
    let run = format!("{prefix}-h-fetch:run");
    let boot = Bootstrap {
        run: run.clone(),
        cert_pin: server.pin().to_string(),
        token: server.tokens().issue(run.clone()),
    };
    let name = format!(
        "{prefix}-h-fe{}",
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let begun = Instant::now();
    let made = d
        .create(&CreateSpec {
            harness: "claude",
            name: Some(&name),
            image: &cfg.sandbox.base_image_ref(),
            resources: &Resources::default(),
            mounts: &[],
            bootstrap: &boot,
            labels: &RunLabels::of(RunKind::Session),
            shape: Shape::Session,
        })
        .await;
    let took = begun.elapsed();
    let handle = Handle(d.sprite_name(&name).unwrap());
    let checked = fetched_in(&d, &handle, made, took, &release, &log).await;
    d.destroy(&handle).await.unwrap();
    server.tokens().revoke(&run);
    if let Err(error) = checked {
        panic!("{error}");
    }
}

async fn fetched_in(
    d: &SpritesDriver,
    handle: &Handle,
    made: Result<Handle, tracon::provider::ProviderError>,
    took: Duration,
    release: &str,
    log: &Captured,
) -> Result<(), String> {
    let logged = || String::from_utf8_lossy(&log.0.lock().unwrap()).to_string();
    let made = made.map_err(|e| format!("{e}\nlog:\n{}", logged()))?;
    if &made != handle {
        return Err(format!("made {made:?}, not {handle:?}"));
    }
    eprintln!(
        "made {} in {took:?} (cold start, the release's bundle fetched by the sprite)",
        handle.0
    );
    let logged = logged();
    eprintln!("log:\n{logged}");
    if logged.contains("writes") {
        return Err(format!("the node wrote its bundle in:\n{logged}"));
    }
    let inside = root(
        d,
        handle,
        "grep -o '\"version\": *\"[^\"]*\"' /opt/tracon/manifest.json | head -1; \
         stat -c '%U %a' /opt/tracon /opt/tracon/bin/tracon-sandbox; \
         ls -A /var/tmp | grep tracon || echo no-leftovers; \
         getent hosts example.com && echo RESOLVED || echo no-resolve; \
         curl -s -m 5 -o /dev/null https://1.1.1.1/ && echo TLS-OK || echo no-tls",
    )
    .await;
    eprintln!("inside:\n{inside}");
    let want = [
        format!("\"{release}\""),
        "root 755".to_string(),
        "no-leftovers".into(),
        "no-resolve".into(),
        "no-tls".into(),
    ];
    for want in want {
        if !inside.contains(&want) {
            return Err(format!("{want} is not in:\n{inside}"));
        }
    }
    let observed = d.observe(handle).await.map_err(|e| e.to_string())?;
    let caps = observed.isolation.map_err(|e| e.to_string())?;
    let destinations = observed.network.map_err(|e| e.to_string())?.destinations;
    eprintln!(
        "route {}, dns {}, policy {destinations:?}",
        caps.route.as_str(),
        caps.dns.as_str()
    );
    if caps.route != tracon::provider::capabilities::Route::NodeOnly || !destinations.is_empty() {
        return Err("the sprite is not closed to everything".into());
    }
    Ok(())
}
