//! Which node a CLI command changes. A shell set up for a scratch node
//! (`TRACON_STATE_DIR`, `TRACON_LISTEN`) once rotated the live node's
//! operator token on :7420, because the CLI read only `TRACON_URL`.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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

use support::fake::FakeAdapter;

/// A node serving the operator API on a free loopback port, under the id
/// given, counting the requests it answers and keeping every body posted to
/// `/api/sessions`. With `answer_sessions` set, it answers those itself with
/// a row made from the request, as a node that started the session would,
/// instead of starting one.
struct Served {
    url: String,
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    state: AppState,
    posted: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    answer_sessions: Arc<std::sync::atomic::AtomicBool>,
    /// How many more posts to `/api/sessions` to answer as a node whose
    /// peer did not answer in time: a 504 whose outcome is unknown.
    unknown: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_node(node_id: &str) -> Served {
    state::isolate();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let cfg = Arc::new(Config::default());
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
        Arc::new(tracon::runner::local::LocalBackend),
    );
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
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    let posted = Arc::new(std::sync::Mutex::new(Vec::new()));
    let answer_sessions = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let unknown = Arc::new(AtomicUsize::new(0));
    let (keep, answer, self_id) = (posted.clone(), answer_sessions.clone(), node_id.to_string());
    let unknowing = unknown.clone();
    let app = tracon::http::router(state.clone())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::guard,
        ))
        .layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let counted = counted.clone();
                let (keep, answer, self_id) = (keep.clone(), answer.clone(), self_id.clone());
                let unknowing = unknowing.clone();
                async move {
                    use axum::response::IntoResponse;
                    counted.fetch_add(1, Ordering::SeqCst);
                    if req.method() != axum::http::Method::POST
                        || req.uri().path() != "/api/sessions"
                    {
                        return next.run(req).await;
                    }
                    let (parts, body) = req.into_parts();
                    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
                    let spec: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    keep.lock().unwrap().push(spec.clone());
                    let unanswered = unknowing
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                    if unanswered {
                        let error = serde_json::json!({ "error": {
                            "code": 504,
                            "kind": "outcome_unknown",
                            "message": format!(
                                "node {} did not answer in time, so it is not known whether it \
                                 created the session",
                                spec["node_id"].as_str().unwrap_or("?")
                            ),
                            "request_id": spec["request_id"],
                        } });
                        return (axum::http::StatusCode::GATEWAY_TIMEOUT, axum::Json(error))
                            .into_response();
                    }
                    if !answer.load(Ordering::SeqCst) {
                        let req = axum::extract::Request::from_parts(parts, bytes.into());
                        return next.run(req).await;
                    }
                    let row = serde_json::json!({
                        "id": "0190aaaa-0000-7000-8000-00000000c0de",
                        "node_id": spec["node_id"].as_str().unwrap_or(&self_id),
                        "channel": spec["channel"],
                        "work_item_id": spec["work_item_id"],
                        "repo_path": spec["repo_path"],
                        "branch": spec["branch"].as_str().unwrap_or("feat/tracon-00000000c0de"),
                        "phase": spec["phase"],
                        "model": spec["model"].as_str().unwrap_or("m/bound"),
                        "harness_id": spec["harness"].as_str().unwrap_or("fake"),
                        "state": "starting",
                    });
                    (axum::http::StatusCode::CREATED, axum::Json(row)).into_response()
                }
            },
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    Served {
        url: format!("http://{addr}"),
        addr,
        hits,
        state,
        posted,
        answer_sessions,
        unknown,
        task,
    }
}

/// Whether the node has an operator token, as `GET /api/auth/sessions` says.
async fn has_token(node: &Served) -> bool {
    let v: serde_json::Value = reqwest::get(format!("{}/api/auth/sessions", node.url))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["configured"].as_bool().unwrap()
}

/// A scratch state directory with an identity of its own, and that id.
fn scratch_state(name: &str) -> (PathBuf, String) {
    let dir = state::scratch(&format!("cli-target-{name}"));
    let (id, _) =
        tracon::mesh::identity::load_or_generate_at(&dir.join("node-identity.seed")).unwrap();
    (dir, id.node_id())
}

/// The CLI in a shell set up for the scratch node: its state and config
/// directories, and none of the variables a test sets on purpose.
fn tracon(state_dir: &Path, args: &[&str]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"));
    cmd.args(args)
        .env("TRACON_STATE_DIR", state_dir)
        .env("TRACON_CONFIG_DIR", state_dir)
        .env_remove("TRACON_URL")
        .env_remove("TRACON_LISTEN")
        .env_remove("TRACON_TOKEN")
        .env("RUST_LOG", "error")
        .stdin(std::process::Stdio::null());
    cmd
}

