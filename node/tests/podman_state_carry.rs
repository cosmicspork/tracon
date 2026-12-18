//! A Podman node upgraded from one that kept the harness state every session
//! once shared in a Podman volume (`<prefix>-harness-state`), against real
//! Podman: its first start carries that volume into the node's files store
//! and says so, a second carries nothing, a session reopened from before the
//! upgrade finds its own conversation (and no other's) in a sandbox that is
//! never handed the shared state, and `tracon gc` lists the volume left
//! behind as legacy, removing it, and never the node's copy, only when asked.
//!
//! Runs only when asked for:
//!
//! ```sh
//! TRACON_PODMAN_TESTS=1 TRACON_SANDBOX_BUNDLE=<bundle>/<version>/amd64 \
//!   [TRACON_SANDBOX_TEST_IMAGE=<default: this version's tracon-sandbox-base>] \
//!   cargo test -p tracon --test podman_state_carry -- --ignored --nocapture
//! ```
//!
//! Everything it makes in Podman is named with its own `[boundary]
//! resource_prefix` (`carrytest`) and removed again.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;

use tracon::boundary::Backend as _;
use tracon::config::{Config, HarnessListen};
use tracon::driver::podman::RunSpec;
use tracon::runner::sandbox_files::FilesStore;
use tracon::runner::{Mount, RunKind, RunLabels, RunnerCommand};
use tracon::session::materialize;

use support::podman::{podman, requested};

const PREFIX: &str = "carrytest";

/// Removes what the test made in Podman, however it ended.
struct Cleanup;

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(ids) = podman(&["ps", "-aq", "--filter", &format!("name=^{PREFIX}-")]) {
            for id in ids.lines() {
                let _ = podman(&["rm", "-f", "-v", id]);
            }
        }
        if let Some(names) = podman(&[
            "volume",
            "ls",
            "-q",
            "--filter",
            &format!("name=^{PREFIX}-"),
        ]) {
            for name in names.lines() {
                let _ = podman(&["volume", "rm", "-f", name]);
            }
        }
    }
}

