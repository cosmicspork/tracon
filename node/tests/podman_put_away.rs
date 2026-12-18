//! A waiting session's sandbox put away (paused) and brought back, against
//! real Podman: a tracon-agent session answers a turn, its sandbox is paused
//! for longer than the sandbox protocol's keepalive deadline, and when it is
//! brought back the same harness process takes the next prompt with its
//! conversation in memory, a process started in the sandbox is still
//! counting where it was, and files outside what the node keeps are still
//! there. Then the fallback: put away again and released as it is, and the
//! session carried on in a new sandbox with its workspace and conversation.
//!
//! Runs only when asked for:
//!
//! ```sh
//! TRACON_PODMAN_TESTS=1 TRACON_SANDBOX_BUNDLE=<bundle>/<version>/amd64 \
//!   [TRACON_SANDBOX_TEST_IMAGE=<default: this version's tracon-sandbox-base>] \
//!   cargo test -p tracon --test podman_put_away -- --ignored --test-threads 1 --nocapture
//! ```
//!
//! The bundle needs `bin/tracon-sandbox` and `bin/tracon-agent`. Everything
//! the test makes in Podman is named with `TRACON_SANDBOX_TEST_PREFIX`
//! (default `test-putaway-`) and removed again.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::routing::post;
use tracon::boundary::Backend as _;
use tracon::config::{Config, HarnessListen};
use tracon::driver::podman::RunSpec;
use tracon::runner::sandbox_files::{self, FilesStore};
use tracon::runner::{Mount, RunKind, RunLabels, Runner, RunnerCommand};

use support::podman::{podman, requested};

/// Longer than the node's keepalive ping and the wait for its pong
/// together, and than the run's resume window below: a sandbox paused this
/// long has had its connection declared dead, and would have lost its run
/// had the node not held it.
const AWAY: Duration = Duration::from_secs(50);

struct Rig {
    prefix: String,
    cfg: Config,
    image: String,
    _short: tempfile::TempDir,
}

impl Rig {
    fn new(tag: &str) -> Option<Rig> {
        if !requested() {
            return None;
        }
        support::state::isolate();
        let bundle = std::env::var("TRACON_SANDBOX_BUNDLE")
            .map(PathBuf::from)
            .expect("TRACON_PODMAN_TESTS=1 needs TRACON_SANDBOX_BUNDLE");
        assert!(bundle.join("bin/tracon-agent").is_file());
        let image = std::env::var("TRACON_SANDBOX_TEST_IMAGE").unwrap_or_else(|_| {
            format!(
                "ghcr.io/cosmicspork/tracon-sandbox-base:{}",
                env!("CARGO_PKG_VERSION")
            )
        });
        assert!(podman(&["image", "exists", &image]).is_some(), "{image}");
        let prefix = format!(
            "{}{tag}-",
            std::env::var("TRACON_SANDBOX_TEST_PREFIX").unwrap_or_else(|_| "test-putaway-".into())
        );
        let short = tempfile::Builder::new()
            .prefix("pa")
            .tempdir_in("/tmp")
            .unwrap();
        let mut cfg = Config::default();
        tracon::driver::podman::table::settings_mut(&mut cfg).gateway_name = format!("{prefix}gw");
        cfg.sandbox.base_image = Some(image.clone());
        cfg.sandbox.resume_within_secs = Some(5);
        cfg.gateway.harness_listen = HarnessListen::Unix(short.path().join("harness.sock"));
        cfg.sandbox.bundle = Some(bundle);
        Some(Rig {
            prefix,
            cfg,
            image,
            _short: short,
        })
    }

    fn name(&self, what: &str) -> String {
        format!("{}{what}", self.prefix)
    }

    fn kept(&self, kind: &str, what: &str) -> String {
        format!("tracon-{kind}-{}{what}", self.prefix)
    }