fn text(out: &std::process::Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write_serve_file(state_dir: &Path, url: &str, node_id: &str, pid: u32) {
    let record = tracon::node_target::ServeRecord {
        url: url.into(),
        node_id: node_id.into(),
        pid,
    };
    std::fs::write(
        tracon::node_target::serve_file(state_dir),
        serde_json::to_string(&record).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn with_tracon_listen_auth_issue_changes_the_scratch_node() {
    let (dir, id) = scratch_state("listen");
    let scratch = serve_node(&id).await;
    let live = serve_node(&"f".repeat(64)).await;

    let out = tracon(&dir, &["auth", "issue", "--yes"])
        .env("TRACON_LISTEN", scratch.addr.to_string())
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.starts_with("trc1."), "{stdout}");
    assert!(
        stderr.contains(&format!(
            "Rotating the operator token of {} at {}",
            tracon::names::node(&id, None),
            scratch.url
        )),
        "{stderr}"
    );
    assert!(has_token(&scratch).await);
    assert!(!has_token(&live).await);
    assert_eq!(
        live.hits.load(Ordering::SeqCst),
        1,
        "only has_token's own read"
    );
}

#[tokio::test]
async fn with_only_the_state_dir_auth_issue_finds_the_node_through_serve_json() {
    let (dir, id) = scratch_state("serve-json");
    let scratch = serve_node(&id).await;
    // This process is alive: the record stands for a running `serve`.
    write_serve_file(&dir, &scratch.url, &id, std::process::id());

    let out = tracon(&dir, &["auth", "issue", "--yes"])
        .output()
        .await
        .unwrap();
    let (_, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(has_token(&scratch).await);
}

#[tokio::test]
async fn a_tracon_url_naming_another_node_is_refused_and_changes_nothing() {
    let (dir, id) = scratch_state("other-node");
    let _scratch = serve_node(&id).await;
    let live = serve_node(&"f".repeat(64)).await;

    let out = tracon(&dir, &["auth", "issue", "--yes"])
        .env("TRACON_URL", &live.url)
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success());
    assert!(!stdout.contains("trc1."), "no token was printed: {stdout}");
    assert!(
        stderr.contains(&format!(
            "TRACON_URL points at {}",
            tracon::names::node(&"f".repeat(64), None)
        )) && stderr.contains(&format!("is {}", tracon::names::node(&id, None)))
            && stderr.contains("set TRACON_URL to the node you mean"),
        "{stderr}"
    );
    assert!(!has_token(&live).await);

    // Revoke and every other write go through the same check.
    let out = tracon(&dir, &["auth", "revoke", "--yes"])
        .env("TRACON_URL", &live.url)
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let out = tracon(&dir, &["work", "add", "nothing"])
        .env("TRACON_URL", &live.url)
        .output()
        .await
        .unwrap();
    let (_, stderr) = text(&out);
    assert!(!out.status.success());
    assert!(
        stderr.contains("set TRACON_URL to the node you mean"),
        "{stderr}"
    );
}

#[tokio::test]
async fn without_a_terminal_auth_issue_needs_yes() {
    let (dir, id) = scratch_state("no-tty");
    let scratch = serve_node(&id).await;

    for args in [&["auth", "issue"][..], &["auth", "revoke"][..]] {
        let out = tracon(&dir, args)
            .env("TRACON_URL", &scratch.url)
            .output()
            .await
            .unwrap();
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{args:?}");
        assert!(!stdout.contains("trc1."), "{stdout}");
        assert!(stderr.contains("pass --yes"), "{stderr}");
        assert!(!has_token(&scratch).await);
    }
}

#[tokio::test]
async fn the_old_url_flag_still_works_and_warns() {
    let (dir, id) = scratch_state("old-flag");
    let scratch = serve_node(&id).await;

    let out = tracon(
        &dir,
        &[
            "auth",
            "issue",
            "--yes",
            "--url",
            "https://node.example.ts.net",
        ],
    )
    .env("TRACON_URL", &scratch.url)
    .output()
    .await
    .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("--url is now --public-url"), "{stderr}");
    assert!(
        stdout.contains("https://node.example.ts.net/#token=trc1."),
        "{stdout}"
    );
    assert!(has_token(&scratch).await);

    let out = tracon(
        &dir,
        &[
            "auth",
            "issue",
            "--yes",
            "--public-url",
            "https://node.example.ts.net",
        ],
    )
    .env("TRACON_URL", &scratch.url)
    .output()
    .await
    .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("--url is now"), "{stderr}");
    assert!(
        stdout.contains("https://node.example.ts.net/#token=trc1."),
        "{stdout}"
    );
}

#[tokio::test]
async fn a_serve_json_naming_a_dead_pid_is_ignored_with_a_warning() {
    let (dir, id) = scratch_state("dead-pid");
    let scratch = serve_node(&id).await;
    // A pid that was, and is no longer.
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    write_serve_file(&dir, &scratch.url, &id, dead);

    // Read-only, so whatever answers the default address is not changed.
    let out = tracon(&dir, &["auth", "sessions"]).output().await.unwrap();
    let (_, stderr) = text(&out);
    assert!(
        stderr.contains(&format!(
            "serve.json in {} names pid {dead}, which is not running",
            dir.display()
        )),
        "{stderr}"
    );
    assert_eq!(scratch.hits.load(Ordering::SeqCst), 0);
    assert!(!has_token(&scratch).await);
}

/// Driving another node through a port-forward from a machine that runs its
/// own: `TRACON_URL` names it, the state directory is left at its default,
/// and the write goes through though the ids differ.
#[tokio::test]
async fn an_explicit_tracon_url_from_the_default_state_dir_is_not_checked() {
    let home = state::scratch("cli-target-default-home");
    let default_dir = home.join("state").join("tracon");
    std::fs::create_dir_all(&default_dir).unwrap();
    tracon::mesh::identity::load_or_generate_at(&default_dir.join("node-identity.seed")).unwrap();
    let forwarded = serve_node(&"e".repeat(64)).await;

    let out = tracon(&home, &["auth", "issue", "--yes"])
        .env_remove("TRACON_STATE_DIR")
        .env("XDG_STATE_HOME", home.join("state"))
        .env("HOME", &home)
        .env("TRACON_URL", &forwarded.url)
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.starts_with("trc1."), "{stdout}");
    assert!(has_token(&forwarded).await);
}

