use std::sync::Mutex;

use super::setup::image_name;
use super::*;
use crate::boundary::{Backend as _, ImageBuild, Presence};
use crate::driver::Boundary;

/// `container` from a script: images it holds by reference, a build that
/// fails or tags, and every call recorded.
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<Vec<String>>>,
    images: Mutex<Vec<String>>,
    fail_build: bool,
}

const DIGEST: &str = "sha256:36a445445dd5983c51e01199a464e5f92aca2e70a4904e0e21cbdfc7a7342568";

#[async_trait]
impl ContainerCli for Fake {
    async fn run(&self, args: &[String]) -> Result<String, CliError> {
        self.calls.lock().unwrap().push(args.to_vec());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["system", "status"] => Ok("apiserver is running".into()),
            ["builder", "status", ..] => {
                Ok(r#"[{"id":"buildkit","status":{"state":"running"}}]"#.into())
            }
            ["build", .., "-t", tag, _context] => match self.fail_build {
                true => Err(CliError::Failed(
                    "#5 ERROR: process did not complete".into(),
                )),
                false => {
                    self.images.lock().unwrap().push(tag.to_string());
                    Ok("#6 DONE 0.2s\n".into())
                }
            },
            ["image", "inspect", image] => {
                match self.images.lock().unwrap().contains(&image.to_string()) {
                    true => Ok(serde_json::json!([{
                        "configuration": {
                            "descriptor": {"digest": DIGEST, "size": 374},
                            "name": format!("docker.io/library/{image}")
                        }
                    }])
                    .to_string()),
                    false => Err(CliError::Failed(format!("Error: image not found: {image}"))),
                }
            }
            ["image", "tag", _, to] => {
                self.images.lock().unwrap().push(to.to_string());
                Ok(String::new())
            }
            ["image", "delete", image] => {
                self.images.lock().unwrap().retain(|held| held != image);
                Ok(String::new())
            }
            ["image", "list", "--format", "json"] => Ok(serde_json::Value::Array(
                self.images
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|name| {
                        serde_json::json!({"configuration": {
                            "name": name, "descriptor": {"digest": DIGEST}
                        }})
                    })
                    .collect(),
            )
            .to_string()),
            other => panic!("unexpected container {other:?}"),
        }
    }
}

fn backend(fake: Fake) -> (AppleDriver, Arc<Fake>) {
    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Apple;
    cfg.gateway.qa_proxy_port = 7423;
    let fake = Arc::new(fake);
    (
        AppleDriver::from_config_with_cli(
            &std::sync::Arc::new(cfg.clone()),
            &Ctx::default(),
            fake.clone(),
        ),
        fake,
    )
}

/// The node's boundary over `driver`, as `boundary::backend_for` makes it.
fn boundary(driver: &AppleDriver) -> Boundary {
    let ctx = Ctx::default();
    Boundary::new(&driver.cfg, Arc::new(driver.clone()), &ctx)
}

#[tokio::test]
async fn a_build_is_tagged_and_reported_by_digest() {
    let (b, fake) = backend(Fake::default());
    let dir = tempfile::tempdir().unwrap();
    let containerfile = dir.path().join("Containerfile");
    let labels = vec![("io.tracon.recipe".to_string(), "abc".to_string())];
    let built = b
        .build(ImageBuild {
            tag: "localhost:5000/tracon-repo-x:abc",
            containerfile: &containerfile,
            context: dir.path(),
            labels: &labels,
            timeout: std::time::Duration::from_secs(60),
        })
        .await
        .unwrap();
    assert_eq!(
        built.image,
        format!("localhost:5000/tracon-repo-x@{DIGEST}")
    );
    assert!(built.log_tail.contains("DONE"));
    let calls = fake.calls.lock().unwrap().clone();
    let containerfile = containerfile.to_string_lossy().into_owned();
    let context = dir.path().to_string_lossy().into_owned();
    // A running builder is someone else's to stop.
    assert!(!calls.iter().any(|c| c[0] == "builder" && c[1] == "stop"));
    let build = calls.iter().find(|c| c[0] == "build").unwrap();
    assert_eq!(
        *build,
        [
            "build",
            "--progress",
            "plain",
            "--label",
            "io.tracon.recipe=abc",
            "-f",
            containerfile.as_str(),
            "-t",
            "localhost:5000/tracon-repo-x:abc",
            context.as_str(),
        ]
    );
    // The digest reference is a tag of its own, which is what makes the
    // image runnable by it.
    let pinned = format!("localhost:5000/tracon-repo-x@{DIGEST}");
    assert!(calls.contains(&vec![
        "image".to_string(),
        "tag".into(),
        "localhost:5000/tracon-repo-x:abc".into(),
        pinned.clone(),
    ]));
    assert!(b.exists(&pinned).await);
    assert!(b.exists("localhost:5000/tracon-repo-x:abc").await);
    assert!(!b.exists("tracon-repo-y:abc").await);
    // `container` runs only on macOS; anywhere else nothing can say.
    let expected = match cfg!(target_os = "macos") {
        true => Presence::Absent,
        false => Presence::Unknown,
    };
    assert_eq!(b.presence("tracon-repo-y:abc").await, expected);
}