    fn runner(&self, mounts: Vec<Mount>) -> Arc<dyn Runner> {
        let mut spec = RunSpec::from_config(&self.cfg);
        spec.image = self.image.clone();
        spec.extra_mounts = mounts;
        tracon::driver::podman::protocol_runner(&Arc::new(self.cfg.clone()), spec)
    }

    fn gateway(&self) -> String {
        format!(
            "http://{}:{}",
            tracon::driver::podman::table::settings(&self.cfg).gateway_name,
            self.cfg.gateway.forward_port
        )
    }

    fn harness_socket(&self) -> PathBuf {
        match &self.cfg.gateway.harness_listen {
            HarnessListen::Unix(path) => path.clone(),
            HarnessListen::Tcp(_) => unreachable!("the rig listens on a socket"),
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(ids) = podman(&["ps", "-aq", "--filter", &format!("name=^{}", self.prefix)]) {
            for id in ids.lines() {
                let _ = podman(&["rm", "-f", "-v", id]);
            }
        }
    }
}

/// The session's runner, starting the harness from the bundle.
struct FromBundle(&'static str, Arc<dyn Runner>);

#[async_trait::async_trait]
impl Runner for FromBundle {
    async fn spawn(
        &self,
        mut cmd: RunnerCommand,
    ) -> Result<tracon::runner::Spawned, tracon::runner::RunnerError> {
        cmd.argv[0] = format!("/opt/tracon/bin/{}", self.0);
        self.1.spawn(cmd).await
    }
    async fn run_capture(
        &self,
        mut cmd: RunnerCommand,
    ) -> Result<std::process::Output, tracon::runner::RunnerError> {
        if cmd.argv[0] != "/bin/sh" {
            cmd.argv[0] = format!("/opt/tracon/bin/{}", self.0);
        }
        self.1.run_capture(cmd).await
    }
    async fn kill(&self, name: &str) -> Result<(), tracon::runner::RunnerError> {
        self.1.kill(name).await
    }
}

/// A fake model answering each request with the next of `script`, where
/// the node's harness listener would be.
async fn fake_model(
    socket: &Path,
    script: Vec<String>,
) -> Arc<std::sync::Mutex<Vec<serde_json::Value>>> {
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let replies = Arc::new(std::sync::Mutex::new(script));
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post({
            let requests = requests.clone();
            move |axum::Json(body): axum::Json<serde_json::Value>| {
                let requests = requests.clone();
                let replies = replies.clone();
                async move {
                    requests.lock().unwrap().push(body);
                    let next = {
                        let mut replies = replies.lock().unwrap();
                        match replies.is_empty() {
                            true => String::new(),
                            false => replies.remove(0),
                        }
                    };
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        next,
                    )
                }
            }
        }),
    );
    let _ = std::fs::remove_file(socket);
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    requests
}