/// A named state directory with no identity (its node never started, or the
/// path is mistyped) doesn't fall through to whatever node answers: only a
/// node `TRACON_URL` names is written to.
#[tokio::test]
async fn a_state_dir_with_no_identity_writes_only_to_tracon_url() {
    let dir = state::scratch("cli-target-no-identity");
    let other = serve_node(&"d".repeat(64)).await;

    let out = tracon(&dir, &["auth", "issue", "--yes"])
        .env("TRACON_LISTEN", other.addr.to_string())
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success());
    assert!(!stdout.contains("trc1."), "{stdout}");
    assert!(
        stderr.contains("holds no node identity") && stderr.contains("set TRACON_URL"),
        "{stderr}"
    );
    assert!(!has_token(&other).await);
    assert!(
        !dir.join("node-identity.seed").exists(),
        "the check created no identity"
    );

    // A CLI used remotely, with TRACON_URL and TRACON_TOKEN, still works.
    let out = tracon(&dir, &["auth", "issue", "--yes"])
        .env("TRACON_URL", &other.url)
        .output()
        .await
        .unwrap();
    let (_, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(has_token(&other).await);
}

// `tracon work start`: a thin client over `POST /api/sessions`, resolving
// what the Composer resolves. The node's own start (readiness, plan, model,
// forwarding to a peer) is tested where it lives; here the node answers the
// post itself, so what is checked is what the CLI sent.

const PEER_A: &str = "ab12cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const PEER_B: &str = "ab12dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const REMOTE: &str = "https://github.com/example/widgets";

/// A node holding a `widgets` project with a forge remote, two peers whose
/// ids share a prefix (`homelab`, unreachable, and `bazzite`), and the
/// CLI's state directory for it.
async fn work_node(name: &str) -> (Served, PathBuf) {
    let (dir, id) = scratch_state(name);
    let node = serve_node(&id).await;
    let store = node.state.store();
    store
        .put_node(&support::rows::node_row(&id, "scratch"))
        .unwrap();
    let mut homelab = support::rows::node_row(PEER_A, "homelab");
    homelab.is_self = 0;
    homelab.reachable = 0;
    store.put_node(&homelab).unwrap();
    let mut bazzite = support::rows::node_row(PEER_B, "bazzite");
    bazzite.is_self = 0;
    store.put_node(&bazzite).unwrap();
    store
        .project_put(&tracon::store::ProjectRow {
            id: "proj-widgets".into(),
            channel: "personal".into(),
            name: "widgets".into(),
            remote_url: Some(REMOTE.into()),
            created_ms: 1,
        })
        .unwrap();
    (node, dir)
}