#[tokio::test]
async fn a_failed_build_keeps_its_log_and_blames_the_recipe() {
    let (b, _) = backend(Fake {
        fail_build: true,
        ..Fake::default()
    });
    let dir = tempfile::tempdir().unwrap();
    let failure = b
        .build(ImageBuild {
            tag: "tracon-repo-x:abc",
            containerfile: &dir.path().join("Containerfile"),
            context: dir.path(),
            labels: &[],
            timeout: std::time::Duration::from_secs(60),
        })
        .await
        .unwrap_err();
    assert!(failure.log_tail.contains("did not complete"), "{failure:?}");
    assert!(!failure.transient);
}

#[test]
fn a_reference_loses_its_tag_but_not_its_port() {
    assert_eq!(image_name("ubuntu:24.04"), "ubuntu");
    assert_eq!(image_name("localhost:5000/x"), "localhost:5000/x");
    assert_eq!(image_name("ghcr.io/a/b:1@sha256:00"), "ghcr.io/a/b:1");
}

/// The harness reaches the node at the sandbox's loopback: its proxies, its
/// state directory and the grant's proxy all say so.
#[test]
fn every_route_to_the_node_is_the_sandboxs_loopback() {
    let (b, _) = backend(Fake::default());
    assert_eq!(b.harness_host(), "127.0.0.1");
    let env = b.sandbox_env(crate::adapter::claude::ClaudeAdapter::ID);
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        get("HTTPS_PROXY"),
        format!("http://127.0.0.1:{}", b.cfg.gateway.proxy_port)
    );
    assert!(get("NO_PROXY").contains("127.0.0.1"));
    let layout = crate::adapter::layout(crate::adapter::claude::ClaudeAdapter::ID);
    if !layout.env.is_empty() {
        assert_eq!(get(layout.env), format!("/home/harness/{}", layout.dir));
    }
    let grant = boundary(&b)
        .egress_grant(crate::gateway::proxy::GrantSpec {
            client: "s-1".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(grant.server, "http://127.0.0.1:7423");
    let names: Vec<_> = crate::runner::tunnels::gateway_tunnels(&b.cfg)
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["gateway", "proxy", "egress"]);
}

/// Every volume is a tree the node keeps: imported, read back, copied and
/// removed without any runtime.
#[tokio::test]
async fn volumes_are_trees_in_the_files_store() {
    let (driver, fake) = backend(Fake::default());
    let b = boundary(&driver);
    let volume =
        crate::config::resource_name(&format!("ws-apple-{}", uuid::Uuid::now_v7().simple()));
    let source = tempfile::tempdir().unwrap();
    std::fs::write(source.path().join("a.txt"), "one").unwrap();
    b.import_volume(&volume, source.path()).await.unwrap();
    assert!(b.volume_exists(&volume).await);
    assert!(b
        .list_volumes()
        .await
        .unwrap()
        .iter()
        .any(|v| v.name == volume));

    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("copy");
    b.export_volume(&volume, &dest).await.unwrap();
    assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "one");

    let copy = format!("{volume}-copy");
    b.clone_volume(&volume, &copy).await.unwrap();
    assert!(b.volume_exists(&copy).await);
    for v in [&volume, &copy] {
        b.remove_volume(v).await.unwrap();
        assert!(!b.volume_exists(v).await);
    }
    assert!(fake.calls.lock().unwrap().is_empty(), "no runtime involved");
}

