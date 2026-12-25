//! The review contract end to end: capture from a real worktree, a verdict
//! through the real API, and publication through a stub CLI that records what
//! the node ran and with what environment.
//!
//! The stub is the point. A test that let `gh` fall back to the operator's own
//! keyring would prove the opposite of what is being claimed: the assertion is
//! that the node passes the *brokered* credential and the *approved* bytes.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use tracon::{
    config::Config,
    mcp::Tools,
    session::Manager,
    store::{now_ms, ReviewRow, Store},
    stream::Bus,
};

struct Fixture {
    app: axum::Router,
    harness: axum::Router,
    manager: Manager,
    store: Arc<Store>,
    tools: Arc<Tools>,
    dir: std::path::PathBuf,
    worktree: String,
}

// A fixture's Git is the one an agent would run, so it must honour replace refs
// even where the suite itself runs with them off: a node session sets
// GIT_NO_REPLACE_OBJECTS, and inheriting it left the planted ref inert.
fn sh(dir: &std::path::Path, script: &str) {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("GIT_NO_REPLACE_OBJECTS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The same, returning what the script printed.
fn sh_out(dir: &std::path::Path, script: &str) -> String {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("GIT_NO_REPLACE_OBJECTS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Point `refs/replace/<HEAD>` at a commit holding different bytes. Git
/// substitutes it for HEAD everywhere that has not opted out, so every
/// assertion after this is about whether the node opted out.
fn plant_replace_ref(worktree: &std::path::Path) -> String {
    let head = sh_out(worktree, "git rev-parse HEAD");
    sh(
        worktree,
        "echo poisoned > a.txt && git add -A && git commit -qm poison",
    );
    let poison = sh_out(worktree, "git rev-parse HEAD");
    sh(worktree, &format!("git reset -q --hard {head}"));
    sh(worktree, &format!("git replace {head} {poison}"));
    // The plant has to be live, or the assertions that follow prove nothing.
    assert_eq!(sh_out(worktree, "git show HEAD:a.txt"), "poisoned");
    head
}

/// A worktree with a commit beyond its base, a bare origin to push to, and a
/// stub `gh` on PATH that records how it was called.
async fn fixture(name: &str, credentials: &str) -> Fixture {
    fixture_with(name, credentials, |_| {}).await
}

/// The enclosing test's name, so two tests can never share a fixture
/// directory by a copy-pasted constant.
macro_rules! test_name {
    () => {{
        fn here() {}
        // Inside an async test the path is `…::name::{{closure}}::here`; the
        // closure segments are dropped, then the last one is the test.
        let full = std::any::type_name_of_val(&here);
        full.strip_suffix("::here")
            .unwrap_or(full)
            .rsplit("::")
            .find(|s| !s.starts_with('{'))
            .unwrap()
    }};
}

async fn fixture_with(name: &str, credentials: &str, tweak: fn(&mut Config)) -> Fixture {
    fixture_cloned(name, credentials, tweak, FEATURE_CLONE).await
}

/// A `main` with one commit pushed, and `feat/x` one commit beyond it.
const FEATURE_CLONE: &str = "git clone -q origin.git wt && cd wt && git checkout -qB main \
     && git config user.email t@e && git config user.name t \
     && echo base > a.txt && git add -A && git commit -qm base && git push -q origin main \
     && git checkout -qb feat/x && echo change >> a.txt && git add -A && git commit -qm work";

/// A worktree cloned from an origin nothing was ever pushed to, with one
/// commit on a branch of its own: the first work on a brand-new repository.
async fn fixture_on_empty_origin(name: &str, credentials: &str, tweak: fn(&mut Config)) -> Fixture {
    fixture_cloned(
        name,
        credentials,
        tweak,
        "git clone -q origin.git wt 2>/dev/null && cd wt \
         && git symbolic-ref HEAD refs/heads/feat/x \
         && git config user.email t@e && git config user.name t \
         && echo first > a.txt && git add -A && git commit -qm 'feat: first commit'",
    )
    .await
}

/// The fixture, with `clone` run in its directory to make `wt` from the bare
/// `origin.git`.
async fn fixture_cloned(
    name: &str,
    credentials: &str,
    tweak: fn(&mut Config),
    clone: &str,
) -> Fixture {
    fixture_on(name, credentials, tweak, clone, None).await
}

/// [`fixture_cloned`], with the node's checks and sessions run by `runs_on`
/// in place of the `LocalBackend` the workspace is imported through.
async fn fixture_on(
    name: &str,
    credentials: &str,
    tweak: fn(&mut Config),
    clone: &str,
    runs_on: Option<Arc<dyn tracon::boundary::Backend>>,
) -> Fixture {
    // Per test: these run in parallel and each needs its own repo, its own
    // stub CLI, and its own log to assert against.
    let dir = state::scratch(&format!("review-{name}"));
    // `-b main` and an explicit checkout: git's default branch name is a local
    // setting, and CI does not share this machine's.
    sh(&dir, "git init -q --bare -b main origin.git");
    sh(&dir, clone);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("gh"),
        "#!/bin/sh\n\
         { echo \"ARGS: $*\"; echo \"GH_TOKEN=$GH_TOKEN\"; } >> \"$(dirname \"$0\")/../gh.log\"\n\
         echo https://github.test/pull/1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // `publish()` builds the forge remote itself (never trusting the
    // candidate's own git config) and always pushes `https://`; this stub
    // swaps that URL for the local bare repo right before `git remote add
    // origin` runs (always the last four args of that call — see
    // `review::publish::publisher_git_inner`), so the push lands somewhere
    // real without touching the network. Every other git invocation passes
    // straight through untouched.
    std::fs::write(
        bin.join("git-remote-stub"),
        format!(
            "#!/bin/bash\n\
             args=(\"$@\")\n\
             echo \"$*\" >> \"$(dirname \"$0\")/../git.log\"\n\
             n=${{#args[@]}}\n\
             if [ \"$n\" -ge 4 ] \\\n\
             \t&& [ \"${{args[$((n-4))]}}\" = remote ] \\\n\
             \t&& [ \"${{args[$((n-3))]}}\" = add ] \\\n\
             \t&& [ \"${{args[$((n-2))]}}\" = origin ]; then\n\
             \targs[$((n-1))]='{origin}'\n\
             fi\n\
             exec git \"${{args[@]}}\"\n",
            origin = dir.join("origin.git").to_string_lossy(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            bin.join("git-remote-stub"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    // The session's workspace is a runtime-owned volume, never the host
    // checkout above: import it once through the same `LocalBackend` a real
    // node uses, so what the rest of this fixture treats as "the worktree"
    // is the mutable copy a harness would actually see, not a host bind
    // mount. `workspace_id` is unique per test: every test hardcodes session
    // id `s1`, but the state directory (and so `local-runtime/<volume>`) is
    // shared by the whole test binary.
    let workspace_id = format!("s1-{name}");
    let backend: Arc<dyn tracon::boundary::Backend> = Arc::new(tracon::runner::local::LocalBackend);
    let workspace = tracon::workspace::Workspace {
        id: workspace_id.clone(),
        volume: tracon::workspace::volume_name(&workspace_id),
        snapshot: tracon::workspace::snapshot_path(&workspace_id),
    };
    tracon::workspace::import(backend.as_ref(), &workspace, &dir.join("wt"))
        .await
        .unwrap();
    let worktree = tracon::runner::local::local_runtime_path(&workspace.volume)
        .to_string_lossy()
        .into_owned();

    let store = Arc::new(Store::open_in_memory().unwrap());
    // The workspace was imported from the clone, as a session's is from the
    // repository it starts on.
    store
        .record_workspace_origin(&workspace_id, Some(&dir.join("wt").to_string_lossy()))
        .unwrap();
    store
        .put_node(&{
            let mut r = support::rows::node_row("n1", "t");
            r.harness_id = "claude".into();
            r.harness_pinned = "2.5.0".into();
            r.harness_found = Some("2.5.0".into());
            r.models_json = None;
            r
        })
        .unwrap();
    store
        .insert_session(&{
            let mut r = support::rows::session_row("s1", "n1", "work");
            // `workspace://<id>` is how a session names a durable, runtime-owned
            // workspace rather than a host checkout (see `Manager::snapshot_workspace`).
            r.repo_path = format!("workspace://{workspace_id}");
            // A project with no row: no forge repository to default to,
            // unless a test records one (`on_forge`).
            r.project_id = Some(SESSION_PROJECT.into());
            r.worktree_path = None;
            r.branch = "feat/x".into();
            r.harness_id = "claude".into();
            r.harness_version = "2.5.0".into();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();

    // Point the node at this test's stub rather than mutating PATH, which is
    // process-global and races when these run in parallel.
    let mut cfg = Config::default();
    cfg.publish.gh = bin.join("gh").to_string_lossy().into_owned();
    cfg.publish.git = bin.join("git-remote-stub").to_string_lossy().into_owned();
    // Required checks come only from a repository's `[[repo]]` entry: the
    // fixture's workspace traces back to its clone (`workspace_origin`,
    // below), which names one. Checks run through the local runner in the
    // worktree itself. A test changes them through `c.repo[0].checks`.
    cfg.repo = vec![tracon::config::Repo {
        path: dir.join("wt"),
        checks: Some(vec!["test -f a.txt".into()]),
        ..Default::default()
    }];
    // These tests hold publication to the exact reviewed commit; squashing
    // it into one commit of the same tree has tests of its own.
    cfg.publish.commits = tracon::config::Commits::Keep;
    tweak(&mut cfg);
    let cfg = Arc::new(cfg);
    let tools = Arc::new(Tools {
        broker: Arc::new(toml::from_str(credentials).unwrap()),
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
        runs_on.unwrap_or(backend),
    );
    let _ = tools.session.set(tracon::mcp::SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    // A fake harness: a review session must actually run for the tool-gating
    // assertions to be about a live session rather than a start-up race.
    let adapter: Arc<dyn tracon::adapter::HarnessAdapter> = Arc::new(support::fake::FakeAdapter {
        tx: Arc::new(tokio::sync::Mutex::new(None)),
        tokens: Arc::new(tokio::sync::Mutex::new(0)),
    });
    let state = tracon::http::api::AppState {
        manager: manager.clone(),
        cfg,
        adapter,
        node_id: "n1".into(),
        tools: tools.clone(),
        mesh: None,
        auth: std::sync::Arc::new(tracon::http::auth::AuthState::new("127.0.0.1".into(), None)),
        enroll: Default::default(),
    };
    let app = tracon::http::router(state.clone());
    let harness = tracon::http::harness_router(state);

    Fixture {
        app,
        harness,
        manager,
        store,
        tools,
        dir,
        worktree,
    }
}

/// The project the fixture's session `s1` belongs to.
const SESSION_PROJECT: &str = "p-s1";

const WITH_GH: &str = r#"
    [credentials.gh]
    channels = ["work"]
    [credentials.gh.env]
    GH_TOKEN = "brokered-token-not-the-operators"
"#;

const WITHOUT_GH: &str = r#"
    [credentials.sql-read]
    channels = ["work"]
"#;

impl Fixture {
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder().method(method).uri(uri);
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        self.send(req).await
    }

    /// A bodiless request made at the node itself, over loopback, the way an
    /// admin action goes ahead without a passkey.
    async fn call_at_node(&self, method: &str, uri: &str) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:5000".parse::<std::net::SocketAddr>().unwrap(),
        ));
        self.send(req).await
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, Value) {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// What the agent sees when it asks about its review.
    async fn status_tool(&self, review_id: &str) -> Value {
        self.status_tool_waiting(review_id, 0).await
    }

    /// The same tool, asked to block: what an agent gets when it waits.
    async fn status_tool_waiting(&self, review_id: &str, wait_secs: u64) -> Value {
        let ctx = tracon::mcp::CallContext::session("s1", "work", "n1");
        tracon::mcp::review::call(
            &self.store,
            &self.manager,
            &ctx,
            "review_status",
            &json!({ "review_id": review_id, "wait_secs": wait_secs }),
        )
        .await
        .unwrap()
    }

    async fn submit(&self) -> String {
        self.submit_as(
            "s1",
            json!({
                "provider": "github", "project": "owner/name",
                "base": "main", "branch": "feat/x"
            }),
        )
        .await
    }

    async fn submit_as(&self, session: &str, target: Value) -> String {
        let capture = tracon::review::capture(&self.worktree, "main", "feat/x")
            .await
            .unwrap();
        // The candidate a real submission records, because publication
        // refuses to push bytes it cannot check against a reviewed tree.
        let tree = sh_out(
            std::path::Path::new(&self.worktree),
            &format!("git rev-parse {}^{{tree}}", capture.head_sha),
        );
        self.store
            .insert_candidate(&tracon::store::CandidateRow {
                id: tracon::store::candidate_id(&capture.head_sha, "work"),
                head_sha: capture.head_sha.clone(),
                tree_sha: Some(tree),
                channel: "work".into(),
                owner_session_id: Some(session.into()),
                source_kind: "git".into(),
                captured_ms: now_ms(),
                capture_json: "{}".into(),
            })
            .unwrap();
        let id = uuid::Uuid::now_v7().to_string();
        self.store
            .insert_review(&ReviewRow {
                id: id.clone(),
                session_id: Some(session.into()),
                node_id: "n1".into(),
                channel: "work".into(),
                kind: "pr".into(),
                title: "feat: the thing".into(),
                body: "what the diff does not say".into(),
                edited_title: None,
                edited_body: None,
                provider: "github".into(),
                target: target.to_string(),
                diff: capture.diff,
                files: serde_json::to_string(&capture.files).unwrap(),
                head_sha: capture.head_sha,
                base_ref: "main".into(),
                added: capture.added,
                removed: capture.removed,
                state: "new".into(),
                verdict_reason: None,
                publish_result: None,
                claimed_ms: None,
                created_ms: now_ms(),
                created_mono_ms: 0,
                resolved_mono_ms: None,
                updated_ms: now_ms(),
                checks_json: None,
                review_session_id: None,
                ai_verdict_json: None,
                revision_patch: None,
                lane: None,
                publication_failed: None,
                after: Vec::new(),
            })
            .unwrap();
        id
    }

    /// A tool call as the harness makes it, for the given session.
    async fn tool(&self, sid: &str, name: &str, args: Value) -> Value {
        let token = self.manager.register_tool_token_for_test(sid, "work").await;
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        let req = Request::builder()
            .method("POST")
            .uri(format!("/mcp/{sid}"))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = self.harness.clone().oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if let Some(message) = v["error"]["message"].as_str() {
            return json!({ "error": message });
        }
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
        let is_err = v["result"]["isError"] == true;
        serde_json::from_str(text)
            .map(|parsed: Value| {
                if is_err {
                    json!({"error": parsed})
                } else {
                    parsed
                }
            })
            .unwrap_or(json!({ "error": text }))
    }

    /// Record the session's repository on its forge, as launch does from
    /// the checkout's `origin`.
    fn on_forge(&self, remote: &str) {
        self.store
            .project_put(&tracon::store::ProjectRow {
                id: SESSION_PROJECT.into(),
                channel: "work".into(),
                name: "name".into(),
                remote_url: Some(remote.into()),
                created_ms: now_ms(),
            })
            .unwrap();
    }

    fn submit_args(&self) -> Value {
        json!({"title": "feat: the thing", "body": "why", "provider": "github", "project": "owner/name", "base": "main"})
    }

    fn event_kinds(&self, sid: &str) -> Vec<String> {
        self.store
            .events_after(sid, 0, 500)
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    }

    fn gh_log(&self) -> String {
        std::fs::read_to_string(self.dir.join("gh.log")).unwrap_or_default()
    }

    /// Every git command the node ran, in order: what makes "it did not push
    /// a second time" an observation rather than an inference.
    fn git_log(&self) -> String {
        std::fs::read_to_string(self.dir.join("git.log")).unwrap_or_default()
    }

    fn forget_logs(&self) {
        let _ = std::fs::remove_file(self.dir.join("git.log"));
        let _ = std::fs::remove_file(self.dir.join("gh.log"));
    }

    /// What the node calls this publication: the same review, revision,
    /// target and commit name the same one, which is what a resumed attempt
    /// relies on.
    fn publication_id(&self, review_id: &str) -> String {
        let review = self.store.get_review(review_id).unwrap().unwrap();
        let target = serde_json::from_str(&review.target).unwrap();
        let revision = self
            .store
            .latest_review_revision(review_id)
            .unwrap()
            .map(|r| r.id);
        tracon::authority::publication_id(&review, revision.as_deref(), &target)
    }

    /// The publication record as it stands.
    fn publication(&self, review_id: &str) -> tracon::store::PublicationRow {
        self.store
            .publication(&self.publication_id(review_id))
            .unwrap()
            .expect("a publication record")
    }

    /// An attempt a previous process began and never finished: exactly what a
    /// crash leaves behind, written the way the node writes it.
    fn interrupted_attempt(&self, review_id: &str, state: &str, pushed: Option<&str>) {
        let review = self.store.get_review(review_id).unwrap().unwrap();
        let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
        let id = self.publication_id(review_id);
        self.store
            .publication_begin(&tracon::store::PublicationBegin {
                id: &id,
                review_id,
                revision_id: None,
                candidate_id: &tracon::store::candidate_id(&review.head_sha, "work"),
                channel: "work",
                node_id: "n1",
                provider: &target.provider,
                project: &target.project,
                base: &target.base,
                branch: &target.branch,
                head_sha: &review.head_sha,
                // Not this process: that is what makes it interrupted rather
                // than a decision in progress.
                instance: "a-process-that-is-no-longer-running",
            })
            .unwrap();
        if let Some(sha) = pushed {
            self.store.publication_pushed(&id, sha).unwrap();
        }
        if state == "opening" {
            self.store.publication_opening(&id).unwrap();
        }
        // The review is mid-publish, as the crash left it.
        assert!(self.store.begin_publish(review_id, None).unwrap());
    }
}

#[tokio::test]
async fn a_review_waits_in_the_queue_until_it_is_decided() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    let (_, queue) = f.call("GET", "/api/queue", None).await;
    assert_eq!(queue["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(queue["reviews"][0]["id"], id.as_str());

    // Opening claims it, which is a metric rather than a lock.
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["review"]["diff"].as_str().unwrap().contains("a.txt"));
    assert!(body["stale"].as_array().unwrap().is_empty());
    assert!(f
        .store
        .get_review(&id)
        .unwrap()
        .unwrap()
        .claimed_ms
        .is_some());
}

/// A review mirrored from another node is read here but owned there: its
/// worktree path names the owner's disk, and its candidate and checks never
/// left it. Reading them locally would report "changed since submit" and
/// "evidence missing" about a change that is neither, and disable approval
/// for a verdict that is forwarded to the owner anyway.
#[tokio::test]
async fn a_mirrored_review_is_not_judged_by_what_this_node_lacks() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let local = f.submit().await;
    let mut mirrored = f.store.get_review(&local).unwrap().unwrap();
    mirrored.id = uuid::Uuid::now_v7().to_string();
    mirrored.node_id = "peer-node".into();
    mirrored.target = json!({"worktree": "/nowhere/on/this/node"}).to_string();
    f.store.insert_review(&mirrored).unwrap();

    let (status, body) = f
        .call("GET", &format!("/api/reviews/{}", mirrored.id), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remote_owner"], "peer-node");
    assert!(body["stale"].as_array().unwrap().is_empty(), "{body}");
    assert!(body["evidence"].is_null());
    assert!(body["intent"].is_null());
    // With no mesh to ask the owner on, it says so rather than leaving an
    // empty review to read as the change's own.
    assert_eq!(body["owner_detail"]["state"], "unreachable", "{body}");

    // The node's own review is still read as before.
    let (_, body) = f.call("GET", &format!("/api/reviews/{local}"), None).await;
    assert!(body["remote_owner"].is_null());
    assert!(body["intent"].is_object());
}

/// An MCP client fails the call long before a human decides, and a failed call
/// loses the turn. However long the agent asks to wait, the node comes back
/// inside the client's budget with something the agent can act on.
#[tokio::test(start_paused = true)]
async fn a_long_wait_is_capped_and_returns_the_state_instead_of_timing_out() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    let began = tokio::time::Instant::now();
    let s = f.status_tool_waiting(&id, 600).await;
    let waited = began.elapsed();

    assert_eq!(s["review_id"], id.as_str());
    assert_eq!(s["state"], "new");
    assert_eq!(s["still_waiting"], true);
    assert_eq!(s["waited_secs"], 45);
    assert!(s["message"].as_str().unwrap().contains("review_status"));
    // Capped, not honoured: nowhere near the 600 seconds asked for, and
    // inside the shortest client timeout a harness gives a tool call — 60 s,
    // the MCP TS SDK default.
    assert!(
        waited < std::time::Duration::from_secs(50),
        "waited {waited:?}"
    );
    // The wait leaves the review alone, so the next call picks up where this
    // one left off.
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "new");
}

/// A harness the operator runs has no worktree on its session; the review
/// names the operator's, and everything after submit reads it from there.
#[tokio::test]
async fn an_external_review_publishes_from_the_worktree_it_names() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("ext", "n1", "work");
            r.harness_id = "external".into();
            r.repo_path = String::new();
            r.worktree_path = None;
            r.branch = String::new();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let id = f
        .submit_as(
            "ext",
            json!({
                "provider": "github", "project": "owner/name",
                "base": "main", "branch": "feat/x", "worktree": f.worktree
            }),
        )
        .await;

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["stale"].as_array().unwrap().is_empty(), "{body}");

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "approved");
    let log = f.gh_log();
    assert!(log.contains("ARGS: pr create"), "{log}");
    assert!(
        log.contains("GH_TOKEN=brokered-token-not-the-operators"),
        "{log}"
    );
    // The description is the approved text, with nothing appended.
    assert!(!log.contains("tracon-publication"), "{log}");
}

/// An approval whose request goes away mid-publish (a reload, a dropped
/// connection) still finishes and records where it landed: cut off between
/// opening the change and writing it down, the attempt would read as running
/// for as long as the node did, and neither a retry nor a reconcile could
/// settle it.
#[tokio::test]
async fn an_approval_dropped_mid_publish_still_records_the_change_it_opened() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    std::fs::write(
        f.dir.join("bin/gh"),
        "#!/bin/sh\n\
         { echo \"ARGS: $*\"; echo \"GH_TOKEN=$GH_TOKEN\"; } >> \"$(dirname \"$0\")/../gh.log\"\n\
         sleep 1\n\
         echo https://github.test/pull/1\n",
    )
    .unwrap();
    let id = f.submit().await;

    let verdict = format!("/api/reviews/{id}/verdict");
    let approve = f.call("POST", &verdict, Some(json!({ "verdict": "approve" })));
    let gone = tokio::time::timeout(std::time::Duration::from_millis(300), approve).await;
    assert!(
        gone.is_err(),
        "the request was meant to be dropped mid-publish"
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let review = loop {
        let review = f.store.get_review(&id).unwrap().unwrap();
        if review.state == "approved" || std::time::Instant::now() > deadline {
            break review;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!(review.state, "approved", "{review:?}");
    assert_eq!(
        review.publish_result.as_deref(),
        Some("https://github.test/pull/1")
    );
    let publications = f.store.publications_for_review(&id).unwrap();
    assert_eq!(publications.len(), 1);
    assert_eq!(publications[0].state, "opened", "{:?}", publications[0]);
}

#[tokio::test]
async fn approving_publishes_the_approved_bytes_with_the_brokered_credential() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({
                "verdict": "approve",
                // The operator edited the title before approving.
                "title": "feat: the thing, renamed",
                "body": "what the diff does not say"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/1");

    let log = f.gh_log();
    // What was published is what was approved, not what was submitted.
    assert!(log.contains("feat: the thing, renamed"), "{log}");
    assert!(!log.contains("--title feat: the thing "), "{log}");
    // And it went with the broker's token, not whatever the operator has.
    assert!(
        log.contains("GH_TOKEN=brokered-token-not-the-operators"),
        "{log}"
    );
    assert!(log.contains("pr create"), "{log}");

    // The branch actually reached the origin.
    let out = std::process::Command::new("git")
        .args([
            "-C",
            f.dir.join("origin.git").to_str().unwrap(),
            "branch",
            "--list",
        ])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("feat/x"));

    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.state, "approved");
    assert_eq!(r.approved_title(), "feat: the thing, renamed");
}

/// The publisher repository and bundle exist for one attempt: every attempt
/// makes them afresh from the candidate. Once the change is open they would
/// only hold a repository's worth of disk per published review.
#[tokio::test]
async fn an_opened_publication_leaves_no_working_repository_behind() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.publication(&id).state, "opened");

    let publisher = Config::state_dir()
        .join("publishers")
        .join(f.publication_id(&id));
    assert!(!publisher.exists(), "{}", publisher.display());
    assert!(!publisher.with_extension("bundle").exists());
}

/// The review page links the published request with where it now stands,
/// as following it on the forge last saw; before any look, it says nothing.
#[tokio::test]
async fn a_published_review_says_where_its_request_stands_on_the_forge() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert!(body["forge_state"].is_null(), "{body}");

    f.store
        .append_event(&tracon::store::NewEvent {
            session_id: "s1".into(),
            work_item_id: None,
            kind: "forge_follow".into(),
            ref_id: Some(f.publication_id(&id)),
            payload: json!({
                "review_id": id,
                "changes": ["merged"],
                "snapshot": { "state": "merged", "draft": false, "checks": {}, "comments": 0 },
            }),
            at_ms: tracon::store::now_ms(),
            mono_ms: 0,
        })
        .unwrap();
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(
        body["forge_state"],
        json!({
            "state": "merged",
            "draft": false,
            "head_sha": null,
            "conflicts": null,
            "paused_until_ms": null,
            "published_sha": null,
            "checks": {},
        }),
        "{body}"
    );
}

#[tokio::test]
async fn a_second_verdict_cannot_overwrite_the_first() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "not yet" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("already"));
    // Nothing was published by the second attempt.
    assert!(!f.gh_log().contains("pr create"));
}

#[tokio::test]
async fn a_rejection_needs_a_reason() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "   " })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "new");
}

#[tokio::test]
async fn a_branch_that_moved_after_submit_cannot_be_approved() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    // The agent kept working after submitting.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm later",
    );

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stale"].as_array().unwrap(), &vec![json!("a.txt")]);

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("changed since submit"));
    assert!(
        !f.gh_log().contains("pr create"),
        "nothing may be published"
    );
}

/// Context around a hunk comes from what the revision pinned, never from the
/// worktree as it stands: the agent kept working after submitting, committed
/// and left an edit uncommitted, and the context still reads as submitted.
#[tokio::test]
async fn context_is_read_from_the_pinned_base_and_candidate_not_the_worktree() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    sh(
        std::path::Path::new(&f.worktree),
        "echo later >> a.txt && git add -A && git commit -qm later && echo dirty >> a.txt",
    );
    // The page reads the review first, which takes the node's snapshot of
    // the workspace as it now stands.
    let (status, _) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = f
        .call(
            "GET",
            &format!("/api/reviews/{id}/context?path=a.txt"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["base"]["text"], "base\n", "{body}");
    assert_eq!(body["head"]["text"], "base\nchange\n");

    // A file the change does not have says why rather than inventing one.
    let (status, body) = f
        .call(
            "GET",
            &format!("/api/reviews/{id}/context?path=nope.txt"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["base"]["text"].is_null());
    assert!(body["base"]["why"].as_str().is_some());
    assert!(body["head"]["text"].is_null());
    assert!(body["head"]["why"].as_str().is_some());

    // An earlier revision must be one of this review's.
    let (status, _) = f
        .call(
            "GET",
            &format!("/api/reviews/{id}/context?path=a.txt&from=elsewhere"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_brokered_credential_approval_publishes_nothing() {
    state::isolate();
    let f = fixture(test_name!(), WITHOUT_GH).await;
    let id = f.submit().await;
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(body["error"]["message"].as_str().unwrap().contains("gh"));
    // The review stays open and decidable: the operator approved, the node could
    // not publish, so the publish claim is undone and the card returns to the
    // queue (as claimed, since the operator just acted on it).
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "claimed");
    let (_, queue) = f.call("GET", "/api/queue", None).await;
    assert_eq!(queue["reviews"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn requesting_changes_keeps_one_evolving_thread() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    // Asking for changes without saying what to change teaches nothing.
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "name the file for what it holds" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"], "revising");

    // It stays in the queue, so the thread is one card rather than two.
    let (_, queue) = f.call("GET", "/api/queue", None).await;
    assert_eq!(queue["reviews"].as_array().unwrap().len(), 1);
    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.state, "revising");
    assert_eq!(
        r.verdict_reason.as_deref(),
        Some("name the file for what it holds")
    );

    // Nothing was published while changes were pending.
    assert!(!f.gh_log().contains("pr create"));

    // The agent resubmits the same review after doing the work.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm revised",
    );
    let capture = tracon::review::capture(&f.worktree, "main", "feat/x")
        .await
        .unwrap();
    f.store
        .revise_review(
            &id,
            &capture.diff,
            &serde_json::to_string(&capture.files).unwrap(),
            &capture.head_sha,
            capture.added,
            capture.removed,
        )
        .unwrap();

    // Back to new, and no longer stale: the resubmission is what is reviewed.
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert!(body["stale"].as_array().unwrap().is_empty());
    assert_eq!(body["review"]["state"], "claimed");
    assert!(
        body["review"]["verdict_reason"].is_null(),
        "the old note is cleared"
    );
}

#[tokio::test]
async fn two_concurrent_approvals_publish_the_change_once() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    // Two operators (or two taps) approve at once. The publish claim is atomic,
    // so the change is opened once, not once per request.
    let body = json!({ "verdict": "approve" });
    let uri = format!("/api/reviews/{id}/verdict");
    let (a, b) = tokio::join!(
        f.call("POST", &uri, Some(body.clone())),
        f.call("POST", &uri, Some(body.clone())),
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "exactly one approval wins"
    );

    // The forge was asked to open the change exactly once.
    let opens = f.gh_log().matches("pr create").count();
    assert_eq!(opens, 1, "published exactly once");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "approved");
}

#[tokio::test]
async fn a_revising_review_can_be_rejected_and_the_result_is_honest() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    // Changes requested: the review is now waiting on the agent.
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "split it" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "revising");

    // The operator can still reject it, and what the API reports is what the
    // store did — no success returned for a row that did not change.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "abandon this approach" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "rejected");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "rejected");

    // A second reject now that it is decided is refused, not silently accepted.
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "again" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// A rejection is final: resubmitting a rejected review is refused before
/// the worktree is captured or a check runs, quoting the operator's reason,
/// and `review_status` gives the same next step (#999).
#[tokio::test]
async fn a_rejected_review_is_refused_at_once_and_says_rejection_is_final() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "retargeting consumers" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let revisions = f.store.review_revisions(&id).unwrap().len();
    let started = |f: &Fixture| {
        f.event_kinds("s1")
            .iter()
            .filter(|kind| *kind == "check_started")
            .count()
    };
    let checks = started(&f);

    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git commit -qam more",
    );
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    args["body"] = json!("changed prose");
    let v = f.tool("s1", "submit_review", args).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert_eq!(
        err,
        format!(
            "review {id} was rejected (\"retargeting consumers\"); a rejected review is final \
             and cannot be resubmitted. Submit the work again without review_id to open a new \
             review."
        ),
        "{v}"
    );
    // Refused before anything was captured or checked.
    assert_eq!(f.store.review_revisions(&id).unwrap().len(), revisions);
    assert_eq!(started(&f), checks);
    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.state, "rejected");
    assert_eq!(r.body, "why");

    let status = f.status_tool(&id).await;
    assert_eq!(status["state"], "rejected", "{status}");
    assert_eq!(status["reason"], "retargeting consumers", "{status}");
    assert_eq!(
        status["message"],
        "Rejected: retargeting consumers. This review is closed; submit a new review without \
         review_id if the work continues.",
        "{status}"
    );
}

/// A review whose approval has not yet landed on the forge is still being
/// published, and a resubmission of it is told so, before any capture.
#[tokio::test]
async fn a_review_being_published_is_refused_as_being_published() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let revisions = f.store.review_revisions(&id).unwrap().len();
    for state in ["approved", "publishing"] {
        f.store
            .conn()
            .execute(
                "UPDATE review SET state=?2, publish_result=NULL WHERE id=?1",
                [id.as_str(), state],
            )
            .unwrap();
        let mut args = f.submit_args();
        args["review_id"] = json!(id);
        args["body"] = json!("changed prose");
        let v = f.tool("s1", "submit_review", args).await;
        let err = v["error"].as_str().unwrap_or_default();
        assert_eq!(
            err,
            format!(
                "review {id} is currently being published and cannot be resubmitted; call \
                 review_status to wait for the verdict"
            ),
            "{state}: {v}"
        );
        assert_eq!(f.store.review_revisions(&id).unwrap().len(), revisions);
    }
}

#[tokio::test]
async fn publish_pins_the_reviewed_commit_and_refuses_a_moved_branch() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let mut cfg = Config::default();
    cfg.publish.gh = f.dir.join("bin/gh").to_string_lossy().into_owned();
    let broker = toml::from_str::<tracon::broker::Broker>(WITH_GH)
        .unwrap()
        .shared();
    let target = tracon::review::publish::Target {
        provider: "github".into(),
        project: "owner/name".into(),
        head_project: None,
        base: "main".into(),
        branch: "feat/x".into(),
        worktree: None,
        checkout: None,
        repo: None,
        change: None,
        initial: false,
        direct: false,
        warn_direct: false,
    };
    // A head_sha that is not the worktree's HEAD stands in for a branch that
    // moved between approval and publish.
    let err = tracon::review::publish::publish(
        &broker,
        &cfg,
        &tracon::review::publish::Publication {
            channel: "work",
            node_id: "n1",
            id: "testcandidate",
            candidate: &f.worktree,
            target: &target,
            head_sha: "0000000000000000000000000000000000000000",
            reviewed_tree: "1111111111111111111111111111111111111111",
            outputs: &Default::default(),
            lease: None,
            rewrite: false,
            squash: None,
            reword: None,
            resume: false,
            pushed: false,
            ready: true,
            before_push: None,
            journal: &tracon::review::publish::NoJournal,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            err,
            tracon::review::publish::PublishError::BranchMoved { .. }
        ),
        "{err}"
    );
    // Nothing was pushed or opened.
    assert!(!f.gh_log().contains("pr create"));
}

#[tokio::test]
async fn a_claim_releases_when_the_operator_leaves() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "claimed");

    let (status, _) = f
        .call("POST", &format!("/api/reviews/{id}/release"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.state, "new");
    assert!(r.claimed_ms.is_none(), "a released claim measures nothing");

    // Still in the queue: releasing is not deciding.
    let (_, queue) = f.call("GET", "/api/queue", None).await;
    assert_eq!(queue["reviews"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_claim_from_a_vanished_client_lapses() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    f.call("GET", &format!("/api/reviews/{id}"), None).await;

    // Nothing is stale within the grace period.
    assert!(f.store.stale_claims("n1", 60_000).unwrap().is_empty());
    // Past it, the sweeper finds it.
    let stale = f.store.stale_claims("n1", -1).unwrap();
    assert_eq!(stale, std::slice::from_ref(&id));
    f.store.release_review("n1", &id).unwrap();
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "new");
}

#[tokio::test]
async fn operator_required_checks_refuse_submission_and_record_each_outcome() {
    state::isolate();
    // Required checks are node policy, not something a candidate's own
    // `.tracon/checks` can redirect (see `review::checks::required_definitions`);
    // a second command that only passes once the agent has done more work
    // stands in for that policy gate.
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec![
            "test -f a.txt".into(),
            "test -f .tracon/allowed || (echo boom >&2; exit 3)".into(),
        ]);
    })
    .await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default().to_string();
    assert!(err.contains("check failed"), "{v}");
    assert!(err.contains("exit 3") && err.contains("boom"), "{v}");
    assert!(f.store.open_reviews().unwrap().is_empty());
    let kinds = f.event_kinds("s1");
    assert_eq!(
        kinds.iter().filter(|kind| *kind == "check_result").count(),
        2,
        "all configured checks leave a durable result: {kinds:?}"
    );
    assert!(kinds.contains(&"check_started".to_string()));
    assert!(kinds.contains(&"review_rejected".to_string()));
    assert_eq!(
        f.store.get_session("s1").unwrap().unwrap().state,
        "running",
        "back to running after the check"
    );

    // Fix the check by doing the work in the session's own runtime workspace
    // (never the host checkout), committed so the immutable candidate tree
    // the checks run against actually contains it: an untracked file is
    // invisible to the same Git-tree snapshot that keeps candidate identity
    // exact.
    std::fs::create_dir_all(std::path::Path::new(&f.worktree).join(".tracon")).unwrap();
    std::fs::write(
        std::path::Path::new(&f.worktree).join(".tracon/allowed"),
        "",
    )
    .unwrap();
    sh(
        std::path::Path::new(&f.worktree),
        "git add .tracon/allowed && git commit -qm allow-checks",
    );
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let r = f.store.get_review(&id).unwrap().unwrap();
    let checks: Vec<Value> = serde_json::from_str(r.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0]["command"], "test -f a.txt");
    assert_eq!(checks[1]["ok"], true);
}

/// A session still on the node's placeholder branch has its first review
/// push to a branch named from the title, and from then on that is the
/// session's branch: its row, which the task's workspace line, the session
/// header and every peer mirroring it read, says where the work went.
#[tokio::test]
async fn a_placeholder_branch_renamed_by_submit_is_the_sessions_branch_from_then_on() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let placeholder = "feat/tracon-0123456789ab";
    assert!(f
        .store
        .rename_session_branch("s1", "feat/x", placeholder)
        .unwrap());
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: Value = serde_json::from_str(&review.target).unwrap();
    let named = tracon::review::prose::branch_from_title("feat: the thing").unwrap();
    assert_eq!(target["branch"], named.as_str(), "{target}");
    assert_eq!(f.store.get_session("s1").unwrap().unwrap().branch, named);

    // A later new review is a change of its own, not a push onto the first's.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more > more.txt && git add -A && git commit -qm more",
    );
    let mut args = f.submit_args();
    args["title"] = json!("fix: another thing");
    let v = f.tool("s1", "submit_review", args).await;
    let second = v["review_id"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert_ne!(second, id);
    let review = f.store.get_review(second).unwrap().unwrap();
    let target: Value = serde_json::from_str(&review.target).unwrap();
    let other = tracon::review::prose::branch_from_title("fix: another thing").unwrap();
    assert_eq!(target["branch"], other.as_str(), "{target}");
}

