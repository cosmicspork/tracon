use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::*;
use crate::boundary::{BuildFailure, BuiltImage, ImageBuild, ImageBuilder, ImageStore};
use crate::config::{Config, Repo};
use crate::driver::testing::Sandboxes;
use crate::driver::{CreateSpec, Handle, ProviderError, Status};

const BASE: &str = "localhost/base@sha256:aa";

/// A runtime whose builder builds steps itself, as Podman's does: each
/// build is recorded with the Containerfile it was given and answered by
/// `fail` when that is set; removals are recorded too.
#[derive(Clone, Default)]
struct Builder {
    builds: Arc<Mutex<Vec<(String, String)>>>,
    removed: Arc<Mutex<Vec<String>>>,
    fail: Arc<Mutex<Option<BuildFailure>>>,
    /// Images the store says it no longer holds.
    gone: Arc<Mutex<Vec<String>>>,
    /// Neither a builder nor a root sandbox: a runtime that cannot build
    /// steps at all.
    lacking: bool,
}

#[async_trait]
impl Sandboxes for Builder {
    async fn create(&self, _: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        Err(ProviderError::Failed("no sandbox here".into()))
    }
    async fn connect(
        &self,
        handle: &Handle,
        _: &SandboxServer,
        _: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        Err(ProviderError::NotFound(handle.0.clone()))
    }
    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        Err(ProviderError::NotFound(handle.0.clone()))
    }
    async fn destroy(&self, _: &Handle) -> Result<(), ProviderError> {
        Ok(())
    }
    fn image_store(&self) -> Option<&dyn ImageStore> {
        Some(self)
    }
    fn builder(&self) -> Option<&dyn ImageBuilder> {
        (!self.lacking).then_some(self as &dyn ImageBuilder)
    }
}

#[async_trait]
impl ImageStore for Builder {
    async fn exists(&self, image: &str) -> bool {
        !self.gone.lock().unwrap().iter().any(|gone| gone == image)
    }
    async fn identity(&self, image: &str) -> Option<String> {
        Some(image.into())
    }
    async fn remove(&self, image: &str) {
        self.removed.lock().unwrap().push(image.into());
    }
}

#[async_trait]
impl ImageBuilder for Builder {
    async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure> {
        let containerfile = std::fs::read_to_string(build.containerfile).unwrap();
        let mut builds = self.builds.lock().unwrap();
        builds.push((build.tag.to_string(), containerfile));
        if let Some(failure) = self.fail.lock().unwrap().clone() {
            return Err(failure);
        }
        let name = crate::image_gc::repository_of(build.tag);
        Ok(BuiltImage {
            image: format!("{name}@sha256:{:064x}", builds.len()),
            log_tail: "built".into(),
        })
    }
}

fn backend(builder: &Builder) -> crate::driver::Boundary {
    crate::driver::Boundary::new(
        &Arc::new(Config::default()),
        Arc::new(builder.clone()),
        &crate::driver::Ctx::default(),
    )
}

/// A node whose `[sandbox] build` names `steps`, which no other test names,
/// so what this process remembers of one test's image is no other's.
fn configured(steps: &[&str]) -> Config {
    let mut cfg = Config::default();
    cfg.sandbox.build = steps.iter().map(|step| step.to_string()).collect();
    cfg.sandbox.egress = vec!["apt".into()];
    cfg
}

fn pinned() {
    crate::sandbox_images::pin("base", BASE);
}

/// What a step's failure looks like in `podman build`'s output.
fn podman_failure(step: &str, code: i32) -> BuildFailure {
    let argv = serde_json::json!(["/bin/sh", "-ec", step]).to_string();
    BuildFailure {
        error: format!("podman build exited {code}"),
        log_tail: format!(
            "STEP 1/7: FROM {BASE}\nSTEP 5/7: RUN {argv}\nsh: 1: nope: not found\n\
             Error: building at STEP \"RUN {argv}\": while running runtime: exit status {code}\n"
        ),
        ..Default::default()
    }
}