/// Removing one of this node's snapshots removes its tag too, and leaves a
/// commit still being configured and another node's.
#[tokio::test]
async fn a_snapshot_is_removed_whole() {
    let ours = crate::sandbox_images::snapshot_repo();
    let tagged = format!("{ours}-app-1:k1");
    let pinned = format!("{ours}-app-1@{DIGEST}");
    let fake = Fake::default();
    *fake.images.lock().unwrap() = vec![
        tagged.clone(),
        pinned.clone(),
        format!("{ours}-app-1-commit:k1"),
        "localhost/other-snapshot-app-1:k1".into(),
        "ubuntu:24.04".into(),
    ];
    let (b, fake) = backend(fake);
    b.remove(&pinned).await;
    let left = fake.images.lock().unwrap().clone();
    assert!(
        !left.contains(&tagged) && !left.contains(&pinned),
        "{left:?}"
    );
    assert_eq!(left.len(), 3, "{left:?}");
}

/// Against a real `container`, the arm64 bundle at `TRACON_E2E_APPLE_BUNDLE`
/// and the base at `TRACON_E2E_APPLE_BASE`, with `TRACON_STATE_DIR` set to a
/// scratch directory: a repository's `prepare` runs once, its sandbox is
/// snapshotted, and a sandbox from the snapshot finds what it left.
#[tokio::test]
#[ignore = "needs Apple's container, a bundle and a base image"]
async fn a_repository_is_prepared_once_and_its_sessions_start_from_the_snapshot() {
    let (Ok(bundle), Ok(base)) = (
        std::env::var("TRACON_E2E_APPLE_BUNDLE"),
        std::env::var("TRACON_E2E_APPLE_BASE"),
    ) else {
        eprintln!("skipped: no bundle or base named");
        return;
    };
    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Apple;
    cfg.sandbox.bundle = Some(bundle.into());
    cfg.sandbox.base_image = Some(base);
    let b = AppleDriver::from_config(&std::sync::Arc::new(cfg.clone()), &Ctx::default());
    let backend = boundary(&b);
    b.converge_images().await.unwrap();

    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=e2e",
                "-c",
                "user.email=e2e@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    std::fs::write(repo.path().join("tracked"), "from the checkout").unwrap();
    git(&["add", "tracked"]);
    git(&["commit", "-q", "-m", "one"]);

    let store = crate::store::Store::open_in_memory().unwrap();
    let environment = crate::environment::RepoEnvironment {
        image: crate::sandbox_images::base_image(&cfg),
        image_source: "base",
        checks: Vec::new(),
        timeout_secs: 600,
        prepare: vec![
            "mkdir -p /cache/e2e && echo warm > /cache/e2e/made && cat tracked > \"$HOME/prepared\""
                .into(),
        ],
        egress: Vec::new(),
        session_egress: Vec::new(),
        cache_volume: crate::config::resource_name("cache-e2e"),
        repo: Some("e2e".into()),
        no_checks: None,
        memory: None,
    };
    let secrets = crate::environment::PrepareSecrets::default();
    let warm =
        || crate::sandbox_images::warm(&backend, &cfg, &store, repo.path(), &environment, &secrets);
    let snapshot = warm().await.unwrap().unwrap();
    assert!(snapshot.contains("@sha256:"), "{snapshot}");
    assert_eq!(warm().await.unwrap().unwrap(), snapshot, "made once");

    let cmd = crate::runner::RunnerCommand {
        argv: vec![
            "sh".into(),
            "-c".into(),
            "cat /cache/e2e/made \"$HOME/prepared\"; echo; id -u".into(),
        ],
        image: Some(snapshot.clone()),
        name: crate::config::resource_name("e2e-from-snapshot"),
        labels: crate::runner::RunLabels::of(crate::runner::RunKind::Probe),
        ..Default::default()
    };
    let out = crate::boundary::Backend::runner(&backend, Vec::new())
        .run_capture(cmd)
        .await;
    let inspected = b
        .container(&["image", "inspect", &snapshot])
        .await
        .unwrap_or_default();
    b.remove(&snapshot).await;
    // The preparation's own token is not kept in the image: a snapshot takes
    // its parent's configuration, so the variable is absent, or at most empty.
    assert!(
        inspected
            .match_indices("TRACON_SANDBOX_TOKEN=")
            .all(|(at, name)| inspected[at + name.len()..].starts_with('"')),
        "{inspected}"
    );
    assert!(
        inspected.contains(crate::sandbox_images::KEY_LABEL),
        "{inspected}"
    );
    let out = out.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.starts_with("warm\nfrom the checkout\n65532\n"),
        "{stdout}"
    );
    assert!(!b.exists(&snapshot).await);
    // Only this repository's: the store may hold a running node's own.
    let ours = image_name(&snapshot).to_string();
    let left: Vec<_> = b
        .references()
        .await
        .into_iter()
        .filter(|(name, _)| image_name(name) == ours || name.starts_with(&format!("{ours}-commit")))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Against a real `container`, as above, and Ubuntu's apt sources: a