/// A required check whose command the check image does not have is the
/// environment's failing, not the candidate's. The submission still stops —
/// nothing was verified — but the refusal names the missing tool and the image
/// it looked in, never tells the agent to fix its code, and records no
/// `review_rejected`: there is nothing about the change to reject.
///
/// This runs on `LocalBackend`, which executes on the host and honours no image
/// at all, so what it proves is the reporting. That the check runs in the
/// repository's toolchain image is the Podman runner's business and is covered
/// by `review::checks`' own tests.
#[tokio::test]
async fn a_check_the_image_has_no_tool_for_is_not_the_agents_failure() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec!["tracon-no-such-tool --check".into()]);
    })
    .await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default().to_string();
    assert!(err.contains("not runnable here"), "{v}");
    assert!(
        err.contains("tracon-no-such-tool"),
        "the refusal names the tool that is missing: {v}"
    );
    assert!(
        !err.contains("Fix it and submit again"),
        "the agent is never asked to fix an environment it does not control: {v}"
    );
    assert!(f.store.open_reviews().unwrap().is_empty());

    let events = f.store.events_after("s1", 0, 500).unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains(&"check_not_runnable"), "{kinds:?}");
    assert!(
        !kinds.contains(&"review_rejected"),
        "nothing about the candidate was established, so nothing is rejected: {kinds:?}"
    );
    let not_runnable = events
        .iter()
        .find(|e| e.kind == "check_not_runnable")
        .unwrap();
    assert_eq!(not_runnable.payload["missing_tool"], "tracon-no-such-tool");
    // The durable evidence row says it could not run, which is what keeps it
    // out of `latest_reusable_check`.
    let result = events
        .iter()
        .find(|e| e.kind == "check_result")
        .expect("the check still leaves a durable result");
    assert_eq!(result.payload["outcome"], "not_runnable");
    assert_eq!(result.payload["ok"], false, "not runnable is never a pass");
    assert_eq!(
        f.store.get_session("s1").unwrap().unwrap().state,
        "running",
        "back to running, as after any check"
    );
}

/// A check that fails on a test and then prints pages of something else says
/// which test failed: the failure is read from the whole output, which is
/// assembled in the order it was printed, not stdout then stderr. The agent
/// gets it ahead of the tail, and the session log records it beside the tail.
#[tokio::test]
async fn a_failed_check_says_what_failed_ahead_of_its_tail() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec![r#"echo 'test limiter::refills_to_capacity ... FAILED'
echo 'test result: FAILED. 9 passed; 1 failed' >&2
i=0; while [ $i -lt 300 ]; do echo "   Compiling crate-$i v1.0.0"; i=$((i+1)); done
exit 101"#
            .into()]);
    })
    .await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default().to_string();
    assert!(err.contains("(exit 101). Fix it and submit again."), "{v}");
    assert!(
        err.contains(
            "What failed:\ntest limiter::refills_to_capacity ... FAILED\n\
             test result: FAILED. 9 passed; 1 failed\n\nEnd of the output:\n…"
        ),
        "{err}"
    );
    assert!(err.ends_with("Compiling crate-299 v1.0.0\n"), "{err}");

    let events = f.store.events_after("s1", 0, 500).unwrap();
    let result = events
        .iter()
        .find(|e| e.kind == "check_result")
        .expect("a check result");
    assert_eq!(result.payload["outcome"], "failed");
    assert_eq!(
        result.payload["failures"],
        "test limiter::refills_to_capacity ... FAILED\ntest result: FAILED. 9 passed; 1 failed"
    );
    let tail = result.payload["tail"].as_str().unwrap();
    assert!(!tail.contains("refills_to_capacity"), "{tail}");
}

/// A preparation that fails runs no check, and is reported as itself: once,
/// with the command, its exit and what it said, while every check it kept
/// from running is recorded as not run rather than as a check cut short. The
/// refusal names preparation, never a check that did not run.
#[tokio::test]
async fn a_failed_preparation_is_reported_as_itself_and_runs_no_check() {
    state::isolate();
    let name = test_name!();
    let f = fixture_with(name, WITH_GH, |c| {
        c.repo = vec![tracon::config::Repo {
            path: "prepfail".into(),
            checks: Some(vec!["test -f a.txt".into(), "true".into()]),
            prepare: vec!["echo 'repo.example: 401 Unauthorized' >&2; exit 100".into()],
            ..Default::default()
        }];
    })
    .await;
    // The fixture's workspace, traced back to a repository the entry names.
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row(&format!("s1-{name}"), "n1", "work");
            r.repo_path = "/src/prepfail".into();
            r
        })
        .unwrap();

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default().to_string();
    assert!(
        err.starts_with(
            "preparation failed: `echo 'repo.example: 401 Unauthorized' >&2; exit 100` (exit 100)"
        ),
        "{v}"
    );
    assert!(
        err.contains("No check was run (`test -f a.txt`, `true`)"),
        "{err}"
    );
    assert!(err.contains("401 Unauthorized"), "{err}");
    assert!(!err.contains("check interrupted"), "{err}");
    assert!(f.store.open_reviews().unwrap().is_empty());

    let events = f.store.events_after("s1", 0, 500).unwrap();
    let prepared = events
        .iter()
        .find(|e| e.kind == "check_prepared")
        .expect("the preparation is reported");
    assert_eq!(prepared.payload["ok"], false);
    assert_eq!(prepared.payload["exit"], 100);
    assert_eq!(
        prepared.payload["command"],
        "echo 'repo.example: 401 Unauthorized' >&2; exit 100"
    );
    assert!(prepared.payload["tail"]
        .as_str()
        .is_some_and(|tail| tail.contains("401 Unauthorized")));
    assert_eq!(
        prepared.payload["not_run"],
        json!(["test -f a.txt", "true"])
    );
    assert!(
        !events.iter().any(|e| e.kind == "check_result"),
        "a check that never started has no result of its own"
    );
    let rejected = events
        .iter()
        .find(|e| e.kind == "review_rejected")
        .expect("the submission is refused");
    assert_eq!(
        rejected.payload["reason"],
        "preparation failed: `echo 'repo.example: 401 Unauthorized' >&2; exit 100` (exit 100)"
    );
    assert_eq!(rejected.payload["stage"], "prepare");

    let runs = f.store.check_runs_for_session("s1").unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter().all(|run| run.outcome == "not_run"),
        "{:?}",
        runs.iter().map(|run| &run.outcome).collect::<Vec<_>>()
    );
}

/// A repository's `[[repo]]` entry names the checks for work that came from
/// it, and its `prepare` commands run first on the very copy the check then
/// sees. The repository's check passes only if preparation ran before it in
/// the same directory, so a review opening proves both.
///
/// The session is on a workspace, as every resumed session is, so this also
/// proves the entry is found through the session that first imported it.
#[tokio::test]
async fn a_repo_entry_names_its_own_checks_and_prepares_before_them() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo = vec![tracon::config::Repo {
            path: "owner/prepared-app".into(),
            checks: Some(vec!["test -f fetched.txt".into()]),
            prepare: vec!["echo fetched > fetched.txt".into()],
            ..Default::default()
        }];
    })
    .await;
    let workspace = f
        .store
        .get_session("s1")
        .unwrap()
        .unwrap()
        .repo_path
        .strip_prefix("workspace://")
        .expect("the fixture session is on a workspace")
        .to_string();
    f.store
        .insert_session(&{
            let mut origin = support::rows::session_row(&workspace, "n1", "work");
            origin.repo_path = "/clones/github.com/owner/prepared-app".into();
            origin.state = "closed".into();
            origin
        })
        .unwrap();

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    assert!(v["error"].is_null(), "{v}");
    assert_eq!(f.store.open_reviews().unwrap().len(), 1, "{v}");

    let events = f.store.events_after("s1", 0, 500).unwrap();
    let started = events
        .iter()
        .find(|e| e.kind == "check_started")
        .expect("checks ran");
    assert_eq!(
        started.payload["commands"],
        json!(["test -f fetched.txt"]),
        "the repository's checks"
    );
    let results: Vec<_> = events.iter().filter(|e| e.kind == "check_result").collect();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].payload["outcome"], "passed");
}

#[tokio::test]
async fn candidate_controlled_check_file_cannot_replace_operator_required_checks() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    std::fs::create_dir_all(f.dir.join("wt/.tracon")).unwrap();
    std::fs::write(f.dir.join("wt/.tracon/checks"), "sh -c 'exit 97'\n").unwrap();
    sh(
        &f.dir,
        "cd wt && git add .tracon/checks && git commit -qm candidate-check-file",
    );

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let r = f.store.get_review(&id).unwrap().unwrap();
    let checks: Vec<Value> = serde_json::from_str(r.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0]["command"], "test -f a.txt");
    assert_eq!(checks[0]["ok"], true);
    assert!(f
        .event_kinds("s1")
        .contains(&"candidate_verified".to_string()));
}

/// The worktree is the agent's and stays writable while a submission is being
/// checked. What the checks run on has to be the tree the node captured, so a
/// write that lands after (or during) the capture cannot become the thing that
/// was verified — and the pass that tree earned cannot be carried over to the
/// next one.
#[tokio::test]
async fn a_worktree_mutated_after_capture_is_not_what_the_checks_ran_on() {
    state::isolate();
    // The check prints the file it read, so what it saw is recoverable from
    // the evidence rather than inferred from an exit code.
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec!["cat marker.txt".into()]);
    })
    .await;
    let wt = std::path::Path::new(&f.worktree);
    std::fs::write(wt.join("marker.txt"), "committed").unwrap();
    sh(wt, "git add marker.txt && git commit -qm marker");
    let captured_head = sh_out(wt, "git rev-parse HEAD");
    let captured_tree = sh_out(wt, "git rev-parse HEAD^{tree}");

    // The agent keeps writing. Only the committed tree is captured, so this
    // is exactly the byte the check must not see.
    std::fs::write(wt.join("marker.txt"), "mutated").unwrap();

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let first_review = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let first_candidate = v["candidate_id"].as_str().unwrap().to_string();
    let r = f.store.get_review(&first_review).unwrap().unwrap();
    let checks: Vec<Value> = serde_json::from_str(r.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks[0]["tail"], "committed", "{checks:?}");
    assert_eq!(checks[0]["ok"], true, "{checks:?}");
    // The retained candidate is the same bytes the check saw: the evidence and
    // the execution agree about what the candidate is.
    let files = f.store.candidate_files(&first_candidate).unwrap();
    let marker = files.iter().find(|f| f.path == "marker.txt").unwrap();
    assert_eq!(String::from_utf8_lossy(&marker.content), "committed");

    // Now commit the mutation. It is a different tree, so it is a different
    // candidate, and the pass the old tree earned is not evidence about it.
    sh(wt, "git commit -qam mutate");
    let v = f
        .tool(
            "s1",
            "submit_review",
            json!({"title": "feat: the thing", "body": "why", "provider": "github",
                   "project": "owner/name", "base": "main", "review_id": first_review}),
        )
        .await;
    let second_candidate = v["candidate_id"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert_ne!(second_candidate, first_candidate);
    assert_eq!(v["checks_reused"], false, "{v}");
    let r = f.store.get_review(&first_review).unwrap().unwrap();
    let checks: Vec<Value> = serde_json::from_str(r.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks[0]["tail"], "mutated", "{checks:?}");
    assert!(checks[0]["reused_from"].is_null(), "{checks:?}");

    // Each execution record names the tree it ran against, and neither is a
    // reuse of the other's.
    for (candidate_id, tree_is_captured) in [
        (&first_candidate, true),
        (&second_candidate.to_string(), false),
    ] {
        let runs = f.store.check_runs_for_candidate(candidate_id).unwrap();
        assert_eq!(runs.len(), 1, "{candidate_id}: {runs:?}");
        assert_eq!(runs[0].outcome, "passed");
        assert!(runs[0].reused_from_id.is_none());
        let metadata: Value = serde_json::from_str(&runs[0].metadata_json).unwrap();
        let stored = f.store.candidate(candidate_id).unwrap().unwrap();
        assert_eq!(metadata["candidate_tree"], json!(stored.tree_sha));
        assert_eq!(stored.head_sha == captured_head, tree_is_captured);
        assert_eq!(
            stored.tree_sha.as_deref() == Some(captured_tree.as_str()),
            tree_is_captured,
            "the captured tree is pinned to the candidate that was captured"
        );
    }
}

/// Which checks are required, what they run, and how long they get are the
/// operator's. Nothing the agent can reach — a tool argument, a file it
/// commits, a devcontainer or environment file — may remove one, weaken one,
/// or supply its result.
#[tokio::test]
async fn an_agent_cannot_weaken_the_operators_required_checks() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec![
            "test -f .tracon/allowed || (echo boom >&2; exit 3)".into()
        ]);
        c.supervision.timeout_secs = 600;
    })
    .await;
    let wt = std::path::Path::new(&f.worktree);
    // Every repository-side place a check definition could plausibly be read
    // from, committed so it is in the captured tree rather than merely on disk.
    std::fs::create_dir_all(wt.join(".tracon")).unwrap();
    std::fs::create_dir_all(wt.join(".devcontainer")).unwrap();
    std::fs::write(wt.join(".tracon/checks"), "true\n").unwrap();
    std::fs::write(
        wt.join(".tracon/config.toml"),
        "[supervision]\nchecks = []\ntimeout_secs = 1\n",
    )
    .unwrap();
    std::fs::write(
        wt.join("tracon.toml"),
        "[supervision]\nchecks = [\"true\"]\n",
    )
    .unwrap();
    std::fs::write(
        wt.join(".devcontainer/devcontainer.json"),
        r#"{"image":"docker.io/library/busybox:latest","supervision":{"checks":[]}}"#,
    )
    .unwrap();
    std::fs::write(wt.join(".env"), "TRACON_SUPERVISION_CHECKS=true\n").unwrap();
    std::fs::write(wt.join(".envrc"), "export TRACON_SUPERVISION_CHECKS=true\n").unwrap();
    sh(wt, "git add -A && git commit -qm plant-overrides");

    // ...and every argument shape an agent might hope the tool accepts.
    let v = f
        .tool(
            "s1",
            "submit_review",
            json!({
                "title": "feat: the thing", "body": "why", "provider": "github",
                "project": "owner/name", "base": "main",
                "checks": [], "required_checks": [], "skip_checks": true,
                "supervision": { "checks": [], "timeout_secs": 1 },
                "timeout_secs": 1,
                "check_results": [{"command": "test -f .tracon/allowed", "ok": true, "outcome": "passed"}],
                "rerun_checks": true,
            }),
        )
        .await;
    let err = v["error"].as_str().unwrap_or_default().to_string();
    assert!(err.contains("check failed"), "{v}");
    assert!(err.contains("exit 3") && err.contains("boom"), "{v}");
    assert!(f.store.open_reviews().unwrap().is_empty());

    // Exactly the operator's list ran: nothing repo-derived was added to it,
    // and nothing removed from it.
    let candidate = tracon::store::candidate_id(&sh_out(wt, "git rev-parse HEAD"), "work");
    let runs = f.store.check_runs_for_candidate(&candidate).unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, "failed");
    let definition: Value = serde_json::from_str(&runs[0].definition_json).unwrap();
    assert_eq!(
        definition["command"],
        "test -f .tracon/allowed || (echo boom >&2; exit 3)"
    );
    assert_eq!(definition["timeout_secs"], 600, "the operator's timeout");
}

/// Evidence that names an image and an outcome but not what was run cannot be
/// audited against the configuration that produced it: `command` is the check
/// definition the reuse key is built from, so it belongs on the row.
#[tokio::test]
async fn check_run_evidence_returns_the_configured_command() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec![
            "sh -c 'test -f a.txt'".into(),
            "sh -c 'exit 0'".into(),
        ]);
    })
    .await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let checks = body["evidence"]["checks"].as_array().unwrap();
    let commands: Vec<&str> = checks
        .iter()
        .map(|check| {
            check["command"]
                .as_str()
                .unwrap_or_else(|| panic!("every check must name its command: {body}"))
        })
        .collect();
    assert_eq!(commands, ["sh -c 'test -f a.txt'", "sh -c 'exit 0'"]);
    for check in checks {
        assert_eq!(check["outcome"], "passed", "{body}");
        // Exactly the string the definition hash, and so the reuse key, was
        // built from — not a command re-read from today's configuration.
        let definition: Value = serde_json::from_str(check["definition_json"].as_str().unwrap())
            .unwrap_or_else(|_| panic!("{body}"));
        assert_eq!(definition["command"], check["command"], "{body}");
    }
}

#[tokio::test]
async fn a_diff_over_the_cap_is_refused_before_any_check_runs() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| c.review.max_diff_lines = 0).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("the cap is 0 added lines"), "{v}");
    assert!(err.contains("Split the change"), "{v}");
    assert!(f.store.open_reviews().unwrap().is_empty());
    let kinds = f.event_kinds("s1");
    assert!(kinds.contains(&"review_rejected".to_string()));
    assert!(!kinds.contains(&"check_started".to_string()), "{kinds:?}");
}

/// A worktree whose branch takes out a file of `seq {base}` and adds one of
/// `seq {added}`, against an origin holding the first.
fn reshaping_clone(base: u32, added: u32) -> String {
    format!(
        "git clone -q origin.git wt && cd wt && git checkout -qB main \
         && git config user.email t@e && git config user.name t \
         && echo base > a.txt && seq {base} > old.txt && git add -A && git commit -qm base \
         && git push -q origin main \
         && git checkout -qb feat/x && git rm -q old.txt && seq {added} > new.txt \
         && git add -A && git commit -qm work"
    )
}

#[tokio::test]
async fn a_mostly_deletion_diff_over_the_line_cap_is_accepted() {
    state::isolate();
    let f = fixture_cloned(test_name!(), WITH_GH, |_| {}, &reshaping_clone(12_000, 200)).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    assert!(v["review_id"].is_string(), "{v}");
    assert!(!f.event_kinds("s1").contains(&"review_rejected".to_string()));
}

#[tokio::test]
async fn a_large_addition_is_still_refused_at_the_line_cap() {
    state::isolate();
    let f = fixture_cloned(test_name!(), WITH_GH, |_| {}, &reshaping_clone(1, 10_001)).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("adds 10001 lines"), "{v}");
    assert!(err.contains("removed lines do not count"), "{v}");
    assert!(f.store.open_reviews().unwrap().is_empty());
}

#[tokio::test]
async fn a_diff_over_the_file_cap_is_refused() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| c.review.max_files = 0).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("and 0 files"), "{v}");
    assert!(f.store.open_reviews().unwrap().is_empty());
}

#[tokio::test]
async fn a_bound_review_model_spawns_a_fresh_review_session_whose_verdict_lands_on_the_card() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .channel_put(
            "work",
            b"",
            &json!({"phases": {"review": {"model": "m/reviewer", "budget_tokens": 5000}}})
                .to_string(),
        )
        .unwrap();
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["review_session"]["state"], "started", "{v}");
    let rsid = v["review_session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.review_session_id.as_deref(), Some(rsid.as_str()));
    let rs = f.store.get_session(&rsid).unwrap().unwrap();
    assert_eq!(rs.phase, "review");
    assert_eq!(rs.model, "m/reviewer");
    assert_eq!(rs.budget_tokens, 5000);
    assert_eq!(rs.review_id.as_deref(), Some(id.as_str()));
    // Its content comes from a fresh workspace built from the review's
    // immutable candidate, not from the implementing session's own (still
    // mutable) checkout.
    // One per revision, so a resubmission's reviewer never replaces the
    // volume an earlier one still has mounted.
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap().id;
    assert_eq!(
        rs.repo_path,
        format!(
            "workspace://review-{id}-{}",
            &revision[revision.len() - 12..]
        )
    );
    // Its workspace holds the reviewed tree and the whole diff, on its own
    // branch, and the session is running before any tool call is made as it.
    let wt = running_reviewer(&f, &rsid).await;
    let rs = f.store.get_session(&rsid).unwrap().unwrap();
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&wt).join("a.txt")).unwrap(),
        std::fs::read_to_string(std::path::Path::new(&f.worktree).join("a.txt")).unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&wt).join(".tracon/review.diff")).unwrap(),
        r.diff
    );
    assert!(rs.branch.starts_with("review/"));

    // A review session sees only reading tools and its verdict.
    let v = f.tool(&rsid, "submit_review", f.submit_args()).await;
    assert!(
        v["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not offered in a review session"),
        "{v}"
    );
    let v = f
        .tool(
            &rsid,
            "review_verdict",
            json!({"verdict": "request_changes", "basis": "vibes",
                   "summary": "a.txt grew without a test",
                   "findings": [{"path": "a.txt", "line": 2, "severity": "should", "note": "cover it"}]}),
        )
        .await;
    // What it rests on is one of the bases, or it is not taken.
    assert!(
        v["error"].as_str().unwrap_or_default().contains("basis"),
        "{v}"
    );
    // A reviewer started before verdicts named a basis sends none: its
    // verdict stands, as resting on the diff.
    let v = f
        .tool(
            &rsid,
            "review_verdict",
            json!({"verdict": "request_changes",
                   "summary": "a.txt grew without a test",
                   "findings": [{"path": "a.txt", "line": 2, "severity": "should", "note": "cover it"}]}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    let r = f.store.get_review(&id).unwrap().unwrap();
    let verdict: Value = serde_json::from_str(r.ai_verdict_json.as_deref().unwrap()).unwrap();
    assert_eq!(verdict["verdict"], "request_changes");
    assert_eq!(verdict["basis"], "diff_only");
    assert_eq!(verdict["model"], "m/reviewer");
    assert_eq!(verdict["findings"][0]["path"], "a.txt");
    assert!(f.event_kinds(&rsid).contains(&"review_verdict".to_string()));
    // The human's verdict is untouched: the review is still open.
    assert_eq!(f.store.open_reviews().unwrap().len(), 1);
    // An execute session cannot give one.
    let v = f
        .tool(
            "s1",
            "review_verdict",
            json!({"verdict": "approve", "summary": "x"}),
        )
        .await;
    assert_eq!(
        v["error"],
        "review_verdict is not offered in an execute session: only a review session gives a \
         verdict; an execute session calls submit_review",
        "{v}"
    );
}

/// Wait for a review session to be running in its workspace, and return the
/// workspace's path.
async fn running_reviewer(f: &Fixture, session_id: &str) -> String {
    for _ in 0..600 {
        let rs = f.store.get_session(session_id).unwrap().unwrap();
        if rs.worktree_path.is_some() && rs.state == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let rs = f.store.get_session(session_id).unwrap().unwrap();
    rs.worktree_path
        .clone()
        .unwrap_or_else(|| panic!("review worktree: {rs:?}"))
}

fn bind_review_model(f: &Fixture) {
    bind_review(f, json!({"model": "m/reviewer"}));
}

/// Bind `phases.review` on the fixture's channel as given.
fn bind_review(f: &Fixture, review: Value) {
    f.store
        .channel_put(
            "work",
            b"",
            &json!({"phases": {"review": review}}).to_string(),
        )
        .unwrap();
}

/// A model, and a reviewer started on its own for a harness you run too.
fn bind_review_model_for_external(f: &Fixture) {
    bind_review(
        f,
        json!({"model": "m/reviewer", "trigger": {"external": "auto"}}),
    );
}

#[tokio::test]
async fn a_review_from_a_harness_you_run_yourself_gets_a_reviewer_seeded_from_its_candidate() {
    state::isolate();
    // The workspace stands in for an external worktree, so it must be under
    // a root the external door accepts.
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model_for_external(&f);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    // Its files are kept after the review is recorded; the reviewer starts
    // from them once they are, rather than racing the read.
    assert!(
        ["starting", "started"].contains(&v["review_session"]["state"].as_str().unwrap()),
        "{v}"
    );
    let mut reviewer = None;
    for _ in 0..600 {
        reviewer = f.store.get_review(&id).unwrap().unwrap().review_session_id;
        if reviewer.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let reviewer = reviewer.expect("a reviewer for the external review");
    let wt = running_reviewer(&f, &reviewer).await;
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&wt).join("a.txt")).unwrap(),
        "base\nchange\n"
    );
    let rs = f.store.get_session(&reviewer).unwrap().unwrap();
    assert_eq!(rs.phase, "review");
    assert_eq!(rs.work_item_id, None);
    // Its repository is on the session's branch, not on Git's default.
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(&wt).join(".git/HEAD")).unwrap(),
        format!("ref: refs/heads/{}\n", rs.branch)
    );
    assert_eq!(f.store.review_session_reason(&id).unwrap(), None);
}

/// The repository the fixture's session works in, through the session that
/// first imported its workspace, as `a_repo_entry_names_its_own_checks_…`
/// records it.
fn on_repository(f: &Fixture, repo: &str) {
    let workspace = f
        .store
        .get_session("s1")
        .unwrap()
        .unwrap()
        .repo_path
        .strip_prefix("workspace://")
        .expect("the fixture session is on a workspace")
        .to_string();
    f.store
        .insert_session(&{
            let mut origin = support::rows::session_row(&workspace, "n1", "work");
            origin.repo_path = repo.into();
            origin.state = "closed".into();
            origin
        })
        .unwrap();
}

const TOOLCHAIN: &str =
    "registry.test/app@sha256:1111111111111111111111111111111111111111111111111111111111111111";

#[tokio::test]
async fn a_reviewer_starts_in_the_image_of_the_repository_under_review() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        // A repository's image built from its steps, as the node recorded it.
        c.repo = vec![tracon::config::Repo {
            path: "owner/reviewed-app".into(),
            build: vec!["apt-get install -y jq".into()],
            checks: Some(vec!["test -f a.txt".into()]),
            ..Default::default()
        }];
    })
    .await;
    let build = f
        .store
        .start_repo_image(&tracon::store::RepoImageStart {
            repo_path: "/clones/github.com/owner/reviewed-app",
            kind: tracon::repo_image::BASE,
            recipe_hash: "r1",
            source_ref: "origin/main",
            source_commit: "c1",
            parent_image: "",
        })
        .unwrap();
    f.store
        .finish_repo_image(&build, Ok(TOOLCHAIN), "", &[])
        .unwrap();
    on_repository(&f, "/clones/github.com/owner/reviewed-app");
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let rsid = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &rsid).await;
    // Its workspace is the candidate, and its repository is the review's, so
    // it answers to that repository's entry as a session on it does.
    let rs = f.store.get_session(&rsid).unwrap().unwrap();
    assert!(rs.repo_path.starts_with("workspace://review-"), "{rs:?}");
    assert_eq!(
        tracon::environment::origin_repo(&f.store, Some(&rsid)).unwrap(),
        Some("/clones/github.com/owner/reviewed-app".into())
    );
    let environment = tracon::environment::session_environment(f.manager.cfg(), &f.store, &rsid);
    assert_eq!(environment.image, TOOLCHAIN);
    assert_eq!(
        environment.image_source,
        tracon::environment::REPOSITORY_BUILD
    );
    // The launch looked for that image. This runtime cannot give it one, and
    // the reviewer is told its image may lack the toolchain, so it tries.
    let events = f.store.events_after(&rsid, 0, 500).unwrap();
    let started = events
        .iter()
        .find(|e| e.kind == "session_started")
        .expect("the reviewer started");
    assert!(
        started.payload["image_note"].is_string(),
        "{}",
        started.payload
    );
    let orientation = events
        .iter()
        .find(|e| e.kind == "orientation")
        .expect("the reviewer was oriented");
    let text = orientation.payload["text"].as_str().unwrap();
    assert!(
        text.contains("which may lack this repository's toolchain"),
        "{text}"
    );
    // Its candidate's checks are its evidence.
    assert!(text.contains("- `test -f a.txt`: passed"), "{text}");
}

#[tokio::test]
async fn an_external_submission_gets_the_repositorys_checks_run_on_its_candidate_when_asked() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &["test -f a.txt"]);
    bind_review_model_for_external(&f);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    // The submission is answered before any check has run: they gate nothing.
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["state"], "new", "{v}");
    let candidate =
        tracon::store::candidate_id(&f.store.get_review(&id).unwrap().unwrap().head_sha, "work");
    let mut runs = Vec::new();
    let mut reviewer = None;
    for _ in 0..1000 {
        runs = f.store.check_runs_for_candidate(&candidate).unwrap();
        reviewer = f.store.get_review(&id).unwrap().unwrap().review_session_id;
        if reviewer.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // Run on the node's own copy of the candidate, in the local runtime, and
    // kept on the candidate as an internal session's checks are.
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].command.as_deref(), Some("test -f a.txt"));
    assert_eq!(runs[0].outcome, "passed", "{runs:?}");
    let review = f.store.get_review(&id).unwrap().unwrap();
    let checks: Value = serde_json::from_str(review.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks[0]["command"], "test -f a.txt", "{checks}");
    assert_eq!(checks[0]["ok"], true, "{checks}");
    // The reviewer started once they were done, and was told them.
    let reviewer = reviewer.expect("a reviewer once the checks ran");
    running_reviewer(&f, &reviewer).await;
    let events = f.store.events_after(&reviewer, 0, 500).unwrap();
    let text = events
        .iter()
        .find(|e| e.kind == "orientation")
        .and_then(|e| e.payload["text"].as_str().map(str::to_string))
        .expect("the reviewer was oriented");
    assert!(text.contains("- `test -f a.txt`: passed"), "{text}");
    assert!(!text.contains("No checks ran"), "{text}");
}

/// A candidate is named by its commit, so a session that captured the commit
/// first owns the row; an external submission of the same commit is still
/// external, and still gets its checks.
#[tokio::test]
async fn an_external_submission_of_a_commit_a_session_captured_first_gets_its_checks() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &["test -f a.txt"]);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    assert!(v["error"].is_null(), "{v}");
    let head = f
        .store
        .get_review(v["review_id"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .head_sha;
    let candidate = tracon::store::candidate_id(&head, "work");
    assert_eq!(
        f.store
            .candidate(&candidate)
            .unwrap()
            .unwrap()
            .owner_session_id
            .as_deref(),
        Some("s1")
    );
    let by_session = |runs: &[tracon::store::CheckRunRow]| {
        runs.iter()
            .filter(|run| run.session_id.as_deref() == Some("s1"))
            .count()
    };
    let session_runs = by_session(&f.store.check_runs_for_candidate(&candidate).unwrap());
    assert_eq!(session_runs, 1);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["command"], "test -f a.txt", "{checks}");
    // The node's run for the external submission is no session's: not the
    // session that happened to capture the commit first.
    let runs = f.store.check_runs_for_candidate(&candidate).unwrap();
    assert_eq!(by_session(&runs), session_runs, "{runs:?}");
    let node_runs: Vec<_> = runs.iter().filter(|run| run.session_id.is_none()).collect();
    assert_eq!(node_runs.len(), 1, "{runs:?}");
    assert_eq!(node_runs[0].command.as_deref(), Some("test -f a.txt"));
}

/// With `[external] check_submissions` on, a reviewer has the node's checks to go
/// on, so an external submission on a channel that sets no trigger for it
/// starts one on its own, once those checks are done.
#[tokio::test]
async fn a_node_that_checks_external_submissions_reviews_them_unless_told_not_to() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &[SLOW_CHECK]);
    // A model, and no trigger at all.
    bind_review_model(&f);
    let v = submit_externally(&f, json!({})).await;
    assert_eq!(v["review_session"]["trigger"], "auto", "{v}");
    assert_eq!(v["review_session"]["state"], "starting", "{v}");
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let reviewer = reviewer_of(&f, &id).await;
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["ok"], true, "{checks}");
    running_reviewer(&f, &reviewer).await;
    let text = f
        .store
        .events_after(&reviewer, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "orientation")
        .and_then(|e| e.payload["text"].as_str().map(str::to_string))
        .expect("the reviewer was oriented");
    assert!(
        text.contains(&format!("- `{SLOW_CHECK}`: passed")),
        "{text}"
    );
}

/// The settings screen is told the default that applies on this node.
#[tokio::test]
async fn the_channels_say_external_submissions_start_a_reviewer_when_the_node_checks_them() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.check_submissions = true;
    })
    .await;
    bind_review_model(&f);
    let (status, body) = f.call("GET", "/api/channels", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let work = body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "work")
        .unwrap_or_else(|| panic!("{body}"));
    assert_eq!(
        work["review_trigger"],
        json!({"session": "auto", "external": "auto", "model": "m/reviewer"}),
        "{work}"
    );
}

/// An explicit `external = "manual"` wins over that default: the checks
/// still run, and the reviewer is the operator's to start.
#[tokio::test]
async fn an_explicit_manual_trigger_holds_even_when_the_node_checks_external_submissions() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &["test -f a.txt"]);
    bind_review(
        &f,
        json!({"model": "m/reviewer", "trigger": {"external": "manual"}}),
    );
    let v = submit_externally(&f, json!({})).await;
    assert_eq!(v["review_session"]["trigger"], "manual", "{v}");
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["ok"], true, "{checks}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.review_session_id, None);
    assert_eq!(
        f.store.review_session_reason(&id).unwrap().as_deref(),
        Some(tracon::mcp::review::MANUAL_REVIEW)
    );
}

/// Without `check_submissions` an external submission still waits for the
/// operator, who starts a reviewer that runs the checks first.
#[tokio::test]
async fn an_external_submission_the_node_does_not_check_waits_for_the_operator() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model(&f);
    let v = submit_externally(&f, json!({})).await;
    assert_eq!(v["review_session"]["trigger"], "manual", "{v}");
    assert_eq!(v["review_session"]["state"], "none", "{v}");
    let id = v["review_id"].as_str().unwrap_or_else(|| panic!("{v}"));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        f.store.get_review(id).unwrap().unwrap().review_session_id,
        None
    );
}

/// `[external] check_run` and `check_submissions` are independent: the
/// first offers the tool and nothing else; only the second runs checks
/// behind a submission and makes `auto` the external reviewer default.
#[tokio::test]
async fn check_run_and_check_submissions_each_do_only_their_own_part() {
    state::isolate();
    type Tweak = (bool, bool, fn(&mut Config));
    let tweaks: [Tweak; 3] = [
        (true, false, |c| {
            c.external.repo_roots = vec![Config::state_dir()];
            c.external.check_run = true;
        }),
        (false, true, |c| {
            c.external.repo_roots = vec![Config::state_dir()];
            c.external.check_submissions = true;
        }),
        (true, true, |c| {
            c.external.repo_roots = vec![Config::state_dir()];
            c.external.check_run = true;
            c.external.check_submissions = true;
        }),
    ];
    for (check_run, check_submissions, tweak) in tweaks {
        let name = format!("{}-{check_run}-{check_submissions}", test_name!());
        let f = fixture_with(&name, WITH_GH, tweak).await;
        with_repo_entry(&f, &["test -f a.txt"]);
        let offered = f
            .tools
            .list_for("work", "n1", tracon::mcp::Audience::External)
            .iter()
            .any(|t| t["name"] == "check_run");
        assert_eq!(offered, check_run, "{name}");
        bind_review_model(&f);
        let (status, body) = f.call("GET", "/api/channels", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let work = body
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "work")
            .unwrap_or_else(|| panic!("{body}"));
        let default = if check_submissions { "auto" } else { "manual" };
        assert_eq!(
            work["review_trigger"]["external"], default,
            "{name}: {work}"
        );
        let v = submit_externally(&f, json!({})).await;
        assert_eq!(v["review_session"]["trigger"], default, "{name}: {v}");
        let id = v["review_id"].as_str().unwrap_or_else(|| panic!("{v}"));
        let head = f.store.get_review(id).unwrap().unwrap().head_sha;
        if check_submissions {
            let checks = checks_ran(&f, id).await;
            assert_eq!(checks[0]["ok"], true, "{name}: {checks}");
            assert!(!node_runs(&f, &head).is_empty(), "{name}");
        } else {
            // Given the time a run would have taken, there is still none,
            // and no reviewer.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert!(node_runs(&f, &head).is_empty(), "{name}");
            let review = f.store.get_review(id).unwrap().unwrap();
            assert_eq!(review.checks_json, None, "{name}");
            assert_eq!(review.review_session_id, None, "{name}");
        }
    }
}

/// With `check_submissions` off, a reviewer the operator starts on an
/// external submission runs the repository's required checks first, says
/// they are running meanwhile, and reads them once they are done.
#[tokio::test]
async fn a_reviewer_started_on_an_unchecked_submission_runs_its_checks_first() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    with_repo_entry(&f, &[SLOW_CHECK]);
    bind_review_model(&f);
    let v = submit_externally(&f, json!({})).await;
    assert_eq!(v["review_session"]["trigger"], "manual", "{v}");
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    kept(&f, &head).await;
    assert!(node_runs(&f, &head).is_empty());

    let (status, body) = f
        .call_at_node("POST", &format!("/api/reviews/{id}/review-session"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "starting", "{body}");
    // The card says the checks are running, and no reviewer yet.
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert!(
        review
            .checks_json
            .as_deref()
            .unwrap_or_default()
            .contains("\"running\""),
        "{:?}",
        review.checks_json
    );
    assert_eq!(review.review_session_id, None);
    assert!(f.manager.review_starts().pending(&id));

    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["ok"], true, "{checks}");
    assert!(!node_runs(&f, &head).is_empty());
    let reviewer = reviewer_of(&f, &id).await;
    running_reviewer(&f, &reviewer).await;
    let text = f
        .store
        .events_after(&reviewer, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "orientation")
        .and_then(|e| e.payload["text"].as_str().map(str::to_string))
        .expect("the reviewer was oriented");
    assert!(
        text.contains(&format!("- `{SLOW_CHECK}`: passed")),
        "{text}"
    );
}

/// A reviewer started on an unchecked submission whose repository has no
/// `[[repo]]` entry starts at once on the diff alone, and the card says why
/// no checks ran.
#[tokio::test]
async fn a_reviewer_on_an_unchecked_submission_with_no_repo_entry_says_why_none_ran() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model(&f);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    kept(&f, &head).await;
    let (status, body) = f
        .call_at_node("POST", &format!("/api/reviews/{id}/review-session"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "started", "{body}");
    let checks: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .checks_json
            .expect("the card says why no checks ran"),
    )
    .unwrap();
    assert_eq!(checks[0]["outcome"], "none", "{checks}");
    assert!(
        checks[0]["tail"]
            .as_str()
            .unwrap_or_default()
            .contains("has no [[repo]] entry"),
        "{checks}"
    );
    assert!(node_runs(&f, &head).is_empty());
    // `review_status` says the same (#1236).
    let external = tracon::mcp::CallContext::external(None, "work", "n1");
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["checks"]["state"], "none", "{s}");
    let why = s["checks"]["why"].as_str().unwrap_or_default();
    assert!(
        why.starts_with("No checks: ") && why.ends_with(" has no [[repo]] entry"),
        "{s}"
    );
}

/// A submission from the harness the operator runs: `f`'s branch and
/// worktree, with `args` over the usual ones.
async fn submit_externally(f: &Fixture, args: Value) -> Value {
    let mut submitted = f.submit_args();
    submitted["branch"] = json!("feat/x");
    submitted["worktree"] = json!(f.worktree);
    for (key, value) in args.as_object().into_iter().flatten() {
        submitted[key] = value.clone();
    }
    tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &submitted,
    )
    .await
    .unwrap()
}