/// With no `[sandbox] build`, nothing here exists and nothing moves: no
/// build, the node's own image is the stock base, repositories build on the
/// pinned base, and a repository's recipe is keyed as it always was.
#[tokio::test]
async fn with_no_steps_nothing_changes() {
    pinned();
    let cfg = Config::default();
    let builder = Builder::default();
    let store = Store::open_in_memory().unwrap();
    assert_eq!(layer(&cfg), None);
    assert_eq!(
        ensure(&backend(&builder), &cfg, &store, true).await,
        Ok(None)
    );
    assert!(builder.builds.lock().unwrap().is_empty());
    assert_eq!(current(&cfg), Ok(None));
    assert!(!will_build(&cfg));
    assert_eq!(
        crate::environment::harness_image(&cfg),
        crate::sandbox_images::base_image(&cfg)
    );
    assert!(status(&cfg, &store).is_none());
    assert!(kept(&cfg, &store).is_empty());

    let dir = tempfile::tempdir().unwrap();
    let entry = Repo {
        path: dir.path().to_path_buf(),
        build: vec!["apt-get update".into()],
        egress: vec!["apt".into()],
        ..Default::default()
    };
    let recipe = crate::repo_image::recipe(
        &cfg,
        dir.path(),
        &entry,
        &crate::repo_image::RunAs::sandbox(),
    )
    .await
    .unwrap();
    assert_eq!(recipe.steps_base, BASE);
    assert!(recipe.tools_image.is_empty());
    assert_eq!(
        crate::repo_image::steps_containerfile(&recipe.steps_base, &recipe.steps),
        crate::repo_image::steps_containerfile(BASE, &entry.build)
    );
}

/// The image is keyed on the pinned base, the steps and the hosts they
/// reach, and on nothing else.
#[test]
fn the_key_moves_with_the_base_the_steps_and_their_hosts() {
    let layer = Layer {
        steps: vec!["apt-get update".into(), "apt-get install -y just".into()],
        hosts: vec!["deb.debian.org".into()],
    };
    let at = key(BASE, &layer);
    assert_eq!(at, key(BASE, &layer.clone()));
    let mut steps = layer.clone();
    steps.steps.push("true".into());
    let mut order = layer.clone();
    order.steps.reverse();
    let mut hosts = layer.clone();
    hosts.hosts.push("github.com".into());
    for (base, changed) in [
        ("localhost/base@sha256:bb", layer.clone()),
        (BASE, steps),
        (BASE, order),
        (BASE, hosts),
    ] {
        assert_ne!(key(base, &changed), at, "{changed:?} on {base}");
    }
    let cfg = configured(&["apt-get update"]);
    let read = super::layer(&cfg).unwrap();
    assert!(read.hosts.iter().any(|host| host == "snapshot.ubuntu.com"));
}

/// Built once, on the pinned base, as root steps the way a repository's
/// are, and recorded under no repository; a second need takes the same
/// image, and what everything stands on is it.
#[tokio::test]
async fn the_tools_image_is_built_once_on_the_pinned_base() {
    pinned();
    let steps = ["echo built-once", "apt-get install -y just"];
    let cfg = configured(&steps);
    let builder = Builder::default();
    let store = Store::open_in_memory().unwrap();
    assert!(will_build(&cfg));
    assert!(current(&cfg).unwrap_err().contains("not built yet"));

    let image = ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert!(image.starts_with(&image_name()), "{image}");
    assert!(is_tools(&image));
    let again = ensure(&backend(&builder), &cfg, &store, false).await;
    assert_eq!(again, Ok(Some(image.clone())));
    {
        let builds = builder.builds.lock().unwrap();
        assert_eq!(builds.len(), 1, "built once");
        let (tag, containerfile) = &builds[0];
        let layer = layer(&cfg).unwrap();
        assert_eq!(
            *tag,
            crate::repo_image::build_tag(
                &image_name(),
                &key(BASE, &layer),
                &store.ready_repo_image(ROW_PATH, KIND).unwrap().unwrap().id
            )
        );
        assert_eq!(
            *containerfile,
            crate::repo_image::steps_containerfile(BASE, &layer.steps)
        );
    }
    let row = store.ready_repo_image(ROW_PATH, KIND).unwrap().unwrap();
    assert_eq!(
        (row.image.as_str(), row.parent_image.as_str()),
        (image.as_str(), BASE)
    );
    assert!(!will_build(&cfg));
    assert_eq!(current(&cfg), Ok(Some(image.clone())));
    assert_eq!(crate::environment::harness_image(&cfg), image);
    // A session with no `[[repo]]` entry runs in it, and says so.
    let session = crate::repo_image::SessionImage::default();
    assert_eq!(session.reported(&cfg), image);
    assert_eq!(session.source(&cfg), SOURCE);
    let environment = crate::environment::environment_for(&cfg, &store, Some(Path::new("/x")));
    assert_eq!(environment.image, image);

    // Gone from the store, it is built again.
    builder.gone.lock().unwrap().push(image.clone());
    let rebuilt = ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(rebuilt, image);
    assert_eq!(builder.builds.lock().unwrap().len(), 2);
}