fn openai_answer(text: &str) -> String {
    use serde_json::json;
    let mut out = String::new();
    for chunk in [
        json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 3}}),
    ] {
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

fn exec(name: &str, script: &str) -> String {
    podman(&["exec", name, "sh", "-c", script])
        .unwrap_or_else(|| panic!("podman exec {name}: {script}"))
}

fn status(name: &str) -> String {
    podman(&["inspect", "--format", "{{.State.Status}}", name]).unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs real Podman; run with TRACON_PODMAN_TESTS=1"]
async fn a_put_away_sandbox_comes_back_as_it_was_and_falls_back_to_a_new_one() {
    use serde_json::json;
    use tracon::adapter::{native::NativeAdapter, HarnessAdapter, LaunchSpec, Resume};

    let Some(rig) = Rig::new("pa") else {
        return;
    };
    let requests = fake_model(
        &rig.harness_socket(),
        vec![
            openai_answer("first answer"),
            openai_answer("second answer"),
            openai_answer("third answer"),
        ],
    )
    .await;
    let backend = tracon::driver::Boundary::for_config(&Arc::new(rig.cfg.clone())).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let work = rig.kept("workspace", "w");
    let scratch = rig.kept("scratch", "s");
    let seed = tmp.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    std::fs::write(seed.join(".gitignore"), "target/\n").unwrap();
    backend.import_volume(&work, &seed).await.unwrap();
    let staged = tmp.path().join("scratch");
    std::fs::create_dir_all(staged.join("harness/config")).unwrap();
    std::fs::create_dir_all(staged.join("harness/run")).unwrap();
    std::fs::write(
        staged.join("harness/config/providers.json"),
        json!([{
            "name": "fake",
            "shape": "openai",
            "base_url": rig.gateway(),
            "key_env": "TRACON_PROVIDER_KEY_FAKE",
            "models": [{"id": "m", "context": 32000, "parallel_tools": true}],
        }])
        .to_string(),
    )
    .unwrap();
    backend.import_volume(&scratch, &staged).await.unwrap();
    let mut mounts = vec![
        Mount::volume(
            tracon::session::materialize::harness_state_volume(),
            "/home/harness/.tracon-agent",
            false,
        ),
        Mount::at(
            &scratch,
            "harness/run",
            "/home/harness/.tracon-agent/run",
            false,
        ),
        Mount::at(
            &scratch,
            "harness/config",
            "/home/harness/.tracon-agent/config",
            true,
        ),
        Mount::volume(&work, "/work", false),
    ];
    tracon::session::materialize::own_state(&mut mounts, &scratch);
    let protocol = rig.runner(mounts);
    assert!(
        protocol.keeps_put_away().is_some(),
        "Podman puts sandboxes away"
    );
    let runner = FromBundle("tracon-agent", protocol.clone());
    let session = rig.name("session");
    let spec = |resume: Option<Resume>| LaunchSpec {
        secret_env: tracon::runner::SecretEnv::new(vec![(
            "TRACON_PROVIDER_KEY_FAKE".into(),
            "not-a-real-key".into(),
        )]),
        cwd_in_runner: "/work".into(),
        model: "fake/m".into(),
        container_name: session.clone(),
        harness_home: "/home/harness".into(),
        mcp_servers: Vec::new(),
        tools: Vec::new(),
        subagents: false,
        subagent_limits: Default::default(),
        env: ["NO_PROXY", "no_proxy"]
            .into_iter()
            .map(|key| {
                (
                    key.into(),
                    tracon::driver::podman::table::settings(&rig.cfg)
                        .gateway_name
                        .clone(),
                )
            })
            .collect(),
        system_prompt_file: None,
        resume,
        labels: RunLabels::of(RunKind::Session),
    };
    let adapter = NativeAdapter::new(NativeAdapter::PINNED_VERSION);
    let (handle, rx) = adapter.launch(&runner, spec(None)).await.unwrap();
    drop(rx);
    let result = tokio::time::timeout(Duration::from_secs(60), handle.prompt("remember me".into()))
        .await
        .expect("the first turn ended")
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    sandbox_files::turn_ended(&session).await;

    // What a release loses and a pause keeps: a process holding its count in
    // memory, /tmp, a tool installed under the home, and output the
    // workspace ignores.
    let harness_pid = exec(
        &session,
        "pgrep -f '/opt/tracon/bin/tracon-agent' | head -1",
    );
    exec(
        &session,
        "nohup sh -c 'i=0; while :; do i=$((i+1)); echo $i > /tmp/count; sleep 1; done' \
         >/dev/null 2>&1 & echo $! > /tmp/counter.pid; mkdir -p ~/.local/bin /work/target; \
         echo tool > ~/.local/bin/made-at-runtime; echo built > /work/target/out.bin; \
         echo scratch > /tmp/scratch.txt",
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    let counter_pid = exec(&session, "cat /tmp/counter.pid");
    // As the supervisor saves a session's context before putting it away.
    sandbox_files::sync_named(&session)
        .await
        .expect("its trees are taken back")
        .unwrap();

    let before = Instant::now();
    protocol
        .put_away(&session, tracon::store::now_ms())
        .await
        .unwrap();
    let paused_in = before.elapsed();
    assert_eq!(status(&session), "paused");
    assert!(
        tracon::runner::reattach::paused_ms(&session).is_some(),
        "a record a restarted node would find"
    );
    tokio::time::sleep(AWAY).await;
    assert_eq!(status(&session), "paused", "still put away");

    let before = Instant::now();
    protocol.bring_back(&session).await.unwrap();
    let back_in = before.elapsed();
    eprintln!(
        "put away in {} ms, brought back (reconnected) in {} ms after {} s away",
        paused_in.as_millis(),
        back_in.as_millis(),
        AWAY.as_secs()
    );
    assert_eq!(status(&session), "running");
    assert!(tracon::runner::reattach::paused_ms(&session).is_none());
    // The same processes, still counting where they were.
    assert_eq!(
        exec(
            &session,
            "pgrep -f '/opt/tracon/bin/tracon-agent' | head -1"
        ),
        harness_pid
    );
    assert_eq!(exec(&session, "cat /tmp/counter.pid"), counter_pid);
    assert!(
        exec(&session, &format!("kill -0 {counter_pid} && echo alive")) == "alive",
        "the counter is still running"
    );
    let count: u64 = exec(&session, "cat /tmp/count").parse().unwrap();
    assert!(
        count >= 3 && count < 3 + AWAY.as_secs() / 2,
        "it counted on from where it was, not through the pause: {count}"
    );
    assert_eq!(exec(&session, "cat /tmp/scratch.txt"), "scratch");
    assert_eq!(exec(&session, "cat ~/.local/bin/made-at-runtime"), "tool");
    assert_eq!(exec(&session, "cat /work/target/out.bin"), "built");

    // The same harness, its conversation in memory, through the sandbox's
    // connection: the model sees the first turn.
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        handle.prompt("still there?".into()),
    )
    .await
    .expect("the turn after it came back ended")
    .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    let second = requests.lock().unwrap()[1].to_string();
    assert!(second.contains("remember me"), "{second}");
    assert!(second.contains("first answer"), "{second}");
    sandbox_files::turn_ended(&session).await;
    let resume = handle.resume_point().expect("a journalled session resumes");

    // The fallback: put away, then released as it is (it will not come
    // back), and carried on in a new sandbox.
    sandbox_files::sync_named(&session).await.unwrap().unwrap();
    protocol
        .put_away(&session, tracon::store::now_ms())
        .await
        .unwrap();
    assert_eq!(status(&session), "paused");
    drop(handle);
    let before = Instant::now();
    tokio::time::timeout(Duration::from_secs(60), runner.kill(&session))
        .await
        .expect("a paused sandbox is released without waiting on it")
        .unwrap();
    eprintln!(
        "released while paused in {} ms",
        before.elapsed().as_millis()
    );
    assert!(podman(&["container", "exists", &session]).is_none());
    assert!(tracon::runner::reattach::paused_ms(&session).is_none());
    let kept = FilesStore::for_node().tree(&work).unwrap();
    assert_eq!(
        std::fs::read_to_string(kept.join("target/out.bin")).unwrap(),
        "built\n",
        "what the workspace held when it was put away is kept"
    );

    let (handle, rx) = adapter
        .launch(&runner, spec(Some(resume.clone())))
        .await
        .unwrap();
    drop(rx);
    assert_eq!(exec(&session, "cat /work/target/out.bin"), "built");
    let result = tokio::time::timeout(Duration::from_secs(60), handle.prompt("and now?".into()))
        .await
        .expect("the carried-on turn ended")
        .unwrap();
    assert_eq!(result.stop_reason, "end_turn");
    let third = requests.lock().unwrap()[2].to_string();
    assert!(third.contains("remember me"), "{third}");
    assert!(third.contains("still there?"), "{third}");
    drop(handle);
    runner.kill(&session).await.unwrap();
    backend.remove_volume(&work).await.unwrap();
    backend.remove_volume(&scratch).await.unwrap();
}