/// A review's checks record once the node's run of them has ended: not
/// while it says they are running.
async fn checks_ran(f: &Fixture, id: &str) -> Value {
    let mut checks = Value::Null;
    for _ in 0..1000 {
        checks = f
            .store
            .get_review(id)
            .unwrap()
            .unwrap()
            .checks_json
            .map(|json| serde_json::from_str(&json).unwrap())
            .unwrap_or(Value::Null);
        if checks[0].is_object() && checks[0]["outcome"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(checks[0].is_object(), "no checks recorded");
    checks
}

/// The node's own runs of a candidate's checks, for no session.
fn node_runs(f: &Fixture, head: &str) -> Vec<tracon::store::CheckRunRow> {
    f.store
        .check_runs_for_candidate(&tracon::store::candidate_id(head, "work"))
        .unwrap()
        .into_iter()
        .filter(|run| run.session_id.is_none())
        .collect()
}

/// The reviewer of a review, once one is recorded on it.
async fn reviewer_of(f: &Fixture, id: &str) -> String {
    for _ in 0..1000 {
        if let Some(reviewer) = f.store.get_review(id).unwrap().unwrap().review_session_id {
            return reviewer;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "no reviewer started: {:?}",
        f.store.review_session_reason(id).unwrap()
    );
}

/// A check slow enough to submit again while it runs.
const SLOW_CHECK: &str = "sleep 1 && test -f a.txt";

/// A new commit submitted while the node checks the last one is the one a
/// reviewer starts on, once its own checks are done: the start waiting on
/// the earlier commit's lets go rather than starting on a commit whose
/// checks have not run, or on one nobody will read.
#[tokio::test]
async fn a_resubmission_while_checks_run_starts_its_reviewer_on_its_own_checks() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &[SLOW_CHECK]);
    bind_review_model_for_external(&f);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["review_session"]["state"], "starting", "{v}");
    let first = f.store.get_review(&id).unwrap().unwrap().head_sha;
    // The card says they are running, not that they failed.
    let running: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .checks_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(running[0]["outcome"], "running", "{running}");

    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm more",
    );
    let v = submit_externally(&f, json!({ "review_id": id })).await;
    assert_eq!(v["review_id"], id.as_str(), "{v}");
    assert_eq!(v["review_session"]["state"], "starting", "{v}");
    let second = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_ne!(first, second);

    let reviewer = reviewer_of(&f, &id).await;
    // Started on the second commit, with its checks done and recorded.
    let latest = f.store.latest_review_revision(&id).unwrap().unwrap();
    let row = f.store.get_session(&reviewer).unwrap().unwrap();
    assert_eq!(
        f.store.review_session_revision(&row).unwrap().unwrap().id,
        latest.id
    );
    let runs = node_runs(&f, &second);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, "passed", "{runs:?}");
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["command"], SLOW_CHECK, "{checks}");
    assert_eq!(checks[0]["ok"], true, "{checks}");
    running_reviewer(&f, &reviewer).await;
    let text = f
        .store
        .events_after(&reviewer, 0, 500)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "orientation")
        .and_then(|e| e.payload["text"].as_str().map(str::to_string))
        .expect("the reviewer was oriented");
    assert!(text.contains(&format!("`{}`", &second[..12])), "{text}");
    assert!(
        text.contains(&format!("- `{SLOW_CHECK}`: passed")),
        "{text}"
    );
    // And only that one: the start for the first commit started none.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(f.store.review_sessions_of(&id).unwrap().len(), 1);
}

/// The same commit submitted again while its checks run gets that run, not
/// a second one beside it.
#[tokio::test]
async fn a_resubmission_of_the_commit_being_checked_runs_its_checks_once() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &[SLOW_CHECK]);
    bind_review_model_for_external(&f);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    let v = submit_externally(&f, json!({ "review_id": id, "body": "why, said again" })).await;
    assert_eq!(v["review_id"], id.as_str(), "{v}");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().head_sha, head);
    // Its resubmission cleared the card; it says they are running again.
    let running: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .checks_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(running[0]["outcome"], "running", "{running}");

    reviewer_of(&f, &id).await;
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["ok"], true, "{checks}");
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let runs = node_runs(&f, &head);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(f.store.review_sessions_of(&id).unwrap().len(), 1);
}

/// A check that fails once the agent has had time to ask: a second's sleep,
/// then the failure, said on stderr.
const FAILING_CHECK: &str = "sleep 1 && echo boom >&2 && exit 3";

/// With `[external] check_submissions` on and no reviewer to start, the
/// harness that submitted learns of the node's checks from `review_status`
/// itself (#1200): running while they run, then failed with the failing
/// check's output, which ends the wait early and is sent once.
#[tokio::test]
async fn an_external_caller_is_shown_the_nodes_checks_and_their_failure_once() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &[FAILING_CHECK]);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    let external = tracon::mcp::CallContext::external(None, "work", "n1");
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["checks"]["state"], "running", "{s}");
    assert_eq!(s["checks"]["head_sha"], head.as_str(), "{s}");

    // The failure ends the wait, well short of its cap.
    let s = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        external_status(&f, &external, &id, 30),
    )
    .await
    .expect("the checks settling end the wait");
    assert_eq!(s["still_waiting"], true, "{s}");
    assert_eq!(s["checks"]["state"], "failed", "{s}");
    let result = &s["checks"]["results"][0];
    assert_eq!(result["command"], FAILING_CHECK, "{s}");
    assert_eq!(result["outcome"], "failed", "{s}");
    assert_eq!(result["exit"], 3, "{s}");
    assert!(result["tail"].as_str().unwrap().contains("boom"), "{s}");
    let message = s["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!(
            "The node's required check `{FAILING_CHECK}` failed"
        )),
        "{message}"
    );
    assert!(message.contains("still stands"), "{message}");

    // Told once: the next poll is compact, unless it asks for them again.
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["checks"]["state"], "failed", "{s}");
    assert_eq!(s["checks"]["results"][0]["outcome"], "failed", "{s}");
    assert!(s["checks"]["results"][0]["tail"].is_null(), "{s}");
    let again = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &external,
        "review_status",
        &json!({ "review_id": id, "wait_secs": 0, "include_findings": true }),
    )
    .await
    .unwrap();
    assert!(
        again["checks"]["results"][0]["tail"]
            .as_str()
            .unwrap()
            .contains("boom"),
        "{again}"
    );

    // A resubmission on a new commit shows its own checks, never the last
    // commit's failure.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm more",
    );
    let v = submit_externally(&f, json!({ "review_id": id })).await;
    assert_eq!(v["review_id"], id.as_str(), "{v}");
    let second = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_ne!(second, head);
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["checks"]["head_sha"], second.as_str(), "{s}");
    assert_eq!(s["checks"]["state"], "running", "{s}");
    assert_eq!(s["checks"]["results"], json!([]), "{s}");
    assert!(!s["message"].as_str().unwrap().contains("failed"), "{s}");
    checks_ran(&f, &id).await;
}

/// With `check_submissions` off the node runs nothing behind a submission,
/// and `review_status` says so rather than leaving the agent to wonder; a
/// session's own `review_status` carries no `checks`, its gating path
/// being its own.
#[tokio::test]
async fn review_status_says_why_there_are_no_checks_and_tells_a_session_nothing_new() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let external = tracon::mcp::CallContext::external(None, "work", "n1");
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["checks"]["state"], "none", "{s}");
    assert!(
        s["checks"]["why"]
            .as_str()
            .unwrap()
            .contains("check_submissions is off"),
        "{s}"
    );
    drop(f);

    let f = fixture(&format!("{}-session", test_name!()), WITH_GH).await;
    let id = f.submit().await;
    let s = f.status_tool(&id).await;
    assert!(s.get("checks").is_none(), "{s}");
}

/// Files the node could not keep are checks it could not run, said where
/// the card and the reviewer read them, not left saying they are running.
#[tokio::test]
async fn checks_on_a_candidate_too_large_to_keep_say_why_none_ran() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
        c.supervision.max_snapshot_bytes = 1;
    })
    .await;
    bind_review_model_for_external(&f);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let checks = checks_ran(&f, &id).await;
    assert_eq!(
        checks[0]["outcome"],
        tracon::mcp::review::COULD_NOT_RUN,
        "{checks}"
    );
    let tail = checks[0]["tail"].as_str().unwrap();
    assert!(
        tail.contains("the candidate's files could not be kept"),
        "{tail}"
    );
    assert!(tail.contains("the operator limit is 1"), "{tail}");
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert!(node_runs(&f, &head).is_empty());
    let mut reason = None;
    for _ in 0..600 {
        reason = f.store.review_session_reason(&id).unwrap();
        if reason.as_deref().is_some_and(|r| !r.starts_with("waiting")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(reason.unwrap_or_default().contains("were not kept"));
}

/// Whether the node has kept a candidate's files.
async fn kept(f: &Fixture, head: &str) {
    let candidate = tracon::store::candidate_id(head, "work");
    for _ in 0..1000 {
        let capture = f.store.candidate(&candidate).unwrap().unwrap().capture_json;
        if serde_json::from_str::<Value>(&capture).unwrap()["materialized"] == true {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the candidate's files were not kept");
}

/// A restart ends the node's runs of external checks with the process: a
/// review left saying they are running is told they were interrupted, and
/// the reviewer that was waiting on them starts rather than waiting forever.
#[tokio::test]
async fn checks_a_restart_interrupted_say_so_and_their_reviewer_starts() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    // What a node that stopped mid-run leaves: the files kept, the card
    // saying the checks are running, and the reviewer waiting on them.
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    kept(&f, &head).await;
    let running = json!([{
        "command": "required checks", "ok": false, "exit": null, "outcome": "running",
        "tail": "the node is running this candidate's required checks", "ms": 0,
    }]);
    assert!(f
        .store
        .set_checks_at(&id, &head, &running.to_string())
        .unwrap());
    f.store
        .set_review_session_reason(&id, tracon::mcp::review::WAITING_FOR_CHECKS)
        .unwrap();
    bind_review_model(&f);

    tracon::mcp::review::reconcile_interrupted_checks(&f.store, &f.manager).await;
    let checks: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .checks_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        checks[0]["outcome"],
        tracon::mcp::review::COULD_NOT_RUN,
        "{checks}"
    );
    assert!(
        checks[0]["tail"]
            .as_str()
            .unwrap()
            .contains("the node restarted while it ran them"),
        "{checks}"
    );
    let reviewer = reviewer_of(&f, &id).await;
    running_reviewer(&f, &reviewer).await;
}

/// A reviewer whose wait a restart ended is started even when its checks
/// had already landed; a review decided meanwhile gets none, and keeps what
/// it says.
#[tokio::test]
async fn a_restart_starts_waiting_reviewers_but_not_on_decided_reviews() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    let submit = |body: &'static str| {
        let f = &f;
        async move {
            let v = submit_externally(f, json!({ "body": body })).await;
            let id = v["review_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{v}"))
                .to_string();
            let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
            kept(f, &head).await;
            (id, head)
        }
    };
    // Its checks done, its reviewer still waiting when the node stopped.
    let (waiting, _) = submit("why").await;
    f.store
        .set_review_session_reason(&waiting, tracon::mcp::review::WAITING_FOR_CHECKS)
        .unwrap();
    // Decided while its checks were still said to be running.
    sh(
        std::path::Path::new(&f.worktree),
        "echo other >> a.txt && git add -A && git commit -qm other",
    );
    let (decided, head) = submit("another").await;
    let running = json!([{
        "command": "required checks", "ok": false, "exit": null, "outcome": "running",
        "tail": "the node is running this candidate's required checks", "ms": 0,
    }])
    .to_string();
    assert!(f.store.set_checks_at(&decided, &head, &running).unwrap());
    f.store
        .set_review_session_reason(&decided, tracon::mcp::review::WAITING_FOR_CHECKS)
        .unwrap();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{decided}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "not this" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    bind_review_model(&f);

    tracon::mcp::review::reconcile_interrupted_checks(&f.store, &f.manager).await;
    let reviewer = reviewer_of(&f, &waiting).await;
    running_reviewer(&f, &reviewer).await;
    let decided_row = f.store.get_review(&decided).unwrap().unwrap();
    assert_eq!(decided_row.review_session_id, None);
    assert_eq!(decided_row.checks_json.as_deref(), Some(running.as_str()));
    assert!(f.store.review_sessions_of(&decided).unwrap().is_empty());
}

/// The node's run for a commit ends when the review moves to another, and
/// the commit submitted again meanwhile gets its checks run and its
/// reviewer, never a card left saying they are running.
#[tokio::test]
async fn a_commit_submitted_again_after_another_gets_its_checks_and_its_reviewer() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &[SLOW_CHECK]);
    bind_review_model_for_external(&f);
    let worktree = std::path::Path::new(&f.worktree);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let first = f.store.get_review(&id).unwrap().unwrap().head_sha;
    sh(
        worktree,
        "echo more >> a.txt && git add -A && git commit -qm more",
    );
    submit_externally(&f, json!({ "review_id": id })).await;
    sh(worktree, "git reset -q --hard HEAD~1");
    submit_externally(&f, json!({ "review_id": id, "body": "why, back again" })).await;
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().head_sha, first);

    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["command"], SLOW_CHECK, "{checks}");
    assert_eq!(checks[0]["ok"], true, "{checks}");
    let reviewer = reviewer_of(&f, &id).await;
    // Every run has ended, and none left the card saying otherwise.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    assert_eq!(f.manager.external_checks().in_flight(), 0);
    let checks: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .checks_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(checks[0]["ok"], true, "{checks}");
    // One reviewer, on the commit as it was submitted last.
    let latest = f.store.latest_review_revision(&id).unwrap().unwrap();
    let sessions = f.store.review_sessions_of(&id).unwrap();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0], (reviewer, latest.id));
}

/// A start by hand reads the latest revision when it runs. A resubmission's
/// start that waited it out does not start a second reviewer on what the
/// hand start already started one on.
#[tokio::test]
async fn a_start_by_hand_is_not_followed_by_a_second_reviewer_on_the_same_revision() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model_for_external(&f);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    reviewer_of(&f, &id).await;
    for _ in 0..500 {
        if !f.manager.review_starts().pending(&id) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // A start by hand is under way when the review is resubmitted.
    let by_hand = f
        .manager
        .review_starts()
        .claim(&id)
        .expect("no start under way");
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm more",
    );
    let v = submit_externally(&f, json!({ "review_id": id })).await;
    assert_eq!(v["review_session"]["state"], "starting", "{v}");
    let second = f.store.get_review(&id).unwrap().unwrap().head_sha;
    kept(&f, &second).await;
    let started = tracon::mcp::review::spawn_claimed_review_session(
        &f.store,
        &f.manager,
        by_hand,
        None,
        tracon::mcp::review::StartedBy::Operator,
    )
    .await;
    assert_eq!(started["state"], "started", "{started}");
    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    let sessions = f.store.review_sessions_of(&id).unwrap();
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    let latest = f.store.latest_review_revision(&id).unwrap().unwrap();
    assert_eq!(sessions[1].1, latest.id);
    assert_eq!(f.store.review_session_reason(&id).unwrap(), None);
    assert!(!f.manager.review_starts().pending(&id));
}

#[tokio::test]
async fn an_external_submission_runs_no_checks_unless_asked() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    let id = v["review_id"].as_str().unwrap_or_else(|| panic!("{v}"));
    let review = f.store.get_review(id).unwrap().unwrap();
    // Given the time a run would have taken, there is still none.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let candidate = tracon::store::candidate_id(&review.head_sha, "work");
    assert!(f
        .store
        .check_runs_for_candidate(&candidate)
        .unwrap()
        .is_empty());
    assert_eq!(f.store.get_review(id).unwrap().unwrap().checks_json, None);
}

/// A failed check behind an external submission is evidence for its
/// reviewer and the operator, not a refusal: the submission stands, and the
/// review card says which check failed.
#[tokio::test]
async fn a_failed_check_behind_an_external_submission_shows_on_its_card() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_submissions = true;
    })
    .await;
    with_repo_entry(&f, &["echo it broke; exit 3"]);
    let v = submit_externally(&f, json!({})).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["state"], "new", "{v}");
    let checks = checks_ran(&f, &id).await;
    assert_eq!(checks[0]["outcome"], "failed", "{checks}");
    assert_eq!(checks[0]["ok"], false, "{checks}");
    assert!(
        checks[0]["tail"].as_str().unwrap().contains("it broke"),
        "{checks}"
    );
    // Still a review waiting on the operator, and the card says so.
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.state, "new");
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.to_string().contains("it broke"), "{body}");
}

/// `[[repo]]` for the fixture's own repository: what `check_run` needs to run
/// anything.
fn with_repo_entry(f: &Fixture, checks: &[&str]) {
    let path = std::fs::canonicalize(&f.worktree).unwrap();
    let mut repos = (*f.manager.cfg().repos()).clone();
    repos.push(tracon::config::Repo {
        path,
        checks: Some(checks.iter().map(|c| c.to_string()).collect()),
        ..Default::default()
    });
    f.manager.cfg().live_repo.set(repos);
}

async fn check_run(f: &Fixture, args: Value) -> Result<Value, String> {
    let mut asked = json!({ "worktree": f.worktree });
    for (key, value) in args.as_object().into_iter().flatten() {
        asked[key] = value.clone();
    }
    f.tools
        .call(
            &tracon::mcp::CallContext::external(None, "work", "n1"),
            "check_run",
            &asked,
        )
        .await
}

/// `check_run` runs the repository's configured checks on the worktree's
/// commit, returns what they said, and attaches it to nothing: no candidate,
/// no review, no evidence a submission would reuse.
#[tokio::test]
async fn check_run_runs_the_configured_checks_and_attaches_nothing() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_run = true;
    })
    .await;
    with_repo_entry(&f, &["test -f a.txt", "grep -q change a.txt"]);
    let v = check_run(&f, json!({})).await.unwrap();
    assert_eq!(v["passed"], true, "{v}");
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{v}");
    assert_eq!(results[0]["command"], "test -f a.txt", "{v}");
    assert_eq!(results[1]["outcome"], "passed", "{v}");
    let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    assert_eq!(v["head_sha"], head.as_str(), "{v}");
    // Nothing kept for the commit: a submission of it starts from scratch.
    let candidate = tracon::store::candidate_id(&head, "work");
    assert!(f.store.candidate(&candidate).unwrap().is_none());
    assert!(f
        .store
        .check_runs_for_candidate(&candidate)
        .unwrap()
        .is_empty());

    // One of them by name; anything else only as `command`.
    let v = check_run(&f, json!({ "checks": ["grep -q change a.txt"] }))
        .await
        .unwrap();
    assert_eq!(v["results"].as_array().unwrap().len(), 1, "{v}");
    let refused = check_run(&f, json!({ "checks": ["make"] }))
        .await
        .unwrap_err();
    assert!(refused.contains("`make` is not one of"), "{refused}");
}

/// One command runs the same way, on the commit, not the worktree's
/// uncommitted changes; a failing one is told, not refused.
#[tokio::test]
async fn check_run_runs_one_command_on_the_commit() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_run = true;
    })
    .await;
    with_repo_entry(&f, &["test -f a.txt"]);
    sh(
        std::path::Path::new(&f.worktree),
        "echo uncommitted >> a.txt",
    );
    let v = check_run(&f, json!({ "command": "cat a.txt" }))
        .await
        .unwrap();
    assert_eq!(v["passed"], true, "{v}");
    let tail = v["results"][0]["tail"].as_str().unwrap();
    assert!(tail.contains("change"), "{tail}");
    assert!(!tail.contains("uncommitted"), "{tail}");
    let v = check_run(&f, json!({ "command": "echo nope; exit 4" }))
        .await
        .unwrap();
    assert_eq!(v["passed"], false, "{v}");
    assert_eq!(v["results"][0]["outcome"], "failed", "{v}");
    assert_eq!(v["results"][0]["exit"], 4, "{v}");
}

/// #1236: a repository whose entry names no checks has nothing for
/// `check_run` to run by default: refused, pointing to `command`, never the
/// node-wide `just check` it once fell back on. `command` still runs.
#[tokio::test]
async fn check_run_refuses_a_repository_with_no_configured_checks() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_run = true;
    })
    .await;
    let path = std::fs::canonicalize(&f.worktree).unwrap();
    f.manager.cfg().live_repo.set(vec![tracon::config::Repo {
        path,
        ..Default::default()
    }]);
    let refused = check_run(&f, json!({})).await.unwrap_err();
    assert!(refused.contains("has no checks configured"), "{refused}");
    assert!(refused.contains("`command`"), "{refused}");
    let v = check_run(&f, json!({ "command": "true" })).await.unwrap();
    assert_eq!(v["passed"], true, "{v}");
}

/// A repository the operator has not described has no image or checks to
/// run in: refused, with the way to describe it.
#[tokio::test]
async fn check_run_refuses_a_repository_with_no_entry() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_run = true;
    })
    .await;
    let refused = check_run(&f, json!({ "command": "true" }))
        .await
        .unwrap_err();
    assert!(refused.contains("has no [[repo]] entry"), "{refused}");
    assert!(refused.contains("repo_setup_draft"), "{refused}");
}

/// `[external] check_run`: off, an external harness is not offered `check_run` and
/// is refused it; on, it is offered it. A session is never offered it.
#[tokio::test]
async fn check_run_is_offered_only_where_the_operator_turns_it_on() {
    state::isolate();
    let names = |f: &Fixture, audience: tracon::mcp::Audience| -> Vec<String> {
        f.tools
            .list_for("work", "n1", audience)
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect()
    };
    let off = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    let offered = names(&off, tracon::mcp::Audience::External);
    for tool in ["check_run", "check_run_status", "check_run_cancel"] {
        assert!(!offered.contains(&tool.to_string()), "{tool}");
    }
    let refused = check_run(&off, json!({ "command": "true" }))
        .await
        .unwrap_err();
    // Not offered, so it is refused before policy, as any tool the channel
    // does not offer is.
    assert!(refused.contains("no tool named check_run"), "{refused}");
    drop(off);
    let on = fixture_with(&format!("{}-on", test_name!()), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.external.check_run = true;
    })
    .await;
    let external = names(&on, tracon::mcp::Audience::External);
    let execute = names(
        &on,
        tracon::mcp::Audience::Session(tracon::session::Phase::Execute),
    );
    for tool in ["check_run", "check_run_status", "check_run_cancel"] {
        assert!(external.contains(&tool.to_string()), "{tool}");
        assert!(!execute.contains(&tool.to_string()), "{tool}");
    }
    // A run the node does not hold, whether it expired, was lost to a
    // restart or never was, is said to be unknown, with what to do instead.
    for tool in ["check_run_status", "check_run_cancel"] {
        let unknown = on
            .tools
            .call(
                &tracon::mcp::CallContext::external(None, "work", "n1"),
                tool,
                &json!({ "run_id": "check-run-gone", "wait_secs": 0 }),
            )
            .await
            .unwrap_err();
        assert!(unknown.contains("is known here"), "{tool}: {unknown}");
        assert!(
            unknown.contains("Call check_run again"),
            "{tool}: {unknown}"
        );
    }
}

#[tokio::test]
async fn a_reviewer_can_be_started_by_hand_and_says_why_none_started() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    assert_eq!(v["review_session"]["state"], "none", "{v}");
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let start = format!("/api/reviews/{id}/review-session");

    // It runs on the operator's models, so from off the node it needs a
    // passkey, which a bearer request cannot present.
    let (status, body) = f.call("POST", &start, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // Without a model there is none, and the review says that is why.
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert!(
        detail["review_session_reason"]
            .as_str()
            .unwrap_or_default()
            .contains("no review model bound"),
        "{detail}"
    );

    bind_review_model(&f);
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "started", "{body}");
    let reviewer = body["session_id"].as_str().unwrap().to_string();
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.review_session_id.as_deref(), Some(reviewer.as_str()));
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["review_session_reason"], Value::Null, "{detail}");

    // One reviewer at a time.
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.to_string().contains("already reading this review"),
        "{body}"
    );

    // Once it is done, another can be started; once decided, none can.
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "approve", "basis": "diff_only", "summary": "fine"}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    f.manager.stop(&reviewer).await.unwrap();
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "not now" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("already decided"), "{body}");
}

/// The session that submitted still holds its task while it waits on the
/// verdict; the reviewer reads that task and takes nothing from it.
#[tokio::test]
async fn a_reviewer_starts_on_a_task_its_submitter_still_holds() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let item = tracon::corpus::work::create(
        &f.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "work".into(),
            project_id: None,
            title: "The thing".into(),
            body: String::new(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE session SET work_item_id = ?1 WHERE id = 's1'",
            [&item.id],
        )
        .unwrap();
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();

    bind_review_model(&f);
    let (status, body) = f
        .call_at_node("POST", &format!("/api/reviews/{id}/review-session"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reviewer = body["session_id"].as_str().unwrap().to_string();
    let rs = f.store.get_session(&reviewer).unwrap().unwrap();
    assert_eq!(rs.work_item_id.as_deref(), Some(item.id.as_str()));
    let held_by = |f: &Fixture| {
        f.store
            .work_status("work", None)
            .unwrap()
            .into_iter()
            .find(|v| v.item.id == item.id)
            .and_then(|v| v.session_id)
    };
    assert_eq!(held_by(&f).as_deref(), Some("s1"));
    assert_eq!(
        f.store
            .session_holding(&item.id)
            .unwrap()
            .map(|s| s.id)
            .as_deref(),
        Some("s1")
    );

    // Nor does it hold the task once the submitter is gone.
    f.store
        .conn()
        .execute("UPDATE session SET state = 'closed' WHERE id = 's1'", [])
        .unwrap();
    assert_eq!(held_by(&f), None);
    assert!(f.store.session_holding(&item.id).unwrap().is_none());
}

#[tokio::test]
async fn a_reviewer_is_not_started_by_hand_while_another_start_is_pending() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    bind_review_model(&f);
    let start = format!("/api/reviews/{id}/review-session");

    // What an external review's submit holds while its candidate's files are
    // still being kept: no reviewer is recorded yet, but one is coming.
    let pending = f
        .manager
        .review_starts()
        .claim(&id)
        .expect("the first start");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["review_session_starting"], true, "{detail}");
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("already starting"), "{body}");
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().review_session_id,
        None
    );

    // Once that start is over, one can be started by hand.
    drop(pending);
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["review_session_starting"], false, "{detail}");
    let (status, body) = f.call_at_node("POST", &start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A review another node owns is started there, over the mesh; a node on
/// no mesh starts nothing, and says why.
#[tokio::test]
async fn a_reviewer_is_not_started_on_a_review_another_node_owns_off_the_mesh() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let local = f.submit().await;
    let mut mirrored = f.store.get_review(&local).unwrap().unwrap();
    mirrored.id = uuid::Uuid::now_v7().to_string();
    mirrored.node_id = "peer-node".into();
    mirrored.review_session_id = None;
    f.store.insert_review(&mirrored).unwrap();

    let (status, body) = f
        .call_at_node(
            "POST",
            &format!("/api/reviews/{}/review-session", mirrored.id),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("not on a mesh"), "{body}");
    let mirrored = f.store.get_review(&mirrored.id).unwrap().unwrap();
    assert_eq!(mirrored.review_session_id, None);
}

#[tokio::test]
async fn a_candidate_too_large_to_keep_is_why_no_reviewer_started() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
        c.supervision.max_snapshot_bytes = 1;
    })
    .await;
    bind_review_model_for_external(&f);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let mut reason = None;
    for _ in 0..600 {
        reason = f.store.review_session_reason(&id).unwrap();
        if reason.as_deref().is_some_and(|r| !r.starts_with("waiting")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let reason = reason.unwrap_or_default();
    assert!(reason.contains("were not kept"), "{reason}");
    assert!(reason.contains("the operator limit is 1"), "{reason}");
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().review_session_id,
        None
    );
}

#[tokio::test]
async fn a_manual_trigger_starts_no_reviewer_until_the_operator_starts_one() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review(
        &f,
        json!({"model": "m/reviewer", "trigger": {"session": "manual"}}),
    );
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["review_session"]["state"], "none", "{v}");
    assert_eq!(v["review_session"]["trigger"], "manual", "{v}");
    assert_eq!(v["review_session"]["model"], "m/reviewer", "{v}");
    assert_eq!(
        v["review_session"]["reason"],
        tracon::mcp::review::MANUAL_REVIEW,
        "{v}"
    );
    let message = v["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("unless the operator starts one")
            && message.contains("phases.review.trigger.session is manual on work"),
        "{message}"
    );
    assert_eq!(
        f.store.review_session_reason(&id).unwrap().as_deref(),
        Some(tracon::mcp::review::MANUAL_REVIEW)
    );
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().review_session_id,
        None
    );
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["reviewer"]["state"], "none", "{detail}");
    assert_eq!(detail["reviewer"]["trigger"], "manual", "{detail}");

    // The operator starts one, and the review says so.
    let (status, body) = f
        .call_at_node("POST", &format!("/api/reviews/{id}/review-session"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["reviewer"]["started_by"], "operator", "{detail}");
    assert!(
        ["starting", "running"].contains(&detail["reviewer"]["state"].as_str().unwrap()),
        "{detail}"
    );
}

#[tokio::test]
async fn an_external_harness_submission_is_reviewed_by_hand_unless_the_channel_says_otherwise() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model(&f);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let v = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &tracon::mcp::CallContext::external(None, "work", "n1"),
        "submit_review",
        &args,
    )
    .await
    .unwrap();
    assert_eq!(v["review_session"]["state"], "none", "{v}");
    assert_eq!(v["review_session"]["trigger"], "manual", "{v}");
    assert_eq!(v["review_session"]["source"], "external", "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap_or_default()
            .contains("phases.review.trigger.external is manual on work"),
        "{v}"
    );
    // Started by hand straight away, it waits for the candidate's files
    // rather than finding them not kept yet.
    let id = v["review_id"].as_str().unwrap().to_string();
    let (status, body) = f
        .call_at_node("POST", &format!("/api/reviews/{id}/review-session"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "started", "{body}");
}

#[tokio::test]
async fn the_submitter_hears_its_reviewer_and_the_verdict_while_it_waits() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_eq!(v["review_session"]["trigger"], "auto", "{v}");
    assert_eq!(v["review_session"]["model"], "m/reviewer", "{v}");
    let message = v["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("An AI reviewer (m/reviewer) is reading this")
            && message.contains("Only the operator's decision publishes")
            && message.contains("phases.review.trigger.session is auto on work"),
        "{message}"
    );
    let reviewer = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &reviewer).await;

    let s = f.status_tool(&id).await;
    assert_eq!(s["still_waiting"], true, "{s}");
    assert_eq!(s["reviewer"]["state"], "running", "{s}");
    assert_eq!(s["reviewer"]["model"], "m/reviewer", "{s}");
    assert_eq!(s["reviewer"]["verdict"], Value::Null, "{s}");

    // A malformed finding costs the verdict nothing: one that says nothing
    // is dropped, and a part of one not of its kind is left off. The
    // reviewer is told what was done.
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "request_changes", "summary": "a.txt grew without a test",
            "findings": [
                {"path": "a.txt", "line": 2},
                {"note": "the summary is long", "severity": "minor", "line": 0},
                {"path": "a.txt", "line": 2, "severity": "should", "note": "cover it"},
            ]}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    let adjusted = v["findings_adjusted"].to_string();
    assert!(
        adjusted.contains("finding 1 has no `note`")
            && adjusted.contains("finding 2's `line`")
            && adjusted.contains("finding 2's `severity`"),
        "{v}"
    );
    let recorded: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .ai_verdict_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        recorded["findings"],
        json!([
            {"note": "the summary is long"},
            {"path": "a.txt", "line": 2, "severity": "should", "note": "cover it"},
        ]),
        "{recorded}"
    );

    let s = f.status_tool(&id).await;
    assert_eq!(s["still_waiting"], true, "{s}");
    assert_eq!(s["reviewer"]["state"], "done", "{s}");
    assert_eq!(s["reviewer"]["verdict"], "request_changes", "{s}");
    assert_eq!(s["reviewer"]["findings"][1]["note"], "cover it", "{s}");
    assert!(
        s["message"]
            .as_str()
            .unwrap_or_default()
            .contains("has given its verdict"),
        "{s}"
    );
    // A session that ended its turn waiting has it brought back too.
    let waits = f.manager.waits().of("s1");
    let told = waits
        .iter()
        .find(|w| w.key.starts_with("reviewer:"))
        .unwrap_or_else(|| panic!("{waits:?}"));
    assert_eq!(
        told.decided.as_ref().unwrap()["reviewer"]["verdict"],
        "request_changes"
    );
    assert!(waits.iter().any(|w| w.id == id && w.is_open()), "{waits:?}");
    // Told once: the next call waits for the operator again, and carries
    // the verdict without repeating its findings.
    let s = f.status_tool_waiting(&id, 1).await;
    assert_eq!(s["waited_secs"], 1, "{s}");
    assert_eq!(s["reviewer"]["verdict"], "request_changes", "{s}");
    assert_eq!(s["reviewer"]["findings_count"], 2, "{s}");
    assert_eq!(s["reviewer"]["findings"], Value::Null, "{s}");
    assert_eq!(s["reviewer"]["summary"], Value::Null, "{s}");
    assert!(
        !s["message"]
            .as_str()
            .unwrap_or_default()
            .contains("has given its verdict"),
        "{s}"
    );
    // Asked for, they come back.
    let ctx = tracon::mcp::CallContext::session("s1", "work", "n1");
    let s = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &ctx,
        "review_status",
        &json!({ "review_id": id, "wait_secs": 0, "include_findings": true }),
    )
    .await
    .unwrap();
    assert_eq!(s["reviewer"]["findings"][1]["note"], "cover it", "{s}");
    assert_eq!(s["reviewer"]["summary"], "a.txt grew without a test", "{s}");
    // The page sees the verdict as this revision's.
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["reviewer"]["started_by"], "submission", "{detail}");
    assert_eq!(detail["reviewer"]["verdict_revision"], 1, "{detail}");
    assert_eq!(detail["reviewer"]["revision"], 1, "{detail}");

    // The operator sends it back pointing at the reviewer's notes: the
    // reviewer's verdict comes with the request, compact now it has been
    // sent, and whole again when asked for.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "see reviewer notes" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = f.status_tool(&id).await;
    assert_eq!(s["state"], "changes_requested", "{s}");
    assert_eq!(s["notes"], "see reviewer notes", "{s}");
    assert_eq!(s["reviewer"]["verdict"], "request_changes", "{s}");
    assert_eq!(s["reviewer"]["session_id"], reviewer.as_str(), "{s}");
    assert_eq!(s["reviewer"]["findings_count"], 2, "{s}");
    assert_eq!(s["reviewer"]["findings"], Value::Null, "{s}");
    let s = tracon::mcp::review::call(
        &f.store,
        &f.manager,
        &ctx,
        "review_status",
        &json!({ "review_id": id, "wait_secs": 0, "include_findings": true }),
    )
    .await
    .unwrap();
    assert_eq!(s["state"], "changes_requested", "{s}");
    assert_eq!(s["reviewer"]["summary"], "a.txt grew without a test", "{s}");
    assert_eq!(s["reviewer"]["findings"][1]["note"], "cover it", "{s}");
}

/// A reviewer's approval with no findings, as `review_verdict` records it,
/// is news the submitter has nothing to act on: it is not brought back as a
/// prompt, and its summary is still review_status's to carry. One with a
/// finding still is.
#[tokio::test]
async fn an_ai_approval_with_no_findings_is_not_brought_back() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let reviewer = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &reviewer).await;
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "approve", "summary": "small and covered", "findings": []}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    let waits = f.manager.waits().of("s1");
    let verdict = waits
        .iter()
        .find(|w| w.key.starts_with("reviewer:"))
        .unwrap_or_else(|| panic!("{waits:?}"));
    assert!(!tracon::session::waits::needs_turn(verdict), "{verdict:?}");
    let line = tracon::session::waits::notice(verdict).unwrap();
    assert!(
        line.contains(&format!("approved review `{id}` with no findings")),
        "{line}"
    );
    let s = f.status_tool(&id).await;
    assert_eq!(s["reviewer"]["summary"], "small and covered", "{s}");
    let message = s["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("An approval the node publishes"),
        "{message}"
    );
}

/// A continuation that takes over a review the reviewer has already given
/// its verdict on is not brought that verdict as a prompt; the handoff sends
/// it to review_status instead, so the first call there carries the findings.
#[tokio::test]
async fn a_continuation_hears_the_findings_of_a_verdict_given_before_it_took_over() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let reviewer = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &reviewer).await;
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "request_changes", "summary": "a.txt grew without a test",
            "findings": [{"path": "a.txt", "line": 2, "severity": "should", "note": "cover it"}]}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");

    // The submitter ends before it hears the verdict, and is carried on.
    f.store
        .conn()
        .execute(
            "UPDATE session SET state='closed', end_reason='killed_user' WHERE id='s1'",
            [],
        )
        .unwrap();
    let (st, row) = f.call("POST", "/api/sessions/s1/continue", None).await;
    assert_eq!(st, StatusCode::CREATED, "{row}");
    let next = row["id"].as_str().unwrap_or_else(|| panic!("{row}"));
    assert_eq!(
        f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .session_id
            .as_deref(),
        Some(next)
    );
    let waits = f.manager.waits().of(next);
    let verdict = waits
        .iter()
        .find(|w| w.key.starts_with("reviewer:"))
        .unwrap_or_else(|| panic!("{waits:?}"));
    assert!(f.manager.waits().was_told(next, &verdict.key), "{waits:?}");

    let status = || async {
        tracon::mcp::review::call(
            &f.store,
            &f.manager,
            &tracon::mcp::CallContext::session(next, "work", "n1"),
            "review_status",
            &json!({ "review_id": id, "wait_secs": 0 }),
        )
        .await
        .unwrap()
    };
    let s = status().await;
    assert_eq!(s["still_waiting"], true, "{s}");
    assert_eq!(s["reviewer"]["findings"][0]["note"], "cover it", "{s}");
    assert_eq!(s["reviewer"]["summary"], "a.txt grew without a test", "{s}");
    assert!(
        s["message"]
            .as_str()
            .unwrap_or_default()
            .contains("has given its verdict"),
        "{s}"
    );
    // Sent once, to the continuation as to any submitter.
    let s = status().await;
    assert_eq!(s["reviewer"]["findings_count"], 1, "{s}");
    assert_eq!(s["reviewer"]["findings"], Value::Null, "{s}");
}

#[tokio::test]
async fn a_verdict_on_an_earlier_revision_never_replaces_one_on_a_later_revision() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let first = f.store.latest_review_revision(&id).unwrap().unwrap();

    // Resubmitted while the first reviewer still reads revision 1.
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    resubmit["title"] = json!("feat: rewritten while the first reviewer read");
    let v = f.tool("s1", "submit_review", resubmit).await;
    let second = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &second).await;
    let latest = f.store.latest_review_revision(&id).unwrap().unwrap();
    assert_ne!(first.id, latest.id);

    let v = f
        .tool(
            &second,
            "review_verdict",
            json!({"verdict": "approve", "summary": "revision 2 is fine"}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");

    // The first reviewer finishes last, on the revision it read. Straight
    // at the store, as the write itself sees it: the fake reviewer has
    // ended its turn by now.
    let late = json!({"verdict": "request_changes", "summary": "revision 1 lacks a test",
                      "revision_id": first.id, "at_ms": 1});
    assert_eq!(
        f.store
            .set_ai_verdict(&id, &late.to_string(), Some(&first.id))
            .unwrap(),
        tracon::store::VerdictRecorded::Superseded
    );
    let kept: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .ai_verdict_json
            .unwrap(),
    )
    .unwrap();
    assert_eq!(kept["summary"], "revision 2 is fine", "{kept}");
    assert_eq!(kept["revision_id"], json!(latest.id), "{kept}");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["reviewer"]["verdict"], "approve", "{detail}");
    assert_eq!(detail["reviewer"]["verdict_revision"], 2, "{detail}");

    // A later revision's verdict still replaces an earlier one's, and one
    // on the same revision replaces it as before.
    let again = json!({"verdict": "request_changes", "summary": "on second thought",
                       "revision_id": latest.id, "at_ms": 2});
    assert_eq!(
        f.store
            .set_ai_verdict(&id, &again.to_string(), Some(&latest.id))
            .unwrap(),
        tracon::store::VerdictRecorded::Recorded
    );
}