/// repository's `build` steps run as root on the base and reach only their
/// egress; its `prepare` then runs as the base's user and is snapshotted, and
/// a sandbox from the snapshot has what both left.
#[tokio::test]
#[ignore = "needs Apple's container, a bundle, a base image and the network"]
async fn build_steps_reach_only_their_egress_and_end_as_the_bases_user() {
    let (Ok(bundle), Ok(base)) = (
        std::env::var("TRACON_E2E_APPLE_BUNDLE"),
        std::env::var("TRACON_E2E_APPLE_BASE"),
    ) else {
        eprintln!("skipped: no bundle or base named");
        return;
    };
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().join("e2e-steps");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=e2e",
                "-c",
                "user.email=e2e@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("data.json"), "{\"answer\": 42}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);

    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Apple;
    cfg.sandbox.bundle = Some(bundle.into());
    cfg.sandbox.base_image = Some(base);
    // `jq` is in the base; `tree` is not, so its presence is the build's.
    cfg.repo = vec![crate::config::Repo {
        path: repo.clone(),
        build: vec![
            "apt-get update".into(),
            "apt-get install -y --no-install-recommends tree".into(),
            "rm -rf /var/lib/apt/lists/*".into(),
            "if curl -fsS --max-time 10 https://example.com >/dev/null; then echo reached-$((1+1)); fi".into(),
            "if curl -fsS --noproxy '*' --max-time 10 https://1.1.1.1 >/dev/null; then echo direct-$((1+1)); fi".into(),
            "curl -sS --max-time 10 -o /dev/null -w 'mirror %{http_code}\\n' https://archive.ubuntu.com/ubuntu/dists/noble/InRelease".into(),
            "id -u > /built-by".into(),
        ],
        egress: vec!["apt".into()],
        prepare: vec![
            "jq -r .answer data.json > /cache/answer && id -u > /cache/prepared-by".into(),
        ],
        ..Default::default()
    }];
    crate::config::validate_repos(&cfg.repo).unwrap();
    let b = AppleDriver::from_config(&std::sync::Arc::new(cfg.clone()), &Ctx::default());
    let backend = boundary(&b);
    b.converge_images().await.unwrap();
    let store = crate::store::Store::open_in_memory().unwrap();

    let began = std::time::Instant::now();
    let ensured = crate::repo_image::ensure_base(&backend, &cfg, &store, &repo, false).await;
    let built_in = began.elapsed();
    let row = store
        .latest_repo_image(&repo.to_string_lossy(), crate::repo_image::BASE)
        .unwrap();
    let image = match &ensured {
        crate::repo_image::Ensured::Rebuilt(image) => image.clone(),
        other => panic!("not built: {other:?}\n{row:?}"),
    };
    let log = row.map(|row| row.log_tail).unwrap_or_default();
    let environment = crate::environment::environment_for(&cfg, &store, Some(&repo));
    let snapshot =
        crate::sandbox_images::snapshot_for(&backend, &cfg, &store, &repo, &environment, false)
            .await;
    eprintln!("built in {built_in:?}: {image} -> {snapshot:?}\n{log}");
    let inspected = b
        .container(&["image", "inspect", &image])
        .await
        .unwrap_or_default();

    let run = |image: String| {
        let cmd = crate::runner::RunnerCommand {
            argv: vec![
                "sh".into(),
                "-c".into(),
                "id -u; cat /built-by; tree --version; cat /cache/answer /cache/prepared-by; claude --version".into(),
            ],
            image: Some(image),
            name: crate::config::resource_name("e2e-steps-session"),
            labels: crate::runner::RunLabels::of(crate::runner::RunKind::Probe),
            ..Default::default()
        };
        let runner = crate::boundary::Backend::runner(&backend, Vec::new());
        async move { runner.run_capture(cmd).await }
    };
    let out = match &snapshot {
        Some(snapshot) => Some(run(snapshot.clone()).await),
        None => None,
    };
    if let Some(snapshot) = &snapshot {
        b.remove(snapshot).await;
    }
    b.remove(&image).await;

    assert!(!log.contains("reached-2"), "{log}");
    assert!(!log.contains("direct-2"), "{log}");
    assert!(log.contains("returned error: 403"), "{log}");
    assert!(log.contains("mirror 200"), "{log}");
    let parsed: serde_json::Value = serde_json::from_str(&inspected).unwrap();
    let config = parsed[0]["variants"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| v["platform"]["architecture"] == "arm64")
        .map(|v| v["config"]["config"].clone())
        .unwrap_or_default();
    assert_eq!(config["User"], "65532:65532", "{config}");
    assert_eq!(config["WorkingDir"], "/work", "{config}");
    assert!(config["Labels"]["io.tracon.recipe"].is_string(), "{config}");
    let env = config["Env"].to_string();
    assert!(env.contains("HOME=/home/harness"), "{env}");
    assert!(!env.to_ascii_lowercase().contains("_proxy"), "{env}");
    assert!(
        !inspected.contains("build:"),
        "the grant is in the image: {inspected}"
    );
    let out = out.expect("a snapshot").unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[0], "65532", "{said}");
    assert_eq!(lines[1], "0", "the steps ran as root: {said}");
    assert!(lines[2].starts_with("tree v"), "{said}");
    assert_eq!(lines[3], "42", "{said}");
    assert_eq!(lines[4], "65532", "{said}");
    assert!(said.contains("Claude Code"), "{said}");
}