/// A repository's image stands on the tools image: its steps are built on
/// it, its recipe is keyed on it and records it, so a new tools image is a
/// new recipe. A snapshot is keyed on the image it is prepared in.
#[tokio::test]
async fn a_repository_recipe_is_keyed_on_the_tools_image_under_it() {
    pinned();
    let dir = tempfile::tempdir().unwrap();
    let entry = Repo {
        path: dir.path().to_path_buf(),
        build: vec!["apt-get install -y jq".into()],
        egress: vec!["apt".into()],
        ..Default::default()
    };
    let run_as = crate::repo_image::RunAs::sandbox();
    let on_stock = crate::repo_image::recipe(&Config::default(), dir.path(), &entry, &run_as)
        .await
        .unwrap();

    let builder = Builder::default();
    let store = Store::open_in_memory().unwrap();
    let cfg = configured(&["echo keyed-on-tools"]);
    let unbuilt = crate::repo_image::recipe(&cfg, dir.path(), &entry, &run_as).await;
    assert!(unbuilt.unwrap_err().contains("not built yet"));
    let first = ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap()
        .unwrap();
    let on_first = crate::repo_image::recipe(&cfg, dir.path(), &entry, &run_as)
        .await
        .unwrap();
    assert_eq!(on_first.steps_base, first);
    assert_eq!(on_first.tools_image, first);
    assert_ne!(on_first.hash, on_stock.hash);

    let changed = configured(&["echo keyed-on-tools", "echo and-more"]);
    let second = ensure(&backend(&builder), &changed, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(second, first);
    let on_second = crate::repo_image::recipe(&changed, dir.path(), &entry, &run_as)
        .await
        .unwrap();
    assert_eq!(on_second.steps_base, second);
    assert_ne!(on_second.hash, on_first.hash);

    let inputs = |image: &str| crate::sandbox_images::SnapshotInputs {
        base: BASE.into(),
        image: image.into(),
        commit: "c1".into(),
        lockfiles: Vec::new(),
        prepare: vec!["npm ci".into()],
        egress: Vec::new(),
    };
    assert_ne!(inputs(&first).key(), inputs(&second).key());
    assert_ne!(inputs(&first).key(), inputs(BASE).key());
}

/// A failed step is said by number with its exit status, recorded, and not
/// tried again on its own: every need is refused with it until it is asked
/// for again. A runtime's own outage is not held against the steps.
#[tokio::test]
async fn a_failed_build_names_its_step_and_refuses_until_asked_again() {
    pinned();
    let steps = ["echo fails-once", "nope"];
    let cfg = configured(&steps);
    let builder = Builder::default();
    *builder.fail.lock().unwrap() = Some(podman_failure("nope", 127));
    let store = Store::open_in_memory().unwrap();

    let refused = ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap_err();
    assert!(
        refused.contains("build step 2 failed (exit 127): podman build exited 127"),
        "{refused}"
    );
    assert!(refused.contains("`tracon repo build --tools`"), "{refused}");
    let row = store.latest_repo_image(ROW_PATH, KIND).unwrap().unwrap();
    assert_eq!(row.status, "failed");
    assert!(row.log_tail.contains("exit status 127"));
    assert_eq!(current(&cfg), Err(refused.clone()));
    assert!(!will_build(&cfg));

    // Not tried again on its own, here or after a restart.
    assert_eq!(
        ensure(&backend(&builder), &cfg, &store, false).await,
        Err(refused.clone())
    );
    forget_for_test(&cfg);
    assert!(will_build(&cfg));
    load(&store);
    assert_eq!(current(&cfg), Err(refused.clone()));
    assert_eq!(builder.builds.lock().unwrap().len(), 1);

    // Asked for, it is.
    *builder.fail.lock().unwrap() = None;
    let image = ensure(&backend(&builder), &cfg, &store, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current(&cfg), Ok(Some(image)));

    // A builder that could not build is no verdict on the steps.
    let other = configured(&["echo builder-down"]);
    *builder.fail.lock().unwrap() = Some(BuildFailure::transient("buildkitd is not answering"));
    let down = ensure(&backend(&builder), &other, &store, false)
        .await
        .unwrap_err();
    assert!(down.contains("could not be built now"), "{down}");
    assert!(will_build(&other), "tried again at the next need");
    *builder.fail.lock().unwrap() = None;
    assert!(ensure(&backend(&builder), &other, &store, false)
        .await
        .unwrap()
        .is_some());
}

/// A build a restart cut short is tried again, not held against the steps.
#[tokio::test]
async fn a_build_a_restart_cut_short_is_tried_again() {
    pinned();
    let cfg = configured(&["echo cut-short"]);
    let store = Store::open_in_memory().unwrap();
    let base = crate::sandbox_images::active_base().unwrap();
    store
        .start_repo_image(&RepoImageStart {
            repo_path: ROW_PATH,
            kind: KIND,
            recipe_hash: &key(&base, &layer(&cfg).unwrap()),
            source_ref: "",
            source_commit: "",
            parent_image: &base,
        })
        .unwrap();
    store.reconcile_repo_images().unwrap();
    load(&store);
    assert!(will_build(&cfg));
    let builder = Builder::default();
    assert!(ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap()
        .is_some());
}

/// A runtime that cannot build steps, and a node with no runtime at all,
/// say so in words rather than failing anything else, and are tried again
/// at the next need.
#[tokio::test]
async fn a_runtime_that_cannot_build_says_so() {
    pinned();
    let cfg = configured(&["echo cannot-build"]);
    let store = Store::open_in_memory().unwrap();
    let lacking = Builder {
        lacking: true,
        ..Default::default()
    };
    let said = ensure(&backend(&lacking), &cfg, &store, false)
        .await
        .unwrap_err();
    assert_eq!(
        said,
        "[sandbox] build is set, but this node cannot make its tools image: the podman runtime \
         cannot build `build` steps: it has no image builder that builds them, and no sandbox it \
         can run as root and snapshot"
    );
    assert_eq!(current(&cfg), Err(said));
    assert!(will_build(&cfg));

    let none = crate::driver::boundary::NoRuntime;
    let said = ensure(&none, &cfg, &store, false).await.unwrap_err();
    assert_eq!(
        said,
        "[sandbox] build is set, but this node cannot make its tools image: the none runtime \
         cannot build images"
    );
    assert!(store.latest_repo_image(ROW_PATH, KIND).unwrap().is_none());
}

/// A superseded tools image goes once nothing current stands on it: kept
/// while a repository's current image records it, removed once that is
/// rebuilt on the newer one.
#[tokio::test]
async fn a_superseded_tools_image_goes_once_nothing_stands_on_it() {
    pinned();
    let builder = Builder::default();
    let store = Store::open_in_memory().unwrap();
    let first = ensure(
        &backend(&builder),
        &configured(&["echo v1-superseded"]),
        &store,
        false,
    )
    .await
    .unwrap()
    .unwrap();
    // A repository image built on it.
    let built_on = |tools: &str, image: &str| {
        let id = store
            .start_repo_image(&RepoImageStart {
                repo_path: "/src/app",
                kind: crate::repo_image::BASE,
                recipe_hash: image,
                source_ref: "",
                source_commit: "",
                parent_image: "",
            })
            .unwrap();
        store.finish_repo_image(&id, Ok(image), "", &[]).unwrap();
        store.set_repo_image_tools(&id, tools).unwrap();
    };
    built_on(&first, "localhost/tracon-repo-app@sha256:01");
    assert!(in_use(&store).contains(&first));

    let cfg = configured(&["echo v2-superseded"]);
    let second = ensure(&backend(&builder), &cfg, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert!(
        builder.removed.lock().unwrap().is_empty(),
        "the repository's current image stands on the first"
    );
    // `tracon gc` keeps it for a repository an entry names, and not for
    // one whose entry is gone, whose image it removes first.
    let mut named = cfg.clone();
    named.repo = vec![Repo {
        path: "/src/app".into(),
        build: vec!["true".into()],
        ..Default::default()
    }];
    let kept_now: Vec<String> = kept(&named, &store)
        .into_iter()
        .map(|k| k.reference)
        .collect();
    assert!(
        kept_now.contains(&first) && kept_now.contains(&second),
        "{kept_now:?}"
    );
    let kept_now: Vec<String> = kept(&cfg, &store)
        .into_iter()
        .map(|k| k.reference)
        .collect();
    assert!(
        !kept_now.contains(&first) && kept_now.contains(&second),
        "{kept_now:?}"
    );

    std::thread::sleep(Duration::from_millis(5));
    built_on(&second, "localhost/tracon-repo-app@sha256:02");
    supersede(&builder, &store, None).await;
    assert_eq!(
        *builder.removed.lock().unwrap(),
        std::slice::from_ref(&first)
    );
    let kept_now: Vec<String> = kept(&cfg, &store)
        .into_iter()
        .map(|k| k.reference)
        .collect();
    assert!(!kept_now.contains(&first), "{kept_now:?}");
}

/// A step is found in what a builder printed by the `RUN` it was written
/// as, and the exit status by how Podman and BuildKit say it.
#[test]
fn a_failed_step_and_its_status_are_read_from_the_log() {
    let steps: Vec<String> = vec!["apt-get update".into(), "make \"it\"".into()];
    let podman = podman_failure("make \"it\"", 2).log_tail;
    assert_eq!(failed_step(&podman, &steps), Some(2));
    assert_eq!(exit_status(&podman), Some(2));
    let buildkit = "#7 [3/4] RUN [\"/bin/sh\",\"-ec\",\"apt-get update\"]\n#7 ERROR: process \
                    \"/bin/sh -ec apt-get update\" did not complete successfully: exit code: 100\n";
    assert_eq!(failed_step(buildkit, &steps), Some(1));
    assert_eq!(exit_status(buildkit), Some(100));
    assert_eq!(failed_step("no steps here", &steps), None);
    assert_eq!(exit_status("no status here"), None);
    // A sandbox's run names the step itself.
    let sandboxed = BuildFailure {
        error: "build step 1 failed (exit 100)".into(),
        ..Default::default()
    };
    assert_eq!(
        described(&sandboxed, &steps),
        "build step 1 failed (exit 100)"
    );
}

/// `[sandbox] build` is checked at load as a repository's steps are.
#[test]
fn the_steps_and_their_egress_are_checked_at_load() {
    let load = |text: &str| Config::from_toml(text, Path::new("node.toml"));
    load("[sandbox]\nbuild = [\"apt-get update\"]\negress = [\"apt\", \"example.com\"]\n").unwrap();
    let empty = load("[sandbox]\nbuild = [\"apt-get update\", \" \"]\n").unwrap_err();
    assert!(
        empty
            .to_string()
            .contains("sandbox.build has an empty step"),
        "{empty}"
    );
    let bad = load("[sandbox]\nbuild = [\"true\"]\negress = [\"not a host\"]\n").unwrap_err();
    assert!(bad.to_string().contains("sandbox.egress"), "{bad}");
}
