//! Setting a repository up once, through the tools a session calls: a draft
//! read from the default branch, a trial of it, and a proposal the node
//! writes only once the operator allows it.

#[path = "support/mod.rs"]
mod support;
use support::{
    harness::{harness, harness_on, Harness},
    rows::session_row,
    state,
};

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tracon::boundary::{
    Backend, BoundaryError, BoundaryReport, BuildFailure, BuiltImage, ImageBuild, ImageBuilder,
    ImageStore, StepsBuild, StepsBuilder,
};
use tracon::config::Config;
use tracon::runner::{local::LocalBackend, Mount, Runner};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

fn git(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A repository whose default branch has a `just check` recipe and a Cargo
/// lockfile, cloned on the node, and a session `s1` working in it.
fn repository(h: &Harness) -> ManagedRepo {
    repository_for(h, "s1")
}

/// A managed clone a test's session works in. Each test gets its own, even
/// for one session id, since tests run at once.
struct ManagedRepo(std::path::PathBuf);

impl ManagedRepo {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

/// As `repository`, for a session of the test's own. Trials are the node's,
/// not the store's, and one session runs one at a time: a test that waits on
/// its own trial does not share a session with another test's.
fn repository_for(h: &Harness, session_id: &str) -> ManagedRepo {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = state::managed_clone(&format!("setup-{session_id}-{n}"));
    std::fs::write(root.join("justfile"), "check:\n    cargo test\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(root.join("Cargo.lock"), "").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "init"]);
    git(&root, &["push", "-q", "origin", "main"]);
    // What the working tree says after the commit is not the default branch.
    std::fs::write(root.join("package.json"), r#"{"scripts":{"test":"x"}}"#).unwrap();
    let mut session = session_row(session_id, "n1", "personal");
    session.repo_path = root.to_string_lossy().to_string();
    h.store.insert_session(&session).unwrap();
    ManagedRepo(root)
}

async fn tool(h: &Harness, name: &str, args: Value) -> Result<Value, String> {
    tool_as(h, "s1", name, args).await
}

async fn tool_as(h: &Harness, session_id: &str, name: &str, args: Value) -> Result<Value, String> {
    let ctx = tracon::mcp::CallContext::session(session_id, "personal", "n1");
    h.tools.call(&ctx, name, &args).await
}

async fn answer(h: &Harness, id: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permissions/{id}/answer"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    // At the node: some answers are admin actions, which only a local caller
    // makes without a passkey.
    let mut req = req;
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5000,
        ))));
    let res = h.operator.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_draft_is_read_from_the_default_branch() {
    let h = harness().await;
    let dir = repository(&h);
    let draft = tool(&h, "repo_setup_draft", json!({})).await.unwrap();
    assert_eq!(draft["entry"]["checks"], json!(["just check"]), "{draft}");
    assert_eq!(draft["entry"]["prepare"], json!(["cargo fetch --locked"]));
    assert_eq!(draft["entry"]["egress"], json!(["crates"]));
    assert_eq!(draft["entry"]["path"], json!(dir.path().to_string_lossy()));
    assert!(draft["current"].is_null());
    assert!(
        !draft.to_string().contains("package.json"),
        "the working tree was read: {draft}"
    );
}

#[tokio::test]
async fn a_proposal_is_written_only_once_the_operator_allows_it() {
    let h = harness().await;
    let dir = repository(&h);
    let repo = dir.path().to_path_buf();
    let asked = tool(
        &h,
        "repo_setup_propose",
        json!({
            "checks": ["just check"],
            "prepare": ["cargo fetch --locked"],
            "egress": ["crates"],
            "why": "the trial passed",
            "run_notes": "  `just dev` serves it on :8080; `just seed` loads the fixtures.  ",
        }),
    )
    .await
    .unwrap();
    assert_eq!(asked["state"], "awaiting_operator", "{asked}");
    let id = asked["approval_id"].as_str().unwrap().to_string();
    assert!(!h.manager.cfg().repos().iter().any(|e| e.matches(&repo)));
    let (_, notes, _) = h.store.manifest_contents("personal").unwrap();
    assert!(notes.is_empty(), "the notes waited for the operator too");

    // Nothing an agent sends writes it: the write runs only from the card.
    let card = h.store.get_approval(&id).unwrap().unwrap();
    let arguments: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(arguments["repo"], json!(repo.to_string_lossy()));

    let (status, body) = answer(&h, &id, json!({ "option_id": "allow_once" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut settled = None;
    for _ in 0..100 {
        let row = h.store.get_approval(&id).unwrap().unwrap();
        if row.is_settled() {
            settled = Some(row);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let settled = settled.expect("the approval settles");
    assert_eq!(settled.state, "succeeded", "{:?}", settled.reason);
    let repos = h.manager.cfg().repos();
    let entry = repos.iter().find(|e| e.matches(&repo)).expect("written");
    // Written by the repository's forge identity, which names the clone.
    let identity = tracon::forge::managed_identity(&Config::state_dir(), &repo).unwrap();
    assert!(identity.starts_with("github.com/setup-s1-"), "{identity}");
    assert_eq!(entry.path, std::path::PathBuf::from(identity));
    assert_eq!(
        entry.checks.as_deref(),
        Some(&["just check".to_string()][..])
    );
    assert_eq!(entry.egress, ["crates"]);
    assert!(!entry.session_egress);
    let file = tracon::config::Config::try_load().unwrap();
    assert!(file.repo.iter().any(|e| e.matches(&repo)));

    // How to run it became a standing note on the session's channel.
    let (_, notes, _) = h.store.manifest_contents("personal").unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].name, tracon::mcp::setup::run_notes_name(&repo));
    assert_eq!(
        notes[0].body,
        "`just dev` serves it on :8080; `just seed` loads the fixtures."
    );
}

#[tokio::test]
async fn a_proposal_the_node_would_refuse_raises_no_card() {
    let h = harness().await;
    let _dir = repository(&h);
    let refused = tool(
        &h,
        "repo_setup_propose",
        json!({ "checks": ["just check"], "image": "node:22" }),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("digest") || refused.contains("pinned"),
        "{refused}"
    );
    assert!(h.store.open_permission_views().unwrap().is_empty());
    // And one that opened its sessions' egress is not something it can ask.
    let schema = h
        .tools
        .list("personal", "n1")
        .into_iter()
        .find(|tool| tool["name"] == "repo_setup_propose")
        .unwrap();
    assert!(schema["inputSchema"]["properties"]
        .get("session_egress")
        .is_none());
}

#[tokio::test]
async fn a_trial_runs_each_check_and_names_what_it_could_not_reach() {
    let h = harness().await;
    let _dir = repository(&h);
    let trial = tool(
        &h,
        "repo_setup_try",
        json!({
            "checks": ["test -f justfile", "exit 3"],
            "egress": ["crates"],
            "wait_secs": 30,
        }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "failed", "{trial}");
    assert_eq!(trial["steps"][0]["ok"], true, "{trial}");
    assert_eq!(trial["steps"][1]["exit"], 3, "{trial}");
    // This session holds no grant, so preparation would have reached nothing.
    assert!(trial["egress_tried"].as_array().unwrap().is_empty());
    assert!(trial["egress_not_tried"]
        .as_array()
        .unwrap()
        .contains(&json!("crates.io")));
    let again = tool(
        &h,
        "repo_setup_try",
        json!({ "trial_id": trial["id"], "wait_secs": 0 }),
    )
    .await
    .unwrap();
    assert_eq!(again["id"], trial["id"]);
}

/// The local backend, with a builder that records what it was asked to build
/// instead of running Podman.
#[derive(Default)]
struct Building {
    built: Mutex<Vec<String>>,
    /// What `unavailable` says, one answer per question; `None` once
    /// these run out.
    down: Mutex<std::collections::VecDeque<Option<String>>>,
}

impl Building {
    fn builds(&self) -> Vec<String> {
        self.built.lock().unwrap().clone()
    }
}

#[async_trait]
impl ImageBuilder for Building {
    async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure> {
        let mut built = self.built.lock().unwrap();
        built.push(build.tag.to_string());
        let name = build.tag.rsplit_once(':').unwrap().0;
        Ok(BuiltImage {
            image: format!("{name}@sha256:{:064x}", built.len()),
            log_tail: "built".into(),
        })
    }
}

#[async_trait]
impl StepsBuilder for Building {
    async fn build_steps(
        &self,
        build: ImageBuild<'_>,
        steps: &StepsBuild<'_>,
    ) -> Result<BuiltImage, BuildFailure> {
        ImageBuilder::build_steps(self, build, steps).await
    }
}

#[async_trait]
impl ImageStore for Building {
    async fn exists(&self, _image: &str) -> bool {
        true
    }
    async fn identity(&self, _image: &str) -> Option<String> {
        None
    }
    async fn remove(&self, _image: &str) {}
    async fn unavailable(&self) -> Option<String> {
        self.down.lock().unwrap().pop_front().flatten()
    }
}

#[async_trait]
impl Backend for Building {
    fn kind(&self) -> &'static str {
        "building"
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        None
    }
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        LocalBackend.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        LocalBackend.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner(extra)
    }
    fn runner_for(&self, harness_id: &str, extra: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner_for(harness_id, extra)
    }
    fn image_store(&self) -> Option<&dyn ImageStore> {
        Some(self)
    }
    fn image_builder(&self) -> Option<&dyn ImageBuilder> {
        Some(self)
    }
    fn steps_builder(&self) -> Result<&dyn StepsBuilder, String> {
        Ok(self)
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        LocalBackend.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        LocalBackend.export_volume(volume, destination).await
    }
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        LocalBackend.clone_volume(source, destination).await
    }
    async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        LocalBackend.remove_volume(volume).await
    }
    fn harness_host(&self) -> String {
        LocalBackend.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        LocalBackend.reconcile(names).await
    }
}

/// A dev Dockerfile on the default branch.
fn dev_dockerfile(root: &std::path::Path) {
    dockerfile_from(root, "debian");
}

fn dockerfile_from(root: &std::path::Path, from: &str) {
    std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
    std::fs::write(
        root.join(".devcontainer/Dockerfile"),
        format!("FROM {from}\n"),
    )
    .unwrap();
    git(root, &["add", ".devcontainer"]);
    git(root, &["commit", "-qm", "devcontainer"]);
    git(root, &["push", "-q", "origin", "main"]);
}

async fn settled(h: &Harness, id: &str) -> tracon::store::approvals::ApprovalRow {
    for _ in 0..100 {
        let row = h.store.get_approval(id).unwrap().unwrap();
        if row.is_settled() {
            return row;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the approval did not settle");
}

/// A first-time setup is proven in the image its Dockerfile builds, not in
/// the harness image: the build is held for the operator, since it runs with
/// the network outside the boundary, and once built the same Dockerfile is
/// tried again without asking or building.
#[tokio::test]
async fn a_dockerfile_is_built_for_a_trial_once_the_operator_allows_it() {
    let backend = Arc::new(Building::default());
    let h = harness_on(Config::default(), backend.clone()).await;
    let dir = repository_for(&h, "s-build");
    dev_dockerfile(dir.path());
    let args = json!({
        "dockerfile": ".devcontainer/Dockerfile",
        "checks": ["test -f justfile"],
        "wait_secs": 30,
    });

    let held = tool_as(&h, "s-build", "repo_setup_try", args.clone())
        .await
        .unwrap();
    assert_eq!(held["state"], "awaiting_operator", "{held}");
    assert!(backend.builds().is_empty(), "built before it was allowed");
    let id = held["approval_id"].as_str().unwrap().to_string();
    let card = h.store.get_approval(&id).unwrap().unwrap();
    assert!(
        card.title.starts_with("repo_setup_try ")
            && card
                .title
                .contains(": build .devcontainer/Dockerfile from origin/main at "),
        "{}",
        card.title
    );
    let asked: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(asked["repo"], json!(dir.path().to_string_lossy()));
    assert_eq!(asked["checks"], json!(["test -f justfile"]));
    assert!(asked.get("wait_secs").is_none(), "{asked}");
    // Asking again while it waits is the same card.
    let again = tool_as(&h, "s-build", "repo_setup_try", args.clone())
        .await
        .unwrap();
    assert_eq!(again["approval_id"], held["approval_id"]);

    // What the card names is what is built: not another Dockerfile.
    let mut edited = asked.clone();
    edited["dockerfile"] = json!("Dockerfile");
    let (status, _) = answer(
        &h,
        &id,
        json!({ "option_id": "allow_once", "arguments": edited }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, body) = answer(&h, &id, json!({ "option_id": "allow_once" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let settled = settled(&h, &id).await;
    assert_eq!(settled.state, "succeeded", "{:?}", settled.reason);
    let started: Value = serde_json::from_str(settled.result.as_deref().unwrap()).unwrap();
    let trial = tool_as(
        &h,
        "s-build",
        "repo_setup_try",
        json!({ "trial_id": started["id"], "wait_secs": 30 }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "passed", "{trial}");
    assert_eq!(trial["image_source"], "repository Dockerfile", "{trial}");
    assert_eq!(trial["steps"][0]["phase"], "build", "{trial}");
    assert_eq!(trial["steps"][1]["phase"], "check", "{trial}");
    let builds = backend.builds();
    assert_eq!(builds.len(), 2, "{builds:?}");
    assert!(trial["image"]
        .as_str()
        .unwrap()
        .starts_with(builds[1].rsplit_once(':').unwrap().0));

    // The same Dockerfile again: no card, no build, the same image.
    let reused = tool_as(&h, "s-build", "repo_setup_try", args)
        .await
        .unwrap();
    assert_eq!(reused["state"], "passed", "{reused}");
    assert_eq!(reused["image"], trial["image"]);
    assert_eq!(reused["image_source"], "repository Dockerfile");
    assert_eq!(reused["steps"][0]["phase"], "check", "{reused}");
    assert_eq!(backend.builds().len(), 2);
}

/// A runtime that cannot build says so, rather than trying the draft in the
/// harness image and failing on a toolchain the Dockerfile would have had.
#[tokio::test]
async fn a_dockerfile_is_never_tried_in_the_harness_image_instead() {
    let h = harness().await;
    let dir = repository_for(&h, "s-unbuilt");
    dev_dockerfile(dir.path());
    let trial = tool_as(
        &h,
        "s-unbuilt",
        "repo_setup_try",
        json!({
            "dockerfile": ".devcontainer/Dockerfile",
            "checks": ["true"],
            "wait_secs": 30,
        }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "failed", "{trial}");
    assert!(
        trial["error"]
            .as_str()
            .unwrap()
            .contains("cannot build images"),
        "{trial}"
    );
    assert!(trial["steps"].as_array().unwrap().is_empty(), "{trial}");
    assert!(h.store.open_permission_views().unwrap().is_empty());
}

/// The operator's own entry already names this Dockerfile, and the node builds
/// that one for its next run without asking: a trial of it builds it the same
/// way, as the repository's image, with no card.
#[tokio::test]
async fn a_dockerfile_the_entry_already_names_is_built_without_a_card() {
    let backend = Arc::new(Building::default());
    // An entry's Dockerfile has to begin on the stock base.
    let h = harness_on(Config::default(), backend.clone()).await;
    let dir = repository_for(&h, "s-held");
    dockerfile_from(dir.path(), "${TRACON_SANDBOX_BASE}");
    h.manager.cfg().live_repo.set(vec![tracon::config::Repo {
        path: dir.path().to_path_buf(),
        dockerfile: Some(".devcontainer/Dockerfile".into()),
        checks: Some(vec!["just check".into()]),
        ..Default::default()
    }]);
    let trial = tool_as(
        &h,
        "s-held",
        "repo_setup_try",
        json!({
            "dockerfile": ".devcontainer/Dockerfile",
            "checks": ["test -f justfile"],
            "wait_secs": 30,
        }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "passed", "{trial}");
    assert_eq!(trial["steps"][0]["phase"], "build", "{trial}");
    assert_eq!(trial["image_source"], "repository Dockerfile");
    assert!(h.store.open_permission_views().unwrap().is_empty());
    let base = h
        .store
        .ready_repo_image(&dir.path().to_string_lossy(), "base")
        .unwrap()
        .expect("built as the repository's image");
    assert_eq!(trial["image"], json!(base.image));
    assert_eq!(backend.builds().len(), 2);
}

/// `build` steps are a field a session drafts: a trial of them is held for
/// the operator, then tried in the image the steps build on the stock base,
/// which the same steps reuse after without asking.
#[tokio::test]
async fn build_steps_are_built_for_a_trial_once_the_operator_allows_it() {
    tracon::sandbox_images::pin(
        "ghcr.io/cosmicspork/tracon-sandbox-base:latest",
        "ghcr.io/cosmicspork/tracon-sandbox-base@sha256:0000000000000000000000000000000000000000000000000000000000000001",
    );
    let backend = Arc::new(Building::default());
    let h = harness_on(Config::default(), backend.clone()).await;
    let _dir = repository_for(&h, "s-steps");
    let args = json!({
        "build": ["curl -fsSL https://bun.sh/install | BUN_INSTALL=/usr/local sh"],
        "egress": ["bun.sh"],
        "checks": ["test -f justfile"],
        "wait_secs": 30,
    });
    let held = tool_as(&h, "s-steps", "repo_setup_try", args.clone())
        .await
        .unwrap();
    assert_eq!(held["state"], "awaiting_operator", "{held}");
    assert!(backend.builds().is_empty(), "built before it was allowed");
    let id = held["approval_id"].as_str().unwrap().to_string();
    let card = h.store.get_approval(&id).unwrap().unwrap();
    assert!(
        card.title
            .contains(": build 1 build step on the stock base (origin/main at "),
        "{}",
        card.title
    );
    let asked: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(asked["build"], args["build"]);

    let (status, body) = answer(&h, &id, json!({ "option_id": "allow_once" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let settled = settled(&h, &id).await;
    assert_eq!(settled.state, "succeeded", "{:?}", settled.reason);
    let started: Value = serde_json::from_str(settled.result.as_deref().unwrap()).unwrap();
    let trial = tool_as(
        &h,
        "s-steps",
        "repo_setup_try",
        json!({ "trial_id": started["id"], "wait_secs": 30 }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "passed", "{trial}");
    assert_eq!(trial["image_source"], "repository build steps", "{trial}");
    assert_eq!(trial["steps"][0]["phase"], "build", "{trial}");
    assert_eq!(backend.builds().len(), 1, "{:?}", backend.builds());

    let reused = tool_as(&h, "s-steps", "repo_setup_try", args)
        .await
        .unwrap();
    assert_eq!(reused["state"], "passed", "{reused}");
    assert_eq!(reused["image"], trial["image"]);
    assert_eq!(reused["image_source"], "repository build steps");
    assert_eq!(reused["steps"][0]["phase"], "check", "{reused}");
    assert_eq!(backend.builds().len(), 1);
}

/// An allowed proposal writes the `build` steps it carries, and keeps every
/// field of the entry a proposal cannot name.
#[tokio::test]
async fn an_allowed_proposal_writes_its_build_and_keeps_the_rest() {
    let h = harness().await;
    let dir = repository_for(&h, "s-keep");
    h.manager.cfg().live_repo.set(vec![tracon::config::Repo {
        path: dir.path().to_path_buf(),
        build: vec!["apt-get install -y libssl-dev".into()],
        checks: Some(vec!["just check".into()]),
        egress: vec!["apt".into()],
        session_egress: true,
        also_read: vec!["github.com/o/lib".into()],
        needs_memory: "6G".into(),
        needs_cpu: Some(2.0),
        ..Default::default()
    }]);
    let build = json!(["apt-get install -y libssl-dev pkg-config"]);
    let asked = tool_as(
        &h,
        "s-keep",
        "repo_setup_propose",
        json!({
            "build": build,
            "checks": ["just check"],
            "egress": ["apt", "crates"],
            "why": "pkg-config was missing",
        }),
    )
    .await
    .unwrap();
    assert_eq!(asked["state"], "awaiting_operator", "{asked}");
    let id = asked["approval_id"].as_str().unwrap().to_string();
    let card = h.store.get_approval(&id).unwrap().unwrap();
    let arguments: Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(arguments["build"], build);
    let (status, body) = answer(&h, &id, json!({ "option_id": "allow_once" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let settled = settled(&h, &id).await;
    assert_eq!(settled.state, "succeeded", "{:?}", settled.reason);
    let repos = h.manager.cfg().repos();
    let entry = repos
        .iter()
        .find(|e| e.matches(dir.path()))
        .expect("written");
    assert_eq!(entry.build, ["apt-get install -y libssl-dev pkg-config"]);
    assert_eq!(entry.egress, ["apt", "crates"]);
    assert!(entry.session_egress);
    assert_eq!(entry.also_read, ["github.com/o/lib"]);
    assert_eq!(entry.needs_memory, "6G");
    assert_eq!(entry.needs_cpu, Some(2.0));
}

/// A field the node does not know is refused by name, never dropped: the
/// agent believes it set it.
#[tokio::test]
async fn an_unknown_field_is_refused_by_name() {
    let h = harness().await;
    let _dir = repository_for(&h, "s-unknown");
    for tool in ["repo_setup_try", "repo_setup_propose"] {
        let refused = tool_as(
            &h,
            "s-unknown",
            tool,
            json!({ "checks": ["true"], "builds": ["apt-get install -y x"], "wait_secs": 0 }),
        )
        .await
        .unwrap_err();
        assert!(refused.contains("`builds`"), "{tool}: {refused}");
    }
    assert!(h.store.open_permission_views().unwrap().is_empty());
    let schema = h
        .tools
        .list("personal", "n1")
        .into_iter()
        .find(|tool| tool["name"] == "repo_setup_try")
        .unwrap();
    assert!(schema["inputSchema"]["properties"].get("build").is_some());
}

/// The local backend, issuing egress grants served by a real per-client
/// proxy on loopback, as Podman's are by the node.
struct Granting {
    grants: tracon::gateway::proxy::Grants,
    proxy: std::net::SocketAddr,
}

impl Granting {
    async fn serving() -> Arc<Self> {
        let grants = tracon::gateway::proxy::Grants::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = listener.local_addr().unwrap();
        tokio::spawn(tracon::gateway::proxy::serve_granted(
            listener,
            tracon::gateway::proxy::Granted::dialling_any_address(grants.clone()),
        ));
        Arc::new(Self { grants, proxy })
    }
}

#[async_trait]
impl Backend for Granting {
    fn kind(&self) -> &'static str {
        "granting"
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        None
    }
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        LocalBackend.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        LocalBackend.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner(extra)
    }
    fn runner_for(&self, harness_id: &str, extra: Vec<Mount>) -> Arc<dyn Runner> {
        LocalBackend.runner_for(harness_id, extra)
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        LocalBackend.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        LocalBackend.export_volume(volume, destination).await
    }
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        LocalBackend.clone_volume(source, destination).await
    }
    async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        LocalBackend.remove_volume(volume).await
    }
    fn harness_host(&self) -> String {
        LocalBackend.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        LocalBackend.reconcile(names).await
    }
    fn egress_grants(&self) -> Option<&tracon::gateway::proxy::Grants> {
        Some(&self.grants)
    }
    fn egress_grant(
        &self,
        spec: tracon::gateway::proxy::GrantSpec,
    ) -> Result<tracon::boundary::EgressGrant, BoundaryError> {
        let username = spec.client.clone();
        let token = self
            .grants
            .issue(spec)
            .map_err(|error| BoundaryError::Other(error.to_string()))?;
        let (grants, revoked) = (self.grants.clone(), token.clone());
        Ok(tracon::boundary::EgressGrant::new(
            format!("http://{}", self.proxy),
            username,
            token,
            move || grants.revoke(&revoked),
        ))
    }
}

/// A preparation that asks for a host nobody granted it, then keeps going
/// as a package manager retrying it does.
const REFUSED_PREPARATION: &str =
    "curl -s -x \"$HTTPS_PROXY\" https://refused.example/ >/dev/null; sleep 60";

/// A trial whose preparation was granted nothing still runs under a grant
/// of its own, so a host it is refused is named while it runs; cancelling
/// it ends it at once and frees the session for the next trial.
#[tokio::test]
async fn a_refused_trial_says_so_while_it_runs_and_can_be_cancelled() {
    let h = harness_on(Config::default(), Granting::serving().await).await;
    let _dir = repository_for(&h, "s-refused");
    let started = tool_as(
        &h,
        "s-refused",
        "repo_setup_try",
        json!({
            "prepare": [REFUSED_PREPARATION],
            "checks": ["true"],
            "wait_secs": 0,
        }),
    )
    .await
    .unwrap();
    assert!(started["egress_tried"].as_array().unwrap().is_empty());
    let mut running = started.clone();
    for _ in 0..100 {
        if running.get("refused").is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        running = tool_as(
            &h,
            "s-refused",
            "repo_setup_try",
            json!({ "trial_id": started["id"], "wait_secs": 0 }),
        )
        .await
        .unwrap();
    }
    assert_eq!(running["state"], "running", "{running}");
    assert_eq!(running["refused"], json!(["refused.example"]), "{running}");

    let cancelled = tool_as(
        &h,
        "s-refused",
        "repo_setup_try",
        json!({ "trial_id": started["id"], "cancel": true }),
    )
    .await
    .unwrap();
    assert_eq!(cancelled["state"], "failed", "{cancelled}");
    assert_eq!(cancelled["error"], "cancelled", "{cancelled}");
    assert_eq!(cancelled["refused"], json!(["refused.example"]));

    let next = tool_as(
        &h,
        "s-refused",
        "repo_setup_try",
        json!({ "checks": ["true"], "wait_secs": 30 }),
    )
    .await
    .unwrap();
    assert_ne!(next["id"], started["id"], "{next}");
    assert_eq!(next["state"], "passed", "{next}");
}

/// A preparation that runs out of time after being refused a host says
/// which, not just that it timed out.
#[tokio::test]
async fn a_trial_that_times_out_after_a_refusal_names_the_refused_host() {
    let h = harness_on(Config::default(), Granting::serving().await).await;
    let _dir = repository_for(&h, "s-timeout");
    let trial = tool_as(
        &h,
        "s-timeout",
        "repo_setup_try",
        json!({
            "prepare": [REFUSED_PREPARATION],
            "checks": ["true"],
            "timeout_secs": 2,
            "wait_secs": 30,
        }),
    )
    .await
    .unwrap();
    assert_eq!(trial["state"], "failed", "{trial}");
    assert_eq!(trial["refused"], json!(["refused.example"]), "{trial}");
    let said = trial["steps"][0]["tail"].as_str().unwrap();
    assert!(
        said.contains("timed out after 2s; egress refused refused.example, which the repository's egress does not name"),
        "{said}"
    );
}

/// A host checkout whose default branch holds a Dockerfile on the stock
/// base, and an entry that builds it.
fn buildable(h: &Harness, name: &str) -> std::path::PathBuf {
    let dir = state::scratch(name);
    let sh = |script: &str| {
        let ok = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{script}");
    };
    sh(
        "git init -q -b main . && git config user.email t@e && git config user.name t \
        && git config commit.gpgsign false && mkdir .devcontainer \
        && printf 'FROM ${TRACON_SANDBOX_BASE}\\n' > .devcontainer/Dockerfile \
        && git add -A && git commit -qm one \
        && git update-ref refs/remotes/origin/main HEAD \
        && git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/main",
    );
    h.manager.cfg().live_repo.set(vec![tracon::config::Repo {
        path: dir.clone(),
        dockerfile: Some(".devcontainer/Dockerfile".into()),
        ..Default::default()
    }]);
    dir
}

/// `tracon repo build` while the builder cannot build is refused with the
/// builder's reason, rather than accepted for a build that never starts.
#[tokio::test]
async fn a_build_asked_of_an_unavailable_builder_is_refused_with_its_reason() {
    let _guard = state::config_lock().await;
    let backend = Arc::new(Building::default());
    let h = harness_on(Config::default(), backend.clone()).await;
    let dir = buildable(&h, "unavailable-builder-refused");
    let said = "the token service answered 403 Forbidden, so a repository's image cannot be built";
    backend.down.lock().unwrap().push_back(Some(said.into()));

    let (status, v) = support::http::call_local(
        &h.operator,
        "POST",
        "/api/repos/environments/build",
        Some(json!({ "repo": dir.to_string_lossy() })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert!(v.to_string().contains(said), "{v}");
    assert!(backend.builds().is_empty());
}

/// A builder that goes away after the build was accepted leaves a reason
/// where the list shows it, which is what the CLI and Settings wait on,
/// rather than no row and nothing to wait for.
#[tokio::test]
async fn a_builder_lost_after_the_build_was_accepted_leaves_its_reason() {
    let _guard = state::config_lock().await;
    let backend = Arc::new(Building::default());
    let h = harness_on(Config::default(), backend.clone()).await;
    let dir = buildable(&h, "unavailable-builder-later");
    let path = dir.to_string_lossy().to_string();
    let said = "buildkitd stopped answering";
    backend
        .down
        .lock()
        .unwrap()
        .extend([None, Some(said.to_string())]);

    let (status, started) = support::http::call_local(
        &h.operator,
        "POST",
        "/api/repos/environments/build",
        Some(json!({ "repo": path })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let since = started["since_ms"].as_i64().unwrap();
    let mut seen = Value::Null;
    for _ in 0..200 {
        let (status, v) =
            support::http::call_local(&h.operator, "GET", "/api/repos/environments", None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let entry = &v["entries"][0];
        if let Some(note) = entry["unbuilt"]
            .as_array()
            .and_then(|notes| notes.iter().find(|note| note["repo_path"] == json!(path)))
        {
            seen = note.clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        seen["reason"].as_str().unwrap_or("").starts_with(said),
        "{seen}"
    );
    assert!(seen["at_ms"].as_i64().unwrap() >= since, "{seen}");
    assert!(backend.builds().is_empty());
}

async fn external(h: &Harness, name: &str, args: Value) -> Result<Value, String> {
    let ctx = tracon::mcp::CallContext::external(Some("my-harness".into()), "personal", "n1");
    h.tools.call(&ctx, name, &args).await
}

fn with_credential(h: &Harness) {
    h.tools.broker.write().unwrap().put(
        "gh",
        tracon::broker::Credential {
            env: [("GH_TOKEN".to_string(), "t".to_string())]
                .into_iter()
                .collect(),
            channels: vec!["personal".into()],
            ..Default::default()
        },
    );
}

/// A harness the operator runs sets a repository up as a session does, naming
/// it by forge identity: only one its channel can clone, read and tried in
/// the node's own clone, with preparation reaching only the entry's egress,
/// and proposed on a card that has no session to restart.
#[tokio::test]
async fn a_harness_you_run_names_the_repository_it_sets_up() {
    let h = harness().await;
    let dir = repository_for(&h, "ext");
    let identity = tracon::forge::managed_identity(&Config::state_dir(), dir.path()).unwrap();

    let refused = external(&h, "repo_setup_draft", json!({}))
        .await
        .unwrap_err();
    assert!(refused.contains("`repository`"), "{refused}");
    let refused = external(&h, "repo_setup_draft", json!({ "repository": identity }))
        .await
        .unwrap_err();
    assert!(refused.contains("holds no forge credential"), "{refused}");
    // A session sets up its own repository, never one it names.
    let refused = tool_as(
        &h,
        "ext",
        "repo_setup_draft",
        json!({ "repository": identity }),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("leave `repository` out"), "{refused}");

    with_credential(&h);
    let draft = external(&h, "repo_setup_draft", json!({ "repository": identity }))
        .await
        .unwrap();
    assert_eq!(draft["entry"]["checks"], json!(["just check"]), "{draft}");

    // Its trial reaches the hosts the entry names: it has no session grant.
    let trial = external(
        &h,
        "repo_setup_try",
        json!({
            "repository": identity,
            "checks": ["true"],
            "egress": ["registry.example.org"],
            "wait_secs": 0,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        trial["egress_tried"],
        json!(["registry.example.org"]),
        "{trial}"
    );
    assert_eq!(trial["egress_not_tried"], json!([]), "{trial}");
    let id = trial["id"].as_str().unwrap();
    external(
        &h,
        "repo_setup_try",
        json!({ "repository": identity, "trial_id": id, "cancel": true }),
    )
    .await
    .unwrap();

    let asked = external(
        &h,
        "repo_setup_propose",
        json!({
            "repository": identity,
            "checks": ["just check"],
            "why": "drafted from outside",
            "run_notes": "`just dev` serves it.",
        }),
    )
    .await
    .unwrap();
    let approval = asked["approval_id"].as_str().unwrap().to_string();
    let card = h.store.get_approval(&approval).unwrap().unwrap();
    assert!(card.session_id.is_none());
    assert_eq!(
        tracon::store::approvals::options_of(&card),
        tracon::store::approvals::CARD_OPTIONS
    );
    let (status, body) = answer(&h, &approval, json!({ "option_id": "allow_restart" })).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let (status, body) = answer(&h, &approval, json!({ "option_id": "allow_once" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = settled(&h, &approval).await;
    assert_eq!(done.state, "succeeded", "{:?}", done.reason);
    let repos = h.manager.cfg().repos();
    assert!(repos.iter().any(|e| e.matches(dir.path())));
    let (_, notes, _) = h.store.manifest_contents("personal").unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
}