/// A task on `personal`, in the project given; its full id.
async fn task(node: &Served, title: &str, project: Option<&str>) -> String {
    let v: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/api/work", node.url))
        .json(&serde_json::json!({ "channel": "personal", "title": title, "project_id": project }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    v["id"].as_str().unwrap().to_string()
}

async fn work_start(node: &Served, dir: &Path, args: &[&str]) -> (bool, String, String) {
    let mut all = vec!["work", "start"];
    all.extend_from_slice(args);
    let out = tracon(dir, &all)
        .env("TRACON_URL", &node.url)
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    (out.status.success(), stdout, stderr)
}

fn posted(node: &Served) -> Vec<serde_json::Value> {
    node.posted.lock().unwrap().clone()
}

#[tokio::test]
async fn work_start_plans_a_task_without_a_plan_in_its_projects_repository() {
    let (node, dir) = work_node("work-start-plan").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;

    let (ok, stdout, stderr) = work_start(&node, &dir, &[&id[..8]]).await;
    assert!(ok, "{stderr}");
    let sent = posted(&node);
    assert_eq!(sent.len(), 1);
    let spec = sent[0].as_object().unwrap();
    assert_eq!(spec["channel"], "personal");
    assert_eq!(spec["repo_path"], REMOTE);
    assert_eq!(spec["work_item_id"], id.as_str());
    assert_eq!(spec["phase"], "plan");
    for unset in [
        "branch",
        "base",
        "model",
        "harness",
        "node_id",
        "budget_tokens",
    ] {
        assert!(!spec.contains_key(unset), "{unset} was sent: {spec:?}");
    }
    assert!(stdout.contains("plan (no plan yet)"), "{stdout}");
    assert!(
        stdout.contains("node         scratch\n"),
        "the node by name: {stdout}"
    );
    assert!(stdout.contains("feat/tracon-00000000c0de"), "{stdout}");
    assert!(stdout.contains("m/bound"), "the resolved model: {stdout}");
    assert!(
        stdout.contains(&format!(
            "{}/sessions/0190aaaa-0000-7000-8000-00000000c0de",
            node.url
        )),
        "{stdout}"
    );
}

#[tokio::test]
async fn work_start_executes_once_a_plan_exists_on_the_latest_sessions_branch() {
    let (node, dir) = work_node("work-start-execute").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;
    let store = node.state.store();
    // A plan session, then a later one on another branch.
    for (sid, branch, created) in [
        ("s-old", "feat/old", 1_000),
        ("s-new", "feat/plan-u2", 2_000),
    ] {
        let mut row = support::rows::session_row(sid, &node.state.node_id, "personal");
        row.work_item_id = Some(id.clone());
        row.branch = branch.into();
        row.phase = "plan".into();
        row.state = "ended".into();
        row.created_ms = created;
        store.insert_session(&row).unwrap();
    }
    // A plan slug whose document is gone is no plan.
    let slug = tracon::corpus::work::plan_slug(&id);
    store
        .conn()
        .execute(
            "UPDATE work_item SET phase_plan_slug = ?1 WHERE id = ?2",
            [&slug, &id],
        )
        .unwrap();
    let (ok, _, stderr) = work_start(&node, &dir, &[&id]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[0]["phase"], "plan");

    let res = reqwest::Client::new()
        .put(format!("{}/api/docs/personal/{slug}", node.url))
        .json(&serde_json::json!({ "body": "# Plan\n\nDo it." }))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.text().await.unwrap());

    let (ok, stdout, stderr) = work_start(&node, &dir, &[&id[..8]]).await;
    assert!(ok, "{stderr}");
    let spec = &posted(&node)[1];
    assert_eq!(spec["phase"], "execute");
    assert_eq!(spec["branch"], "feat/plan-u2");
    assert!(stdout.contains("execute (the task has a plan)"), "{stdout}");
    assert!(stdout.contains("feat/plan-u2"), "{stdout}");

    // What is given wins over what is found.
    let (ok, _, stderr) = work_start(
        &node,
        &dir,
        &[
            &id[..8],
            "--phase",
            "plan",
            "--branch",
            "feat/again",
            "--base",
            "develop",
            "--model",
            "m/a",
            "--harness",
            "native",
            "--budget",
            "5000",
        ],
    )
    .await;
    assert!(ok, "{stderr}");
    let spec = &posted(&node)[2];
    assert_eq!(spec["phase"], "plan");
    assert_eq!(spec["branch"], "feat/again");
    assert_eq!(spec["base"], "develop");
    assert_eq!(spec["model"], "m/a");
    assert_eq!(spec["harness"], "native");
    assert_eq!(spec["budget_tokens"], 5000);
}

#[tokio::test]
async fn work_start_resolves_the_node_by_name_or_prefix_and_refuses_an_ambiguous_one() {
    let (node, dir) = work_node("work-start-node").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;

    let (ok, stdout, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "BAZZITE"]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[0]["node_id"], PEER_B);
    assert!(stdout.contains("node         bazzite\n"), "{stdout}");
    assert!(!stderr.contains("not reachable"), "{stderr}");

    let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "ab12c"]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[1]["node_id"], PEER_A);
    assert!(stderr.contains("node homelab is not reachable"), "{stderr}");

    let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "self"]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[2]["node_id"], node.state.node_id.as_str());

    // A node is also found by the generated name the node's own pages and
    // messages give it.
    let generated = tracon::names::node(PEER_B, None);
    let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8], "--node", &generated]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[3]["node_id"], PEER_B);

    for (text, says) in [
        ("ab12", "names more than one node"),
        ("nowhere", "no node \"nowhere\""),
    ] {
        let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8], "--node", text]).await;
        assert!(!ok, "{text}");
        assert!(stderr.contains(says), "{stderr}");
        assert!(
            stderr.contains("homelab") && stderr.contains("bazzite"),
            "the known nodes are listed: {stderr}"
        );
    }
    assert_eq!(
        posted(&node).len(),
        4,
        "nothing was posted for a refused --node"
    );
}

#[tokio::test]
async fn work_start_without_a_project_needs_repo_and_json_prints_the_row() {
    let (node, dir) = work_node("work-start-repo").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "loose task", None).await;

    let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8]]).await;
    assert!(!ok);
    assert!(
        stderr.contains("has no project") && stderr.contains("--repo"),
        "{stderr}"
    );
    assert!(posted(&node).is_empty());

    let (ok, stdout, stderr) = work_start(
        &node,
        &dir,
        &[
            &id[..8],
            "--repo",
            "https://github.com/example/other",
            "--json",
        ],
    )
    .await;
    assert!(ok, "{stderr}");
    assert_eq!(
        posted(&node)[0]["repo_path"],
        "https://github.com/example/other"
    );
    let row: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(row["id"], "0190aaaa-0000-7000-8000-00000000c0de");
    assert_eq!(row["work_item_id"], id.as_str());
}

#[tokio::test]
async fn work_start_prints_the_nodes_refusal_and_fails() {
    let (node, dir) = work_node("work-start-refused").await;
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;

    // The node itself answers: execute on a task with no plan.
    let (ok, stdout, stderr) = work_start(
        &node,
        &dir,
        &[&id[..8], "--phase", "execute", "--model", "m/a"],
    )
    .await;
    assert!(!ok, "{stdout}");
    assert_eq!(posted(&node).len(), 1);
    assert!(
        stderr.contains("execute needs a plan: run a plan session for this task first"),
        "{stderr}"
    );
    assert!(!stdout.contains("started"), "{stdout}");
}