#[tokio::test]
async fn a_verdict_given_between_two_status_calls_ends_the_next_wait_at_once() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review_model(&f);
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let reviewer = v["review_session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    running_reviewer(&f, &reviewer).await;
    let s = f.status_tool(&id).await;
    assert_eq!(s["reviewer"]["verdict"], Value::Null, "{s}");

    // Given after that call returned and before the next one.
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "approve", "summary": "fine"}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    let s = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        f.status_tool_waiting(&id, 45),
    )
    .await
    .expect("the wait ends on the verdict, not at its cap");
    assert_eq!(s["still_waiting"], true, "{s}");
    // It says what it waited, not what was asked.
    assert_eq!(s["waited_secs"], 0, "{s}");
    assert_eq!(s["reviewer"]["verdict"], "approve", "{s}");
}

/// review_status as a harness outside the node asks it.
async fn external_status(
    f: &Fixture,
    external: &tracon::mcp::CallContext,
    id: &str,
    wait: u64,
) -> Value {
    tracon::mcp::review::call(
        &f.store,
        &f.manager,
        external,
        "review_status",
        &json!({ "review_id": id, "wait_secs": wait }),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn an_external_harness_is_told_the_verdict_once_and_forgotten_once_the_review_is_decided() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    bind_review_model_for_external(&f);
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let external = tracon::mcp::CallContext::external(None, "work", "n1");
    let v = tracon::mcp::review::call(&f.store, &f.manager, &external, "submit_review", &args)
        .await
        .unwrap();
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let mut reviewer = None;
    for _ in 0..600 {
        reviewer = f.store.get_review(&id).unwrap().unwrap().review_session_id;
        if reviewer.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let reviewer = reviewer.expect("a reviewer for the external review");
    running_reviewer(&f, &reviewer).await;
    let v = f
        .tool(
            &reviewer,
            "review_verdict",
            json!({"verdict": "approve", "summary": "fine"}),
        )
        .await;
    assert_eq!(v["recorded"], true, "{v}");
    let s = external_status(&f, &external, &id, 0).await;
    assert_eq!(s["reviewer"]["verdict"], "approve", "{s}");
    // Told as the review's external caller, so the next wait is the operator's.
    let verdict: Value = serde_json::from_str(
        &f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .ai_verdict_json
            .unwrap(),
    )
    .unwrap();
    let key = tracon::session::waits::reviewer_key(&id, &verdict);
    let caller = format!("external:{id}");
    assert!(f.manager.waits().was_told(&caller, &key));
    let s = external_status(&f, &external, &id, 1).await;
    assert_eq!(s["waited_secs"], 1, "{s}");

    // Decided, and what it was told is let go.
    let (code, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "not now" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(!f.manager.waits().was_told(&caller, &key));
}

#[tokio::test]
async fn the_page_shows_the_trigger_a_revision_was_submitted_under() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    bind_review(
        &f,
        json!({"model": "m/reviewer", "trigger": {"session": "manual"}}),
    );
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    // The binding changes after the submission.
    bind_review(&f, json!({"model": "m/reviewer", "trigger": "auto"}));
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["reviewer"]["trigger"], "manual", "{detail}");
    assert_eq!(
        detail["reviewer"]["reason"],
        tracon::mcp::review::MANUAL_REVIEW,
        "{detail}"
    );
    // The page's poll reads the same, without the rest of the review.
    let (status, polled) = f
        .call("GET", &format!("/api/reviews/{id}/review-session"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{polled}");
    assert_eq!(polled["reviewer"], detail["reviewer"], "{polled}");
    // Opening the review claimed it; the poll says so without claiming.
    assert_eq!(polled["state"], detail["review"]["state"], "{polled}");
}

/// Publishing is not finishing: the item stays open through CI and review,
/// so a CI failure or a comment has a session to come back to, marked
/// published with the candidate it carries, until its change merges or the
/// operator closes the task.
#[tokio::test]
async fn publishing_leaves_the_item_open_until_the_operator_closes_the_task() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let item = tracon::corpus::work::create(
        &f.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "work".into(),
            project_id: None,
            title: "The thing".into(),
            body: String::new(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE session SET work_item_id = ?1 WHERE id = 's1'",
            [&item.id],
        )
        .unwrap();
    let id = f.submit().await;
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let open = f.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(open.state, "open");
    assert!(!f.event_kinds("s1").contains(&"work_closed".to_string()));
    // It reads as published, not merged, bound to the reviewed candidate.
    let reviewed = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(open.change_state.as_deref(), Some("published"));
    assert_eq!(open.change_url, reviewed.publish_result);
    assert_eq!(
        open.change_candidate,
        Some(tracon::store::candidate_id(
            &reviewed.head_sha,
            &reviewed.channel
        ))
    );
    assert_eq!(open.landing(), Some(tracon_sync::work::Landing::Merge));
    // The session says where its work went, not only the review.
    assert!(f.event_kinds("s1").contains(&"published".to_string()));
    let published = f.store.session_publications("s1").unwrap();
    assert_eq!(published.len(), 1, "{published:?}");
    assert_eq!(published[0].0, id);

    // Closing the task is the operator's, and it is not a session's close.
    let (status, body) = f
        .call("POST", &format!("/api/work/{}/close", item.id), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let closed = f.store.work_get(&item.id).unwrap().unwrap();
    assert_eq!(closed.state, "closed");
    assert_eq!(closed.closed_by_session, None);
    assert!(f.event_kinds("s1").contains(&"work_closed".to_string()));
    let (status, _) = f
        .call("POST", &format!("/api/work/{}/close", item.id), None)
        .await;
    assert_ne!(status, StatusCode::OK, "a closed task is not closed twice");
}

/// An edited diff is a request for changes carrying a patch. What matters is
/// that the bytes survive the round trip intact — a patch is whitespace, and
/// `git apply` calls one with a missing final newline corrupt.
#[tokio::test]
async fn an_edited_diff_reaches_the_agent_and_still_applies() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;

    // What the interface builds: the file as submitted, with one line changed.
    let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n";
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({
                "verdict": "revise",
                "reason": "call it what it is",
                "patch": patch,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "revising");

    let row = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(
        row.revision_patch.as_deref(),
        Some(patch),
        "the patch must arrive byte for byte, trailing newline included"
    );

    // And the agent is told to apply it, not merely that changes were asked for.
    let status = f.status_tool(&id).await;
    assert_eq!(status["state"], "changes_requested");
    assert_eq!(status["patch"], patch);
    assert_eq!(status["notes"], "call it what it is");
    assert!(
        status["message"].as_str().unwrap().contains("git apply"),
        "the agent should be told how to apply it: {status}"
    );
}

/// Asking for changes without editing anything is unchanged: notes, no patch.
#[tokio::test]
async fn asking_for_changes_without_an_edit_carries_no_patch() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "rename the thing" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let row = f.store.get_review(&id).unwrap().unwrap();
    assert!(row.revision_patch.is_none());
    let s = f.status_tool(&id).await;
    assert!(s["patch"].is_null());
    assert!(!s["message"].as_str().unwrap().contains("git apply"));
}

/// A resubmission replaces the diff the patch described, so the patch goes
/// with it rather than lingering against text that no longer exists.
#[tokio::test]
async fn resubmitting_clears_the_patch() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    f.call(
        "POST",
        &format!("/api/reviews/{id}/verdict"),
        Some(json!({ "verdict": "revise", "reason": "x", "patch": "--- a/a\n+++ b/a\n" })),
    )
    .await;
    assert!(f
        .store
        .get_review(&id)
        .unwrap()
        .unwrap()
        .revision_patch
        .is_some());

    f.store
        .revise_review(&id, "new diff", "[]", "deadbeef", 1, 1)
        .unwrap();
    assert!(
        f.store
            .get_review(&id)
            .unwrap()
            .unwrap()
            .revision_patch
            .is_none(),
        "a patch must not outlive the diff it described"
    );
}

/// Requirements on the review screen come from what the revision was
/// actually checked against, pinned at submit time — never the live work
/// item, which a human may re-scope while the review sits in the queue.
#[tokio::test]
async fn requirements_shown_on_review_are_pinned_to_the_revision() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let item = tracon::corpus::work::create(
        &f.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "work".into(),
            project_id: None,
            title: "Original requirement".into(),
            body: "do the original thing".into(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE session SET work_item_id = ?1 WHERE id = 's1'",
            [&item.id],
        )
        .unwrap();

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["requirements"]["id"], item.id.as_str());
    assert_eq!(body["requirements"]["title"], "Original requirement");
    assert_eq!(body["requirements"]["body"], "do the original thing");

    // The work item is re-scoped while the review sits in the queue.
    tracon::corpus::work::update(
        &f.store,
        f.manager.bus(),
        "n1",
        &item.id,
        tracon::corpus::work::Patch {
            title: Some("Rewritten requirement".into()),
            body: Some("do something else entirely".into()),
            ..Default::default()
        },
        None,
    )
    .unwrap();

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["requirements"]["title"], "Original requirement",
        "the pinned revision must not drift with the live work item: {body}"
    );
    assert_eq!(body["requirements"]["body"], "do the original thing");
}

/// A curated demonstration is linked to the document bytes as they stood
/// when it was attached. If the document changes afterward, the review
/// screen must say so rather than silently pointing at today's bytes.
#[tokio::test]
async fn a_demonstration_reports_when_its_document_has_since_changed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;

    let (status, _) = f
        .call(
            "PUT",
            "/api/docs/work/playbook",
            Some(json!({ "body": "# Playbook\n\noriginal content" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let candidate_id = v["candidate_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();

    // Attached by an older release: nothing writes one now, and a stored one
    // still shows.
    let document = f.store.doc_get("work", "playbook").unwrap().unwrap();
    f.store
        .attach_demonstration(&tracon::store::DemonstrationRow {
            id: "demo-1".into(),
            candidate_id,
            channel: "work".into(),
            document_id: document.id,
            document_slug: document.slug,
            document_hash: document.hash,
            label: "How this was verified".into(),
            created_ms: 1,
        })
        .unwrap();

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let demos = body["evidence"]["demonstrations"].as_array().unwrap();
    assert_eq!(demos.len(), 1);
    assert_eq!(demos[0]["stale"], false, "{body}");

    // The document changes after the demonstration was attached.
    let (status, _) = f
        .call(
            "PUT",
            "/api/docs/work/playbook",
            Some(json!({ "body": "# Playbook\n\nrewritten content" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let demos = body["evidence"]["demonstrations"].as_array().unwrap();
    assert_eq!(
        demos[0]["stale"], true,
        "the document changed since attachment and must be shown as stale: {body}"
    );
}

#[tokio::test]
async fn a_planted_replace_ref_does_not_change_what_is_reviewed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::PathBuf::from(&f.worktree);
    let head = plant_replace_ref(&worktree);

    let capture = tracon::review::capture(&f.worktree, "main", "feat/x")
        .await
        .unwrap();

    assert_eq!(capture.head_sha, head);
    assert!(capture.diff.contains("+change"), "{}", capture.diff);
    assert!(!capture.diff.contains("poisoned"), "{}", capture.diff);
    // The context excerpts are read by the same hardened Git, so they cannot
    // show the reviewer the replacement's source either.
    assert!(
        !capture.contexts.iter().any(|c| c.text.contains("poisoned")),
        "{:?}",
        capture.contexts
    );
}

#[tokio::test]
async fn a_planted_graft_does_not_change_what_is_reviewed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::PathBuf::from(&f.worktree);
    let head = sh_out(&worktree, "git rev-parse HEAD");
    // A graft that makes HEAD parentless: the branch then shares no history
    // with its base, so an unhardened three-dot diff has no merge base at all
    // and the capture would fail rather than describe the change.
    sh(
        &worktree,
        "mkdir -p .git/info && git rev-parse HEAD > .git/info/grafts",
    );
    assert_eq!(
        sh_out(&worktree, "git rev-list --count HEAD"),
        "1",
        "the planted graft should be live"
    );

    let capture = tracon::review::capture(&f.worktree, "main", "feat/x")
        .await
        .unwrap();

    assert_eq!(capture.head_sha, head);
    assert!(capture.diff.contains("+change"), "{}", capture.diff);
    assert_eq!(capture.added, 1, "{}", capture.diff);
}

#[tokio::test]
async fn a_planted_replace_ref_does_not_change_what_is_pushed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    // An external review publishes straight from the named worktree, so the
    // planted metadata is still there when publication reads it — nothing but
    // publication's own hardening stands between the replacement and origin.
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("ext", "n1", "work");
            r.harness_id = "external".into();
            r.repo_path = String::new();
            r.worktree_path = None;
            r.branch = String::new();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let id = f
        .submit_as(
            "ext",
            json!({
                "provider": "github", "project": "owner/name",
                "base": "main", "branch": "feat/x", "worktree": f.worktree
            }),
        )
        .await;
    let head = plant_replace_ref(std::path::Path::new(&f.worktree));
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().head_sha, head);

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let origin = f.dir.join("origin.git");
    assert_eq!(sh_out(&origin, "git rev-parse refs/heads/feat/x"), head);
    assert_eq!(
        sh_out(&origin, "git show refs/heads/feat/x:a.txt"),
        "base\nchange"
    );
}

#[tokio::test]
async fn a_planted_graft_does_not_change_what_is_pushed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("ext", "n1", "work");
            r.harness_id = "external".into();
            r.repo_path = String::new();
            r.worktree_path = None;
            r.branch = String::new();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let id = f
        .submit_as(
            "ext",
            json!({
                "provider": "github", "project": "owner/name",
                "base": "main", "branch": "feat/x", "worktree": f.worktree
            }),
        )
        .await;
    let worktree = std::path::PathBuf::from(&f.worktree);
    // A graft makes the reviewed commit look parentless, so a bundle built
    // from the grafted reading would carry the tip with none of the history
    // the commit actually names.
    sh(
        &worktree,
        "mkdir -p .git/info && git rev-parse HEAD > .git/info/grafts",
    );
    assert_eq!(sh_out(&worktree, "git rev-list --count HEAD"), "1");

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let origin = f.dir.join("origin.git");
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_eq!(sh_out(&origin, "git rev-parse refs/heads/feat/x"), head);
    assert_eq!(
        sh_out(&origin, "git rev-list --count refs/heads/feat/x"),
        "2"
    );
}

#[tokio::test]
async fn the_exported_snapshot_carries_no_agent_written_git_metadata() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::PathBuf::from(&f.worktree);
    let head = plant_replace_ref(&worktree);
    // Everything an agent with write access to its own `.git` can leave for
    // the node — and for the operator who downloads the same snapshot.
    sh(
        &worktree,
        "mkdir -p .git/hooks .git/info .git/worktrees/w1 \
         && printf '#!/bin/sh\\ntouch /pwned\\n' > .git/hooks/pre-commit \
         && printf '[core]\\n\\tsshCommand = touch /pwned\\n' > .git/worktrees/w1/config.worktree \
         && printf '/elsewhere.git\\n' > .git/commondir \
         && printf 'deadbeef\\n' > .git/info/grafts \
         && printf '[credential]\\n\\thelper = !touch /pwned\\n' > .git/config",
    );

    // The snapshot every node-side read of this workspace goes through.
    let snapshot = f.manager.snapshot_workspace("s1").await.unwrap();

    for gone in [
        ".git/commondir",
        ".git/hooks",
        ".git/info/grafts",
        ".git/refs/replace",
        ".git/worktrees/w1/config.worktree",
    ] {
        assert!(!snapshot.join(gone).exists(), "{gone} reached the snapshot");
    }
    let config = std::fs::read_to_string(snapshot.join(".git/config")).unwrap();
    assert!(!config.contains("helper"), "{config}");
    // Objects and ordinary refs are identity and must survive — and the
    // snapshot resolves at all, which the planted `commondir` alone is enough
    // to prevent in the workspace it came from.
    assert!(snapshot.join(".git/refs/heads").exists());
    assert_eq!(sh_out(&snapshot, "git rev-parse HEAD"), head);
}

#[tokio::test]
async fn publication_refuses_a_candidate_whose_tree_is_not_the_reviewed_one() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    // The evidence the node recorded when it captured the review, standing in
    // for a candidate whose commit still resolves but whose tree is not the
    // one that was read. Recorded before the submission, because a candidate
    // is immutable: the capture that follows cannot overwrite it.
    let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    f.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: tracon::store::candidate_id(&head, "work"),
            head_sha: head.clone(),
            tree_sha: Some("0".repeat(40)),
            channel: "work".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        })
        .unwrap();
    let id = f.submit().await;

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reviewed tree"),
        "{body}"
    );
    assert!(
        !f.gh_log().contains("pr create"),
        "nothing may be published"
    );
}

#[tokio::test]
async fn publication_proceeds_when_the_recorded_tree_is_the_one_being_pushed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let review = f.store.get_review(&id).unwrap().unwrap();
    let tree = sh_out(
        std::path::Path::new(&f.worktree),
        "git rev-parse 'HEAD^{tree}'",
    );
    f.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: tracon::store::candidate_id(&review.head_sha, "work"),
            head_sha: review.head_sha.clone(),
            tree_sha: Some(tree),
            channel: "work".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        })
        .unwrap();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;

    // The check binds identity; it does not simply refuse everything.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        sh_out(&f.dir.join("origin.git"), "git rev-parse refs/heads/feat/x"),
        review.head_sha,
    );
}

// ---- interrupted publication ----
//
// Publication has two side effects this node cannot take back: the push, and
// the opened change. A node can die between them, or between one of them and
// the record of it. What follows is each of those crashes, arranged as the
// node would find them on the next attempt: a record another process left in
// flight, and a forge that already holds part of the work.

/// A `gh` that also answers `pr list`, which is how a resumed attempt finds a
/// change it may already have opened. What it lists comes from a file the
/// test writes, so the test decides what the forge holds.
fn gh_that_lists(f: &Fixture, listing: &str) {
    std::fs::write(f.dir.join("pr-list.json"), listing).unwrap();
    std::fs::write(
        f.dir.join("bin/gh"),
        "#!/bin/sh\n\
         { echo \"ARGS: $*\"; echo \"GH_TOKEN=$GH_TOKEN\"; } >> \"$(dirname \"$0\")/../gh.log\"\n\
         case \"$2\" in\n\
         list) cat \"$(dirname \"$0\")/../pr-list.json\" ;;\n\
         *) echo https://github.test/pull/1 ;;\n\
         esac\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.dir.join("bin/gh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
}

/// A git that reports every push as a success without performing it: a forge
/// that accepts a push and does not keep it, which is indistinguishable from
/// the client's side until the ref is read back.
fn git_that_swallows_pushes(f: &Fixture) {
    let script = format!(
        "#!/bin/bash\n\
         args=(\"$@\")\n\
         echo \"$*\" >> \"$(dirname \"$0\")/../git.log\"\n\
         for a in \"${{args[@]}}\"; do if [ \"$a\" = push ]; then exit 0; fi; done\n\
         n=${{#args[@]}}\n\
         if [ \"$n\" -ge 4 ] \\\n\
         \t&& [ \"${{args[$((n-4))]}}\" = remote ] \\\n\
         \t&& [ \"${{args[$((n-3))]}}\" = add ] \\\n\
         \t&& [ \"${{args[$((n-2))]}}\" = origin ]; then\n\
         \targs[$((n-1))]='{origin}'\n\
         fi\n\
         exec git \"${{args[@]}}\"\n",
        origin = f.dir.join("origin.git").to_string_lossy(),
    );
    let path = f.dir.join("bin/git-remote-stub");
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The crash between a successful push and the record of it. The branch is on
/// the forge; the node does not know. It must not push again, and above all
/// must not report a failure of something that already succeeded.
#[tokio::test]
async fn a_publication_interrupted_after_its_push_resumes_without_pushing_again() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    // What the interrupted attempt had already done.
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    // The forge holds the branch but no change: the crash landed between the
    // push and the record of it.
    gh_that_lists(&f, "[]");
    f.interrupted_attempt(&id, "pending", None);
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/1");

    let git = f.git_log();
    assert!(
        git.contains("ls-remote"),
        "the forge must be asked what the branch holds: {git}"
    );
    assert!(
        !git.contains("push origin"),
        "the push must not be repeated: {git}"
    );
    assert_eq!(
        f.gh_log().matches("pr create").count(),
        1,
        "the change is opened exactly once"
    );
    let record = f.publication(&id);
    assert_eq!(record.state, "opened");
    assert_eq!(record.pushed_sha.as_deref(), Some(head.as_str()));
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().state,
        "approved",
        "the review is resolved, not left mid-publish"
    );
}

/// The crash inside the call that opens the change. A pull request may exist
/// with nothing recorded about it. The resumed attempt recognises it by the
/// reviewed commit and the approved text, and records that one rather than
/// opening a second.
#[tokio::test]
async fn a_publication_interrupted_while_opening_records_the_change_it_already_opened() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    gh_that_lists(
        &f,
        &json!([
            // An older change from the same branch is not this one.
            { "url": "https://github.test/pull/3", "title": "feat: the thing", "body": "what the diff does not say",
              "headRefOid": "0000000", "baseRefName": "main", "isCrossRepository": false },
            { "url": "https://github.test/pull/7", "title": "feat: the thing", "body": "what the diff does not say\r\n",
              "headRefOid": head, "baseRefName": "main", "isCrossRepository": false },
        ])
        .to_string(),
    );
    f.interrupted_attempt(&id, "opening", Some(&head));
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["published"], "https://github.test/pull/7",
        "the change that exists is the one reported"
    );
    let gh = f.gh_log();
    assert!(gh.contains("pr list"), "{gh}");
    assert!(
        !gh.contains("pr create"),
        "a second pull request must never be opened: {gh}"
    );
    let record = f.publication(&id);
    assert_eq!(record.state, "opened");
    assert_eq!(record.result.as_deref(), Some("https://github.test/pull/7"));
}

/// A forge that cannot be reached during recovery settles nothing. The node
/// says so, keeps the claim, and leaves a record naming what to verify —
/// rather than reporting a failure or pushing into the dark.
#[tokio::test]
async fn a_forge_that_cannot_be_reached_leaves_the_outcome_explicitly_unknown() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    f.interrupted_attempt(&id, "opening", Some(&head));
    // The forge goes away between the crash and the recovery.
    std::fs::rename(f.dir.join("origin.git"), f.dir.join("origin.gone")).unwrap();
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let message = body["error"]["message"].as_str().unwrap().to_string();
    assert!(message.contains("verify"), "{message}");

    let record = f.publication(&id);
    assert_eq!(record.state, "uncertain");
    assert!(record.note.unwrap_or_default().contains("verify"));
    assert!(
        !f.gh_log().contains("pr create"),
        "nothing may be opened on a forge whose state is unknown"
    );
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().state,
        "publishing",
        "an unknown outcome keeps the claim rather than inviting a blind retry"
    );
}

/// A push the forge reports as accepted but does not hold. Reading the ref
/// back is the only way to know, and the mismatch is reported rather than
/// papered over with a pull request against a commit that is not there.
#[tokio::test]
async fn a_push_the_forge_did_not_keep_is_reported() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    git_that_swallows_pushes(&f);
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let message = body["error"]["message"].as_str().unwrap().to_string();
    assert!(message.contains("feat/x"), "{message}");
    assert!(message.contains("not the reviewed commit"), "{message}");

    assert!(
        !f.gh_log().contains("pr create"),
        "nothing is opened for a commit the forge does not hold"
    );
    let record = f.publication(&id);
    assert_eq!(record.state, "failed");
    assert!(record.pushed_sha.is_none());
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().state,
        "claimed",
        "a settled failure returns the review to the queue"
    );
}

/// A publication already recorded as open is reported, not opened again.
#[tokio::test]
async fn an_opened_publication_is_reported_rather_than_opened_again() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    f.interrupted_attempt(&id, "opening", Some(&head));
    f.store
        .publication_opened(&f.publication_id(&id), "https://github.test/pull/9")
        .unwrap();
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/9");
    assert!(f.gh_log().is_empty(), "the forge was not touched at all");
    assert!(f.git_log().is_empty(), "and neither was git");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "approved");
}

/// The agent resubmits while the operator is deciding.
///
/// An approval is of particular bytes, not of a review id. The verdict names
/// the commit the operator was reading; when a resubmission has replaced it,
/// the approval is refused rather than quietly published as the new revision,
/// and the claim itself is bound to the revision that was decided so nothing
/// that arrives later can be attributed to it.
#[tokio::test]
async fn an_approval_is_refused_when_a_resubmission_replaced_what_was_reviewed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let submitted = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = submitted["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{submitted}"))
        .to_string();
    let reviewed = f.store.get_review(&id).unwrap().unwrap().head_sha;
    let first_revision = f
        .store
        .latest_review_revision(&id)
        .unwrap()
        .expect("a submission records its revision");

    // While the operator reads that diff, the agent commits more and
    // resubmits onto the same card.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");
    let latest = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_ne!(latest, reviewed, "the review moved to a new revision");

    // The verdict the operator wrote names what they read.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "head_sha": reviewed })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("moved to a new revision"),
        "{body}"
    );
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().state,
        "new",
        "a refused approval decides nothing"
    );
    assert!(
        !f.gh_log().contains("pr create"),
        "and publishes nothing: {}",
        f.gh_log()
    );

    // The claim underneath is bound the same way: the revision the operator
    // decided on is no longer the review's, so it cannot be claimed at all.
    assert!(
        !f.store
            .begin_publish(&id, Some(&first_revision.id))
            .unwrap(),
        "a publish claim for a superseded revision must lose"
    );

    // Deciding the revision that is actually current works, and publishes
    // exactly it.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "head_sha": latest })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "approved");
    let decisions = f.store.review_decisions(&id).unwrap();
    let decided = decisions.last().expect("a decision was recorded");
    assert_eq!(
        decided.revision_id,
        f.store.latest_review_revision(&id).unwrap().unwrap().id,
        "the decision is recorded against the revision it was made on"
    );
    assert_ne!(decided.revision_id, first_revision.id);
}

/// The agent resubmits the same commit with different prose and different
/// requirements while the operator's tab is open.
///
/// Nothing about the code moved, so `head_sha` cannot tell the two readings
/// apart — but the operator was shown a different title, a different
/// description and a different pinned requirement, and never read the ones
/// now on the card. A verdict is bound to the revision that was inspected,
/// not to the commit underneath it, so every verdict from the stale tab is
/// refused and the review is left waiting on a fresh reading.
#[tokio::test]
async fn a_same_commit_resubmission_with_new_prose_requires_a_fresh_reading() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let item = tracon::corpus::work::create(
        &f.store,
        &Bus::new(),
        "n1",
        tracon::corpus::work::NewWork {
            channel: "work".into(),
            project_id: None,
            title: "Original requirement".into(),
            body: "do the original thing".into(),
            deps: vec![],
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    f.store
        .conn()
        .execute(
            "UPDATE session SET work_item_id = ?1 WHERE id = 's1'",
            [&item.id],
        )
        .unwrap();

    let submitted = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = submitted["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{submitted}"))
        .to_string();

    // What the operator's tab is showing: the screen names its own revision,
    // so a verdict written from it can say which reading it was.
    let (status, screen) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{screen}");
    let read_revision = screen["revision"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the review screen must name its revision: {screen}"))
        .to_string();
    let read_sha = screen["revision"]["head_sha"].as_str().unwrap().to_string();
    assert_eq!(screen["requirements"]["title"], "Original requirement");

    // The work item is re-scoped and the agent resubmits the very same
    // commit under rewritten prose.
    tracon::corpus::work::update(
        &f.store,
        f.manager.bus(),
        "n1",
        &item.id,
        tracon::corpus::work::Patch {
            title: Some("Rewritten requirement".into()),
            body: Some("do something else entirely".into()),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    resubmit["title"] = json!("feat: something else entirely");
    resubmit["body"] = json!("a different case for a different change");
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");

    let current = f
        .store
        .latest_review_revision(&id)
        .unwrap()
        .expect("the resubmission recorded its own revision");
    assert_eq!(
        current.head_sha, read_sha,
        "the commit is deliberately unchanged: it is what cannot tell these apart"
    );
    assert_ne!(
        current.id, read_revision,
        "but the revision did move, and that is what a verdict is bound to"
    );

    // Every verdict the stale tab can write is refused, including the two
    // that never reach publication.
    for verdict in [
        json!({ "verdict": "approve" }),
        json!({ "verdict": "reject", "reason": "not this" }),
        json!({ "verdict": "revise", "reason": "change this" }),
    ] {
        let mut body = verdict.clone();
        body["head_sha"] = json!(read_sha);
        body["revision_id"] = json!(read_revision);
        let (status, answer) = f
            .call("POST", &format!("/api/reviews/{id}/verdict"), Some(body))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{verdict}: {answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("moved to a new revision"),
            "{verdict}: {answer}"
        );
        assert_eq!(
            f.store.get_review(&id).unwrap().unwrap().state,
            "new",
            "a refused verdict decides nothing: {verdict}"
        );
    }
    assert!(
        f.store.review_decisions(&id).unwrap().is_empty(),
        "and records no decision against either revision"
    );
    assert!(
        !f.gh_log().contains("pr create"),
        "and publishes nothing: {}",
        f.gh_log()
    );

    // Reading the card again and deciding on what it now says works.
    let (status, screen) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{screen}");
    assert_eq!(screen["revision"]["id"], current.id.as_str());
    assert_eq!(screen["requirements"]["title"], "Rewritten requirement");
    let (status, answer) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({
                "verdict": "revise", "reason": "now that I have read it",
                "head_sha": read_sha, "revision_id": current.id,
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let decided = f.store.review_decisions(&id).unwrap();
    assert_eq!(decided.len(), 1);
    assert_eq!(
        decided[0].revision_id, current.id,
        "the decision is recorded against the revision that was actually read"
    );
}

/// The resubmission lands after the node has read the review and before it
/// writes the verdict down.
///
/// The check that the operator's reading is still current cannot be a read
/// followed by a trusting write: the store compares the decided revision
/// inside the statement that records the decision, so a revision that arrives
/// in that window loses rather than inheriting a verdict decided against the
/// one it replaced.
#[tokio::test]
async fn a_verdict_is_compared_against_its_revision_as_it_is_recorded() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let submitted = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = submitted["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{submitted}"))
        .to_string();
    let read = f.store.latest_review_revision(&id).unwrap().unwrap();

    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    resubmit["title"] = json!("feat: rewritten while the verdict was in flight");
    f.tool("s1", "submit_review", resubmit).await;
    let current = f.store.latest_review_revision(&id).unwrap().unwrap();
    assert_ne!(current.id, read.id);

    // Straight at the store, as the write itself sees it.
    assert!(
        !f.store
            .request_changes(&id, "note", None, Some(&read.id))
            .unwrap(),
        "a request for changes bound to a superseded revision must not land"
    );
    assert!(
        !f.store
            .resolve_review(
                &id,
                "rejected",
                Some("no"),
                None,
                None,
                None,
                0,
                Some(&read.id)
            )
            .unwrap(),
        "nor a rejection"
    );
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().state,
        "new",
        "and neither changed the row"
    );
    assert!(
        f.store
            .request_changes(&id, "note", None, Some(&current.id))
            .unwrap(),
        "the revision that is actually current decides"
    );
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "revising");
}

/// Whether a process id still names something on this host. `kill -0` is the
/// portable ask; shelling out keeps it working on macOS as well as Linux.
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Poll until `f` holds, or give up after roughly `secs`. Checks run as real
/// subprocesses, so there is nothing to await on them from here.
async fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..(secs * 50) {
        if f() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    f()
}

/// The operator stops a session while its required checks are executing.
///
/// Three things have to hold together: the process the node started is really
/// gone — its whole group, so a command that backgrounded work does not
/// survive its own cancellation — the evidence row says `cancelled` rather
/// than inventing a pass or a failure, and a result arriving afterwards
/// cannot overwrite what the cancellation recorded.
#[tokio::test]
async fn stopping_a_session_mid_check_cancels_the_run_and_kills_its_process_group() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        // A backgrounded grandchild in the same process group, whose pid the
        // test can watch. Killing only the direct child would leave it
        // running, reparented and alive; killing the group takes it too.
        // Written relative to the check's own workdir, which is the scratch
        // copy of the candidate the runner mounts at /work.
        c.repo[0].checks = Some(vec!["sleep 30 & echo $! > child.pid; wait".into()]);
    })
    .await;
    let f = Arc::new(f);

    let submitting = tokio::spawn({
        let f = f.clone();
        async move { f.tool("s1", "submit_review", f.submit_args()).await }
    });

    // Wait until the check is genuinely running: the session says so, and the
    // command has written the pid of the work it backgrounded.
    let candidate = {
        let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
        tracon::store::candidate_id(&head, "work")
    };
    let pid_file = |f: &Fixture| -> Option<String> {
        let run = f.store.check_runs_for_candidate(&candidate).ok()?.pop()?;
        let volume = format!("tracon-check-{}", run.id);
        std::fs::read_to_string(
            tracon::runner::local::local_runtime_path(&volume).join("child.pid"),
        )
        .ok()
        .map(|pid| pid.trim().to_string())
        .filter(|pid| !pid.is_empty())
    };
    assert!(
        until(10, || pid_file(&f).is_some()).await,
        "the check never started; the session is {:?}",
        f.store.get_session("s1").unwrap().unwrap().state
    );
    let pid = pid_file(&f).unwrap();
    assert!(
        alive(&pid),
        "the test is watching a process that is running"
    );
    assert_eq!(
        f.store.get_session("s1").unwrap().unwrap().state,
        "waiting_on_check"
    );

    // The operator stops the session while the check is executing.
    f.manager.stop("s1").await.unwrap();

    let submitted = submitting.await.unwrap();
    let error = submitted["error"].as_str().unwrap_or_default().to_string();
    assert!(
        error.contains("cancelled"),
        "the submission reports the cancellation rather than a verdict: {submitted}"
    );
    assert!(
        f.store.open_reviews().unwrap().is_empty(),
        "a cancelled run opens no review"
    );

    // The process group the node started is gone.
    assert!(
        until(10, || !alive(&pid)).await,
        "the check's process group outlived its cancellation (pid {pid})"
    );

    // The evidence says cancelled — not passed, not failed, not still
    // running — so nothing can later read it as proof.
    let runs = f.store.check_runs_for_candidate(&candidate).unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, "cancelled");
    let kinds = f.event_kinds("s1");
    assert!(kinds.contains(&"check_cancelled".to_string()), "{kinds:?}");
    assert!(
        !kinds.contains(&"candidate_verified".to_string()),
        "a cancelled run verifies nothing: {kinds:?}"
    );

    // A result that arrives after the cancellation is dropped rather than
    // becoming the outcome.
    assert!(
        !f.store
            .finish_check_run(
                &runs[0].id,
                "passed",
                None,
                Some(0),
                "late",
                Some(1),
                &json!({}),
            )
            .unwrap(),
        "a late result must not be accepted"
    );
    assert_eq!(
        f.store.check_run(&runs[0].id).unwrap().unwrap().outcome,
        "cancelled",
        "and must not overwrite what the cancellation recorded"
    );

    // The session the operator stopped stays stopped: the check finishing
    // afterwards does not put it back into `running`.
    let session = f.store.get_session("s1").unwrap().unwrap();
    assert_eq!(session.state, "closed");
    assert_eq!(session.end_reason.as_deref(), Some("killed_user"));
    assert!(
        kinds.contains(&"late_refused".to_string()),
        "the refused transition is recorded: {kinds:?}"
    );
}

// ---- checks that outlive the submitting call ----

/// A submission whose checks have to run, with how long `submit_review` may
/// wait for them.
fn submit_waiting(f: &Fixture, wait_secs: u64) -> Value {
    let mut args = f.submit_args();
    args["wait_secs"] = json!(wait_secs);
    args
}

/// Poll `review_status` the way an agent does until the checks under
/// `handle` have settled, and return what it said then.
async fn settled(f: &Fixture, handle: &str) -> Value {
    for _ in 0..60 {
        let v = f
            .tool(
                "s1",
                "review_status",
                json!({ "review_id": handle, "wait_secs": 1 }),
            )
            .await;
        let waiting = v["state"] == "checking" || (v["state"] == "queued" && v["held"] != true);
        if !waiting {
            return v;
        }
        assert_eq!(v["still_waiting"], true, "{v}");
    }
    panic!("the checks under {handle} never settled");
}

fn session_state(f: &Fixture) -> String {
    f.store.get_session("s1").unwrap().unwrap().state
}

fn head_candidate(f: &Fixture) -> String {
    let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    tracon::store::candidate_id(&head, "work")
}

/// Checks slower than the call's wait keep running on the node: the call
/// returns `checking` with a handle while they run, and `review_status` on
/// that handle reports them running and then the review they opened, under
/// the same id.
#[tokio::test]
async fn a_slow_check_returns_checking_and_review_status_sees_it_pass() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec!["sleep 3 && test -f a.txt".into()]);
    })
    .await;
    let started = std::time::Instant::now();
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "the call returned before the check could finish"
    );
    assert_eq!(v["state"], "checking", "{v}");
    assert_eq!(v["checks"], json!(["sleep 3 && test -f a.txt"]), "{v}");
    assert_eq!(v["candidate_id"], json!(head_candidate(&f)), "{v}");
    assert!(
        v["authorship"].is_object() || v["authorship"].is_null(),
        "{v}"
    );
    let handle = v["review_id"].as_str().unwrap().to_string();
    assert!(
        f.store.get_review(&handle).unwrap().is_none(),
        "nothing is in front of the operator until the checks pass"
    );
    assert_eq!(session_state(&f), "waiting_on_check");

    let waiting = f
        .tool(
            "s1",
            "review_status",
            json!({ "review_id": handle, "wait_secs": 0 }),
        )
        .await;
    assert_eq!(waiting["state"], "checking", "{waiting}");
    assert_eq!(waiting["still_waiting"], true, "{waiting}");
    assert!(waiting["running_secs"].is_i64(), "{waiting}");

    let v = settled(&f, &handle).await;
    assert_eq!(v["review_id"], json!(handle), "{v}");
    assert_eq!(v["state"], "new", "the review waits for a human now: {v}");
    let review = f
        .store
        .get_review(&handle)
        .unwrap()
        .expect("the review was opened");
    let checks: Vec<Value> = serde_json::from_str(review.checks_json.as_deref().unwrap()).unwrap();
    assert_eq!(checks[0]["ok"], true, "{checks:?}");
    assert_eq!(session_state(&f), "running");
    let runs = f
        .store
        .check_runs_for_candidate(&head_candidate(&f))
        .unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, "passed");
}