/// A session from a snapshot finds its cache in the snapshot, and one with
/// no base cache held has nothing to copy: neither looks for a cache volume.
#[tokio::test]
async fn a_session_cache_is_not_copied_from_a_base_cache_the_snapshot_holds() {
    let (driver, fake) = backend(Fake::default());
    let b = boundary(&driver);
    let base = crate::environment::base_cache_volume(
        Some(std::path::Path::new("/src/no-such-app")),
        "localhost/tracon-repo-x@sha256:0",
    );
    assert!(!b.seeds_cache(&base, true).await);
    assert!(!b.seeds_cache(&base, false).await);
    assert!(fake.calls.lock().unwrap().is_empty(), "no runtime involved");
}

/// Against a real `container`, under a prefix and node id of the test's own
/// so a node's images in the same store are never this sweep's: a superseded
/// build and snapshot go by every name, the current build and another node's
/// image stay, and a builder the builds started is stopped after them.
#[tokio::test]
#[ignore = "needs Apple's container"]
async fn a_sweep_removes_only_this_nodes_superseded_images() {
    use crate::image_gc::{Kept, Knowledge, NODE_LABEL, PREFIX_LABEL};

    async fn status(cli: &SystemCli) -> String {
        let args = ["builder", "status", "--format", "json"].map(String::from);
        let text = cli.run(&args).await.unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default()[0]["status"]["state"]
            .as_str()
            .unwrap_or("none")
            .to_string()
    }
    let cli = SystemCli::default();
    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Apple;
    let b = AppleDriver::from_config(&std::sync::Arc::new(cfg.clone()), &Ctx::default());
    if let Some(why) = AppleDriver::unavailable(&b).await {
        panic!("{why}");
    }
    let builder_before = status(&cli).await;

    let id = uuid::Uuid::now_v7().simple().to_string();
    let run = &id[id.len() - 8..];
    let prefix = "gce2e";
    let node = format!("gce2e-node-{run}");
    let repo = format!("localhost/{prefix}-repo-app-{run}");
    let snap = format!("localhost/{prefix}-snapshot-app-{run}");
    let owner = |node: &str| {
        vec![
            (PREFIX_LABEL.to_string(), prefix.to_string()),
            (NODE_LABEL.to_string(), node.to_string()),
        ]
    };
    let dir = tempfile::tempdir().unwrap();
    let build = |tag: String, labels: Vec<(String, String)>| {
        let dir = dir.path().join(tag.replace(['/', ':'], "_"));
        std::fs::create_dir(&dir).unwrap();
        // Content of its own, so each is an image of its own.
        std::fs::write(dir.join("made"), &tag).unwrap();
        std::fs::write(dir.join("Containerfile"), "FROM scratch\nCOPY made /made\n").unwrap();
        let b = &b;
        async move {
            b.build(ImageBuild {
                tag: &tag,
                containerfile: &dir.join("Containerfile"),
                context: &dir,
                labels: &labels,
                timeout: std::time::Duration::from_secs(600),
            })
            .await
            .unwrap_or_else(|failure| panic!("{tag}: {failure:?}"))
            .image
        }
    };
    let current = build(format!("{repo}:cur"), owner(&node)).await;
    let old = build(format!("{repo}:old"), owner(&node)).await;
    let mut snapshot_labels = owner(&node);
    snapshot_labels.push((crate::sandbox_images::KEY_LABEL.into(), "k".into()));
    snapshot_labels.push((crate::sandbox_images::FROM_LABEL.into(), current.clone()));
    let snapshot = build(format!("{snap}:old"), snapshot_labels).await;
    let theirs = build(format!("{repo}:theirs"), owner("another-node")).await;
    let builder_after = status(&cli).await;

    let knowledge = Knowledge {
        prefix: prefix.into(),
        node_id: node.clone(),
        kept: vec![Kept {
            reference: current.clone(),
            why: "the current build".into(),
        }],
        // Past the grace an image just made has.
        now_ms: crate::store::now_ms() + 2 * crate::image_gc::GRACE_MS,
        ..Default::default()
    };
    let dry = crate::image_gc::apple::sweep(&cli, &knowledge, false).await;
    let applied = crate::image_gc::apple::sweep(&cli, &knowledge, true).await;
    let held: Vec<String> = b
        .references()
        .await
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name.starts_with(&repo) || name.starts_with(&snap))
        .collect();
    for image in [&current, &old, &snapshot, &theirs] {
        b.remove(image).await;
    }
    eprintln!("builder {builder_before} -> {builder_after}\n{dry:#?}\n{held:#?}");

    let dry = dry.unwrap();
    let mut going: Vec<&str> = dry
        .iter()
        .filter(|s| s.remove)
        .map(|s| s.name.as_str())
        .collect();
    going.sort();
    assert_eq!(going, [format!("{repo}:old"), format!("{snap}:old")]);
    assert!(dry.iter().all(|s| !s.removed));
    assert!(dry.iter().all(|s| !s.name.contains("theirs")), "{dry:#?}");
    let current_listed = dry.iter().find(|s| s.name == format!("{repo}:cur"));
    assert!(
        current_listed.is_some_and(|s| !s.remove && s.reason == "the current build"),
        "{dry:#?}"
    );
    let applied = applied.unwrap();
    assert!(
        applied
            .iter()
            .filter(|s| s.remove)
            .all(|s| s.removed && s.error.is_none()),
        "{applied:#?}"
    );
    let mut held = held;
    held.sort();
    let expected = {
        let mut names = vec![
            format!("{repo}:cur"),
            current.clone(),
            format!("{repo}:theirs"),
            theirs.clone(),
        ];
        names.sort();
        names
    };
    assert_eq!(held, expected, "every name of what went, and nothing else");
    if builder_before != "running" {
        assert_eq!(
            builder_after, "stopped",
            "the builds stop what they started"
        );
    }
}