/// A start whose node could not say whether its peer made the session is
/// sent once more with the same request id, which cannot make a second one;
/// every start carries one, a given `--request-id` as given.
#[tokio::test]
async fn work_start_retries_an_unknown_outcome_with_the_same_request_id() {
    let (node, dir) = work_node("work-start-unknown-once").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;
    node.unknown.store(1, Ordering::SeqCst);

    let (ok, stdout, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "bazzite"]).await;
    assert!(ok, "{stderr}");
    let sent = posted(&node);
    assert_eq!(sent.len(), 2, "{sent:?}");
    let request_id = sent[0]["request_id"].as_str().unwrap().to_string();
    assert!(!request_id.is_empty());
    assert_eq!(sent[1]["request_id"], request_id.as_str());
    assert_eq!(sent[1]["node_id"], PEER_B);
    assert!(stderr.contains(&request_id), "{stderr}");
    assert!(stdout.contains("started 0190aaaa"), "{stdout}");

    // A fresh start is a fresh request; a given id is sent as given.
    let (ok, _, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "bazzite"]).await;
    assert!(ok, "{stderr}");
    assert_ne!(posted(&node)[2]["request_id"], request_id.as_str());
    let (ok, _, stderr) = work_start(
        &node,
        &dir,
        &[&id[..8], "--node", "bazzite", "--request-id", "given-1"],
    )
    .await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[3]["request_id"], "given-1");
}

/// Still unknown after the retry: the start fails, and says how to check
/// and how to retry without starting a second session.
#[tokio::test]
async fn work_start_that_stays_unknown_names_the_check_and_the_safe_retry() {
    let (node, dir) = work_node("work-start-unknown").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let id = task(&node, "supervise plugins", Some("proj-widgets")).await;
    node.unknown.store(usize::MAX, Ordering::SeqCst);

    let (ok, stdout, stderr) = work_start(&node, &dir, &[&id[..8], "--node", "bazzite"]).await;
    assert!(!ok, "{stdout}");
    let sent = posted(&node);
    assert_eq!(sent.len(), 2, "one retry, no more: {sent:?}");
    let request_id = sent[0]["request_id"].as_str().unwrap();
    assert_eq!(sent[1]["request_id"], request_id);
    let task_name = tracon::names::task(&id);
    assert!(
        stderr.contains(&format!("tracon work show {task_name} --channel personal")),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("--request-id {request_id}")),
        "{stderr}"
    );
    assert!(stderr.contains("may still be created"), "{stderr}");
    assert!(!stdout.contains("started"), "{stdout}");
}

/// `tracon session start` with the scratch node, in `cwd`, with `stdin` fed
/// to it when given.
async fn session_start(
    node: &Served,
    dir: &Path,
    cwd: &Path,
    stdin: Option<&str>,
    args: &[&str],
) -> (bool, String, String) {
    use tokio::io::AsyncWriteExt;
    let mut all = vec!["session", "start"];
    all.extend_from_slice(args);
    let mut cmd = tracon(dir, &all);
    cmd.env("TRACON_URL", &node.url)
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if stdin.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(text.as_bytes()).await.unwrap();
        drop(pipe);
    }
    let out = child.wait_with_output().await.unwrap();
    let (stdout, stderr) = text(&out);
    (out.status.success(), stdout, stderr)
}

/// A scratch Git checkout with the remotes given, as `(name, url)`.
fn checkout(name: &str, remotes: &[(&str, &str)]) -> PathBuf {
    let dir = state::scratch(&format!("cli-checkout-{name}"));
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    for (remote, url) in remotes {
        git(&["remote", "add", remote, url]);
    }
    dir
}

#[tokio::test]
async fn session_start_sends_the_prompt_and_every_choice_and_prints_the_session() {
    let (node, dir) = work_node("session-start-flags").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let elsewhere = state::scratch("cli-session-start-nowhere");

    let (ok, stdout, stderr) = session_start(
        &node,
        &dir,
        &elsewhere,
        None,
        &[
            "Bump the lockfile",
            "--repo",
            "git@github.com:Example/Other.git",
            "--branch",
            "feat/bump",
            "--base",
            "develop",
            "--model",
            "m/a",
            "--harness",
            "native",
            "--budget",
            "5000",
            "--node",
            "bazzite",
        ],
    )
    .await;
    assert!(ok, "{stderr}");
    let sent = posted(&node);
    assert_eq!(sent.len(), 1);
    let spec = sent[0].as_object().unwrap();
    assert_eq!(spec["channel"], "personal");
    assert_eq!(spec["repo_path"], "github.com/Example/Other");
    assert_eq!(spec["initial_prompt"], "Bump the lockfile");
    assert_eq!(spec["phase"], "execute");
    assert_eq!(spec["branch"], "feat/bump");
    assert_eq!(spec["base"], "develop");
    assert_eq!(spec["model"], "m/a");
    assert_eq!(spec["harness"], "native");
    assert_eq!(spec["budget_tokens"], 5000);
    assert_eq!(spec["node_id"], PEER_B);
    assert!(!spec.contains_key("work_item_id"), "{spec:?}");
    assert!(
        !spec["request_id"].as_str().unwrap_or("").is_empty(),
        "every start carries a request id"
    );
    let name = tracon::names::session("0190aaaa-0000-7000-8000-00000000c0de");
    assert!(
        stdout.contains(&format!(
            "started 0190aaaa-0000-7000-8000-00000000c0de {name}"
        )),
        "the id and the name: {stdout}"
    );
    assert!(stdout.contains("node         bazzite\n"), "{stdout}");

    // `--json` prints the session as the node returned it.
    let (ok, stdout, stderr) = session_start(
        &node,
        &dir,
        &elsewhere,
        None,
        &["again", "--repo", "github.com/example/widgets", "--json"],
    )
    .await;
    assert!(ok, "{stderr}");
    let row: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(row["id"], "0190aaaa-0000-7000-8000-00000000c0de");
    assert_eq!(row["repo_path"], "github.com/example/widgets");
}