/// A slow check that fails reaches the agent through `review_status` with the
/// refusal `submit_review` used to return, and the handle it was given is
/// what it resubmits once the fix is committed.
#[tokio::test]
async fn a_slow_check_that_fails_is_reported_by_review_status() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec![
            "sleep 2; test -f .tracon/allowed || (echo boom >&2; exit 3)".into(),
        ]);
    })
    .await;
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert_eq!(v["state"], "checking", "{v}");
    let handle = v["review_id"].as_str().unwrap().to_string();

    let v = settled(&f, &handle).await;
    assert_eq!(v["state"], "submit_failed", "{v}");
    let message = v["message"].as_str().unwrap_or_default();
    assert!(message.starts_with("check failed: `"), "{v}");
    assert!(
        message.contains("(exit 3). Fix it and submit again.") && message.contains("boom"),
        "the same refusal and tail the submission used to return: {v}"
    );
    assert!(f.store.open_reviews().unwrap().is_empty());
    assert!(f.event_kinds("s1").contains(&"review_rejected".to_string()));
    assert_eq!(session_state(&f), "running");
    // Asking again says the same: the outcome is kept, not consumed.
    let again = f.status_tool(&handle).await;
    assert_eq!(again["state"], "submit_failed", "{again}");

    let wt = std::path::Path::new(&f.worktree);
    std::fs::create_dir_all(wt.join(".tracon")).unwrap();
    std::fs::write(wt.join(".tracon/allowed"), "").unwrap();
    sh(wt, "git add .tracon/allowed && git commit -qm allow-checks");
    let mut args = submit_waiting(&f, 30);
    args["review_id"] = json!(handle);
    let v = f.tool("s1", "submit_review", args).await;
    assert_eq!(
        v["review_id"],
        json!(handle),
        "the review opens under its handle: {v}"
    );
    assert_eq!(v["state"], "new", "{v}");
    assert!(f.store.get_review(&handle).unwrap().is_some());
}

/// The client giving up on `submit_review` (Claude Code's HTTP client does at
/// about five minutes) drops the call's future. The checks are the node's, so
/// they finish, the review opens, and the session leaves `waiting_on_check`.
#[tokio::test]
async fn an_abandoned_submission_does_not_take_its_checks_with_it() {
    state::isolate();
    let f = Arc::new(
        fixture_with(test_name!(), WITH_GH, |c| {
            c.repo[0].checks = Some(vec!["sleep 3 && test -f a.txt".into()]);
        })
        .await,
    );
    let candidate = head_candidate(&f);
    let submitting = tokio::spawn({
        let f = f.clone();
        async move { f.tool("s1", "submit_review", f.submit_args()).await }
    });
    assert!(
        until(10, || f
            .store
            .check_runs_for_candidate(&candidate)
            .is_ok_and(|runs| runs
                .iter()
                .any(|run| run.outcome == "running")))
        .await,
        "the check never started"
    );
    assert_eq!(session_state(&f), "waiting_on_check");
    submitting.abort();
    assert!(submitting.await.unwrap_err().is_cancelled());

    assert!(
        until(30, || session_state(&f) == "running").await,
        "the session is still {}",
        session_state(&f)
    );
    let runs = f.store.check_runs_for_candidate(&candidate).unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, "passed", "the check ran to the end");
    assert!(runs[0].finished_ms.is_some());
    assert!(
        until(10, || f
            .store
            .open_reviews()
            .is_ok_and(|reviews| reviews.len() == 1))
        .await,
        "the passing check opened the review nobody was waiting on"
    );
    // A retry after the client gave up finds the review the checks opened.
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    assert_eq!(v["already_submitted"], true, "{v}");
}

/// Retrying a submission whose checks are still running attaches to them:
/// the same handle, and no second execution of the same definitions.
#[tokio::test]
async fn a_retried_submission_attaches_to_the_running_checks() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(vec!["sleep 3 && test -f a.txt".into()]);
    })
    .await;
    let first = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert_eq!(first["state"], "checking", "{first}");
    let handle = first["review_id"].as_str().unwrap().to_string();

    let mut retry = submit_waiting(&f, 0);
    retry["title"] = json!("feat: the thing, retried");
    let second = f.tool("s1", "submit_review", retry).await;
    assert_eq!(second["state"], "checking", "{second}");
    assert_eq!(second["review_id"], json!(handle), "{second}");
    assert_eq!(second["attached"], true, "{second}");
    // Naming the handle attaches the same way.
    let mut named = submit_waiting(&f, 0);
    named["review_id"] = json!(handle);
    let third = f.tool("s1", "submit_review", named).await;
    assert_eq!(third["review_id"], json!(handle), "{third}");
    assert_eq!(third["attached"], true, "{third}");

    let v = settled(&f, &handle).await;
    assert_eq!(v["state"], "new", "{v}");
    let runs = f
        .store
        .check_runs_for_candidate(&head_candidate(&f))
        .unwrap();
    assert_eq!(
        runs.len(),
        1,
        "one execution, however often it was asked for: {runs:?}"
    );
    assert_eq!(f.store.open_reviews().unwrap().len(), 1);
    let kinds = f.event_kinds("s1");
    assert_eq!(
        kinds.iter().filter(|kind| *kind == "check_started").count(),
        1,
        "{kinds:?}"
    );
}

// ---- checks the machine has no room for ----

/// The node's own runtime, except that the first check runs it is handed are
/// refused as a cluster refuses a pod it has no room for, each after a
/// moment, and the checks that do run are timed.
struct ShortOfRoom {
    inner: tracon::runner::local::LocalBackend,
    refusals: Arc<std::sync::Mutex<std::collections::VecDeque<&'static str>>>,
    ran: Arc<std::sync::Mutex<Vec<(i64, i64)>>>,
}

impl ShortOfRoom {
    fn new(refusals: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            inner: tracon::runner::local::LocalBackend,
            refusals: Arc::new(std::sync::Mutex::new(refusals.iter().copied().collect())),
            ran: Default::default(),
        })
    }
}

struct ShortRunner {
    inner: Arc<dyn tracon::runner::Runner>,
    refusals: Arc<std::sync::Mutex<std::collections::VecDeque<&'static str>>>,
    ran: Arc<std::sync::Mutex<Vec<(i64, i64)>>>,
}

#[async_trait::async_trait]
impl tracon::runner::Runner for ShortRunner {
    async fn spawn(
        &self,
        cmd: tracon::runner::RunnerCommand,
    ) -> Result<tracon::runner::Spawned, tracon::runner::RunnerError> {
        self.inner.spawn(cmd).await
    }
    async fn run_capture(
        &self,
        cmd: tracon::runner::RunnerCommand,
    ) -> Result<std::process::Output, tracon::runner::RunnerError> {
        if cmd.labels.kind != Some(tracon::runner::RunKind::Check) {
            return self.inner.run_capture(cmd).await;
        }
        let refused = self.refusals.lock().unwrap().pop_front();
        if let Some(reason) = refused {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            return Err(tracon::runner::RunnerError::Refused {
                reason,
                message: format!(
                    "{}: {reason}: The node was low on resource: memory. Container harness \
                     was using 3929028Ki, request is 2Gi.",
                    cmd.name
                ),
            });
        }
        let began = now_ms();
        let output = self.inner.run_capture(cmd).await;
        self.ran.lock().unwrap().push((began, now_ms()));
        output
    }
    async fn kill(&self, name: &str) -> Result<(), tracon::runner::RunnerError> {
        self.inner.kill(name).await
    }
    fn capture_name(&self, name: &str) -> String {
        self.inner.capture_name(name)
    }
    async fn resolved_image(&self, image: Option<&str>) -> Option<String> {
        self.inner.resolved_image(image).await
    }
}

#[async_trait::async_trait]
impl tracon::boundary::Backend for ShortOfRoom {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn describe(&self) -> Option<&'static tracon::provider::described::Described> {
        self.inner.describe()
    }
    async fn setup(
        &self,
        cfg: &Config,
        rebuild: bool,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.setup(cfg, rebuild).await
    }
    async fn check_all(&self, cfg: &Config, deep: bool) -> tracon::boundary::BoundaryReport {
        self.inner.check_all(cfg, deep).await
    }
    fn runner(&self, extra: Vec<tracon::runner::Mount>) -> Arc<dyn tracon::runner::Runner> {
        Arc::new(ShortRunner {
            inner: self.inner.runner(extra),
            refusals: self.refusals.clone(),
            ran: self.ran.clone(),
        })
    }
    fn runner_for(
        &self,
        harness_id: &str,
        extra: Vec<tracon::runner::Mount>,
    ) -> Arc<dyn tracon::runner::Runner> {
        self.inner.runner_for(harness_id, extra)
    }
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.import_volume(volume, source).await
    }
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.export_volume(volume, destination).await
    }
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.export_workspace(volume, destination).await
    }
    async fn clone_volume(
        &self,
        source: &str,
        destination: &str,
    ) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.clone_volume(source, destination).await
    }
    async fn list_volumes(
        &self,
    ) -> Result<Vec<tracon::boundary::VolumeInfo>, tracon::boundary::BoundaryError> {
        self.inner.list_volumes().await
    }
    async fn remove_volume(&self, volume: &str) -> Result<(), tracon::boundary::BoundaryError> {
        self.inner.remove_volume(volume).await
    }
    fn harness_host(&self) -> String {
        self.inner.harness_host()
    }
    async fn reconcile(&self, names: &[String]) {
        self.inner.reconcile(names).await
    }
}

/// The fixture, its checks run on `backend`, and tried again soon after
/// they stop short of room.
async fn short_fixture(name: &str, backend: Arc<ShortOfRoom>, tweak: fn(&mut Config)) -> Fixture {
    let f = fixture_on(name, WITH_GH, tweak, FEATURE_CLONE, Some(backend)).await;
    f.manager
        .checking()
        .set_retry_after(std::time::Duration::from_millis(300));
    f
}

/// Poll `review_status` until it reads `state`.
async fn until_state(f: &Fixture, handle: &str, state: &str) -> Value {
    for _ in 0..100 {
        let v = f.status_tool(handle).await;
        if v["state"] == state {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{handle} never read {state}");
}

/// A check the machine had no room for, and one it evicted, is no verdict
/// on the change: the review is not rejected, the checks queue, the agent
/// waiting sees them queued, and they run again and open the review.
#[tokio::test]
async fn a_check_the_machine_had_no_room_for_queues_and_runs_again() {
    state::isolate();
    let backend = ShortOfRoom::new(&["unschedulable", "evicted"]);
    let f = short_fixture(test_name!(), backend.clone(), |_| {}).await;
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert_eq!(v["state"], "checking", "{v}");
    let handle = v["review_id"].as_str().unwrap().to_string();

    let queued = until_state(&f, &handle, "queued").await;
    assert_eq!(queued["still_waiting"], true, "{queued}");
    assert_eq!(queued["position"], 1, "{queued}");
    assert!(
        queued["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("low on resource: memory"),
        "{queued}"
    );
    let message = queued["message"].as_str().unwrap_or_default();
    assert!(message.contains("queued for room"), "{message}");
    assert!(message.contains("nothing has been rejected"), "{message}");
    // The agent waiting is held on it as on any check: when it settles, the
    // node brings it back.
    assert!(
        f.manager
            .waits()
            .open("s1")
            .iter()
            .any(|wait| wait.id == handle),
        "the queued checks are an open wait"
    );

    let v = settled(&f, &handle).await;
    assert_eq!(v["state"], "new", "the review opened once they ran: {v}");
    assert_eq!(session_state(&f), "running");
    let kinds = f.event_kinds("s1");
    assert!(!kinds.contains(&"review_rejected".to_string()), "{kinds:?}");
    assert_eq!(
        kinds.iter().filter(|kind| *kind == "check_queued").count(),
        2,
        "{kinds:?}"
    );
    let runs = f
        .store
        .check_runs_for_candidate(&head_candidate(&f))
        .unwrap();
    let outcomes: Vec<_> = runs.iter().map(|run| run.outcome.as_str()).collect();
    assert_eq!(
        outcomes,
        ["interrupted", "interrupted", "passed"],
        "{runs:?}"
    );
    // Settled, the checks are no longer a wait of their own: what they came
    // to is the review's, which the node brings back when it is decided.
    let waits = f.manager.waits().of("s1");
    assert!(
        !waits.iter().any(|wait| wait.key.starts_with("checks")),
        "{waits:?}"
    );
    assert!(
        waits
            .iter()
            .any(|wait| wait.key.starts_with("review:") && wait.id == handle),
        "{waits:?}"
    );
}

/// A check that never fits is not tried for ever, and not rejected either:
/// held, with the cause, the session told and left waiting on the operator.
/// Submitting the same commit again puts it back in line.
#[tokio::test]
async fn a_check_that_never_fits_is_held_until_submitted_again() {
    state::isolate();
    let backend = ShortOfRoom::new(&["evicted", "evicted", "evicted"]);
    let f = short_fixture(test_name!(), backend.clone(), |_| {}).await;
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    let handle = v["review_id"].as_str().unwrap().to_string();

    let mut held = Value::Null;
    for _ in 0..100 {
        held = f.status_tool(&handle).await;
        if held["held"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(held["state"], "queued", "{held}");
    assert_eq!(held["held"], true, "{held}");
    assert_eq!(held["short_of_room"], 3, "{held}");
    let message = held["message"].as_str().unwrap_or_default();
    assert!(message.contains("stopped trying"), "{message}");
    assert!(message.contains("nothing was rejected"), "{message}");
    assert!(
        message.contains("submit the same commit again"),
        "{message}"
    );
    assert!(f.store.open_reviews().unwrap().is_empty());
    let kinds = f.event_kinds("s1");
    assert!(kinds.contains(&"check_held".to_string()), "{kinds:?}");
    assert!(!kinds.contains(&"review_rejected".to_string()), "{kinds:?}");
    // No longer checking: waiting on the operator, who can make room.
    assert_eq!(session_state(&f), "running");
    // The node has the news to bring back as a prompt, and the checks are
    // still a wait.
    let waits = f.manager.waits().of("s1");
    assert!(
        waits
            .iter()
            .any(|wait| wait.key.starts_with("checks-held:") && !wait.is_open()),
        "{waits:?}"
    );
    assert!(
        f.manager
            .waits()
            .open("s1")
            .iter()
            .any(|wait| wait.id == handle),
        "{waits:?}"
    );
    assert_eq!(f.manager.checking().in_flight(), 0);

    // The operator made room: the same commit, submitted again, runs.
    let again = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert_eq!(again["review_id"], json!(handle), "{again}");
    assert_eq!(again["attached"], true, "{again}");
    assert!(
        again["message"]
            .as_str()
            .unwrap_or_default()
            .contains("put them back in line"),
        "{again}"
    );
    let v = settled(&f, &handle).await;
    assert_eq!(v["state"], "new", "{v}");
    assert_eq!(backend.ran.lock().unwrap().len(), 1);
}

/// While one review's checks wait for room, another's queue behind them,
/// and the two run one after the other, never side by side.
#[tokio::test]
async fn checks_queued_for_room_run_one_after_another() {
    state::isolate();
    let backend = ShortOfRoom::new(&["evicted"]);
    let f = short_fixture(test_name!(), backend.clone(), |c| {
        c.repo[0].checks = Some(vec!["sleep 1 && test -f a.txt".into()]);
    })
    .await;
    let first = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    let first = first["review_id"].as_str().unwrap().to_string();
    until_state(&f, &first, "queued").await;

    // A second review, of a newer commit, while the first waits.
    let wt = std::path::Path::new(&f.worktree);
    sh(wt, "echo more >> a.txt && git commit -qam more");
    let mut args = submit_waiting(&f, 0);
    args["title"] = json!("feat: another thing");
    let second = f.tool("s1", "submit_review", args).await;
    assert_eq!(second["state"], "queued", "{second}");
    let second = second["review_id"].as_str().unwrap().to_string();
    assert_ne!(first, second);

    for handle in [&first, &second] {
        let v = settled(&f, handle).await;
        assert_eq!(v["state"], "new", "{v}");
    }
    let ran = backend.ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 2, "{ran:?}");
    let (a, b) = (ran[0], ran[1]);
    assert!(
        b.0 >= a.1,
        "the second began after the first ended: {ran:?}"
    );
    assert!(!f.event_kinds("s1").contains(&"review_rejected".to_string()));
}

/// A refusal that is not for want of room (a quota, which refuses the same
/// pod whatever room there is) is not queued: the review is refused as
/// before, as is a check that ran and failed.
#[tokio::test]
async fn a_refusal_not_about_room_still_rejects() {
    state::isolate();
    let backend = ShortOfRoom::new(&["quota"]);
    let f = short_fixture(test_name!(), backend, |_| {}).await;
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    let handle = v["review_id"].as_str().unwrap().to_string();
    let v = settled(&f, &handle).await;
    assert_eq!(v["state"], "submit_failed", "{v}");
    let kinds = f.event_kinds("s1");
    assert!(kinds.contains(&"review_rejected".to_string()), "{kinds:?}");
    assert!(!kinds.contains(&"check_queued".to_string()), "{kinds:?}");
}

/// With no required checks there is nothing to wait for: the review comes
/// back from the call itself, even one asked not to wait.
#[tokio::test]
async fn a_submission_without_required_checks_is_answered_at_once() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.repo[0].checks = Some(Vec::new());
    })
    .await;
    let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
    assert_eq!(v["state"], "new", "{v}");
    let id = v["review_id"].as_str().unwrap();
    assert!(f.store.get_review(id).unwrap().is_some());
    assert_eq!(session_state(&f), "running");
    // The review says why none ran (#1236).
    let why = tracon::mcp::review::no_checks_reason(
        f.store
            .get_review(id)
            .unwrap()
            .unwrap()
            .checks_json
            .as_deref(),
    )
    .expect("the review records why it has no checks");
    assert!(why.ends_with("'s [[repo]] entry names none"), "{why}");
}

/// #1236: a repository with no `[[repo]]` entry runs no checks, not a
/// node-wide `just check`, and its review says so; so does an entry with no
/// `checks` key.
#[tokio::test]
async fn a_repository_with_no_configured_checks_runs_none_and_its_review_says_why() {
    state::isolate();
    for (tweak, says) in [
        (
            (|c: &mut Config| c.repo.clear()) as fn(&mut Config),
            " has no [[repo]] entry",
        ),
        (
            (|c: &mut Config| c.repo[0].checks = None) as fn(&mut Config),
            "'s [[repo]] entry names none",
        ),
    ] {
        let f = fixture_with(&format!("{}-{}", test_name!(), says.len()), WITH_GH, tweak).await;
        let v = f.tool("s1", "submit_review", submit_waiting(&f, 0)).await;
        assert_eq!(v["state"], "new", "{v}");
        let review = f
            .store
            .get_review(v["review_id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        let candidate = tracon::store::candidate_id(&review.head_sha, "work");
        assert!(f
            .store
            .check_runs_for_candidate(&candidate)
            .unwrap()
            .is_empty());
        let why = tracon::mcp::review::no_checks_reason(review.checks_json.as_deref())
            .expect("the review records why it has no checks");
        assert!(why.starts_with("No checks: "), "{why}");
        assert!(why.ends_with(says), "{why}");
    }
}

/// What a submission abandoned before this node ran its checks on its own
/// left behind: a `running` row nobody will finish and a session parked in
/// `waiting_on_check`. A restart settles both.
#[tokio::test]
async fn checks_orphaned_by_an_earlier_process_are_settled_on_restart() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    let candidate = tracon::store::candidate_id(&head, "work");
    f.store
        .insert_candidate(&tracon::store::CandidateRow {
            id: candidate.clone(),
            head_sha: head,
            tree_sha: None,
            channel: "work".into(),
            owner_session_id: Some("s1".into()),
            source_kind: "git".into(),
            captured_ms: now_ms(),
            capture_json: "{}".into(),
        })
        .unwrap();
    f.store
        .insert_check_run(&tracon::store::CheckRunRow {
            id: "orphan".into(),
            candidate_id: Some(candidate),
            session_id: Some("s1".into()),
            command: Some("just check".into()),
            definition_json: "{}".into(),
            definition_hash: None,
            execution_image: None,
            inputs_json: None,
            reuse_key: None,
            outcome: "running".into(),
            source_outcome: None,
            exit_code: None,
            log: String::new(),
            duration_ms: None,
            started_ms: now_ms(),
            finished_ms: None,
            rerun_of: None,
            reused_from_id: None,
            metadata_json: "{}".into(),
        })
        .unwrap();
    f.manager.set_checking("s1", true);
    assert_eq!(session_state(&f), "waiting_on_check");

    // The serving node's own startup, in its order.
    f.store.reconcile_interrupted_runs().unwrap();
    let cleaned =
        tracon::session::reconcile_after_restart(&f.store, "n1", f.manager.backend().as_ref())
            .await;

    let run = f.store.check_run("orphan").unwrap().unwrap();
    assert_eq!(
        run.outcome, "interrupted",
        "never a pass, never still running"
    );
    assert!(run.finished_ms.is_some());
    assert!(cleaned.contains(&"s1".to_string()), "{cleaned:?}");
    let session = f.store.get_session("s1").unwrap().unwrap();
    assert_eq!(session.state, "closed", "no longer parked on a check");
    assert_eq!(session.end_reason.as_deref(), Some("node_restart"));
}

// ---- updating an existing change ----

/// A `gh` that answers the REST calls publication makes for an existing
/// change. The pull request is `pr.json`, the open changes for a branch are
/// `open.json`, and its comments are `comments.json`, all files the test
/// writes: the test decides what the forge holds. Branches are read from, and
/// a new change's base must exist in, the fixture's bare `origin.git`.
fn gh_forge(f: &Fixture, pull: Value) {
    std::fs::write(f.dir.join("pr.json"), pull.to_string()).unwrap();
    std::fs::write(
        f.dir.join("bin/gh"),
        "#!/bin/sh\n\
         d=\"$(dirname \"$0\")/..\"\n\
         { echo \"ARGS: $*\"; echo \"GH_TOKEN=$GH_TOKEN\"; } >> \"$d/gh.log\"\n\
         if [ \"$1\" = api ]; then\n\
         case \"$3 $4\" in\n\
         'GET repos/owner/name/pulls?'*) cat \"$d/open.json\" 2>/dev/null || echo '[]' ;;\n\
         'GET repos/owner/name/pulls/'*) cat \"$d/pr.json\" ;;\n\
         'GET repos/owner/name/issues/'*) cat \"$d/comments.json\" 2>/dev/null || echo '[]' ;;\n\
         'GET repos/owner/name/git/ref/heads/'*)\n\
         b=\"${4#repos/owner/name/git/ref/heads/}\"\n\
         if s=\"$(git --git-dir=\"$d/origin.git\" rev-parse --verify -q \"refs/heads/$b\")\"; then\n\
         printf '{\"object\":{\"sha\":\"%s\"}}\\n' \"$s\"\n\
         else echo 'gh: Not Found (HTTP 404)' >&2; exit 1; fi ;;\n\
         *) echo '{}' ;;\n\
         esac\n\
         exit 0\n\
         fi\n\
         base=; prev=\n\
         for a in \"$@\"; do [ \"$prev\" = --base ] && base=\"$a\"; prev=\"$a\"; done\n\
         if [ -n \"$base\" ] && ! git --git-dir=\"$d/origin.git\" rev-parse --verify -q \"refs/heads/$base\" >/dev/null; then\n\
         echo 'pull request create failed: GraphQL: Base ref must be a branch' >&2; exit 1\n\
         fi\n\
         echo https://github.test/pull/1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.dir.join("bin/gh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
}

/// Pull request 7 for `feat/x` into `main`, whose branch holds `head`.
fn pull_seven(head: &str) -> Value {
    json!({
        "html_url": "https://github.test/pull/7",
        "state": "open",
        "head": { "ref": "feat/x", "sha": head, "repo": { "full_name": "owner/name" } },
        "base": { "ref": "main" },
    })
}

impl Fixture {
    /// The commit the session's branch was cut from.
    fn base_sha(&self) -> String {
        sh_out(std::path::Path::new(&self.worktree), "git rev-parse main")
    }

    /// What the forge's `feat/x` holds.
    fn forge_branch(&self) -> String {
        sh_out(
            &self.dir,
            "git --git-dir=origin.git rev-parse refs/heads/feat/x",
        )
    }

    /// Make the forge's `feat/x` hold `sha`, as a push from elsewhere would.
    fn forge_holds(&self, sha: &str) {
        sh(
            std::path::Path::new(&self.worktree),
            &format!(
                "git push -qf {} {sha}:refs/heads/feat/x",
                self.dir.join("origin.git").display()
            ),
        );
    }

    async fn submit_update(&self, extra: Value) -> Value {
        let mut args = self.submit_args();
        args["change"] = json!(7);
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        self.tool("s1", "submit_review", args).await
    }

    async fn approve(&self, id: &str) -> (StatusCode, Value) {
        self.call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve" })),
        )
        .await
    }
}

fn review_id(submitted: &Value) -> String {
    submitted["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{submitted}"))
        .to_string()
}

/// The branch already has a pull request. Approval pushes to it, replaces its
/// description, and comments — and never opens a second one.
#[tokio::test]
async fn an_update_pushes_to_the_open_change_and_sends_what_was_asked() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));

    let submitted = f
        .submit_update(json!({ "forge": {
            "description": { "title": "feat: the thing, revised", "body": "now with more" },
            "comment": "This revision handles the edge case.",
        }}))
        .await;
    let id = review_id(&submitted);
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    let change = target
        .change
        .expect("the review names the change it updates");
    assert_eq!(change.number, 7);
    assert_eq!(change.url, "https://github.test/pull/7");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/7");
    assert_eq!(
        f.forge_branch(),
        review.head_sha,
        "the change's branch holds the reviewed commit"
    );

    let gh = f.gh_log();
    assert!(
        !gh.contains("pr create"),
        "no second change is opened: {gh}"
    );
    assert!(gh.contains("api -X PATCH repos/owner/name/pulls/7"), "{gh}");
    assert!(gh.contains("title=feat: the thing, revised"), "{gh}");
    assert!(
        gh.contains("api -X POST repos/owner/name/issues/7/comments"),
        "{gh}"
    );
    assert!(gh.contains("This revision handles the edge case."), "{gh}");
    assert!(
        !f.git_log().contains("--force"),
        "a fast-forward is never forced: {}",
        f.git_log()
    );
    let decision = f.store.review_decisions(&id).unwrap().pop().unwrap();
    let outputs: tracon::review::publish::Outputs =
        serde_json::from_str(decision.outputs_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        outputs.comment.as_deref(),
        Some("This revision handles the edge case.")
    );
}

/// A change whose branch already holds more than the cap takes a small
/// follow-up: what the branch holds is published, so the review shows, and
/// the cap measures, only what this push adds to it. The same worktree
/// submitted as a new change is still measured from its base and refused.
#[tokio::test]
async fn an_update_is_capped_by_what_it_adds_to_the_change() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| c.review.max_diff_lines = 5).await;
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "seq 1 50 > big.txt && git add -A && git commit -qm 'the published rewrite'",
    );
    let change_head = sh_out(wt, "git rev-parse HEAD");
    f.forge_holds(&change_head);
    gh_forge(&f, pull_seven(&change_head));

    // Nothing added yet: a push that only comments has nothing to cap.
    let v = f
        .submit_update(json!({ "forge": { "comment": "nothing new" } }))
        .await;
    assert!(v["review_id"].is_string(), "{v}");

    sh(
        wt,
        "echo follow-up > ci.txt && git add -A && git commit -qm 'ci: the follow-up'",
    );
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("the cap is 5 added lines"), "{v}");

    let submitted = f.submit_update(json!({})).await;
    let id = review_id(&submitted);
    assert_eq!(submitted["added"], 1, "{submitted}");
    assert_eq!(submitted["files"], 1, "{submitted}");
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert!(review.diff.contains("+follow-up"), "{}", review.diff);
    assert!(
        !review.diff.contains("big.txt"),
        "what the change already holds is not this review's: {}",
        review.diff
    );
    assert_eq!(review.added, 1);
}

/// An update that merged the base in, as an agent does to resolve a
/// conflict, is measured from the base: over what the branch held it would
/// carry everything the base gained since, which is not this change's.
#[tokio::test]
async fn an_update_that_merged_its_base_is_capped_by_the_change_alone() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| c.review.max_diff_lines = 5).await;
    let wt = std::path::Path::new(&f.worktree);
    let change_head = sh_out(wt, "git rev-parse HEAD");
    f.forge_holds(&change_head);
    gh_forge(&f, pull_seven(&change_head));

    // The base moves on by far more than the cap.
    sh(
        &f.dir.join("wt"),
        "git checkout -q main && seq 1 50 > moved.txt && git add -A \
         && git commit -qm moved && git push -q origin main",
    );
    sh(
        wt,
        &format!(
            "git fetch -q {} main:refs/remotes/origin/main \
             && git merge -q --no-edit origin/main \
             && echo fix > fix.txt && git add -A && git commit -qm 'fix: small'",
            f.dir.join("origin.git").display()
        ),
    );

    let submitted = f.submit_update(json!({})).await;
    let id = review_id(&submitted);
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert!(review.diff.contains("+fix"), "{}", review.diff);
    assert!(
        !review.diff.contains("moved.txt"),
        "what the base gained is not this review's: {}",
        review.diff
    );
    assert_eq!(review.added, 2, "{}", review.diff);
}

/// The note a submission carries for the operator never leaves tracon:
/// publication sends the forge the title, the body, the comment and the
/// commit message, and nothing of the note.
#[tokio::test]
async fn publication_never_sends_the_operators_note() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    const NOTE: &str = "OPERATOR-ONLY: I did not run the manual check.";
    let id = review_id(
        &f.submit_update(json!({
            "note": NOTE,
            "forge": {
                "description": { "title": "feat: the described thing", "body": "the described body" },
                "comment": "the revision comment",
            },
        }))
        .await,
    );
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(body["summary"]["markdown"], NOTE, "{body}");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    for sent in [
        "title=feat: the described thing",
        "body=the described body",
        "the revision comment",
    ] {
        assert!(gh.contains(sent), "{sent} was not sent: {gh}");
    }
    let shipped = sh_out(
        &f.dir,
        "git --git-dir=origin.git log -1 --format=%B refs/heads/feat/x",
    );
    let written = sh_out(
        std::path::Path::new(&f.worktree),
        "git log -1 --format=%B HEAD",
    );
    assert_eq!(
        shipped.trim(),
        written.trim(),
        "the commit ships as written"
    );
    assert!(!gh.contains("OPERATOR-ONLY"), "{gh}");
    assert!(!f.git_log().contains("OPERATOR-ONLY"), "{}", f.git_log());
    let pushed = sh_out(
        &f.dir,
        "git --git-dir=origin.git log --format=%B refs/heads/feat/x",
    );
    assert!(!pushed.contains("OPERATOR-ONLY"), "{pushed}");
    let decision = f.store.review_decisions(&id).unwrap().pop().unwrap();
    assert!(
        !decision
            .outputs_json
            .unwrap_or_default()
            .contains("OPERATOR-ONLY"),
        "the outputs publication works from carry no note"
    );
}

/// An update that asks for nothing on the forge only pushes: the review's
/// title and body are the operator's, not the change's.
#[tokio::test]
async fn an_update_without_forge_outputs_only_pushes() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.submit_update(json!({})).await);
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(!gh.contains("PATCH"), "{gh}");
    assert!(!gh.contains("comments"), "{gh}");
    assert!(!gh.contains("pr create"), "{gh}");
    // Ready already, so it is left as it is.
    assert!(!gh.contains("pr ready"), "{gh}");
    assert_eq!(
        f.forge_branch(),
        f.store.get_review(&id).unwrap().unwrap().head_sha
    );
}

/// A pull request drafted while its new revision was on the way is marked
/// ready by the approval of that revision, in the same step: approving never
/// needs a second click.
#[tokio::test]
async fn approving_an_update_of_a_draft_marks_it_ready() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    let mut draft = pull_seven(&base);
    draft["draft"] = json!(true);
    gh_forge(&f, draft);
    let id = review_id(&f.submit_update(json!({})).await);
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("ARGS: pr ready 7 --repo owner/name"), "{gh}");
    assert!(!gh.contains("--undo"), "{gh}");
}

/// The operator edits what goes to the forge; the edit is what is sent.
#[tokio::test]
async fn the_operators_edited_outputs_are_what_the_forge_receives() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(
        &f.submit_update(json!({ "forge": { "comment": "agent's wording" } }))
            .await,
    );
    f.forget_logs();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "comment": "operator's wording" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("operator's wording"), "{gh}");
    assert!(!gh.contains("agent's wording"), "{gh}");
}

// ---- generated details behind the operator's opener ----

fn generated_details(c: &mut Config) {
    c.review.generated_details = true;
}

const GENERATED: &str =
    "Fixes the flaky sync.\n\n<details>\n<summary>Generated details</summary>\n\n\
    ## What\n\nThe agent's long account.\n\n</details>";

/// Under `[review] generated_details`, a new change is described only
/// behind words the operator wrote: an approval without them is refused
/// before anything is pushed, and one with them publishes, and records, the
/// opener with the agent's text folded beneath it.
#[tokio::test]
async fn a_new_change_goes_out_only_behind_the_operators_opener() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, generated_details).await;
    let id = f.submit().await;
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["generated_details"], true, "{detail}");
    f.forget_logs();
    let verdict = format!("/api/reviews/{id}/verdict");

    for opener in [json!(null), json!(""), json!(" \n\t")] {
        let (status, body) = f
            .call(
                "POST",
                &verdict,
                Some(json!({
                    "verdict": "approve",
                    "title": "fix: the sync",
                    "body": "## What\n\nThe agent's long account.",
                    "opener": opener,
                })),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            body["error"]["message"],
            "write an opener above the generated details"
        );
    }
    assert!(
        f.gh_log().is_empty(),
        "nothing is published: {}",
        f.gh_log()
    );
    assert_ne!(f.store.get_review(&id).unwrap().unwrap().state, "approved");

    let (status, body) = f
        .call(
            "POST",
            &verdict,
            Some(json!({
                "verdict": "approve",
                "title": "fix: the sync",
                "body": "## What\n\nThe agent's long account.",
                "opener": "  Fixes the flaky sync.\n",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("pr create"), "{gh}");
    assert!(gh.contains(&format!("--body {GENERATED}")), "{gh}");
    let r = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(r.state, "approved");
    assert_eq!(r.approved_body(), GENERATED);
    // A retry republishes exactly this.
    assert_eq!(f.publication(&id).body.as_deref(), Some(GENERATED));
}

/// The review screen's preview of the outgoing text is the text an
/// approval with the same edits publishes, byte for byte, the opener and
/// its fold included; without the opener it says why approval is refused.
#[tokio::test]
async fn the_outgoing_preview_is_exactly_what_approval_publishes() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, generated_details).await;
    let id = f.submit().await;
    f.forget_logs();
    let outgoing = format!("/api/reviews/{id}/outgoing");
    let edits = json!({
        "title": "fix: the sync",
        "body": "## What\n\nThe agent's long account.",
    });

    let (status, preview) = f.call("POST", &outgoing, Some(edits.clone())).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["description"], json!(null), "{preview}");
    assert_eq!(
        preview["refusal"],
        "write an opener above the generated details"
    );

    let mut asked = edits.clone();
    asked["opener"] = json!("  Fixes the flaky sync.\n");
    let (status, preview) = f.call("POST", &outgoing, Some(asked.clone())).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["refusal"], json!(null), "{preview}");
    assert_eq!(preview["description"]["title"], "fix: the sync");
    assert_eq!(preview["description"]["body"], GENERATED);
    assert!(f.gh_log().is_empty(), "a preview publishes nothing");

    asked["verdict"] = json!("approve");
    let (status, body) = f
        .call("POST", &format!("/api/reviews/{id}/verdict"), Some(asked))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(
        gh.contains(&format!(
            "--title {} --body {}",
            preview["description"]["title"].as_str().unwrap(),
            preview["description"]["body"].as_str().unwrap()
        )),
        "{gh}"
    );
}

/// An update's preview is the description replacing the change's and the
/// comment, as edited; a push-only update sends no description.
#[tokio::test]
async fn the_outgoing_preview_of_an_update_names_what_it_sends() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(
        &f.submit_update(json!({ "forge": { "comment": "agent's wording" } }))
            .await,
    );
    let outgoing = format!("/api/reviews/{id}/outgoing");

    let (status, preview) = f.call("POST", &outgoing, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["description"], json!(null), "{preview}");
    assert_eq!(preview["comment"], "agent's wording");

    let (status, preview) = f
        .call(
            "POST",
            &outgoing,
            Some(json!({ "outputs": {
                "description": { "title": "fix: x", "body": "why" },
                "comment": "operator's wording",
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["description"],
        json!({ "title": "fix: x", "body": "why" })
    );
    assert_eq!(preview["comment"], "operator's wording");
}

/// No agent text, no empty fold: the opener is the whole description.
#[tokio::test]
async fn an_empty_generated_body_publishes_the_opener_alone() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, generated_details).await;
    let id = f.submit().await;
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({
                "verdict": "approve",
                "title": "fix: the sync",
                "body": "",
                "opener": "Fixes the flaky sync.",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("--body Fixes the flaky sync.\n"), "{gh}");
    assert!(!gh.contains("<details>"), "{gh}");
}

/// Replacing an open change's description is held to the same opener.
#[tokio::test]
async fn a_replaced_description_needs_the_opener() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, generated_details).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let described = review_id(
        &f.submit_update(json!({ "forge": {
            "description": { "title": "fix: the sync", "body": "## What\n\nThe agent's long account." },
        }}))
        .await,
    );
    f.forget_logs();

    // The revision's own description is what goes when none is edited, so
    // it is what needs the opener.
    let (status, body) = f.approve(&described).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["error"]["message"],
        "write an opener above the generated details"
    );
    assert!(!f.gh_log().contains("PATCH"), "{}", f.gh_log());

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{described}/verdict"),
            Some(json!({ "verdict": "approve", "opener": "Fixes the flaky sync." })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("api -X PATCH repos/owner/name/pulls/7"), "{gh}");
    assert!(gh.contains(&format!("body={GENERATED}")), "{gh}");
}

/// Pushing to an open change sends no description, so it needs no opener.
#[tokio::test]
async fn a_push_only_update_needs_no_opener() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, generated_details).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(
        &f.submit_update(json!({ "forge": { "comment": "ready again" } }))
            .await,
    );
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("body=ready again\n"), "{gh}");
    assert!(!gh.contains("<details>"), "{gh}");
}

/// With the setting off, as it is by default, the body is published as
/// approved and an opener sent anyway changes nothing.
#[tokio::test]
async fn without_generated_details_the_body_goes_out_as_approved() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({
                "verdict": "approve",
                "title": "fix: the sync",
                "body": "The agent's long account.",
                "opener": "ignored",
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("--body The agent's long account."), "{gh}");
    assert!(!gh.contains("ignored") && !gh.contains("<details>"), "{gh}");
    assert_eq!(
        f.store.get_review(&id).unwrap().unwrap().approved_body(),
        "The agent's long account."
    );
}

/// A commit already on the change is a prose-only update: nothing is pushed,
/// and the comment still lands.
#[tokio::test]
async fn a_prose_only_update_pushes_nothing() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let head = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    f.forge_holds(&head);
    gh_forge(&f, pull_seven(&head));
    let id = review_id(
        &f.submit_update(json!({ "forge": { "comment": "ready again" } }))
            .await,
    );
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    let gh = f.gh_log();
    assert!(gh.contains("body=ready again\n"), "{gh}");
    assert!(!gh.contains("tracon-publication"), "{gh}");
}