/// The node serves before it converges. While its own converge is pending
/// (as it is from the node's start), the check fetches nothing and pulls
/// nothing itself (here, a fetch that would never finish) but says the
/// runtime is pending on the bundles, and leaves the probe unrun.
#[tokio::test]
async fn while_the_node_fetches_its_bundles_the_check_is_pending_not_fetching() {
    // A release that takes every connection and answers none.
    let release = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", release.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((conn, _)) = release.accept().await {
            held.push(conn);
        }
    });
    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Apple;
    cfg.sandbox.release_url = Some(url);
    let Some(bundle) = crate::bundle::effective(&cfg) else {
        return; // no release is built for this architecture
    };
    assert!(!bundle.exists(), "{}", bundle.display());
    let fake = Arc::new(Fake::default());
    let backend = AppleDriver::from_config_with_cli(
        &std::sync::Arc::new(cfg.clone()),
        &Ctx::default(),
        fake.clone(),
    );

    let report = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        super::checks::check_all_while(&backend, &cfg, false, true),
    )
    .await
    .expect("the check waited on a fetch");
    let runtime = &report.checks[0];
    assert_eq!(runtime.id, crate::boundary::CheckId::Runtime);
    assert!(runtime.pending && !runtime.ok, "{runtime:?}");
    assert!(runtime.detail.contains("bundle"), "{runtime:?}");
    assert_eq!(report.checks.len(), 4);
    assert!(
        report.checks[1..].iter().all(|c| c.pending && !c.ok),
        "{report:?}"
    );
    // Not ready: nothing runs on a bundle that is not here.
    assert_eq!(
        report.first_failure().map(|c| c.id),
        Some(crate::boundary::CheckId::Runtime)
    );
    assert!(fake.calls.lock().unwrap().is_empty());
    assert!(!bundle.exists());
}