#[tokio::test]
async fn session_start_reads_the_prompt_from_stdin_and_the_repository_from_the_checkout() {
    let (node, dir) = work_node("session-start-cwd").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let here = checkout(
        "origin",
        &[
            ("upstream", "https://gitlab.com/other/thing.git"),
            ("origin", "https://github.com/example/widgets.git"),
        ],
    );

    let (ok, _, stderr) =
        session_start(&node, &dir, &here, Some("Fix the flaky test\n"), &["-"]).await;
    assert!(ok, "{stderr}");
    let spec = &posted(&node)[0];
    assert_eq!(spec["repo_path"], "github.com/example/widgets");
    assert_eq!(spec["initial_prompt"], "Fix the flaky test\n");

    // No origin: the only remote.
    let only = checkout("only", &[("forge", "git@gitlab.com:group/sub/proj.git")]);
    let (ok, _, stderr) = session_start(&node, &dir, &only, None, &["go"]).await;
    assert!(ok, "{stderr}");
    assert_eq!(posted(&node)[1]["repo_path"], "gitlab.com/group/sub/proj");
}

#[tokio::test]
async fn session_start_with_no_forge_remote_here_names_the_repo_flag() {
    let (node, dir) = work_node("session-start-no-remote").await;
    node.answer_sessions.store(true, Ordering::SeqCst);
    let cases = [
        (
            state::scratch("cli-session-start-plain"),
            "not a Git checkout",
        ),
        (checkout("none", &[]), "has no remote"),
        (
            checkout(
                "two",
                &[
                    ("a", "https://github.com/o/a"),
                    ("b", "https://github.com/o/b"),
                ],
            ),
            "no origin and 2 other remotes",
        ),
        (
            checkout("elsewhere", &[("origin", "https://example.com/o/r.git")]),
            "is not a GitHub or GitLab repository",
        ),
    ];
    for (cwd, says) in cases {
        let (ok, stdout, stderr) = session_start(&node, &dir, &cwd, None, &["go"]).await;
        assert!(!ok, "{stdout}");
        assert!(stderr.contains(says), "{says}: {stderr}");
        assert!(stderr.contains("--repo"), "{stderr}");
    }
    assert!(posted(&node).is_empty(), "nothing was posted");

    let (ok, _, stderr) = session_start(
        &node,
        &dir,
        &checkout("empty", &[("origin", "https://github.com/o/r")]),
        Some("  \n"),
        &["-"],
    )
    .await;
    assert!(!ok);
    assert!(stderr.contains("the prompt is empty"), "{stderr}");
}

#[tokio::test]
async fn session_start_prints_the_nodes_refusal_and_fails() {
    let (node, dir) = work_node("session-start-refused").await;
    let elsewhere = state::scratch("cli-session-start-refused-cwd");

    // A budget below zero is no budget; the node says so.
    let (ok, stdout, stderr) = session_start(
        &node,
        &dir,
        &elsewhere,
        None,
        &[
            "plan it",
            "--repo",
            "github.com/example/widgets",
            "--budget=-1",
        ],
    )
    .await;
    assert!(!ok, "{stdout}");
    assert_eq!(posted(&node).len(), 1);
    assert!(stderr.contains("budget must not be negative"), "{stderr}");
    assert!(!stdout.contains("started"), "{stdout}");
}

/// `move-home` runs only at the home node: `--node` is refused before any
/// config is read, here a node.toml that would not even parse (#1388).
#[tokio::test]
async fn move_home_through_another_node_is_refused_up_front() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("node.toml"), "this is not toml [").unwrap();
    let out = tracon(
        dir.path(),
        &[
            "--node",
            "homelab",
            "mesh",
            "move-home",
            "--to",
            "https://mesh.example.org",
            "--yes",
        ],
    )
    .output()
    .await
    .unwrap();
    assert!(!out.status.success());
    let (_, err) = text(&out);
    assert!(
        err.contains("move-home runs at the home node itself"),
        "{err}"
    );
    assert!(err.contains("homelab"), "{err}");
    assert!(!err.contains("node.toml"), "{err}");
}

/// A node that relays `--node` requests, faked: it answers `/api/node` as
/// `self_id`, lists itself and `bazzite` (PEER_B) at `/api/nodes`, and
/// answers the relayed credential routes as bazzite would, keeping every
/// request it is sent.
async fn relaying_node(
    self_id: &str,
) -> (
    String,
    Arc<std::sync::Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
) {
    use axum::{routing::get, Json};
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = seen.clone();
    let me = self_id.to_string();
    let nodes = serde_json::json!([
        { "id": me, "name": "scratch", "is_self": true },
        { "id": PEER_B, "name": "bazzite", "is_self": false },
    ]);
    let app = axum::Router::new()
        .route("/api/awake", get(|| async { "ok" }))
        .route(
            "/api/node",
            get(move || {
                let me = me.clone();
                async move { Json(serde_json::json!({ "id": me, "name": "scratch" })) }
            }),
        )
        .route(
            "/api/nodes",
            get(move || {
                let nodes = nodes.clone();
                async move { Json(nodes) }
            }),
        )
        .route(
            &format!("/api/nodes/{PEER_B}/admin/credentials"),
            get(|| async {
                Json(serde_json::json!([{
                    "name": "bazzite-mail", "kind": "env", "provider": null,
                    "channels": ["personal"], "nodes": [], "repos": [],
                    "identity": null, "expires_ms": null, "env_keys": ["TOKEN"],
                }]))
            }),
        )
        .route(
            &format!("/api/nodes/{PEER_B}/admin/credentials/import"),
            axum::routing::post(|| async {
                Json(serde_json::json!({ "imported": ["fresh"], "shared": {} }))
            }),
        )
        .route(
            &format!("/api/nodes/{PEER_B}/admin/credentials/revokes"),
            get(|| async { Json(serde_json::json!([])) }),
        )
        .layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let keep = keep.clone();
                async move {
                    keep.lock()
                        .unwrap()
                        .push(format!("{} {}", req.method(), req.uri().path()));
                    next.run(req).await
                }
            },
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (url, seen, task)
}