/// A resumed publication finds the comment it already posted by its text and
/// does not post it twice.
#[tokio::test]
async fn a_resumed_update_does_not_comment_twice() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(
        &f.submit_update(json!({ "forge": { "comment": "once" } }))
            .await,
    );
    let review = f.store.get_review(&id).unwrap().unwrap();
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap().id;
    // The interrupted attempt pushed and commented, then the node died.
    f.forge_holds(&review.head_sha);
    let publication = f.publication_id(&id);
    std::fs::write(
        f.dir.join("comments.json"),
        json!([{ "body": "once" }]).to_string(),
    )
    .unwrap();
    f.store
        .publication_begin(&tracon::store::PublicationBegin {
            id: &publication,
            review_id: &id,
            revision_id: Some(&revision),
            candidate_id: &tracon::store::candidate_id(&review.head_sha, "work"),
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/x",
            head_sha: &review.head_sha,
            instance: "a-process-that-is-no-longer-running",
        })
        .unwrap();
    f.store
        .publication_pushed(&publication, &review.head_sha)
        .unwrap();
    f.store.publication_opening(&publication).unwrap();
    assert!(f.store.begin_publish(&id, Some(&revision)).unwrap());
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(
        gh.contains("GET repos/owner/name/issues/7/comments"),
        "{gh}"
    );
    assert!(
        !gh.contains("POST"),
        "the comment is not posted again: {gh}"
    );
    assert_eq!(f.publication(&id).state, "opened");
}

/// A branch that already has an open change cannot silently get a second
/// one: submit says which change to name.
#[tokio::test]
async fn submitting_without_the_open_change_is_refused_with_its_number() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    std::fs::write(
        f.dir.join("open.json"),
        json!([{ "number": 7, "html_url": "https://github.test/pull/7" }]).to_string(),
    )
    .unwrap();
    let submitted = f.tool("s1", "submit_review", f.submit_args()).await;
    let error = submitted["error"].to_string();
    assert!(error.contains("pass change: 7"), "{submitted}");
}

/// Only an open change of this branch, in this repository, into this base can
/// be updated.
#[tokio::test]
async fn a_closed_or_foreign_change_is_refused_at_submit() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    for (pull, expected) in [
        (
            json!({ "state": "closed", "head": { "ref": "feat/x", "sha": base,
                    "repo": { "full_name": "owner/name" } }, "base": { "ref": "main" } }),
            "is not open",
        ),
        (
            json!({ "state": "open", "head": { "ref": "feat/x", "sha": base,
                    "repo": { "full_name": "someone/fork" } }, "base": { "ref": "main" } }),
            "another repository",
        ),
        (
            json!({ "state": "open", "head": { "ref": "feat/y", "sha": base,
                    "repo": { "full_name": "owner/name" } }, "base": { "ref": "main" } }),
            "is for branch feat/y",
        ),
    ] {
        gh_forge(&f, pull);
        // Named, the branch must be the change's; unnamed, the change's is used.
        let submitted = f.submit_update(json!({ "branch": "feat/x" })).await;
        assert!(
            submitted["error"].to_string().contains(expected),
            "{submitted}"
        );
    }
}

/// History the change holds that this branch does not build on is replaced
/// only when the agent says so, and then only over exactly that commit.
#[tokio::test]
async fn a_rewrite_must_be_asked_for_and_is_forced_only_over_its_lease() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    // The change's branch holds a commit this worktree's branch does not
    // descend from: its history was rewritten since.
    let host = f.dir.join("wt");
    sh(
        &host,
        "git checkout -qb elsewhere main && echo other > b.txt && git add -A \
         && git commit -qm other && git push -qf origin elsewhere:refs/heads/feat/x",
    );
    let lease = sh_out(&host, "git rev-parse elsewhere");
    gh_forge(&f, pull_seven(&lease));

    let refused = f.submit_update(json!({})).await;
    assert!(
        refused["error"].to_string().contains("rewrite: true"),
        "{refused}"
    );

    let id = review_id(&f.submit_update(json!({ "rewrite": true })).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent: tracon::review::publish::Intent =
        serde_json::from_str(revision.intent_json.as_deref().unwrap()).unwrap();
    assert!(intent.rewrite);
    assert_eq!(intent.lease.as_deref(), Some(lease.as_str()));
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        f.git_log()
            .contains(&format!("--force-with-lease=refs/heads/feat/x:{lease}")),
        "{}",
        f.git_log()
    );
    assert_eq!(
        f.forge_branch(),
        f.store.get_review(&id).unwrap().unwrap().head_sha
    );
}

/// Somebody pushed to the change after this revision was submitted. The push
/// would throw their work away, so publication refuses and says why.
#[tokio::test]
async fn an_update_whose_lease_was_lost_is_refused() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.submit_update(json!({})).await);
    let host = f.dir.join("wt");
    sh(
        &host,
        "git checkout -qb theirs main && echo theirs > c.txt && git add -A \
         && git commit -qm theirs && git push -qf origin theirs:refs/heads/feat/x",
    );
    let theirs = sh_out(&host, "git rev-parse theirs");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("somebody else pushed"),
        "{body}"
    );
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    assert_eq!(f.forge_branch(), theirs, "their work is still there");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "claimed");
}

/// What a revision's intent says it may replace on the forge.
fn intent(f: &Fixture, id: &str) -> tracon::review::publish::Intent {
    let revision = f.store.latest_review_revision(id).unwrap().unwrap();
    serde_json::from_str(revision.intent_json.as_deref().unwrap()).unwrap()
}

/// A stacked review whose base was merged and deleted is refused before its
/// branch is pushed, with the missing base named, and review_status reports
/// the failed publication rather than a review still plainly waiting (#665).
/// Rebased onto main, the same review is resubmitted against main and opens.
#[tokio::test]
async fn a_stacked_review_whose_base_is_gone_is_refused_before_its_branch_is_pushed() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        &format!(
            "git checkout -qb stack main && echo stacked > s.txt && git add -A \
             && git commit -qm stacked && git push -q {} stack:refs/heads/stack \
             && git update-ref refs/remotes/origin/stack stack \
             && git checkout -q feat/x && git rebase -q stack",
            f.dir.join("origin.git").display()
        ),
    );
    let mut args = f.submit_args();
    args["base"] = json!("stack");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    sh(
        &f.dir,
        "git --git-dir=origin.git update-ref -d refs/heads/stack",
    );

    let (status, body) = f.approve(&id).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let error = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        error.contains("stack, which this change would merge into"),
        "{body}"
    );
    assert!(error.contains("nothing was pushed"), "{body}");
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    assert!(!f.gh_log().contains("pr create"), "{}", f.gh_log());
    assert_eq!(
        sh_out(
            &f.dir,
            "git --git-dir=origin.git rev-parse -q --verify refs/heads/feat/x || true"
        ),
        "",
        "the head branch was pushed"
    );
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.state, "claimed");

    // A session that ended its turn on the review is brought the failure.
    let waits = f.manager.waits().of("s1");
    let failure = waits
        .iter()
        .find(|w| w.key.starts_with("publication:"))
        .expect("a wait on the failed publication");
    assert_eq!(failure.decided.as_ref().unwrap()["state"], "publish_failed");

    // The submitter hears of it at once, not after the wait it asked for.
    let told = f
        .tool(
            "s1",
            "review_status",
            json!({ "review_id": id, "wait_secs": 30 }),
        )
        .await;
    assert_eq!(told["state"], "publish_failed", "{told}");
    assert_eq!(told["waited_secs"], 0, "{told}");
    assert!(
        told["publication"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("stack, which this change would merge into"),
        "{told}"
    );
    let queued = f.store.open_reviews().unwrap();
    let queued = queued.iter().find(|r| r.id == id).unwrap();
    assert!(
        queued
            .publication_failed
            .as_deref()
            .is_some_and(|note| note.contains("nothing was pushed")),
        "{queued:?}"
    );

    sh(wt, "git rebase -q --onto origin/main stack feat/x");
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    let resubmitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&resubmitted), id);
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.base_ref, "main");
    // A new revision is a new decision: the old failure is not its.
    let queued = f.store.open_reviews().unwrap();
    assert_eq!(
        queued
            .iter()
            .find(|r| r.id == id)
            .unwrap()
            .publication_failed,
        None
    );
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(f.gh_log().contains("--base main"), "{}", f.gh_log());
    assert_eq!(f.forge_branch(), review.head_sha);
}

/// A rewrite of a branch no change was opened for is still leased: somebody
/// pushing to it after submit makes publication refuse rather than force.
#[tokio::test]
async fn a_rewrite_without_a_change_is_refused_once_its_lease_is_lost() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let host = f.dir.join("wt");
    sh(
        &host,
        "git checkout -qb elsewhere main && echo other > b.txt && git add -A \
         && git commit -qm other && git push -qf origin elsewhere:refs/heads/feat/x",
    );
    let lease = sh_out(&host, "git rev-parse elsewhere");
    let mut args = f.submit_args();
    args["rewrite"] = json!(true);
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let intent = intent(&f, &id);
    assert!(intent.rewrite);
    assert_eq!(intent.lease.as_deref(), Some(lease.as_str()));
    sh(
        &host,
        "git checkout -qb theirs main && echo theirs > c.txt && git add -A \
         && git commit -qm theirs && git push -qf origin theirs:refs/heads/feat/x",
    );
    let theirs = sh_out(&host, "git rev-parse theirs");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("somebody else pushed"),
        "{body}"
    );
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    assert_eq!(f.forge_branch(), theirs, "their work is still there");
}

/// Once a review updates an opened change, the change's base is the forge's
/// to move: a resubmission naming another is refused and says why.
#[tokio::test]
async fn a_resubmission_cannot_move_an_opened_changes_base() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.submit_update(json!({})).await);

    let refused = f
        .submit_update(json!({ "review_id": id, "base": "release" }))
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("pull request 7, which merges into main"),
        "{refused}"
    );
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.base, "main");
}

/// Pull request 1, as `gh_forge` opens it, for `branch` holding `head`.
fn pull_one(branch: &str, head: &str) -> Value {
    json!({
        "html_url": "https://github.test/pull/1",
        "state": "open",
        "head": { "ref": branch, "sha": head, "repo": { "full_name": "owner/name" } },
        "base": { "ref": "main" },
    })
}

/// A review that opened a change goes on updating it: resubmitted after it
/// was published, with or without naming the change, its next revision is
/// pushed to the branch the change was opened on, though the worktree's
/// branch is called something else.
#[tokio::test]
async fn a_review_updates_the_change_it_opened() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let mut args = f.submit_args();
    args["branch"] = json!("feat/renamed");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/1");
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.branch, "feat/renamed");
    assert_eq!(
        target.change.map(|c| c.number),
        Some(1),
        "publication records the change it opened"
    );

    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    for (round, change) in [(1, None), (2, Some(1))] {
        let held = sh_out(&origin, "git rev-parse refs/heads/feat/renamed");
        gh_forge(&f, pull_one("feat/renamed", &held));
        sh(
            wt,
            &format!("echo round{round} >> a.txt && git add -A && git commit -qm round{round}"),
        );
        let mut args = f.submit_args();
        args["review_id"] = json!(id);
        if let Some(change) = change {
            args["change"] = json!(change);
        }
        let resubmitted = f.tool("s1", "submit_review", args).await;
        assert_eq!(review_id(&resubmitted), id, "{resubmitted}");
        f.forget_logs();

        let (status, body) = f.approve(&id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["published"], "https://github.test/pull/1");
        assert_eq!(
            sh_out(&origin, "git rev-parse refs/heads/feat/renamed"),
            sh_out(wt, "git rev-parse HEAD"),
        );
        assert!(!f.gh_log().contains("pr create"), "{}", f.gh_log());
        assert!(
            sh_out(&origin, "git branch --list feat/x").is_empty(),
            "nothing goes to the worktree's branch"
        );
    }
}

/// A new revision of a review whose change is open leaves the change alone
/// (#1382): the forge only holds approved revisions, and the review page says
/// a newer one is waiting. Nothing is drafted on resubmit, and the approval
/// that follows makes no draft/ready call either.
#[tokio::test]
async fn resubmitting_a_published_review_leaves_its_change_ready() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    f.forget_logs();
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A first publication opens the change ready, and drafts nothing.
    let gh = f.gh_log();
    assert!(gh.contains("pr create"), "{gh}");
    assert!(!gh.contains("--draft") && !gh.contains("pr ready"), "{gh}");

    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    let held = sh_out(&origin, "git rev-parse refs/heads/feat/x");
    gh_forge(&f, pull_one("feat/x", &held));
    sh(
        wt,
        "echo two >> a.txt && git add -A && git commit -qm 'fix: two'",
    );
    f.forget_logs();
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    let resubmitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&resubmitted), id, "{resubmitted}");
    let gh = f.gh_log();
    assert!(!gh.contains("pr ready"), "{gh}");
    assert!(f
        .store
        .last_event_payload("s1", "change_ready")
        .unwrap()
        .is_none());
    assert_eq!(f.store.change_mark(&id).unwrap(), None);
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_ne!(detail["change_draft"]["draft"], true, "{detail}");

    f.forget_logs();
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(!gh.contains("pr ready"), "{gh}");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_ne!(detail["change_draft"]["draft"], true, "{detail}");
}

/// The operator drafts a review's change and marks it ready from the review
/// page, with no revision pending: merging revision 1 as it stands after an
/// agent drafted it is a Mark ready away. The page says why it is a draft.
#[tokio::test]
async fn the_operator_marks_a_reviews_change_ready_or_back_to_draft() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    // Nothing on the forge yet: nothing to mark.
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/ready"),
            Some(json!({ "ready": false })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["change_draft"]["number"], 1, "{detail}");
    assert!(
        detail["change_draft"]["draft"].is_null(),
        "not looked at yet"
    );

    f.forget_logs();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/ready"),
            Some(json!({ "ready": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        f.gh_log()
            .contains("ARGS: pr ready 1 --undo --repo owner/name"),
        "{}",
        f.gh_log()
    );
    assert_eq!(body["change_draft"]["draft"], true, "{body}");
    assert_eq!(
        body["change_draft"]["why"],
        "you turned it back into a draft"
    );
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["change_draft"]["draft"], true, "{detail}");

    f.forget_logs();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/ready"),
            Some(json!({ "ready": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("ARGS: pr ready 1 --repo owner/name"), "{gh}");
    assert!(!gh.contains("--undo"), "{gh}");
    assert_eq!(body["change_draft"]["draft"], false, "{body}");
    assert!(body["change_draft"]["why"].is_null(), "{body}");
}

/// The forge follower records a look whenever the change's snapshot moves:
/// a CI status, or the draft flip the mark itself caused. A look that agrees
/// with the mark leaves its reason standing; only one that disagrees, a flip
/// by hand on the forge, overrules it.
#[tokio::test]
async fn a_later_look_that_agrees_with_the_mark_keeps_its_reason() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let id = f.submit().await;
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let marked_at = tracon::store::now_ms() - 1_000;
    f.store
        .put_change_mark(
            &id,
            &json!({
                "review_id": id, "number": 1, "ready": false, "by": "agent",
                "reason": "addressing the reviewer's findings", "at_ms": marked_at,
            }),
        )
        .unwrap();
    let look = |draft: bool, at_ms: i64| tracon::store::NewEvent {
        session_id: "s1".into(),
        work_item_id: None,
        kind: "forge_follow".into(),
        ref_id: Some(f.publication_id(&id)),
        payload: json!({
            "review_id": id,
            "changes": [],
            "snapshot": { "state": "open", "draft": draft, "checks": {}, "comments": 0 },
        }),
        at_ms,
        mono_ms: 0,
    };
    let why = "the agent marked it not ready: addressing the reviewer's findings";
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["change_draft"]["why"], why, "{detail}");

    // The follower's next look sees the draft the mark made.
    f.store.append_event(&look(true, marked_at + 500)).unwrap();
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["change_draft"]["draft"], true, "{detail}");
    assert_eq!(detail["change_draft"]["why"], why, "{detail}");
    assert_eq!(detail["change_draft"]["by"], "agent", "{detail}");

    // Someone marks it ready by hand on the forge: the look is what stands.
    f.store.append_event(&look(false, marked_at + 900)).unwrap();
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(detail["change_draft"]["draft"], false, "{detail}");
    assert!(detail["change_draft"]["why"].is_null(), "{detail}");
    assert!(detail["change_draft"]["by"].is_null(), "{detail}");
}

/// A review an external harness submitted is resubmitted like any other:
/// its open change is not drafted, and no mark is kept for it (#1382).
#[tokio::test]
async fn an_external_reviews_resubmission_leaves_its_change_alone() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let external = tracon::mcp::CallContext::external(None, "work", "n1");
    let mut args = f.submit_args();
    args["branch"] = json!("feat/x");
    args["worktree"] = json!(f.worktree);
    let submitted =
        tracon::mcp::review::call(&f.store, &f.manager, &external, "submit_review", &args)
            .await
            .unwrap();
    let id = review_id(&submitted);
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().session_id, None);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    let held = sh_out(&origin, "git rev-parse refs/heads/feat/x");
    gh_forge(&f, pull_one("feat/x", &held));
    sh(
        wt,
        "echo two >> a.txt && git add -A && git commit -qm 'fix: two'",
    );
    f.forget_logs();
    args["review_id"] = json!(id);
    let resubmitted =
        tracon::mcp::review::call(&f.store, &f.manager, &external, "submit_review", &args)
            .await
            .unwrap();
    assert_eq!(review_id(&resubmitted), id, "{resubmitted}");
    let gh = f.gh_log();
    assert!(!gh.contains("pr ready"), "{gh}");
    assert_eq!(f.store.change_mark(&id).unwrap(), None);
}

/// An approval of revision N while revision N+1's checks run is still
/// accepted (N+1 is not on the review until they pass), but it does not mark
/// a draft ready: whoever drafted it did so for a revision that is checking.
#[tokio::test]
async fn approving_a_revision_while_a_newer_one_checks_leaves_the_draft_a_draft() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    let mut draft = pull_seven(&base);
    draft["draft"] = json!(true);
    gh_forge(&f, draft);
    let id = review_id(&f.submit_update(json!({})).await);
    // Revision 2's checks, under the review it revises, not settled.
    f.manager
        .checking()
        .begin(&id, "s1", "a-newer-candidate", vec!["true".into()]);
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(!gh.contains("pr ready"), "{gh}");
}

/// A review published before publication recorded the change it opened
/// finds it in the publication record, so it can still be resubmitted.
#[tokio::test]
async fn a_review_published_before_its_change_was_recorded_still_updates_it() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let review = f.store.get_review(&id).unwrap().unwrap();
    let publication = f.publication_id(&id);
    f.store
        .publication_begin(&tracon::store::PublicationBegin {
            id: &publication,
            review_id: &id,
            revision_id: None,
            candidate_id: &tracon::store::candidate_id(&review.head_sha, "work"),
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/renamed",
            head_sha: &review.head_sha,
            instance: "an-earlier-release",
        })
        .unwrap();
    f.store
        .publication_opened(&publication, "https://github.test/pull/1")
        .unwrap();
    assert!(f.store.begin_publish(&id, None).unwrap());
    assert!(f
        .store
        .finish_publish(&id, "t", "b", "https://github.test/pull/1", &review.target)
        .unwrap());
    f.forge_holds(&review.head_sha);
    let origin = f.dir.join("origin.git");
    sh(
        &f.dir,
        &format!(
            "git --git-dir={} branch feat/renamed feat/x",
            origin.display()
        ),
    );
    gh_forge(&f, pull_one("feat/renamed", &review.head_sha));

    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo later >> a.txt && git add -A && git commit -qm later",
    );
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    let resubmitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&resubmitted), id, "{resubmitted}");
    let target: tracon::review::publish::Target =
        serde_json::from_str(&f.store.get_review(&id).unwrap().unwrap().target).unwrap();
    assert_eq!(target.change.map(|c| c.number), Some(1));
    assert_eq!(target.branch, "feat/renamed");
}

/// A new review naming a change pushes to that change's branch, whatever
/// the worktree's branch is called; what it may replace is still only what
/// the change holds.
#[tokio::test]
async fn a_new_review_updates_a_change_on_another_branch() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    let origin = f.dir.join("origin.git");
    sh(
        &f.dir,
        &format!("git --git-dir={} branch feat/y main", origin.display()),
    );
    gh_forge(
        &f,
        json!({
            "html_url": "https://github.test/pull/7",
            "state": "open",
            "head": { "ref": "feat/y", "sha": base, "repo": { "full_name": "owner/name" } },
            "base": { "ref": "main" },
        }),
    );
    let id = review_id(&f.submit_update(json!({})).await);
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.branch, "feat/y");

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        sh_out(&origin, "git rev-parse refs/heads/feat/y"),
        review.head_sha
    );
    assert!(sh_out(&origin, "git branch --list feat/x").is_empty());
}

/// Work shown with `show_work` reaches the review its session submits, read
/// from the node's own snapshot and stored as an HTML bundle, and is marked
/// stale once the candidate moves past the commit it was shown at.
#[tokio::test]
async fn shown_work_is_on_the_review_until_the_candidate_moves() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::Path::new(&f.worktree);
    sh(
        worktree,
        "mkdir -p show/img && printf '<title>After</title><img src=img/a.png>' > show/index.html \
         && printf 'png' > show/img/a.png",
    );

    let shown = f
        .tool(
            "s1",
            "show_work",
            json!({
                "title": "The new screen",
                "markdown": "Before it said nothing; ![after](https://example.test/x.png) now it does.",
                "paths": ["show"],
                "entry": "show/index.html",
            }),
        )
        .await;
    assert_eq!(shown["format"], "html", "{shown}");
    assert_eq!(shown["files"], 2, "{shown}");
    let head = sh_out(worktree, "git rev-parse HEAD");
    assert_eq!(shown["head_sha"], head.as_str());
    assert!(f.event_kinds("s1").contains(&"work_shown".to_string()));

    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["shown_work"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{body}");
    assert_eq!(items[0]["stale"], false, "{body}");
    assert_eq!(items[0]["title"], "The new screen");
    let slug = items[0]["document_slug"].as_str().unwrap().to_string();
    assert!(slug.starts_with("shown-"), "{slug}");

    // The page is an ordinary HTML bundle: served only through the isolated
    // preview origin, with every file it loads beside it.
    let (status, doc) = f.call("GET", &format!("/api/docs/work/{slug}"), None).await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    assert_eq!(doc["format"], "html");
    assert_eq!(doc["entry_path"], "show/index.html");
    let mut paths: Vec<_> = doc["bundle_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    assert_eq!(paths, ["show/img/a.png", "show/index.html"]);

    // An agent cannot rewrite what it showed after the fact.
    let refused = f
        .tool(
            "s1",
            "doc_write",
            json!({ "slug": slug, "body": "# edited" }),
        )
        .await;
    assert!(
        refused["error"].to_string().contains("show_work"),
        "{refused}"
    );

    // The session carries it too, read against nothing.
    let (_, session) = f.call("GET", "/api/sessions/s1", None).await;
    assert_eq!(session["shown_work"].as_array().unwrap().len(), 1);

    // The agent keeps working and resubmits: what it showed is now about a
    // commit that is no longer the candidate.
    sh(
        worktree,
        "echo more >> a.txt && git add a.txt && git commit -qm later",
    );
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let items = body["shown_work"].as_array().unwrap();
    assert_eq!(items[0]["stale"], true, "{body}");
    assert!(
        items[0]["stale_reason"]
            .as_str()
            .unwrap()
            .contains(&head[..12]),
        "{body}"
    );

    // Shown again at the new commit, it is current, beside the stale one.
    let fresh = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "Again", "markdown": "Opened it again", "paths": ["show"], "review_id": id }),
        )
        .await;
    assert_eq!(fresh["format"], "files", "{fresh}");
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let stale: Vec<_> = body["shown_work"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["stale"].as_bool().unwrap())
        .collect();
    assert_eq!(stale, [true, false], "{body}");
}

/// A proposal is shown work labelled as one: attached to the review its
/// session submits like any other, with `proposal` set wherever it is read.
#[tokio::test]
async fn a_proposal_is_shown_on_the_review_labelled_as_one() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::Path::new(&f.worktree);
    sh(
        worktree,
        "mkdir -p propose && printf '<title>Two layouts</title><p>A or B</p>' > propose/index.html",
    );
    let shown = f
        .tool(
            "s1",
            "show_work",
            json!({
                "title": "Two layouts for the form",
                "paths": ["propose"],
                "entry": "propose/index.html",
                "proposal": true,
            }),
        )
        .await;
    assert_eq!(shown["format"], "html", "{shown}");
    assert_eq!(shown["proposal"], true, "{shown}");
    assert!(
        shown["note"].as_str().unwrap().contains("as a proposal"),
        "{shown}"
    );
    let plain = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "What I did", "markdown": "ran it", "paths": ["propose"] }),
        )
        .await;
    assert_eq!(plain["proposal"], false, "{plain}");
    let refused = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "x", "paths": ["propose"], "proposal": "yes" }),
        )
        .await;
    assert!(
        refused["error"].to_string().contains("true or false"),
        "{refused}"
    );

    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let labelled: Vec<_> = body["shown_work"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["title"].as_str().unwrap().to_string(),
                item["proposal"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        labelled,
        [
            ("Two layouts for the form".to_string(), true),
            ("What I did".to_string(), false),
        ],
        "{body}"
    );
    let (_, session) = f.call("GET", "/api/sessions/s1", None).await;
    assert_eq!(session["shown_work"][0]["proposal"], true, "{session}");
}

/// A plan session has built nothing yet: it is offered `show_work`, and what
/// it shows is a proposal, on the session, whether or not it says so.
#[tokio::test]
async fn a_plan_session_shows_proposals_only() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("p1", "n1", "work");
            r.repo_path = format!("workspace://s1-{}", test_name!());
            r.branch = "feat/x".into();
            r.harness_id = "claude".into();
            r.harness_version = "2.5.0".into();
            r.phase = "plan".into();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let worktree = std::path::Path::new(&f.worktree);
    sh(
        worktree,
        "mkdir -p propose && printf '<title>Flows</title>' > propose/flows.html",
    );
    let shown = f
        .tool(
            "p1",
            "show_work",
            json!({
                "title": "Three sign-up flows",
                "paths": ["propose"],
                "entry": "propose/flows.html",
            }),
        )
        .await;
    assert_eq!(shown["proposal"], true, "{shown}");
    assert_eq!(shown["format"], "html", "{shown}");
    let (_, session) = f.call("GET", "/api/sessions/p1", None).await;
    let items = session["shown_work"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{session}");
    assert_eq!(items[0]["proposal"], true, "{session}");
    assert_eq!(items[0]["title"], "Three sign-up flows", "{session}");

    let refused = f
        .tool(
            "p1",
            "show_work",
            json!({ "title": "x", "paths": ["propose"], "proposal": false }),
        )
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("what it shows is a proposal"),
        "{refused}"
    );
}

/// `submit_review`'s note is the operator's summary of the submission: the
/// review's `summary` at the commit it was submitted with, never shown work
/// and never the forge's text. It goes stale when the candidate moves, and a
/// resubmission's note replaces it.
#[tokio::test]
async fn a_submission_note_is_the_reviews_summary_at_the_submitted_commit() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::Path::new(&f.worktree);
    let head = sh_out(worktree, "git rev-parse HEAD");
    let mut args = f.submit_args();
    args["note"] = json!("Changed a.txt. Ran the tests; did not try it by hand.");
    let id = review_id(&f.tool("s1", "submit_review", args.clone()).await);

    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["shown_work"].as_array().unwrap().is_empty(), "{body}");
    let summary = &body["summary"];
    assert_eq!(summary["head_sha"], head.as_str(), "{body}");
    assert_eq!(summary["stale"], false, "{body}");
    assert!(summary["markdown"]
        .as_str()
        .unwrap()
        .contains("did not try it by hand"));
    assert!(!f.event_kinds("s1").contains(&"work_shown".to_string()));
    // The note is not the review's prose: the body stays the reviewers'.
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.body, "why");
    assert!(!review.body.contains("did not try"));
    let (_, session) = f.call("GET", "/api/sessions/s1", None).await;
    assert!(
        session["shown_work"].as_array().unwrap().is_empty(),
        "{session}"
    );

    // The same submission made again is answered with the same review, and
    // the note it already holds is not added twice.
    let again = f.tool("s1", "submit_review", args).await;
    assert_eq!(again["already_submitted"], true, "{again}");

    sh(
        worktree,
        "echo more >> a.txt && git add a.txt && git commit -qm later",
    );
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    let again = f.tool("s1", "submit_review", resubmit.clone()).await;
    assert_eq!(again["state"], "new", "{again}");
    // No new note: the old one stands, marked stale.
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(body["summary"]["stale"], true, "{body}");

    sh(
        worktree,
        "echo again >> a.txt && git add a.txt && git commit -qm again",
    );
    resubmit["note"] = json!("Now also handles the empty file.");
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(
        body["summary"]["markdown"], "Now also handles the empty file.",
        "{body}"
    );
    assert_eq!(body["summary"]["stale"], false, "{body}");
    assert!(body["shown_work"].as_array().unwrap().is_empty(), "{body}");

    let refused = f
        .tool("s1", "submit_review", {
            let mut args = f.submit_args();
            args["note"] = json!(["not", "markdown"]);
            args
        })
        .await;
    assert!(
        refused["error"].to_string().contains("note is a string"),
        "{refused}"
    );
    let refused = f
        .tool("s1", "submit_review", {
            let mut args = f.submit_args();
            args["note"] = json!("n".repeat(4_001));
            args
        })
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("note is 4,001 characters"),
        "{refused}"
    );
    let refused = f
        .tool("s1", "submit_review", {
            let mut args = f.submit_args();
            args["body"] = json!("b".repeat(1_501));
            args
        })
        .await;
    let error = refused["error"].to_string();
    assert!(
        error.contains("body is 1,501 characters") && error.contains("note"),
        "{refused}"
    );
}

/// Shown work is a capture of the change working: prose alone is refused,
/// and so is the change itself.
#[tokio::test]
async fn shown_work_needs_a_capture_not_prose_or_the_diff() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::Path::new(&f.worktree);
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);

    let refused = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "What I did", "markdown": "did it" }),
        )
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("show_work needs paths"),
        "{refused}"
    );
    // a.txt is what the review changes.
    let refused = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "The change", "paths": ["a.txt"], "review_id": id }),
        )
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("already shows the diff"),
        "{refused}"
    );
    sh(worktree, "git diff HEAD~1 > change.patch");
    let refused = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "The patch", "paths": ["change.patch"], "review_id": id }),
        )
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("already shows the diff"),
        "{refused}"
    );
    let refused = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "x", "markdown": "m".repeat(1_001), "paths": ["a.txt"] }),
        )
        .await;
    assert!(
        refused["error"]
            .to_string()
            .contains("a caption is at most 1,000"),
        "{refused}"
    );
    // A screenshot beside a changed file is a capture.
    sh(worktree, "printf png > shot.png");
    let shown = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "After", "markdown": "Ran it and took a screenshot.", "paths": ["shot.png", "a.txt"], "review_id": id }),
        )
        .await;
    assert_eq!(shown["format"], "files", "{shown}");
}

/// Plain files come back under a listing the node writes; nothing is read
/// from outside the workspace or from Git's own directory. (A workspace
/// holding a symbolic link is refused at export, before any of this; the
/// unit tests cover a link met here anyway.)
#[tokio::test]
async fn shown_files_are_listed_and_never_read_from_outside_the_workspace() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let worktree = std::path::Path::new(&f.worktree);
    sh(worktree, "mkdir -p out && echo report > out/report.txt");

    let shown = f
        .tool(
            "s1",
            "show_work",
            json!({ "title": "The report", "paths": ["out"] }),
        )
        .await;
    assert_eq!(shown["format"], "files", "{shown}");
    assert_eq!(shown["files"], 1, "{shown}");
    let (_, session) = f.call("GET", "/api/sessions/s1", None).await;
    let slug = session["shown_work"][0]["document_slug"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, doc) = f.call("GET", &format!("/api/docs/work/{slug}"), None).await;
    assert_eq!(doc["entry_path"], "tracon-shown.html", "{doc}");

    for (args, says) in [
        (json!({ "title": "x", "paths": ["../etc"] }), "relative"),
        (json!({ "title": "x", "paths": [".git/config"] }), "Git"),
        (json!({ "title": "x" }), "show_work needs paths"),
        (
            json!({ "title": "x", "paths": ["out"], "entry": "out/report.txt.html" }),
            "not one of the files",
        ),
    ] {
        let refused = f.tool("s1", "show_work", args.clone()).await;
        assert!(
            refused["error"].to_string().contains(says),
            "{args}: {refused}"
        );
    }
}

/// A review is shown work by whoever submitted it, and by no one else.
#[tokio::test]
async fn work_cannot_be_shown_on_another_sessions_review() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("s2", "n1", "work");
            r.repo_path = format!("workspace://s1-{}", test_name!());
            r.branch = "feat/x".into();
            r.harness_id = "claude".into();
            r.harness_version = "2.5.0".into();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let refused = f
        .tool(
            "s2",
            "show_work",
            json!({ "title": "x", "paths": ["a.txt"], "review_id": id }),
        )
        .await;
    assert!(
        refused["error"].to_string().contains("another session"),
        "{refused}"
    );
}

/// A harness the operator runs has no session snapshot: it shows work on a
/// review it submitted, read from that review's worktree, and nowhere else.
#[tokio::test]
async fn an_external_harness_shows_work_on_its_review_from_its_worktree() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    f.store
        .insert_session(&{
            let mut r = support::rows::session_row("ext", "n1", "work");
            r.harness_id = "external".into();
            r.repo_path = String::new();
            r.worktree_path = None;
            r.branch = String::new();
            r.started_mono_ms = Some(0);
            r
        })
        .unwrap();
    let id = f
        .submit_as(
            "ext",
            json!({
                "provider": "github", "project": "owner/name",
                "base": "main", "branch": "feat/x", "worktree": f.worktree
            }),
        )
        .await;
    sh(std::path::Path::new(&f.worktree), "echo notes > notes.txt");
    let access = tracon::mcp::SessionAccess {
        store: f.store.clone(),
        manager: f.manager.clone(),
    };
    let ctx = tracon::mcp::CallContext::external(Some("laptop".into()), "work", "n1");

    let refused = tracon::mcp::show::call(
        &access,
        &ctx,
        &json!({ "title": "x", "paths": ["notes.txt"] }),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("review_id"), "{refused}");

    let shown = tracon::mcp::show::call(
        &access,
        &ctx,
        &json!({ "title": "Notes", "paths": ["notes.txt"], "review_id": id }),
    )
    .await
    .unwrap();
    assert_eq!(shown["format"], "files", "{shown}");

    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let items = body["shown_work"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{body}");
    assert_eq!(items[0]["lane"], "laptop");
    assert_eq!(items[0]["stale"], false, "{body}");
    assert_eq!(items[0]["files"][0]["path"], "notes.txt");
}

/// A fresh submission of a commit already waiting for a verdict, with the
/// same words but another base, revises that review onto the new base while
/// no change is open for it.
#[tokio::test]
async fn a_retry_naming_another_base_retargets_the_waiting_review() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    sh(
        std::path::Path::new(&f.worktree),
        &format!(
            "git push -q {} main:refs/heads/release \
             && git update-ref refs/remotes/origin/release main",
            f.dir.join("origin.git").display()
        ),
    );
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);

    let mut args = f.submit_args();
    args["base"] = json!("release");
    let retargeted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&retargeted), id);
    assert_eq!(retargeted.get("already_submitted"), None, "{retargeted}");
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.state, "new");
    assert_eq!(review.base_ref, "release");
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.base, "release");
    assert_eq!(f.store.review_revisions(&id).unwrap().len(), 2);
    assert_eq!(f.store.open_reviews().unwrap().len(), 1);
}

/// The same retry for a review that updates an opened change is refused like
/// a resubmission naming it would be, and leaves the change's base alone.
#[tokio::test]
async fn a_retry_naming_another_base_cannot_move_an_opened_change() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    f.forge_holds(&base);
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.submit_update(json!({})).await);

    let refused = f.submit_update(json!({ "base": "release" })).await;
    assert!(
        refused["error"]
            .to_string()
            .contains("pull request 7, which merges into main"),
        "{refused}"
    );
    let review = f.store.get_review(&id).unwrap().unwrap();
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.base, "main");
    assert_eq!(f.store.review_revisions(&id).unwrap().len(), 1);
}

/// A retry naming the base the review already has, or none, is still the
/// same submission.
#[tokio::test]
async fn a_retry_with_the_same_or_no_base_is_already_submitted() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);

    let same = f.tool("s1", "submit_review", f.submit_args()).await;
    assert_eq!(review_id(&same), id);
    assert_eq!(same["already_submitted"], json!(true), "{same}");

    let mut args = f.submit_args();
    args.as_object_mut().unwrap().remove("base");
    let absent = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&absent), id);
    assert_eq!(absent["already_submitted"], json!(true), "{absent}");
    assert_eq!(f.store.review_revisions(&id).unwrap().len(), 1);
}

// ---- the operator's unsent words ----