/// A base already held by its platform's digest (another release's, with the
/// same digest) is named as configured once, with no pull, so an offline
/// start finds it; one already named so is left alone.
#[tokio::test]
async fn a_held_base_is_named_as_configured_without_a_pull() {
    let configured = "ghcr.io/cosmicspork/tracon-sandbox-base:0.61.0";
    let target = format!("ghcr.io/cosmicspork/tracon-sandbox-base@{DIGEST}");
    let fake = Fake::default();
    *fake.images.lock().unwrap() = vec![target.clone()];
    let (b, fake) = backend(fake);
    assert_eq!(
        b.pull_platform(configured, &target).await.unwrap(),
        (target.clone(), false)
    );
    let calls = fake.calls.lock().unwrap().clone();
    let tags: Vec<_> = calls.iter().filter(|c| c[1] == "tag").collect();
    assert_eq!(
        tags,
        [&["image", "tag", &target, configured]
            .map(String::from)
            .to_vec()]
    );
    assert!(!calls.iter().any(|c| c[1] == "pull"), "{calls:?}");

    // Named as configured now: a second start tags nothing.
    fake.calls.lock().unwrap().clear();
    assert!(!b.pull_platform(configured, &target).await.unwrap().1);
    let calls = fake.calls.lock().unwrap().clone();
    assert!(
        !calls.iter().any(|c| c[1] == "tag" || c[1] == "pull"),
        "{calls:?}"
    );
}

/// A `container` that can save, as the real one can.
struct Saving;

#[async_trait]
impl ContainerCli for Saving {
    async fn run(&self, _args: &[String]) -> Result<String, CliError> {
        Ok(String::new())
    }

    fn save(&self, image: &str) -> Result<Box<dyn std::io::Read + Send>, CliError> {
        Ok(Box::new(std::io::Cursor::new(format!(
            "archive of {image}"
        ))))
    }
}

#[test]
fn the_shared_cli_saves_through_the_one_it_wraps() {
    let driver = AppleDriver::with_cli(AppleOptions::default(), Box::new(Saving));
    let shared = driver.build_driver().cli;
    let mut archive = String::new();
    std::io::Read::read_to_string(&mut shared.save("snap").unwrap(), &mut archive).unwrap();
    assert_eq!(archive, "archive of snap");
}