/// A credentials file for `import`, in `dir`.
fn credentials_file(dir: &Path) -> PathBuf {
    let file = dir.join("incoming.toml");
    std::fs::write(
        &file,
        "[credentials.fresh]\nchannels = [\"personal\"]\n[credentials.fresh.env]\nTOKEN = \"t\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    file
}

/// `credential ls --node` lists the peer's credentials, not this node's, and
/// `import --node` says it imported into the peer, by its name (#1603).
#[tokio::test]
async fn credential_commands_with_node_act_on_and_name_the_peer() {
    let (dir, id) = scratch_state("credential-peer");
    let (url, seen, _task) = relaying_node(&id).await;
    // A credential in the local store, which `--node` must not print.
    let local = dir.join("local.toml");
    std::fs::write(
        &local,
        "[credentials.local-only]\nchannels = [\"personal\"]\n[credentials.local-only.env]\nX = \"y\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let out = tracon(&dir, &["credential", "import", local.to_str().unwrap()])
        .env("TRACON_URL", "http://127.0.0.1:9")
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "{:?}", text(&out));

    let out = tracon(&dir, &["--node", "bazzite", "credential", "ls"])
        .env("TRACON_URL", &url)
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("bazzite-mail"), "{stdout}");
    assert!(!stdout.contains("local-only"), "{stdout}");
    assert!(!stdout.contains("TOKEN"), "no env keys or values: {stdout}");

    let file = credentials_file(&dir);
    let out = tracon(
        &dir,
        &[
            "--node",
            "bazzite",
            "credential",
            "import",
            file.to_str().unwrap(),
        ],
    )
    .env("TRACON_URL", &url)
    .output()
    .await
    .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.contains(&format!(
            "1 credential imported into node bazzite (through the node at {url})"
        )),
        "{stdout}"
    );

    let out = tracon(&dir, &["--node", "bazzite", "credential", "revokes"])
        .env("TRACON_URL", &url)
        .output()
        .await
        .unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.contains("no credential revokes on node bazzite"),
        "{stdout}"
    );

    let out = tracon(
        &dir,
        &[
            "--node",
            "bazzite",
            "credential",
            "revokes",
            "--cancel",
            "abcd1234",
        ],
    )
    .env("TRACON_URL", &url)
    .output()
    .await
    .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).1.contains("is not sent to another node"),
        "{:?}",
        text(&out)
    );

    let seen = seen.lock().unwrap().clone();
    assert!(
        seen.contains(&format!("GET /api/nodes/{PEER_B}/admin/credentials")),
        "{seen:?}"
    );
    assert!(
        seen.contains(&format!(
            "POST /api/nodes/{PEER_B}/admin/credentials/import"
        )),
        "{seen:?}"
    );
    // The local store still holds only what was imported into it.
    let local_ls = tracon(&dir, &["credential", "ls"])
        .env("TRACON_URL", "http://127.0.0.1:9")
        .output()
        .await
        .unwrap();
    let (stdout, _) = text(&local_ls);
    assert!(
        stdout.contains("local-only") && !stdout.contains("fresh"),
        "{stdout}"
    );
}

/// An unknown `--node` fails `ls` and `import` without printing the local
/// list, and with no node running to relay through, `import` and `rm` fail
/// without touching the local store (#1603).
#[tokio::test]
async fn credential_commands_with_a_bad_or_unreachable_node_change_nothing() {
    let (dir, id) = scratch_state("credential-bad-peer");
    let (url, seen, _task) = relaying_node(&id).await;
    let file = credentials_file(&dir);
    let file = file.to_str().unwrap();
    let listing = || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let before = listing();

    for args in [
        vec!["--node", "no-such-node-xyz", "credential", "ls"],
        vec!["--node", "no-such-node-xyz", "credential", "import", file],
        vec!["--node", "scratch", "credential", "ls"],
    ] {
        let out = tracon(&dir, &args)
            .env("TRACON_URL", &url)
            .output()
            .await
            .unwrap();
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{args:?}: {stdout}");
        assert!(stdout.is_empty(), "{args:?}: {stdout}");
        assert!(
            stderr.contains("no node of the mesh is named no-such-node-xyz")
                || stderr.contains("leave --node out"),
            "{args:?}: {stderr}"
        );
    }
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|r| r.starts_with("GET /api/node")),
        "nothing but the node lookups was sent: {:?}",
        seen.lock().unwrap()
    );

    for args in [
        vec!["--node", "bazzite", "credential", "import", file],
        vec!["--node", "bazzite", "credential", "rm", "fresh"],
    ] {
        let out = tracon(&dir, &args)
            .env("TRACON_URL", "http://127.0.0.1:9")
            .output()
            .await
            .unwrap();
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{args:?}: {stdout}");
        assert!(
            stderr.contains("which must be running"),
            "{args:?}: {stderr}"
        );
    }
    assert_eq!(
        listing(),
        before,
        "nothing was written to the state directory"
    );
}