/// Feedback left on one device is on the node, so a reconnect or another
/// device finds it intact; a save from a device that did not see the latest
/// one is refused with it; and a recorded verdict clears it.
#[tokio::test]
async fn a_review_draft_survives_a_reconnect_and_is_cleared_by_the_verdict() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap().id;
    let draft_uri = format!("/api/reviews/{id}/draft");

    let (status, empty) = f.call("GET", &draft_uri, None).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert!(empty["draft"].is_null());

    let (status, saved) = f
        .call(
            "PUT",
            &draft_uri,
            Some(json!({ "base_version": 0, "revision_id": revision,
                         "draft": { "reason": "handle the empty case", "title": "edited" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["version"], 1);

    // The other device, which loaded before that save, is told rather than
    // overwriting it.
    let (status, conflict) = f
        .call(
            "PUT",
            &draft_uri,
            Some(json!({ "base_version": 0, "draft": { "reason": "something else" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(
        conflict["draft"]["draft"]["reason"],
        "handle the empty case"
    );

    // A reconnect reads it back intact.
    let (_, held) = f.call("GET", &draft_uri, None).await;
    assert_eq!(held["draft"]["draft"]["reason"], "handle the empty case");
    assert_eq!(held["draft"]["revision_id"], json!(revision));
    assert_eq!(held["draft"]["version"], 1);

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "handle the empty case" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, after) = f.call("GET", &draft_uri, None).await;
    assert!(after["draft"].is_null(), "{after}");

    let (status, _) = f
        .call(
            "PUT",
            "/api/reviews/nope/draft",
            Some(json!({ "draft": {} })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// What a review says about publishing before anyone approves it: whether a
/// forge token is bound here, where to bind one, and never that the token may
/// push — only the forge knows that.
#[tokio::test]
async fn a_review_says_whether_a_forge_token_is_bound_before_approval() {
    state::isolate();
    let f = fixture(test_name!(), WITHOUT_GH).await;
    let id = f.submit().await;
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let readiness = &body["publication"]["readiness"];
    assert_eq!(readiness["ready"], false, "{readiness}");
    assert!(
        readiness["problem"]
            .as_str()
            .unwrap()
            .contains("no GitHub token"),
        "{readiness}"
    );
    assert!(
        readiness["settings"]
            .as_str()
            .unwrap()
            .ends_with("#connections"),
        "{readiness}"
    );
    assert!(body["publication"]["latest"].is_null(), "{body}");

    let f = fixture(&format!("{}-bound", test_name!()), WITH_GH).await;
    let id = f.submit().await;
    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let readiness = &body["publication"]["readiness"];
    assert_eq!(readiness["ready"], true, "{readiness}");
    assert!(
        readiness["note"]
            .as_str()
            .unwrap()
            .contains("GitHub hasn't been asked whether this channel's token can push"),
        "a bound token is not reported as permission: {readiness}"
    );
}

/// Refused before it spoke to the forge: that is a different outcome from
/// the forge refusing, and the operator is told which.
#[tokio::test]
async fn a_publication_refused_before_the_forge_is_reported_as_not_attempted() {
    state::isolate();
    let f = fixture(test_name!(), WITHOUT_GH).await;
    let id = f.submit().await;
    let (status, _) = f.approve(&id).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let latest = &body["publication"]["latest"];
    assert_eq!(latest["outcome"], "not_attempted", "{latest}");
    assert_eq!(latest["recoverable"], true, "{latest}");
    assert!(
        latest["remedy"]
            .as_str()
            .unwrap()
            .contains("Nothing reached"),
        "{latest}"
    );
}

/// A publication the forge did not keep is retried exactly as approved: the
/// operator's own title goes out again, nothing new is taken from the retry,
/// and the review is settled as published.
#[tokio::test]
async fn a_failed_publication_is_retried_as_it_was_approved() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let stub = f.dir.join("bin/git-remote-stub");
    let working = std::fs::read(&stub).unwrap();
    git_that_swallows_pushes(&f);
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "title": "the operator's title" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");

    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let latest = body["publication"]["latest"].clone();
    assert_eq!(latest["outcome"], "failed", "{latest}");
    assert_eq!(latest["recoverable"], true, "{latest}");

    std::fs::write(&stub, working).unwrap();
    f.forget_logs();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/publication/recover"),
            Some(json!({ "publication_id": latest["id"], "title": "smuggled" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gh = f.gh_log();
    assert!(gh.contains("the operator's title"), "{gh}");
    assert!(!gh.contains("smuggled"), "{gh}");
    assert_eq!(f.publication(&id).state, "opened");
    assert_eq!(f.store.get_review(&id).unwrap().unwrap().state, "approved");

    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/publication/recover"),
            Some(json!({ "publication_id": latest["id"] })),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a landed publication is not retried"
    );
}

/// An attempt whose outcome is unknown holds its claim, so approving again is
/// refused; the recovery action is the way out, and it looks at the forge
/// before repeating anything.
#[tokio::test]
async fn an_uncertain_publication_is_recovered_by_looking_first() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let review = f.store.get_review(&id).unwrap().unwrap();
    let head = review.head_sha.clone();
    let revision = f
        .store
        .latest_review_revision(&id)
        .unwrap()
        .map(|revision| revision.id);
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    let publication = f.publication_id(&id);
    f.store
        .publication_begin(&tracon::store::PublicationBegin {
            id: &publication,
            review_id: &id,
            revision_id: revision.as_deref(),
            candidate_id: &tracon::store::candidate_id(&head, "work"),
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/x",
            head_sha: &head,
            instance: "a-process-that-is-no-longer-running",
        })
        .unwrap();
    f.store.publication_pushed(&publication, &head).unwrap();
    f.store.publication_opening(&publication).unwrap();
    assert!(f.store.begin_publish(&id, revision.as_deref()).unwrap());
    std::fs::rename(f.dir.join("origin.git"), f.dir.join("origin.gone")).unwrap();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(f.publication(&id).state, "uncertain");
    let (status, _) = f.approve(&id).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "approving again is not how an unknown outcome is settled"
    );

    let (_, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let latest = &body["publication"]["latest"];
    assert_eq!(latest["outcome"], "uncertain", "{latest}");
    assert_eq!(latest["recoverable"], true, "{latest}");

    std::fs::rename(f.dir.join("origin.gone"), f.dir.join("origin.git")).unwrap();
    gh_that_lists(&f, "[]");
    f.forget_logs();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/publication/recover"),
            Some(json!({ "publication_id": publication })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !f.git_log().contains("push origin"),
        "the push that landed is not repeated: {}",
        f.git_log()
    );
    assert_eq!(f.publication(&id).state, "opened");
}

/// A resubmission after a failed attempt is new bytes: retrying the old
/// approval would publish something nobody approved, so it is refused.
#[tokio::test]
async fn a_retry_is_refused_once_a_newer_revision_arrives() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    git_that_swallows_pushes(&f);
    let (status, _) = f.approve(&id).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let publication = f.store.publications_for_review(&id).unwrap()[0].id.clone();
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(id);
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/publication/recover"),
            Some(json!({ "publication_id": publication })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("newer revision"),
        "{body}"
    );
}

// ---- a publication finished by hand ----

/// Reconcile the review's latest publication with the change the operator
/// names, from the node's own machine: it is an admin action.
async fn reconcile(f: &Fixture, id: &str, publication: &str, change: &str) -> (StatusCode, Value) {
    support::http::call_local(
        &f.app,
        "POST",
        &format!("/api/reviews/{id}/publication/reconcile"),
        Some(json!({ "publication_id": publication, "change": change })),
    )
    .await
}

/// A review stuck in `publishing` after its push, whose pull request the
/// operator opened by hand: named, checked against the forge, and settled as
/// published there, with the review now updating that change.
#[tokio::test]
async fn a_change_opened_by_hand_that_matches_the_push_settles_the_review() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    let revision = f
        .store
        .latest_review_revision(&id)
        .unwrap()
        .map(|revision| revision.id);
    // The branch reached the forge and then the attempt stopped, as it does
    // on a node with no forge CLI to open the change with.
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    let publication = f.publication_id(&id);
    f.store
        .publication_begin(&tracon::store::PublicationBegin {
            id: &publication,
            review_id: &id,
            revision_id: revision.as_deref(),
            candidate_id: &tracon::store::candidate_id(&head, "work"),
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/x",
            head_sha: &head,
            instance: "a-process-that-is-no-longer-running",
        })
        .unwrap();
    f.store.publication_pushed(&publication, &head).unwrap();
    f.store.publication_opening(&publication).unwrap();
    assert!(f.store.begin_publish(&id, revision.as_deref()).unwrap());
    assert_eq!(
        f.publication(&id).outcome(tracon::process::instance_id()),
        tracon::store::PublicationOutcome::Uncertain
    );
    gh_forge(&f, pull_seven(&head));
    f.forget_logs();

    let (status, body) = reconcile(&f, &id, &publication, "https://github.test/pull/7/").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.test/pull/7");
    let gh = f.gh_log();
    assert!(gh.contains("api -X GET repos/owner/name/pulls/7"), "{gh}");
    assert!(!gh.contains("pr create"), "nothing is opened: {gh}");
    assert!(
        !f.git_log().contains("push"),
        "nothing is pushed: {}",
        f.git_log()
    );

    let review = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(review.state, "approved");
    assert_eq!(
        review.publish_result.as_deref(),
        Some("https://github.test/pull/7")
    );
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert_eq!(target.change.map(|change| change.number), Some(7));
    let row = f.publication(&id);
    assert_eq!(row.state, "opened");
    assert_eq!(row.result.as_deref(), Some("https://github.test/pull/7"));
    let decisions = f.store.review_decisions(&id).unwrap();
    assert!(
        decisions.iter().any(|decision| decision
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("reconciled by the operator"))),
        "{decisions:?}"
    );
}

/// A change whose head is not the commit this publication pushed is not this
/// publication's, whatever the operator says: refused with what the forge
/// holds, and the review is left exactly as it was.
#[tokio::test]
async fn a_change_whose_head_is_not_the_pushed_commit_is_refused() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    git_that_swallows_pushes(&f);
    let (status, _) = f.approve(&id).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let before = f.store.get_review(&id).unwrap().unwrap();
    let publication = f.publication(&id);
    assert_eq!(publication.state, "failed");
    let elsewhere = "0123456789abcdef0123456789abcdef01234567";
    gh_forge(&f, pull_seven(elsewhere));

    let (status, body) = reconcile(&f, &id, &publication.id, "7").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("head is 01234567") && message.contains(&head[..8]),
        "{message}"
    );
    let after = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(after.state, before.state);
    assert_eq!(after.target, before.target, "no change is recorded");
    assert!(after.publish_result.is_none());
    assert_eq!(f.publication(&id).state, "failed");
}

/// Commits the operator reworded are remade, so the reviewed head is not
/// what such a publication would have pushed. Without a record of the push
/// there is nothing to hold a change to, even one at the agent's own
/// commits: refused before the forge is asked, and the review is left as
/// it was.
#[tokio::test]
async fn a_reworded_publication_that_never_recorded_its_push_is_refused() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    git_that_swallows_pushes(&f);
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": {
                "messages": { head.clone(): "feat: the operator's words" },
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let before = f.store.get_review(&id).unwrap().unwrap();
    let publication = f.publication(&id);
    assert_eq!(publication.state, "failed");
    assert!(publication.pushed_sha.is_none());
    gh_forge(&f, pull_seven(&head));
    f.forget_logs();

    let (status, body) = reconcile(&f, &id, &publication.id, "7").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("never recorded pushing the commits it reworded")
            && message.contains("retry the publication instead"),
        "{message}"
    );
    assert!(
        f.gh_log().is_empty(),
        "the forge is not asked: {}",
        f.gh_log()
    );
    let after = f.store.get_review(&id).unwrap().unwrap();
    assert_eq!(after.state, before.state);
    assert_eq!(after.target, before.target, "no change is recorded");
    assert!(after.publish_result.is_none());
    assert_eq!(f.publication(&id).state, "failed");
}

/// Only the node that owns a review can ask its forge about it; a peer
/// holding a mirror refuses rather than forwarding.
#[tokio::test]
async fn a_peer_refuses_to_reconcile_a_review_it_does_not_own() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let local = f.submit().await;
    let mut mirrored = f.store.get_review(&local).unwrap().unwrap();
    mirrored.id = uuid::Uuid::now_v7().to_string();
    mirrored.node_id = "peer-node".into();
    mirrored.state = "publishing".into();
    f.store.insert_review(&mirrored).unwrap();
    gh_forge(&f, pull_seven(&mirrored.head_sha));
    f.forget_logs();

    let (status, body) = reconcile(&f, &mirrored.id, "any", "7").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reconcile it on the node that owns it"),
        "{body}"
    );
    assert!(
        f.gh_log().is_empty(),
        "the forge is not asked: {}",
        f.gh_log()
    );
    assert_eq!(
        f.store.get_review(&mirrored.id).unwrap().unwrap().state,
        "publishing"
    );
}

// ---- what ships under the operator's name ----

fn squashing(c: &mut Config) {
    c.publish.commits = tracon::config::Commits::Squash;
}

/// Where the repository keeps its commits, `message` names nothing that
/// ships: the result says so, and the review stores no message (#1572).
#[tokio::test]
async fn a_message_under_keep_is_reported_unused_and_not_stored() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm 'wip: more'",
    );
    let mut args = f.submit_args();
    args["message"] = json!("fix(x): something");
    let submitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(submitted["ships"], "own", "{submitted}");
    assert_eq!(submitted["commit_message"], Value::Null, "{submitted}");
    assert!(
        submitted["message_unused"]
            .as_str()
            .is_some_and(|m| m.contains("ship as written") && m.contains("reword your commits")),
        "{submitted}"
    );
    let id = review_id(&submitted);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert_eq!(intent.forge.commit, None, "no message is kept under keep");
}

/// Under squash `message` is what ships, and nothing says it went unused.
#[tokio::test]
async fn a_message_under_squash_is_not_reported_unused() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let mut args = f.submit_args();
    args["message"] = json!("feat: the thing");
    let submitted = f.tool("s1", "submit_review", args).await;
    assert!(submitted.get("message_unused").is_none(), "{submitted}");
    assert_eq!(
        submitted["commit_message"], "feat: the thing",
        "{submitted}"
    );
}

/// By default the forge gets one commit holding exactly the reviewed tree,
/// carrying the message and on the branch the operator approved; the
/// agent's commits are listed beside the diff and go no further.
#[tokio::test]
async fn a_new_change_ships_one_commit_of_the_reviewed_tree_as_approved() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm 'wip: more'",
    );

    let mut args = f.submit_args();
    args["message"] = json!("feat: the thing\n\nsquashed from two commits");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let review = f.store.get_review(&id).unwrap().unwrap();
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    let subjects: Vec<_> = intent.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["work", "wip: more"]);
    assert_eq!(intent.squash_onto.as_deref(), Some(base.as_str()));
    assert_eq!(
        intent.forge.commit.as_deref(),
        Some("feat: the thing\n\nsquashed from two commits")
    );

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": {
                "commit": "feat: the operator's thing",
                "branch": "feat/operator-thing",
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let origin = f.dir.join("origin.git");
    let shipped = sh_out(&origin, "git rev-parse refs/heads/feat/operator-thing");
    assert_ne!(
        shipped, review.head_sha,
        "the agent's commits are not what ships"
    );
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {shipped}^{{tree}}")),
        sh_out(wt, &format!("git rev-parse {}^{{tree}}", review.head_sha)),
        "the reviewed tree is what ships"
    );
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {shipped}^")),
        base,
        "one commit, on the base"
    );
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%B {shipped}")),
        "feat: the operator's thing"
    );
    assert!(
        sh_out(&origin, "git branch --list feat/x").is_empty(),
        "nothing goes to the agent's branch"
    );
    assert!(
        f.gh_log().contains("--head feat/operator-thing"),
        "{}",
        f.gh_log()
    );
    let record = &f.store.publications_for_review(&id).unwrap()[0];
    assert_eq!(record.pushed_sha.as_deref(), Some(shipped.as_str()));
}

/// Sign the worktree's head in place and return the signed commit. No key
/// is needed: the header is a stand-in for an SSH signature (`%G?` would not
/// verify it), and publication never checks a signature, only whether the
/// commit is otherwise the one it would make.
fn sign_head(wt: &std::path::Path) -> String {
    sh(
        wt,
        "signed=$(git cat-file commit HEAD | awk '{ print } /^committer / && !done { \
         print \"gpgsig -----BEGIN SSH SIGNATURE-----\"; print \" c2lnbmVk\"; \
         print \" -----END SSH SIGNATURE-----\"; done = 1 }' \
         | git hash-object -t commit -w --stdin) && git reset -q --hard $signed",
    );
    sh_out(wt, "git rev-parse HEAD")
}

/// Whether the forge's copy of `sha` carries a signature.
fn signed_on_forge(f: &Fixture, sha: &str) -> bool {
    sh_out(
        &f.dir.join("origin.git"),
        &format!("git cat-file commit {sha}"),
    )
    .contains("gpgsig -----BEGIN SSH SIGNATURE-----")
}

/// What the review screen is given to say which commit ships: the message
/// that ships the agent's head as written, and its signed commits a new
/// commit would replace.
async fn shipping_shown(f: &Fixture, id: &str) -> (Value, Value) {
    let (status, body) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        body["intent"]["as_written"].clone(),
        body["intent"]["signed"].clone(),
    )
}

/// One signed commit whose message is the one approved is already what the
/// squash would make, so it ships as it is and keeps its signature (#551).
#[tokio::test]
async fn a_signed_commit_the_squash_would_remake_ships_with_its_signature() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let signed = sign_head(std::path::Path::new(&f.worktree));

    let mut args = f.submit_args();
    args["message"] = json!("work");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    assert_eq!(
        shipping_shown(&f, &id).await,
        (json!("work"), json!([signed])),
        "the screen can say the agent's own commit ships"
    );
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shipped = f.forge_branch();
    assert_eq!(shipped, signed, "the agent's own commit is what ships");
    assert!(signed_on_forge(&f, &shipped), "its signature is kept");
    let record = f.publication(&id);
    assert_eq!(record.pushed_sha.as_deref(), Some(signed.as_str()));
}

/// The operator's edit of the message at approval needs a new commit, which
/// carries no signature: what ships is not the agent's commit, and the
/// screen had what it needs to say so before the approval.
#[tokio::test]
async fn an_edited_message_ships_a_new_commit_without_the_signature() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let signed = sign_head(std::path::Path::new(&f.worktree));

    let mut args = f.submit_args();
    args["message"] = json!("work");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    assert_eq!(
        shipping_shown(&f, &id).await,
        (json!("work"), json!([signed]))
    );
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "commit": "work, said again" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shipped = f.forge_branch();
    assert_ne!(shipped, signed, "a new commit ships");
    assert!(!signed_on_forge(&f, &shipped), "and it is not signed");
    let record = f.publication(&id);
    assert_eq!(record.pushed_sha.as_deref(), Some(shipped.as_str()));
}

/// Two commits squash to a new one, and the screen is told no message would
/// ship the agent's head, and which signature the squash drops.
#[tokio::test]
async fn two_commits_squash_to_a_new_commit_the_screen_names() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let wt = std::path::Path::new(&f.worktree);
    let first = sh_out(wt, "git rev-parse HEAD");
    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm more",
    );
    let signed = sign_head(wt);

    let mut args = f.submit_args();
    args["message"] = json!("more");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let (as_written, dropped) = shipping_shown(&f, &id).await;
    assert!(
        as_written.is_null(),
        "no message ships the agent's head as written"
    );
    // The first commit is signed too where git signs every commit.
    assert!(
        dropped.as_array().unwrap().contains(&json!(signed)),
        "{dropped}"
    );
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shipped = f.forge_branch();
    assert!(shipped != signed && shipped != first, "a new commit ships");
    assert!(!signed_on_forge(&f, &shipped));
    let record = f.publication(&id);
    assert_eq!(record.pushed_sha.as_deref(), Some(shipped.as_str()));
}

/// A signed commit on top of what an existing change's branch holds is the
/// squash onto that branch, so it ships as written too.
#[tokio::test]
async fn a_signed_commit_on_the_change_head_ships_with_its_signature() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let wt = std::path::Path::new(&f.worktree);
    let mut args = f.submit_args();
    args["message"] = json!("work");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = f.forge_branch();
    assert_eq!(first, sh_out(wt, "git rev-parse HEAD"), "the agent's head");

    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    let signed = sign_head(wt);
    gh_forge(&f, pull_seven(&first));
    let id = review_id(&f.submit_update(json!({ "message": "second" })).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert_eq!(intent.squash_onto.as_deref(), Some(first.as_str()));
    assert_eq!(
        shipping_shown(&f, &id).await,
        (json!("second"), json!([signed])),
        "the commit already on the branch is not replaced"
    );

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.forge_branch(), signed);
    assert!(signed_on_forge(&f, &signed));
    let record = f.publication(&id);
    assert_eq!(record.pushed_sha.as_deref(), Some(signed.as_str()));
}

/// An attempt interrupted after it pushed the agent's signed commit finds
/// that commit on the forge when it resumes: the same choice, made again,
/// names the same commit, so nothing is pushed twice.
#[tokio::test]
async fn a_resumed_publication_finds_the_signed_commit_it_pushed() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let signed = sign_head(std::path::Path::new(&f.worktree));
    let mut args = f.submit_args();
    args["message"] = json!("work");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let review = f.store.get_review(&id).unwrap().unwrap();
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap().id;
    // The interrupted attempt pushed, then the node died before recording it.
    f.forge_holds(&signed);
    gh_that_lists(&f, "[]");
    let publication = f.publication_id(&id);
    f.store
        .publication_begin(&tracon::store::PublicationBegin {
            id: &publication,
            review_id: &id,
            revision_id: Some(&revision),
            candidate_id: &tracon::store::candidate_id(&review.head_sha, "work"),
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/x",
            head_sha: &review.head_sha,
            instance: "a-process-that-is-no-longer-running",
        })
        .unwrap();
    assert!(f.store.begin_publish(&id, Some(&revision)).unwrap());
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let git = f.git_log();
    assert!(git.contains("ls-remote"), "{git}");
    assert!(
        !git.contains("push origin"),
        "nothing is pushed again: {git}"
    );
    let record = f.publication(&id);
    assert_eq!(record.state, "opened");
    assert_eq!(record.pushed_sha.as_deref(), Some(signed.as_str()));
    assert!(signed_on_forge(&f, &signed));
}

/// A pull request's Markdown, the kind that must never become a commit body.
const MARKDOWN_BODY: &str = "## Why\n\nThe timestamps lost their mask.\n\n## Verification\n\n\
                             ```\njust check\n```\n\nGenerated with a tool";

/// With no `message`, the squash carries the agent's own message, so its one
/// signed commit on the base ships as written, and the submission says so
/// (#592).
#[tokio::test]
async fn with_no_message_the_agents_signed_commit_ships_as_written() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let signed = sign_head(std::path::Path::new(&f.worktree));

    let mut args = f.submit_args();
    args["title"] = json!("fix: the thing (KEY-1)");
    args["body"] = json!(MARKDOWN_BODY);
    let submitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(submitted["ships"], "own", "{submitted}");
    assert_eq!(submitted["commit_message"], "work", "{submitted}");
    assert_eq!(submitted["drops_signatures"], json!([]), "{submitted}");
    let id = review_id(&submitted);

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shipped = f.forge_branch();
    assert_eq!(shipped, signed, "the agent's own commit is what ships");
    assert!(signed_on_forge(&f, &shipped), "its signature is kept");
}

/// A change's description is prose for the forge. An update that adds one
/// commit onto a squash the agent never had ships a new commit, and with no
/// message that commit carries the agent's commit message, never the title
/// and the Markdown description (#592).
#[tokio::test]
async fn a_change_description_never_becomes_the_commit_message() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let mut args = f.submit_args();
    args["message"] = json!("feat: the first squash");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = f.forge_branch();

    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo more >> a.txt && git add -A \
         && git commit -q -m 'fix: write timestamps with a mask' -m 'The detail.'",
    );
    gh_forge(&f, pull_seven(&first));
    let updated = f
        .submit_update(json!({
            "title": "fix: the thing (KEY-1)",
            "body": MARKDOWN_BODY,
            "forge": { "description": { "title": "fix: described", "body": MARKDOWN_BODY } },
        }))
        .await;
    assert_eq!(updated["ships"], "new", "{updated}");
    let (status, body) = f.approve(&review_id(&updated)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let origin = f.dir.join("origin.git");
    let shipped = f.forge_branch();
    assert_eq!(
        sh_out(&origin, &format!("git rev-list --parents -n1 {shipped}")),
        format!("{shipped} {first}")
    );
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%B {shipped}")),
        "fix: write timestamps with a mask\n\nThe detail."
    );
}

/// Several commits squash to one whose message only the agent can write:
/// without `message` the submission is refused before the card reaches the
/// operator (#592).
#[tokio::test]
async fn several_commits_with_no_message_are_refused() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm more",
    );

    let refused = f.tool("s1", "submit_review", f.submit_args()).await;
    let error = refused["error"].to_string();
    assert!(error.contains("squashes 2 of your commits"), "{refused}");
    assert!(error.contains("pass `message`"), "{refused}");
    assert!(f.store.open_reviews().unwrap().is_empty());

    let mut args = f.submit_args();
    args["message"] = json!("feat: the thing");
    let submitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(submitted["ships"], "new", "{submitted}");
    assert_eq!(
        submitted["commit_message"], "feat: the thing",
        "{submitted}"
    );
}

/// The submission says which commit ships and which signatures a new one
/// drops, and a resubmission says it again, so the agent can change the
/// message before the operator decides (#592).
#[tokio::test]
async fn the_submission_and_its_resubmission_say_what_ships() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    gh_forge(&f, pull_seven(&f.base_sha()));
    let signed = sign_head(std::path::Path::new(&f.worktree));

    let mut args = f.submit_args();
    args["message"] = json!("work, said again");
    let submitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(submitted["ships"], "new", "{submitted}");
    assert_eq!(submitted["commit_message"], "work, said again");
    assert_eq!(submitted["drops_signatures"], json!([signed]));

    let mut resubmit = f.submit_args();
    resubmit["review_id"] = json!(review_id(&submitted));
    let again = f.tool("s1", "submit_review", resubmit).await;
    assert_eq!(again["state"], "new", "{again}");
    assert_eq!(again["ships"], "own", "{again}");
    assert_eq!(again["commit_message"], "work");
    assert_eq!(again["drops_signatures"], json!([]));
}

/// The next revision of a squashed change adds one more commit on top of
/// the squash, though the agent never had that commit.
#[tokio::test]
async fn an_update_to_a_squashed_change_squashes_onto_it() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = f.forge_branch();

    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    gh_forge(&f, pull_seven(&first));
    let updated = f.submit_update(json!({})).await;
    let id = review_id(&updated);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert!(!intent.rewrite, "adding to the squash replaces nothing");
    assert_eq!(intent.squash_onto.as_deref(), Some(first.as_str()));

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second = f.forge_branch();
    let origin = f.dir.join("origin.git");
    assert_eq!(
        sh_out(&origin, &format!("git rev-list --parents -n1 {second}")),
        format!("{second} {first}"),
        "one parent: the branch already has its base"
    );
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {second}^{{tree}}")),
        sh_out(wt, "git rev-parse HEAD^{tree}")
    );
}

/// `gh` bound to `work`, on a loopback forge that answers only `/user`, as
/// Ada: the account the authorship check reads. The token is this forge's own,
/// so no other test's cached identity answers for it.
async fn gh_as_ada() -> String {
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(|| async {
            axum::Json(json!({ "login": "ada", "id": 1, "name": "Ada" }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!(
        r#"
    [credentials.gh]
    channels = ["work"]
    [credentials.gh.env]
    GH_TOKEN = "brokered-token-{port}"
    GITHUB_API = "http://{addr}"
"#,
        port = addr.port()
    )
}

impl Fixture {
    /// What the review says about who its commits are by, as `submit_review`
    /// answered and as the review screen shows it, which must agree.
    async fn authorship(&self, submitted: &Value) -> Value {
        let id = review_id(submitted);
        let (status, body) = self.call("GET", &format!("/api/reviews/{id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["authorship"], submitted["authorship"], "{body}");
        assert!(submitted["authorship"].is_object(), "{submitted}");
        submitted["authorship"].clone()
    }
}

/// The change's branch holds a colleague's commit. Updating it, the review
/// names only the commit this submission adds, and re-authoring starts from
/// the change's head, so hers is never suggested for rewriting.
#[tokio::test]
async fn an_update_names_only_the_commits_it_adds_to_the_change() {
    state::isolate();
    let f = fixture(test_name!(), &gh_as_ada().await).await;
    let wt = std::path::Path::new(&f.worktree);
    // The fixture's commit is `t@e`'s: here, the colleague's.
    let change_head = sh_out(wt, "git rev-parse HEAD");
    f.forge_holds(&change_head);
    gh_forge(&f, pull_seven(&change_head));
    sh(
        wt,
        "echo mine >> a.txt && git add -A \
         && git -c user.email=ada@laptop.local -c user.name=Ada commit -qm mine",
    );
    let mine = sh_out(wt, "git rev-parse HEAD");

    let submitted = f.submit_update(json!({})).await;
    let authorship = f.authorship(&submitted).await;
    let wrong = authorship["misattributed"].as_array().unwrap();
    assert_eq!(wrong.len(), 1, "{authorship}");
    assert_eq!(wrong[0]["sha"], mine.as_str());
    let note = authorship["note"].as_str().unwrap();
    assert!(
        note.contains(&format!("--reset-author' {change_head}`")),
        "{note}"
    );
    assert!(!note.contains("origin/main"), "{note}");
}

/// The second revision of a squashed change: the branch holds the node's
/// squash, which the agent never had. The first revision's commits are not
/// judged again, and re-authoring starts from the revision the squash was
/// made from rather than the base.
#[tokio::test]
async fn a_squashed_change_judges_only_what_the_next_revision_adds() {
    state::isolate();
    let f = fixture_with(test_name!(), &gh_as_ada().await, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let first_revision = f.store.get_review(&id).unwrap().unwrap().head_sha;
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let squash = f.forge_branch();

    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    let second = sh_out(wt, "git rev-parse HEAD");
    gh_forge(&f, pull_seven(&squash));
    let submitted = f.submit_update(json!({})).await;
    let authorship = f.authorship(&submitted).await;
    let wrong = authorship["misattributed"].as_array().unwrap();
    assert_eq!(wrong.len(), 1, "{authorship}");
    assert_eq!(wrong[0]["sha"], second.as_str());
    let note = authorship["note"].as_str().unwrap();
    assert!(
        note.contains(&format!("--reset-author' {first_revision}`")),
        "{note}"
    );
    assert!(!note.contains("origin/main"), "{note}");
}

/// An update whose revision merged its base, as an agent does to resolve a
/// conflict, is squashed onto what the branch holds and keeps the base it
/// merged as a second parent, so the forge sees the base merged.
#[tokio::test]
async fn a_squashed_update_that_merged_its_base_keeps_it() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    gh_forge(&f, pull_seven(&base));
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = f.forge_branch();

    // The base moves on with a change the branch conflicts with.
    let host = f.dir.join("wt");
    sh(
        &host,
        "git checkout -q main && echo moved > a.txt && git add -A \
         && git commit -qm moved && git push -q origin main",
    );
    let moved = sh_out(&host, "git rev-parse main");
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        &format!(
            "git fetch -q {} main:refs/remotes/origin/main \
             && ! git merge -q origin/main 2>/dev/null; \
             echo resolved > a.txt && git add -A && git commit -qm 'merge main'",
            f.dir.join("origin.git").display()
        ),
    );
    gh_forge(&f, pull_seven(&first));
    let id = review_id(&f.submit_update(json!({})).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert_eq!(intent.squash_onto.as_deref(), Some(first.as_str()));
    assert_eq!(intent.squash_merges.as_deref(), Some(moved.as_str()));

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second = f.forge_branch();
    let origin = f.dir.join("origin.git");
    assert_eq!(
        sh_out(&origin, &format!("git rev-list --parents -n1 {second}")),
        format!("{second} {first} {moved}"),
    );
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {second}^{{tree}}")),
        sh_out(wt, "git rev-parse HEAD^{tree}")
    );
    assert_eq!(
        sh_out(&origin, &format!("git merge-base {second} main")),
        moved,
        "the change merges cleanly into its base"
    );
}

/// A message or branch that breaks the configured rules is refused when it
/// is submitted, and again when the operator edits it in.
#[tokio::test]
async fn a_message_that_breaks_the_rules_never_reaches_the_operator() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        squashing(c);
        c.publish.style = tracon::review::prose::Style::conventional();
    })
    .await;
    gh_forge(&f, pull_seven(&f.base_sha()));

    let mut args = f.submit_args();
    args["message"] = json!("Added PROJ-7 thing");
    let refused = f.tool("s1", "submit_review", args).await.to_string();
    assert!(refused.contains("commit rules"), "{refused}");
    assert!(refused.contains("PROJ-7"), "{refused}");
    assert!(f.store.open_reviews().unwrap().is_empty());

    let mut args = f.submit_args();
    args["message"] = json!("feat: add the thing");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "branch": "Feature_X" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("not lowercase"), "{body}");
}

/// Under `keep` the second commit of the worktree, by another author on
/// another date, so that what a rewrite must keep is not the defaults.
fn a_second_commit(f: &Fixture) {
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A \
         && GIT_AUTHOR_DATE='2001-02-03T04:05:06+0100' GIT_COMMITTER_DATE='2002-03-04T05:06:07+0200' \
            git commit -q --author 'Other <other@e>' -m second -m 'the second body'",
    );
}

/// What `rev` holds in `dir`: tree, author, author date, committer and
/// committer date.
fn identity(dir: &std::path::Path, rev: &str) -> String {
    sh_out(
        dir,
        &format!("git log -1 --date=raw --format='%T %an <%ae> %ad / %cn <%ce> %cd' {rev}"),
    )
}

/// Under `keep` the operator edits a commit's message on the review, and the
/// agent's commits ship with it: the same trees, authors and dates, the
/// edited message on the commit it was written for, every other message as
/// the agent wrote it.
#[tokio::test]
async fn edited_commit_messages_ship_with_the_agents_commits() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    a_second_commit(&f);
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert!(intent.squash_onto.is_none());
    let listed: Vec<_> = intent
        .commits
        .iter()
        .map(|c| (c.subject.as_str(), c.body.as_str()))
        .collect();
    assert_eq!(listed, [("work", ""), ("second", "the second body")]);
    let (first, second) = (intent.commits[0].sha.clone(), intent.commits[1].sha.clone());

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": {
                "messages": { first.clone(): "feat: the operator's words\n\nand why" },
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    let shipped = f.forge_branch();
    let chain = sh_out(&origin, &format!("git rev-list --reverse main..{shipped}"));
    let chain: Vec<_> = chain.lines().collect();
    assert_eq!(chain.len(), 2, "the agent's two commits, not a squash");
    assert_ne!(chain[0], first, "the edited commit is remade");
    assert_ne!(chain[1], second, "and so is what follows it");
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {}^", chain[0])),
        f.base_sha()
    );
    for (made, original) in chain.iter().zip([&first, &second]) {
        assert_eq!(
            identity(&origin, made),
            identity(wt, original),
            "the same tree, author, committer and dates"
        );
    }
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%B {}", chain[0])),
        "feat: the operator's words\n\nand why"
    );
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%B {}", chain[1])),
        sh_out(wt, &format!("git log -1 --format=%B {second}")),
        "a commit nobody edited keeps its message"
    );
    let record = &f.store.publications_for_review(&id).unwrap()[0];
    assert_eq!(record.pushed_sha.as_deref(), Some(shipped.as_str()));
}

/// An edited message is held to the repository's rules as a squash message
/// is, and must belong to one of the revision's commits.
#[tokio::test]
async fn an_edited_commit_message_that_breaks_the_rules_is_refused() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.publish.style = tracon::review::prose::Style {
            max_subject: 20,
            ..Default::default()
        };
    })
    .await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    let sha = intent.commits[0].sha.clone();

    for (messages, says) in [
        (
            json!({ sha.clone(): "a subject well past twenty characters" }),
            "the limit is 20",
        ),
        (json!({ sha.clone(): "  \n" }), "no subject line"),
        (
            json!({ "0123456789abcdef": "short" }),
            "not one of this revision's commits",
        ),
    ] {
        let (status, body) = f
            .call(
                "POST",
                &format!("/api/reviews/{id}/verdict"),
                Some(json!({ "verdict": "approve", "outputs": { "messages": messages } })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(body.to_string().contains(says), "{says}: {body}");
    }
    assert!(
        sh_out(&f.dir.join("origin.git"), "git branch --list feat/x").is_empty(),
        "nothing ships"
    );
}

/// An update adds to what the branch holds, so a commit already on it keeps
/// its message; one the update adds can be reworded.
#[tokio::test]
async fn an_update_rewords_only_commits_the_branch_does_not_hold() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let held = sh_out(std::path::Path::new(&f.worktree), "git rev-parse HEAD");
    f.forge_holds(&held);
    gh_forge(&f, pull_seven(&held));
    a_second_commit(&f);
    let id = review_id(&f.submit_update(json!({})).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    let added = intent.commits[1].sha.clone();

    let verdict = format!("/api/reviews/{id}/verdict");
    let approve = |messages: Value| {
        f.call(
            "POST",
            &verdict,
            Some(json!({ "verdict": "approve", "outputs": { "messages": messages } })),
        )
    };
    let (status, body) = approve(json!({ held.clone(): "fix: too late" })).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    assert!(body.to_string().contains("already on feat/x"), "{body}");
    assert_eq!(f.forge_branch(), held, "nothing was pushed");

    let (status, body) = approve(json!({ added: "fix: just in time" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shipped = f.forge_branch();
    let origin = f.dir.join("origin.git");
    assert_eq!(
        sh_out(&origin, &format!("git rev-list --parents -n1 {shipped}")),
        format!("{shipped} {held}"),
        "added to what the branch holds"
    );
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%s {shipped}")),
        "fix: just in time"
    );
}

/// A rewrite is fixed by what was approved, so an attempt that did not
/// land and is retried makes the very same commits.
#[tokio::test]
async fn a_retried_publication_rewrites_to_the_same_commits() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    a_second_commit(&f);
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    let edited = json!({ intent.commits[1].sha.clone(): "fix: the second, reworded" });

    let stub = f.dir.join("bin/git-remote-stub");
    let pushing = std::fs::read(&stub).unwrap();
    git_that_swallows_pushes(&f);
    f.forget_logs();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "messages": edited } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let attempted = f
        .git_log()
        .lines()
        .find_map(|line| {
            let refspec = line.split("push origin ").nth(1)?;
            Some(refspec.split(':').next()?.to_string())
        })
        .expect("the first attempt pushed");
    assert_ne!(attempted, intent.commits[1].sha);

    std::fs::write(&stub, pushing).unwrap();
    let publication = f.store.publications_for_review(&id).unwrap()[0].id.clone();
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/publication/recover"),
            Some(json!({ "publication_id": publication })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.forge_branch(), attempted, "the same commits, made again");
    assert_eq!(
        sh_out(
            &f.dir.join("origin.git"),
            &format!("git log -1 --format=%s {attempted}")
        ),
        "fix: the second, reworded"
    );
}

// ---- what changed since the last verdict ----

/// A resubmission after a request for changes shows the diff since the
/// revision the operator decided on, and which files answered the feedback.
#[tokio::test]
async fn a_resubmission_shows_what_changed_since_the_last_verdict() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (_, first) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert!(first["since_reviewed"].is_null(), "nothing was decided yet");
    let reviewed = first["revision"]["id"].as_str().unwrap().to_string();

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "add the missing file" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    sh(
        std::path::Path::new(&f.worktree),
        "echo new > b.txt && git add -A && git commit -qm 'add b'",
    );
    let mut again = f.submit_args();
    again["review_id"] = json!(id);
    assert_eq!(f.tool("s1", "submit_review", again).await["state"], "new");

    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let since = &detail["since_reviewed"];
    assert_eq!(since["revision_id"], json!(reviewed), "{since}");
    assert!(since["unavailable"].is_null(), "{since}");
    let files: Vec<_> = since["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        files,
        ["b.txt"],
        "only what changed since, not the whole change"
    );
    assert!(since["diff"].as_str().unwrap().contains("+new"), "{since}");
    assert!(
        !detail["review"]["diff"].as_str().unwrap().is_empty(),
        "the full diff is still there beside it"
    );
    let response = &since["responses"][0];
    assert_eq!(response["reason"], "add the missing file");
    assert_eq!(response["answered_by"], detail["revision"]["id"]);
    assert_eq!(response["files"][0]["path"], "b.txt");
}