#[tokio::test]
#[ignore = "needs real Podman; run with TRACON_PODMAN_TESTS=1"]
async fn an_upgraded_node_carries_the_shared_harness_state_into_its_store_once() {
    if !requested() {
        return;
    }
    support::state::isolate();
    let _ = tracing_subscriber::fmt()
        .with_env_filter("tracon::session::materialize=info")
        .with_test_writer()
        .try_init();
    let config_dir = PathBuf::from(std::env::var("TRACON_CONFIG_DIR").unwrap());
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("node.toml"),
        format!("[boundary]\nresource_prefix = \"{PREFIX}\"\n"),
    )
    .unwrap();
    let mut cfg = Config::load().unwrap();
    assert_eq!(tracon::config::resource_prefix(), PREFIX);
    let bundle = PathBuf::from(
        std::env::var("TRACON_SANDBOX_BUNDLE")
            .expect("TRACON_PODMAN_TESTS=1 needs TRACON_SANDBOX_BUNDLE"),
    );
    assert!(bundle.join("bin/tracon-sandbox").is_file());
    let image = std::env::var("TRACON_SANDBOX_TEST_IMAGE").unwrap_or_else(|_| {
        format!(
            "ghcr.io/cosmicspork/tracon-sandbox-base:{}",
            env!("CARGO_PKG_VERSION")
        )
    });
    assert!(podman(&["image", "exists", &image]).is_some(), "{image}");
    let _cleanup = Cleanup;
    let short = tempfile::Builder::new()
        .prefix("carry")
        .tempdir_in("/tmp")
        .unwrap();
    tracon::driver::podman::table::settings_mut(&mut cfg).gateway_name = format!("{PREFIX}-gw");
    cfg.sandbox.base_image = Some(image.clone());
    cfg.gateway.harness_listen = HarnessListen::Unix(short.path().join("harness.sock"));
    cfg.sandbox.bundle = Some(bundle);
    let backend = tracon::driver::Boundary::for_config(&Arc::new(cfg.clone())).unwrap();

    // The volume as a node before this one left it: written by a session's
    // harness, as the sandbox's user, the conversation of a session that was
    // suspended before the upgrade beside another session's.
    let shared = materialize::harness_state_volume();
    assert_eq!(shared, format!("{PREFIX}-harness-state"));
    let id = "0b1e4c7a-carry";
    let marker = "the conversation from before the upgrade";
    podman(&["volume", "create", &shared]).unwrap();
    let mount = format!("type=volume,src={shared},dst=/s");
    let userns = format!("--userns={}", tracon::sandbox_images::USERNS);
    let wrote = podman(&[
        "run",
        "--rm",
        "--network",
        "none",
        &userns,
        "--user",
        tracon::sandbox_images::USER,
        "--entrypoint",
        "sh",
        "--mount",
        &mount,
        &image,
        "-c",
        &format!(
            "mkdir -p /s/projects/-work/{id} && printf '%s' '{marker}' > /s/projects/-work/{id}.jsonl \
             && echo subagent > /s/projects/-work/{id}/agent.jsonl \
             && echo another > /s/projects/-work/other.jsonl && echo written"
        ),
    ]);
    assert_eq!(wrote.as_deref(), Some("written"));
    let store = FilesStore::for_node();
    assert!(!store.holds(&shared));

    // The upgraded node's first start.
    assert!(materialize::carry_shared_state(&backend).await);
    let kept = store.tree(&shared).expect("the node keeps it now");
    let transcript = kept.join(format!("projects/-work/{id}.jsonl"));
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), marker);
    assert!(kept.join("projects/-work/other.jsonl").is_file());
    assert!(
        podman(&["volume", "exists", &shared]).is_some(),
        "the volume is left as it was"
    );

    // A second start carries nothing, and leaves the node's copy as it is.
    std::fs::write(kept.join("kept-by-the-node"), "mine").unwrap();
    assert!(!materialize::carry_shared_state(&backend).await);
    assert_eq!(
        std::fs::read_to_string(kept.join("kept-by-the-node")).unwrap(),
        "mine"
    );
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), marker);

    // The session suspended before the upgrade is reopened: its scratch is
    // staged afresh, given its own conversation out of the node's copy, and
    // sent into a sandbox whose state directory is its own.
    let staged = tempfile::tempdir().unwrap();
    let scratch = materialize::Scratch {
        dir: staged.path().join("scratch"),
        volume: tracon::workspace::scratch_volume_name("carried"),
        mounts: Vec::new(),
        orientation_path: String::new(),
    };
    std::fs::create_dir_all(&scratch.dir).unwrap();
    materialize::carry_from_runtime_volumes(&backend, &scratch, id).await;
    backend
        .import_volume(&scratch.volume, &scratch.dir)
        .await
        .unwrap();
    let home = tracon::sandbox_images::HOME;
    let state = format!("{home}/.claude");
    let mut mounts = vec![Mount::volume(&shared, &state, false)];
    materialize::own_state(&mut mounts, &scratch.volume);
    let run = |name: &str, mounts: Vec<Mount>, script: String| {
        let mut spec = RunSpec::from_config(&cfg);
        spec.image = image.clone();
        spec.extra_mounts = mounts;
        let runner = tracon::driver::podman::protocol_runner(&Arc::new(cfg.clone()), spec);
        let cmd = RunnerCommand {
            argv: vec!["sh".into(), "-c".into(), script],
            name: format!("{PREFIX}-{name}"),
            labels: RunLabels::of(RunKind::Probe),
            ..Default::default()
        };
        async move { runner.run_capture(cmd).await.unwrap() }
    };
    let out = run(
        "reopened",
        mounts,
        format!(
            "cat {state}/projects/-work/{id}.jsonl; echo; cat {state}/projects/-work/{id}/agent.jsonl; \
             test -e {state}/projects/-work/other.jsonl && echo another; \
             grep -c {shared} /proc/self/mountinfo || true"
        ),
    )
    .await;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(said.lines().collect::<Vec<_>>(), [marker, "subagent", "0"]);

    // Anywhere else the shared state is named (the model probe, the boundary
    // check), the run is given empty storage of its own there, never the
    // node's copy and never the volume.
    let out = run(
        "probe",
        vec![Mount::volume(&shared, &state, false)],
        format!(
            "ls -A {state} | wc -l; touch {state}/x && echo writable; stat -c %u {state}; \
             grep -c {shared} /proc/self/mountinfo || true"
        ),
    )
    .await;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let uid = tracon::sandbox_images::USER.split(':').next().unwrap();
    assert_eq!(
        said.lines().collect::<Vec<_>>(),
        ["0", "writable", uid, "0"]
    );
    assert!(!kept.join("x").exists());

    // `tracon gc` lists the volume left behind beside the node's copy: the
    // node's copy is kept, and the volume goes only with `--legacy`, as
    // the runtime's volume, never the node's copy.
    let listed = backend.list_volumes().await.unwrap();
    let named: Vec<_> = listed.iter().filter(|v| v.name == shared).collect();
    assert_eq!(named.len(), 2, "{listed:?}");
    assert!(named.iter().any(|v| v.superseded));
    assert!(named.iter().any(|v| !v.superseded));
    let db = tempfile::tempdir().unwrap();
    let records = tracon::store::Store::open(&db.path().join("tracon.db")).unwrap();
    for legacy in [false, true] {
        let items = tracon::gc::sweep(
            &backend,
            &cfg,
            &records,
            "carry-node",
            tracon::gc::Sweep {
                legacy,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let items: Vec<_> = items.iter().filter(|i| i.name == shared).collect();
        assert_eq!(items.len(), 2, "{items:?}");
        let listed = format!("{items:?}");
        let (old, ours): (Vec<&tracon::gc::Item>, Vec<&tracon::gc::Item>) = items
            .into_iter()
            .partition(|i| i.reason.contains("the runtime's copy"));
        assert_eq!(old.len(), 1, "{listed}");
        assert_eq!(old[0].remove, legacy, "{:?}", old[0]);
        assert!(!ours[0].remove, "{:?}", ours[0]);
        eprintln!("gc (legacy: {legacy}): {} — {}", old[0].name, old[0].reason);
    }
    backend.remove_superseded_volume(&shared).await.unwrap();
    assert!(podman(&["volume", "exists", &shared]).is_none());
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), marker);
    let _ = backend.remove_volume(&scratch.volume).await;
}