/// A session on a workspace whose working tree holds a committed and an
/// uncommitted file.
async fn session_with_files(node: &Served, id: &str, state: &str) {
    let from = state::scratch(&format!("cli-download-{id}"));
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&from)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(from.join("committed.txt"), "kept").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    std::fs::write(from.join("uncommitted.txt"), "not yet").unwrap();
    let workspace = tracon::workspace::Workspace {
        id: id.into(),
        volume: tracon::workspace::volume_name(id),
        snapshot: tracon::workspace::snapshot_path(id),
    };
    tracon::workspace::import(&tracon::runner::local::LocalBackend, &workspace, &from)
        .await
        .unwrap();
    let mut row = support::rows::session_row(id, &node.state.node_id, "personal");
    row.repo_path = format!("workspace://{id}");
    row.worktree_path = None;
    row.state = state.into();
    let store = node.state.manager.store();
    store.ensure_peer_node(&node.state.node_id).unwrap();
    store.insert_session(&row).unwrap();
}

fn zip_names(bytes: Vec<u8>) -> Vec<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().to_string())
        .collect()
}

async fn download(node: &Served, dir: &Path, args: &[&str]) -> std::process::Output {
    tracon(dir, &[&["session", "download"], args].concat())
        .env("TRACON_URL", &node.url)
        .current_dir(dir)
        .output()
        .await
        .unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn session_download_writes_the_files_of_running_and_ended_sessions() {
    let node = serve_node("n-download").await;
    let dir = state::scratch("cli-download-out");
    for (id, state) in [
        ("0190aaaa-0000-7000-8000-0000000d0001", "idle"),
        ("0190aaaa-0000-7000-8000-0000000d0002", "done"),
    ] {
        session_with_files(&node, id, state).await;
        let out = download(&node, &dir, &[id]).await;
        let (stdout, stderr) = text(&out);
        assert!(out.status.success(), "{stderr}");
        let name = format!("workspace-{id}.zip");
        assert_eq!(stdout.trim(), name);
        let names = zip_names(std::fs::read(dir.join(&name)).unwrap());
        for file in ["committed.txt", "uncommitted.txt"] {
            assert!(names.iter().any(|n| n == file), "{state}: {names:?}");
        }
    }
}

#[tokio::test]
async fn session_download_replaces_a_file_only_with_force_and_writes_to_stdout() {
    let node = serve_node("n-download-force").await;
    let dir = state::scratch("cli-download-force");
    let id = "0190aaaa-0000-7000-8000-0000000d0003";
    session_with_files(&node, id, "idle").await;
    std::fs::write(dir.join("mine.zip"), "mine").unwrap();

    let out = download(&node, &dir, &[id, "-o", "mine.zip"]).await;
    assert!(!out.status.success());
    assert!(text(&out).1.contains("--force"), "{:?}", text(&out));
    assert_eq!(std::fs::read(dir.join("mine.zip")).unwrap(), b"mine");

    let out = download(&node, &dir, &[id, "-o", "mine.zip", "--force"]).await;
    assert!(out.status.success(), "{:?}", text(&out));
    assert!(!zip_names(std::fs::read(dir.join("mine.zip")).unwrap()).is_empty());

    let before = listing(&dir);
    let out = download(&node, &dir, &[id, "-o", "-"]).await;
    assert!(out.status.success(), "{:?}", text(&out));
    assert!(zip_names(out.stdout).iter().any(|n| n == "uncommitted.txt"));
    assert_eq!(listing(&dir), before);
}

#[tokio::test]
async fn session_download_takes_an_imported_workspace_that_ran_no_session() {
    let node = serve_node("n-download-import").await;
    let dir = state::scratch("cli-download-import");
    let boundary = "tracon-test";
    let imported: serde_json::Value = reqwest::Client::new()
        .post(format!("{}/api/workspaces/import", node.url))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(format!(
            "--{boundary}\r\ncontent-disposition: form-data; name=\"files\"; \
             filename=\"notes/a.txt\"\r\n\r\nhello\r\n--{boundary}--\r\n"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = imported["workspace_id"].as_str().expect("an import");
    let out = download(&node, &dir, &[id, "-o", "import.zip"]).await;
    assert!(out.status.success(), "{:?}", text(&out));
    let names = zip_names(std::fs::read(dir.join("import.zip")).unwrap());
    assert!(names.iter().any(|n| n == "notes/a.txt"), "{names:?}");
}

#[tokio::test]
async fn session_download_of_an_unknown_id_or_a_peer_fails_and_leaves_no_file() {
    let node = serve_node("n-download-unknown").await;
    let dir = state::scratch("cli-download-unknown");
    for given in ["0190aaaa-0000-7000-8000-0000000dffff", "nobody"] {
        let out = download(&node, &dir, &[given]).await;
        assert!(!out.status.success(), "{given}: {:?}", text(&out));
        assert!(!text(&out).1.trim().is_empty(), "{given}");
    }
    let out = download(&node, &dir, &["nobody", "--node", "homelab"]).await;
    assert!(!out.status.success());
    assert!(text(&out).1.contains("on that node"), "{:?}", text(&out));
    assert_eq!(listing(&dir), Vec::<String>::new());
}