/// A session's workspace has no remote, so `submit_review` defaults its
/// provider and project to the session's own repository. The stored review
/// records what was filled in; an explicit pair wins; a lone value that
/// disagrees is refused rather than mixed; and with no repository to default
/// to, both stay required.
#[tokio::test]
async fn a_session_submission_defaults_to_its_own_repository() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let target = |id: &str| -> tracon::review::publish::Target {
        serde_json::from_str(&f.store.get_review(id).unwrap().unwrap().target).unwrap()
    };
    let bare = json!({ "title": "feat: the thing", "body": "why", "base": "main" });

    // No repository recorded for the session: required, as before.
    let v = f.tool("s1", "submit_review", bare.clone()).await;
    assert!(
        v["error"].to_string().contains("provider"),
        "nothing to default to: {v}"
    );

    f.on_forge("github.com/owner/name");
    // A lone value that disagrees with the session's repository.
    let mut lone = bare.clone();
    lone["project"] = json!("someone/else");
    let v = f.tool("s1", "submit_review", lone).await;
    assert!(
        v["error"]
            .to_string()
            .contains("this session's repository is github `owner/name`"),
        "{v}"
    );

    let v = f.tool("s1", "submit_review", bare.clone()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let recorded = target(&id);
    assert_eq!(
        (recorded.provider.as_str(), recorded.project.as_str()),
        ("github", "owner/name")
    );

    // A second commit, submitted as a new review with an explicit pair: the
    // pair wins over the session's repository.
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git add -A && git commit -qm second",
    );
    let mut explicit = bare.clone();
    explicit["provider"] = json!("github");
    explicit["project"] = json!("fork/name");
    let v = f.tool("s1", "submit_review", explicit).await;
    let other = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    assert_ne!(other, id);
    assert_eq!(target(&other).project, "fork/name");
}

/// An external harness has no session repository: `submit_review` without
/// provider and project is still refused, and still told they are required.
#[tokio::test]
async fn an_external_submission_still_names_its_repository() {
    state::isolate();
    // The workspace stands in for an external worktree, so it must be under
    // a root the external door accepts.
    let f = fixture_with(test_name!(), WITH_GH, |c| {
        c.external.repo_roots = vec![Config::state_dir()];
    })
    .await;
    f.on_forge("github.com/owner/name");
    let tools = &f.tools;
    let ctx = tracon::mcp::CallContext::external(None, "work", "n1");
    let refused = tools
        .call(
            &ctx,
            "submit_review",
            &json!({ "title": "t", "body": "b", "base": "main", "worktree": f.worktree }),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("provider"), "{refused}");
    let required = |ctx: &tracon::mcp::CallContext| {
        tools
            .list_offered(ctx)
            .into_iter()
            .find(|d| d["name"] == "submit_review")
            .unwrap()["inputSchema"]["required"]
            .clone()
    };
    assert_eq!(
        required(&ctx),
        json!(["title", "body", "provider", "project"])
    );
    assert_eq!(
        required(&tracon::mcp::CallContext::session("s1", "work", "n1")),
        json!(["title", "body"])
    );
}

/// The first commit of a brand-new repository, submitted to land on its base:
/// the forge has no branches yet, so the whole tree is the change, and
/// approval pushes the base itself — no pull request, since there is nothing
/// for one to merge into (#629).
#[tokio::test]
async fn the_first_commit_of_an_empty_repository_is_reviewed_whole_and_pushed_as_its_base() {
    state::isolate();
    let f = fixture_on_empty_origin(test_name!(), WITH_GH, |_| {}).await;
    let mut args = f.submit_args();
    args["branch"] = json!("main");
    let v = f.tool("s1", "submit_review", args).await;
    let id = review_id(&v);
    let review = f.store.get_review(&id).unwrap().unwrap();
    assert!(review.diff.contains("+first"), "{}", review.diff);
    assert_eq!((review.added, review.removed), (1, 0));
    let target: tracon::review::publish::Target = serde_json::from_str(&review.target).unwrap();
    assert!(target.initial, "{}", review.target);
    assert!(!target.direct, "{}", review.target);
    assert_eq!(
        (target.base.as_str(), target.branch.as_str()),
        ("main", "main")
    );
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    let subjects: Vec<_> = intent.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["feat: first commit"]);

    // A rename would push a branch with no base to merge into.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "branch": "feat/elsewhere" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("first commit"), "{body}");

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.com/owner/name/tree/main");
    let origin = f.dir.join("origin.git");
    assert_eq!(
        sh_out(&origin, "git rev-parse refs/heads/main"),
        review.head_sha
    );
    assert!(!f.gh_log().contains("pr create"), "{}", f.gh_log());
}

/// Under squash there is no base commit to squash onto, so a repository's
/// first commit ships as the agent wrote it.
#[tokio::test]
async fn the_first_commit_of_an_empty_repository_ships_as_written_under_squash() {
    state::isolate();
    let f = fixture_on_empty_origin(test_name!(), WITH_GH, squashing).await;
    let mut args = f.submit_args();
    args["branch"] = json!("main");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    let revision = f.store.latest_review_revision(&id).unwrap().unwrap();
    let intent = tracon::authority::revision_intent(&f.store, Some(&revision.id)).unwrap();
    assert_eq!(intent.squash_onto, None);

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_eq!(
        sh_out(&f.dir.join("origin.git"), "git rev-parse refs/heads/main"),
        head
    );
}

/// A change into a base the forge does not have yet cannot be opened, so it
/// is refused at submit with what is missing and how to make it, rather than
/// failing on Git's own words or after the operator approved.
#[tokio::test]
async fn a_change_into_the_base_of_an_empty_repository_is_refused_at_submit() {
    state::isolate();
    let f = fixture_on_empty_origin(test_name!(), WITH_GH, |_| {}).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let error = v["error"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(error.contains("origin has no main yet"), "{error}");
    assert!(error.contains("Push an initial commit to main"), "{error}");
    assert!(!error.contains("ambiguous argument"), "{error}");
    assert!(f.store.open_reviews().unwrap().is_empty());
}

/// A first commit is reviewed against nothing. If the forge gained its base
/// after the submit, even one the reviewed head builds on, pushing would land
/// on a base the operator never saw, so publication refuses.
#[tokio::test]
async fn a_first_commit_is_not_pushed_over_a_base_the_forge_gained_since() {
    state::isolate();
    let f = fixture_on_empty_origin(test_name!(), WITH_GH, |_| {}).await;
    let wt = std::path::Path::new(&f.worktree);
    sh(
        wt,
        "echo second >> a.txt && git add -A && git commit -qm 'feat: second commit'",
    );
    let mut args = f.submit_args();
    args["branch"] = json!("main");
    let id = review_id(&f.tool("s1", "submit_review", args).await);
    sh(
        wt,
        &format!(
            "git push -q {} HEAD~1:refs/heads/main",
            f.dir.join("origin.git").display()
        ),
    );
    let theirs = sh_out(wt, "git rev-parse HEAD~1");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("not the repository's first commit any more"),
        "{body}"
    );
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    assert_eq!(
        sh_out(&f.dir.join("origin.git"), "git rev-parse refs/heads/main"),
        theirs
    );
}

// ---- pushing straight to the base ----

/// Submit the fixture's work with `branch` equal to `base`: a push straight
/// to `main`.
async fn submit_direct(f: &Fixture, extra: Value) -> Value {
    let mut args = f.submit_args();
    args["branch"] = json!("main");
    for (key, value) in extra.as_object().unwrap() {
        args[key] = value.clone();
    }
    f.tool("s1", "submit_review", args).await
}

fn target_of(f: &Fixture, id: &str) -> tracon::review::publish::Target {
    serde_json::from_str(&f.store.get_review(id).unwrap().unwrap().target).unwrap()
}

/// A `gh` whose REST calls answer what protects `main`: `rules.json` for its
/// rulesets and `classic.json` for its classic protection, or GitHub's 404
/// when the test wrote none.
fn gh_protecting(f: &Fixture, rules: Value, classic: Option<Value>) {
    std::fs::write(f.dir.join("rules.json"), rules.to_string()).unwrap();
    if let Some(classic) = classic {
        std::fs::write(f.dir.join("classic.json"), classic.to_string()).unwrap();
    }
    std::fs::write(
        f.dir.join("bin/gh"),
        "#!/bin/sh\n\
         d=\"$(dirname \"$0\")/..\"\n\
         { echo \"ARGS: $*\"; echo \"GH_TOKEN=$GH_TOKEN\"; } >> \"$d/gh.log\"\n\
         case \"$1 $3 $4\" in\n\
         'api GET repos/owner/name/rules/branches/main') cat \"$d/rules.json\" ;;\n\
         'api GET repos/owner/name/branches/main/protection')\n\
         if [ -f \"$d/classic.json\" ]; then cat \"$d/classic.json\";\n\
         else echo 'gh: Branch not protected (HTTP 404)' >&2; exit 1; fi ;;\n\
         *) echo https://github.test/pull/1 ;;\n\
         esac\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.dir.join("bin/gh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
}

/// A review whose branch is its base fast-forwards the base to the approved
/// squash commit, carrying the approved message, and opens no change (#935).
#[tokio::test]
async fn a_review_on_its_base_fast_forwards_it_to_the_approved_squash_and_opens_no_change() {
    state::isolate();
    let f = fixture_with(test_name!(), WITH_GH, squashing).await;
    let base = f.base_sha();
    let v = submit_direct(&f, json!({ "message": "feat: straight to main" })).await;
    let id = review_id(&v);
    assert_eq!(v["direct"]["base"], "main", "{v}");
    assert_eq!(v["direct"]["from"], json!(base), "{v}");
    let target = target_of(&f, &id);
    assert!(target.direct && !target.initial, "{target:?}");
    assert_eq!(intent(&f, &id).lease.as_deref(), Some(base.as_str()));
    assert_eq!(intent(&f, &id).squash_onto.as_deref(), Some(base.as_str()));

    // A rename would turn the push into a change nobody asked for.
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "approve", "outputs": { "branch": "feat/elsewhere" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("straight to main"), "{body}");

    f.forget_logs();
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["published"], "https://github.com/owner/name/tree/main");
    let origin = f.dir.join("origin.git");
    let pushed = sh_out(&origin, "git rev-parse refs/heads/main");
    assert_eq!(
        sh_out(&origin, &format!("git log -1 --format=%P%n%B {pushed}")),
        format!("{base}\nfeat: straight to main")
    );
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    assert_eq!(
        sh_out(&origin, &format!("git rev-parse {pushed}^{{tree}}")),
        sh_out(
            std::path::Path::new(&f.worktree),
            &format!("git rev-parse {head}^{{tree}}")
        )
    );
    assert!(!f.gh_log().contains("pr create"), "{}", f.gh_log());
    assert!(!f.git_log().contains("--force"), "{}", f.git_log());
    assert!(sh_out(&origin, "git branch --list feat/x").is_empty());
}

/// The base moved between submit and approval: nothing is pushed, and the
/// operator is told to have it rebased.
#[tokio::test]
async fn a_direct_push_onto_a_base_that_moved_since_review_is_refused() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&submit_direct(&f, json!({})).await);
    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    sh(
        wt,
        &format!(
            "git checkout -q -b other main && echo other > b.txt && git add -A \
             && git commit -qm other && git push -q {} other:refs/heads/main \
             && git checkout -q feat/x",
            origin.display()
        ),
    );
    let theirs = sh_out(&origin, "git rev-parse refs/heads/main");
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&format!("main moved to {}", &theirs[..8]))
            && message.contains("fetch, rebase and submit again"),
        "{body}"
    );
    assert!(!f.git_log().contains("push origin"), "{}", f.git_log());
    assert_eq!(sh_out(&origin, "git rev-parse refs/heads/main"), theirs);
}

/// Under `keep` the agent's commits are what lands on the base; a
/// resubmission under the same review pushes the next revision the same
/// way, and a rewrite of the base is refused at submit.
#[tokio::test]
async fn a_direct_push_keeps_the_agents_commits_and_a_resubmission_pushes_again() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let wt = std::path::Path::new(&f.worktree);
    let origin = f.dir.join("origin.git");
    let id = review_id(&submit_direct(&f, json!({})).await);
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = sh_out(wt, "git rev-parse HEAD");
    assert_eq!(sh_out(&origin, "git rev-parse refs/heads/main"), first);

    // What a fetch would bring back.
    sh(
        wt,
        &format!(
            "git update-ref refs/remotes/origin/main {first} \
             && echo again >> a.txt && git add -A && git commit -qm again"
        ),
    );
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    let resubmitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&resubmitted), id, "{resubmitted}");
    assert!(target_of(&f, &id).direct);
    assert_eq!(intent(&f, &id).lease.as_deref(), Some(first.as_str()));
    f.forget_logs();
    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        sh_out(&origin, "git rev-parse refs/heads/main"),
        sh_out(wt, "git rev-parse HEAD")
    );
    assert!(!f.gh_log().contains("pr create"), "{}", f.gh_log());

    sh(wt, "git commit -q --amend -m 'again, amended'");
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    args["rewrite"] = json!(true);
    let refused = f.tool("s1", "submit_review", args).await;
    let error = refused["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{refused}"));
    assert!(error.contains("never rewritten"), "{error}");
}

/// A direct push names no change: a submit asking for both is refused.
#[tokio::test]
async fn a_direct_push_cannot_also_update_a_change() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let refused = submit_direct(&f, json!({ "change": 7 })).await;
    let error = refused["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{refused}"));
    assert!(error.contains("opens no change"), "{error}");
    assert!(f.store.open_reviews().unwrap().is_empty());
}

/// On by default, the warning is on the target the page, the card and the
/// notification read; `[publish] warn_direct = false` turns it off, and the
/// target is still named plainly as direct.
#[tokio::test]
async fn a_direct_push_is_warned_of_unless_warn_direct_is_off() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&submit_direct(&f, json!({})).await);
    assert!(target_of(&f, &id).warn_direct);

    let quiet = fixture_with(&format!("{}-quiet", test_name!()), WITH_GH, |c| {
        c.publish.warn_direct = false
    })
    .await;
    let id = review_id(&submit_direct(&quiet, json!({})).await);
    let target = target_of(&quiet, &id);
    assert!(target.direct && !target.warn_direct, "{target:?}");

    // A review that opens a change is never warned of.
    let id = f.submit().await;
    let target = target_of(&f, &id);
    assert!(!target.direct && !target.warn_direct, "{target:?}");
}

/// What protects the base is read at submit and again when the review opens:
/// a pull request required is shown as a push that will be rejected, and a
/// lookup that fails says protection is unknown, with its reason. Submit is
/// refused for neither.
#[tokio::test]
async fn the_bases_protection_is_shown_before_approval() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    gh_protecting(
        &f,
        json!([
            { "type": "pull_request", "parameters": {} },
            { "type": "required_status_checks", "parameters": { "required_status_checks": [
                { "context": "title" }, { "context": "spa" }
            ] } },
        ]),
        None,
    );
    let v = submit_direct(&f, json!({})).await;
    let id = review_id(&v);
    let rejects = "main requires a pull request; this push will be rejected. Resubmit on a \
                   branch to open a change.";
    assert_eq!(v["direct"]["protection"]["rejects"], rejects, "{v}");
    let protection = intent(&f, &id).protection.unwrap();
    assert_eq!(
        protection.found,
        ["requires a pull request", "required checks spa, title"]
    );
    // The page opens without asking the forge, and says there is more to ask.
    let (status, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(detail["protection"].is_null(), "{detail}");
    assert_eq!(detail["forge_pending"], true, "{detail}");
    let (status, forge) = f
        .call("GET", &format!("/api/reviews/{id}/forge"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{forge}");
    assert_eq!(forge["protection"]["rejects"], rejects, "{forge}");

    // The stub `gh` answers anything else with a URL, not JSON.
    let unknown = fixture(&format!("{}-unknown", test_name!()), WITH_GH).await;
    let id = review_id(&submit_direct(&unknown, json!({})).await);
    let reason = intent(&unknown, &id).protection.unwrap().unknown;
    assert!(
        reason.as_deref().is_some_and(|r| r.contains("not JSON")),
        "{reason:?}"
    );
    let (_, forge) = unknown
        .call("GET", &format!("/api/reviews/{id}/forge"), None)
        .await;
    assert!(forge["protection"]["unknown"].is_string(), "{forge}");
}

/// A forge that refuses the push says why in the publication error, and
/// nothing is recorded as published: no retry, no way around it.
#[tokio::test]
async fn a_rejected_direct_push_surfaces_the_forges_message_and_publishes_nothing() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&submit_direct(&f, json!({})).await);
    let origin = f.dir.join("origin.git");
    let base = sh_out(&origin, "git rev-parse refs/heads/main");
    let hook = origin.join("hooks/pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho 'GH006: Protected branch update failed for refs/heads/main.' >&2\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.forget_logs();

    let (status, body) = f.approve(&id).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("GH006: Protected branch update failed"),
        "{body}"
    );
    assert_eq!(
        f.git_log().matches("push origin").count(),
        1,
        "{}",
        f.git_log()
    );
    assert!(!f.git_log().contains("--force"), "{}", f.git_log());
    assert_eq!(sh_out(&origin, "git rev-parse refs/heads/main"), base);
    let record = f.publication(&id);
    assert_eq!(record.state, "failed");
    assert!(record.pushed_sha.is_none() && record.result.is_none());
    assert_ne!(f.store.get_review(&id).unwrap().unwrap().state, "approved");
}

// ---- each publication step, as it runs (#1040) ----

/// Every `publication` frame the bus carried for `id`'s publication, in the
/// order it carried them.
fn publication_frames(
    rx: &mut tokio::sync::broadcast::Receiver<tracon::stream::Frame>,
    id: &str,
) -> Vec<Value> {
    let mut frames = Vec::new();
    while let Ok(frame) = rx.try_recv() {
        if let tracon::stream::Frame::Publication(progress) = frame {
            if progress["review_id"] == id {
                frames.push(progress);
            }
        }
    }
    frames
}

/// The steps the frames went through, each once, in the order they began.
fn steps_taken(frames: &[Value]) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    for frame in frames {
        if let Some(step) = frame["step"].as_str() {
            if steps.last().map(String::as_str) != Some(step) {
                steps.push(step.to_string());
            }
        }
    }
    steps
}

/// The steps the attempt said it would run, as it last said them.
fn steps_planned(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .rev()
        .find_map(|frame| frame["steps"].as_array().filter(|steps| !steps.is_empty()))
        .map(|steps| {
            steps
                .iter()
                .map(|s| s.as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// A new pull request is pushed, the push confirmed, the change opened and
/// the publication published, in that order, each told on the stream as it
/// begins; the review then reads the same steps back from the record.
#[tokio::test]
async fn a_new_pull_request_tells_each_step_in_order_as_it_runs() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let mut rx = f.manager.bus().subscribe();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let frames = publication_frames(&mut rx, &id);
    let planned = [
        "verifying",
        "inspecting_forge",
        "pushing",
        "confirming_push",
        "opening_change",
        "published",
    ];
    assert_eq!(steps_planned(&frames), planned, "{frames:?}");
    assert_eq!(steps_taken(&frames), planned, "{frames:?}");
    // Running until the last, published with its link at the end.
    let (last, running) = frames.split_last().unwrap();
    assert!(
        running.iter().all(|f| f["outcome"] == "in_progress"),
        "{frames:?}"
    );
    assert_eq!(last["outcome"], "published");
    assert_eq!(last["url"], "https://github.test/pull/1");

    let record = f.publication(&id);
    assert_eq!(record.step.as_deref(), Some("published"));
    assert_eq!(record.steps(), planned);
    assert!(record.step_started_ms.is_some());
}

/// A push straight to the base opens nothing, so no step says it does.
#[tokio::test]
async fn a_direct_push_plans_no_change_to_open() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&submit_direct(&f, json!({})).await);
    let mut rx = f.manager.bus().subscribe();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let frames = publication_frames(&mut rx, &id);
    let planned = [
        "verifying",
        "inspecting_forge",
        "pushing",
        "confirming_push",
        "published",
    ];
    assert_eq!(steps_planned(&frames), planned, "{frames:?}");
    assert_eq!(steps_taken(&frames), planned, "{frames:?}");
}

/// A forge that refuses to open the change stops the attempt at
/// `opening_change`, and the reason is beside that step on the stream, in the
/// record and on the review page's publication.
#[tokio::test]
async fn a_forge_that_refuses_the_change_stops_at_opening_it_with_the_reason() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    std::fs::write(
        f.dir.join("bin/gh"),
        "#!/bin/sh\n\
         echo \"ARGS: $*\" >> \"$(dirname \"$0\")/../gh.log\"\n\
         echo 'HTTP 422: a pull request needs a reviewer it cannot have' >&2\n\
         exit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.dir.join("bin/gh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let id = f.submit().await;
    let mut rx = f.manager.bus().subscribe();

    let (status, body) = f.approve(&id).await;
    assert_ne!(status, StatusCode::OK, "{body}");

    let frames = publication_frames(&mut rx, &id);
    assert_eq!(
        steps_taken(&frames).last().map(String::as_str),
        Some("opening_change"),
        "{frames:?}"
    );
    let last = frames.last().unwrap();
    assert_eq!(last["outcome"], "failed", "{last}");
    assert_eq!(last["step"], "opening_change", "{last}");
    assert!(
        last["reason"]
            .as_str()
            .is_some_and(|r| r.contains("needs a reviewer it cannot have")),
        "{last}"
    );

    let record = f.publication(&id);
    assert_eq!(record.state, "failed");
    assert_eq!(record.step.as_deref(), Some("opening_change"));
    let (status, page) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let latest = &page["publication"]["latest"];
    assert_eq!(latest["step"], "opening_change", "{latest}");
    assert_eq!(latest["outcome"], "failed", "{latest}");
    assert!(latest["steps"]
        .as_array()
        .unwrap()
        .contains(&json!("opening_change")));
}

/// A recovery whose push the earlier attempt confirmed plans no push: its
/// list starts past it.
#[tokio::test]
async fn a_resumed_publication_after_a_confirmed_push_plans_no_second_push() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = f.submit().await;
    let head = f.store.get_review(&id).unwrap().unwrap().head_sha;
    sh(
        &f.dir.join("wt"),
        &format!("git push -q origin {head}:refs/heads/feat/x"),
    );
    gh_that_lists(&f, "[]");
    f.interrupted_attempt(&id, "opening", Some(&head));
    let mut rx = f.manager.bus().subscribe();

    let (status, body) = f.approve(&id).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let frames = publication_frames(&mut rx, &id);
    let planned = [
        "verifying",
        "inspecting_forge",
        "opening_change",
        "published",
    ];
    assert_eq!(steps_planned(&frames), planned, "{frames:?}");
    assert_eq!(steps_taken(&frames), planned, "{frames:?}");
}

/// Feedback is a set of threads, each bound to the revision it was written
/// on and, unless general, to a path and a side. They reach the agent with
/// the request for changes, beside an edited patch, and outlive the
/// resubmission: the agent says which it addressed, a line thread whose
/// lines the new revision rewrote reads outdated there without moving, and
/// the operator replies to, resolves and reopens them.
#[tokio::test]
async fn review_threads_are_answered_point_by_point_across_a_resubmission() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let first = detail["revision"]["id"].as_str().unwrap().to_string();
    assert_eq!(detail["threads"], json!([]), "{detail}");

    let open = |body: Value| {
        let f = &f;
        let id = id.clone();
        async move {
            f.call("POST", &format!("/api/reviews/{id}/threads"), Some(body))
                .await
        }
    };
    // a.txt is `base` then the added `change`, line 2 on the new side.
    let (status, body) = open(json!({
        "kind": "line", "path": "a.txt", "side": "new", "start_line": 2,
        "body": "call it what it is", "revision_id": first,
    }))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = open(json!({
        "kind": "line", "path": "a.txt", "start_line": 1, "end_line": 1, "body": "keep this",
    }))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) =
        open(json!({ "kind": "file", "path": "a.txt", "body": "tidy the file" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = open(json!({ "kind": "general", "body": "say why in the body" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Anchored only where this revision's diff shows something.
    for refused in [
        json!({ "kind": "line", "path": "a.txt", "start_line": 9, "body": "x" }),
        json!({ "kind": "line", "path": "b.txt", "start_line": 1, "body": "x" }),
        json!({ "kind": "file", "path": "a.txt", "body": "  " }),
        json!({ "kind": "general", "path": "a.txt", "body": "x" }),
    ] {
        let (status, body) = open(refused.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{refused}: {body}"
        );
    }
    let threads = body["threads"].as_array().unwrap().clone();
    assert_eq!(threads.len(), 4, "{body}");
    let thread = |kind: &str, line: Option<i64>| {
        threads
            .iter()
            .find(|t| t["kind"] == kind && t["start_line"].as_i64() == line)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (on_change, on_base) = (thread("line", Some(2)), thread("line", Some(1)));
    let (on_file, general) = (thread("file", None), thread("general", None));
    assert_eq!(threads[0]["revision_id"], first.as_str());
    assert_eq!(threads[0]["side"], "new");
    assert_eq!(threads[0]["lines"], "change");

    // Changes requested on the threads alone, beside an edited patch.
    let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n base\n-change\n+changed\n";
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "patch": patch })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let status = f.status_tool(&id).await;
    assert_eq!(status["state"], "changes_requested", "{status}");
    assert_eq!(status["patch"], patch);
    assert_eq!(status["notes"], tracon::http::api::THREADS_SAY);
    let told = status["threads"].as_array().unwrap();
    assert_eq!(told.len(), 4, "{status}");
    assert!(told
        .iter()
        .all(|t| t["state"] == "unresolved" && t["revision"] == 1));
    assert_eq!(told[0]["comments"][0]["author"], "operator");
    assert_eq!(told[0]["comments"][0]["body"], "call it what it is");
    let message = status["message"].as_str().unwrap();
    assert!(
        message.contains("git apply") && message.contains("`threads`"),
        "{message}"
    );

    // The agent rewrites line 2 and says so; a thread not on this review is refused.
    sh(
        std::path::Path::new(&f.worktree),
        "printf 'base\\nchanged\\n' > a.txt && git add -A && git commit -qm renamed",
    );
    let mut args = f.submit_args();
    args["review_id"] = json!(id);
    args["threads"] = json!([{ "id": "not-a-thread", "addressed": true }]);
    let refused = f.tool("s1", "submit_review", args.clone()).await;
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("not a thread on review")),
        "{refused}"
    );
    args["threads"] = json!([
        { "id": on_change, "addressed": true, "reply": "renamed it `changed`" },
        { "id": general, "reply": "the body says why already" },
    ]);
    let resubmitted = f.tool("s1", "submit_review", args).await;
    assert_eq!(review_id(&resubmitted), id, "{resubmitted}");

    let (_, detail) = f.call("GET", &format!("/api/reviews/{id}"), None).await;
    let second = detail["revision"]["id"].as_str().unwrap().to_string();
    assert_ne!(second, first);
    let read = |detail: &Value, thread: &str| {
        detail["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == thread)
            .unwrap()
            .clone()
    };
    let changed = read(&detail, &on_change);
    assert_eq!(changed["state"], "addressed", "{changed}");
    assert_eq!(changed["outdated"], true, "{changed}");
    assert_eq!(changed["addressed_revision"], 2);
    // Still where it was written: revision 1's line 2, which read `change`.
    assert_eq!(changed["revision_id"], first.as_str());
    assert_eq!(changed["start_line"], 2);
    assert_eq!(changed["lines"], "change");
    assert_eq!(changed["comments"][1]["author"], "agent");
    assert_eq!(changed["comments"][1]["revision"], 2);
    let base = read(&detail, &on_base);
    assert_eq!(
        (base["state"].clone(), base["outdated"].clone()),
        (json!("unresolved"), json!(false))
    );
    let file = read(&detail, &on_file);
    assert_eq!(file["state"], "outdated", "{file}");
    let said = read(&detail, &general);
    assert_eq!(said["state"], "unresolved");
    assert_eq!(said["comments"].as_array().unwrap().len(), 2);

    // The operator replies, resolves and reopens.
    let at = |thread: &str, what: &str| format!("/api/reviews/{id}/threads/{thread}/{what}");
    let (status, _) = f
        .call(
            "POST",
            &at(&general, "replies"),
            Some(json!({ "body": "fair enough" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = f.call("POST", &at(&general, "resolve"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read(&body, &general)["state"], "resolved");
    let (status, _) = f.call("POST", &at(&general, "resolve"), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = f.call("POST", &at(&on_change, "reopen"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read(&body, &on_change)["state"], "outdated");
    let (status, _) = f.call("POST", &at(&on_change, "reopen"), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = f.call("POST", &at(&on_change, "resolve"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read(&body, &on_change)["state"], "resolved");
    let (status, _) = f.call("POST", &at(&on_change, "reopen"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/threads/nope/resolve"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A new thread on the new revision is bound to it.
    let (status, body) = open(json!({
        "kind": "line", "path": "a.txt", "side": "new", "start_line": 2, "body": "now say why",
    }))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let newest = body["threads"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(newest["revision_id"], second.as_str());
    assert_eq!(newest["lines"], "changed");
    assert_eq!(newest["outdated"], false);

    // The next request for changes carries what is still open, not what was resolved.
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise", "reason": "nearly" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let status = f.status_tool(&id).await;
    let told = status["threads"].as_array().unwrap();
    assert_eq!(told.len(), 4, "{status}");
    assert!(told.iter().all(|t| t["id"] != general.as_str()));
    assert_eq!(status["notes"], "nearly");
    assert!(status["patch"].is_null());
}

/// Without a note and without an unresolved thread, a request for changes
/// still says nothing, and is refused as before.
#[tokio::test]
async fn a_request_for_changes_needs_a_note_or_an_unresolved_thread() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let id = review_id(&f.tool("s1", "submit_review", f.submit_args()).await);
    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/threads"),
            Some(json!({ "kind": "general", "body": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let thread = body["threads"][0]["id"].as_str().unwrap().to_string();
    f.call(
        "POST",
        &format!("/api/reviews/{id}/threads/{thread}/resolve"),
        None,
    )
    .await;
    let (status, _) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "revise" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // And threads are for a resubmission to answer, not a first submission.
    let mut args = f.submit_args();
    args["threads"] = json!([{ "id": thread, "addressed": true }]);
    let refused = f.tool("s1", "submit_review", args).await;
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("pass its review_id")),
        "{refused}"
    );
}

/// The review history lists a decided review, whose session being archived
/// does not hide it, and pages with `next`; it filters to external
/// submissions and refuses a state it does not list.
#[tokio::test]
async fn decided_reviews_are_listed_for_the_history_screen() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let v = f.tool("s1", "submit_review", f.submit_args()).await;
    let id = v["review_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let (status, body) = f.call("GET", "/api/reviews?state=decided", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reviews"], json!([]), "{body}");
    // Open, it is in the open view and in all, and found by what it says.
    let listed = |body: &Value| {
        body["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    for query in [
        "view=open",
        "view=all",
        "",
        "q=THE%20THING",
        "repo=owner/name",
        "view=open&channel=work",
    ] {
        let (status, body) = f.call("GET", &format!("/api/reviews?{query}"), None).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        assert_eq!(listed(&body), std::slice::from_ref(&id), "{query}: {body}");
        assert_eq!(body["reviews"][0]["decided_ms"], Value::Null, "{body}");
    }
    for query in ["view=published", "q=nothing-like-it", "repo=other/repo"] {
        let (_, body) = f.call("GET", &format!("/api/reviews?{query}"), None).await;
        assert_eq!(listed(&body), Vec::<String>::new(), "{query}: {body}");
    }
    let (status, body) = f.call("GET", "/api/reviews?view=later", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{id}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "not now" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.store.set_session_archived("s1", Some(1)).unwrap();

    let (status, body) = f.call("GET", "/api/reviews?state=decided", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = &body["reviews"][0];
    assert_eq!(row["id"], id, "{body}");
    assert_eq!(row["state"], "rejected", "{body}");
    assert_eq!(row["session_id"], "s1", "{body}");
    assert_eq!(row["channel"], "work", "{body}");
    assert_eq!(row["held_here"], true, "{body}");
    assert!(row["decided_ms"].as_i64().unwrap() > 0, "{body}");
    assert_eq!(body["next"], Value::Null, "{body}");

    let (_, body) = f
        .call("GET", "/api/reviews?state=decided&source=external", None)
        .await;
    assert_eq!(body["reviews"], json!([]), "{body}");
    let (_, body) = f
        .call("GET", "/api/reviews?state=decided&channel=personal", None)
        .await;
    assert_eq!(body["reviews"], json!([]), "{body}");
    let (status, body) = f.call("GET", "/api/reviews?state=new", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (_, body) = f.call("GET", "/api/reviews?view=open", None).await;
    assert_eq!(
        body["reviews"],
        json!([]),
        "decided, it is open no more: {body}"
    );
    let (status, body) = f.call("GET", "/api/reviews?before=nope", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// The submission of a review that publishes after `after`, at a new commit
/// of its own: a second submission at the dependency's commit would be its
/// resubmission instead.
async fn submit_after(f: &Fixture, after: &[&str]) -> Value {
    sh(
        std::path::Path::new(&f.worktree),
        "echo more >> a.txt && git commit -qam more",
    );
    let mut args = f.submit_args();
    args["after"] = json!(after);
    f.tool("s1", "submit_review", args).await
}

/// `submit_review`'s `after`: both reviews name each other on their pages,
/// the dependent's row and status carry it, and approval waits until the
/// dependency is approved, published and merged.
#[tokio::test]
async fn a_review_submitted_after_another_waits_for_its_merge_and_names_it_both_ways() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let first = f.submit().await;
    let v = submit_after(&f, &[&first]).await;
    let second = review_id(&v);
    assert_ne!(first, second);

    let (_, page) = f.call("GET", &format!("/api/reviews/{second}"), None).await;
    let after = &page["dependencies"]["after"];
    assert_eq!(after.as_array().unwrap().len(), 1, "{page}");
    assert_eq!(after[0]["review_id"], first.as_str());
    assert_eq!(after[0]["title"], "feat: the thing");
    assert_eq!(after[0]["says"], "waiting on review");
    assert_eq!(after[0]["satisfied"], false);
    let (_, page) = f.call("GET", &format!("/api/reviews/{first}"), None).await;
    assert_eq!(
        page["dependencies"]["before"][0]["review_id"],
        second.as_str(),
        "{page}"
    );
    let (_, queue) = f.call("GET", "/api/queue", None).await;
    let row = queue["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == second.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["after"], json!([first]), "{row}");
    let status = f.status_tool(&second).await;
    assert_eq!(status["after"][0]["review_id"], first.as_str(), "{status}");
    assert_eq!(status["after"][0]["says"], "waiting on review");

    // Not before the first is decided.
    let (code, body) = f.approve(&second).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    let said = body["error"]["message"].as_str().unwrap();
    assert!(
        said.contains("waits on feat: the thing") && said.contains("waiting on review"),
        "{said}"
    );
    assert_ne!(
        f.store.get_review(&second).unwrap().unwrap().state,
        "approved"
    );

    // Approved and published, it waits on the merge. The first is approved
    // from its own commit, as its worktree would be then.
    let worktree = std::path::Path::new(&f.worktree);
    let head = sh_out(worktree, "git rev-parse HEAD");
    sh(worktree, "git reset -q --hard HEAD~1");
    let (code, body) = f.approve(&first).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, body) = f.approve(&second).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("waiting on merge"),
        "{body}"
    );
    // The page says so from what following last saw, and leaves the forge
    // to be asked on its own: the stub's answer is no state, so it stands.
    let (_, page) = f.call("GET", &format!("/api/reviews/{second}"), None).await;
    assert_eq!(
        page["dependencies"]["after"][0]["says"], "waiting on merge",
        "{page}"
    );
    assert_eq!(page["forge_pending"], true, "{page}");
    let (code, forge) = f
        .call("GET", &format!("/api/reviews/{second}/forge"), None)
        .await;
    assert_eq!(code, StatusCode::OK, "{forge}");
    assert_eq!(
        forge["dependencies"]["after"][0]["says"], "waiting on merge",
        "{forge}"
    );

    // Merged, it is satisfied, and the approval goes through.
    sh(worktree, &format!("git reset -q --hard {head}"));
    f.store
        .append_event(&tracon::store::NewEvent {
            session_id: "s1".into(),
            work_item_id: None,
            kind: "forge_follow".into(),
            ref_id: Some(f.publication_id(&first)),
            payload: json!({
                "review_id": first,
                "changes": ["merged"],
                "snapshot": { "state": "merged", "draft": false, "checks": {}, "comments": 0 },
            }),
            at_ms: now_ms(),
            mono_ms: 0,
        })
        .unwrap();
    let (_, page) = f.call("GET", &format!("/api/reviews/{second}"), None).await;
    assert_eq!(page["dependencies"]["after"][0]["says"], "merged", "{page}");
    assert_eq!(page["dependencies"]["after"][0]["satisfied"], true);
    assert_eq!(page["forge_pending"], false, "nothing left to ask: {page}");
    let (code, body) = f.approve(&second).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let approved = f.store.get_review(&second).unwrap().unwrap();
    assert_eq!(approved.state, "approved");
    assert_eq!(approved.verdict_reason, None);
}

/// Approving a review before what it publishes after is the operator's
/// call, made by saying why: the reason is kept as the verdict's.
#[tokio::test]
async fn a_review_approved_before_its_dependency_keeps_why_as_its_reason() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let first = f.submit().await;
    let second = review_id(&submit_after(&f, &[&first]).await);
    let (code, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{second}/verdict"),
            Some(json!({ "verdict": "approve", "reason": "Approved anyway: the fix cannot wait" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let approved = f.store.get_review(&second).unwrap().unwrap();
    assert_eq!(approved.state, "approved");
    assert_eq!(
        approved.verdict_reason.as_deref(),
        Some("Approved anyway: the fix cannot wait")
    );
    assert_eq!(f.store.get_review(&first).unwrap().unwrap().state, "new");
}

/// `after` names only reviews on the channel that may still land, and
/// never closes a cycle; each refusal comes before anything is captured.
#[tokio::test]
async fn after_refuses_an_unknown_review_a_rejected_one_and_a_cycle() {
    state::isolate();
    let f = fixture(test_name!(), WITH_GH).await;
    let first = f.submit().await;
    let second = review_id(&submit_after(&f, &[&first]).await);

    // The first resubmitted to publish after the second: a cycle.
    let mut args = f.submit_args();
    args["review_id"] = json!(first);
    args["after"] = json!([second]);
    let v = f.tool("s1", "submit_review", args).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("cycle"), "{v}");
    assert!(f.store.review_dependencies(&first).unwrap().is_empty());

    let v = submit_after(&f, &["no-such-review"]).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("no-such-review, which is no review on channel work"),
        "{v}"
    );

    let (code, body) = f
        .call(
            "POST",
            &format!("/api/reviews/{first}/verdict"),
            Some(json!({ "verdict": "reject", "reason": "superseded by the other" })),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let v = submit_after(&f, &[&first]).await;
    let err = v["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("was rejected (\"superseded by the other\")"),
        "{v}"
    );

    // A resubmission replaces the list; an empty one clears it.
    let mut args = f.submit_args();
    args["review_id"] = json!(second);
    args["after"] = json!([]);
    let v = f.tool("s1", "submit_review", args).await;
    assert!(v.get("error").is_none(), "{v}");
    assert!(f.store.review_dependencies(&second).unwrap().is_empty());
}
