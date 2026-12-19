//! The Sprites driver against the real Sprites API: one sprite made as a
//! session's would be (bundle fetched and checked inside it, the network
//! closed to one address and read back, the supervisor started as a
//! service), suspended and resumed, and removed. Billed: a few cents.
//!
//! Runs only when asked for:
//!
//! ```sh
//! TRACON_SPRITES_TOKEN_FILE=<file holding a Sprites API token> \
//!   [TRACON_SPRITES_PREFIX=<resource prefix the token may name; default scrd13b>] \
//!   [TRACON_SPRITES_IMAGE=<runtime.sprites.image; default "sprites">] \
//!   cargo test -p tracon --test sprites_live -- --ignored --test-threads 1 --nocapture
//! ```
//!
//! The token is read from the file and never printed. The sprite is named
//! `<prefix>-d13b0000-…`, and removed whether the test passes or not. Nothing
//! dials back: the node address it is given is not this machine's, so the
//! supervisor's dial is seen trying, not connecting.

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
             credential = \"sprites\"\nnode_address = \"1.1.1.1:7443\"\n\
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
