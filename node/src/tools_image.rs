//! The node's own tools image: `[sandbox] build`, root steps the node makes,
//! once, into an image on the pinned stock base, which everything this node
//! runs then starts from in place of the bare base.
//!
//! The chain is the pinned stock base, then this image, then a repository's
//! own image (its `[[repo]] build` steps, or its Dockerfile, whose
//! `FROM ${TRACON_SANDBOX_BASE}` names this image), then its `prepare`,
//! snapshotted. A session or check on a repository with no image of its own,
//! or with no `[[repo]]` entry at all, runs in this image
//! (`environment::harness_image`). With no steps there is no such image, and
//! every name, key and log line is what it was without one.
//!
//! The steps come only from `node.toml`, never from a repository, and no
//! mesh offer carries them. They are made into an image the way a
//! repository's `build` steps are (`driver::build_steps`), so a runtime that
//! cannot build those cannot build this either, and says so.
//!
//! What it is keyed on ([`key`]): the pinned base's digest, the steps, and the
//! hosts they reach. A repository image's recipe is keyed on the image it is
//! built on (this one's digest, `repo_image::recipe`), and a prepared snapshot
//! on the image it was prepared in (`sandbox_images::SnapshotInputs`), so a
//! changed layer builds a new image and, as each is next needed, rebuilds and
//! prepares again what stood on the old one.
//!
//! Built when first needed: by a session's start, a check, a repository's
//! build or warm-up. `tracon repo build --tools` builds it again. A build
//! that fails is not tried again on its own, and every session and check is
//! refused with its reason until it builds: nothing runs on the bare base in
//! its place. Its builds are `repo_image` rows of kind [`KIND`] recorded
//! under no repository ([`ROW_PATH`]); each build a repository image or
//! snapshot makes on it records it (`tools_image`), so a superseded tools
//! image goes only once nothing current stands on it ([`supersede`]).

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use sha2::{Digest as _, Sha256};

use crate::boundary::{
    Backend, BuildFailure, BuiltImage, ImageBuild, ImageStore, Presence, StepsBuild, StepsBuilder,
};
use crate::config::Config;
use crate::store::{RepoImageStart, Store};

/// `repo_image` rows of this kind are builds of the node's tools image.
pub const KIND: &str = "tools";

/// The `repo_path` a tools build is recorded under: no repository's. No
/// `[[repo]]` entry matches an empty path.
pub const ROW_PATH: &str = "";

/// Bumped when what a tools image is made from changes, so every node builds
/// its own again.
const SCHEME: &str = "tools-1";

/// `image_source` for a run in the node's tools image.
pub const SOURCE: &str = "node tools image";

const UNPINNED: &str = "the node's tools image ([sandbox] build) stands on the stock sandbox \
     base, which this node has not pinned yet: it pins it when the boundary converges";

const NOT_BUILT: &str = "the node's tools image ([sandbox] build) is not built yet; the next \
     session or check builds it, or `tracon repo build --tools`";

/// `[sandbox] build` as it applies now: the steps, and the hosts they reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub steps: Vec<String>,
    pub hosts: Vec<String>,
}

/// The node's layer, or `None` when `[sandbox] build` names no steps.
pub fn layer(cfg: &Config) -> Option<Layer> {
    let live = cfg.live();
    if live.sandbox.build.is_empty() {
        return None;
    }
    Some(Layer {
        steps: live.sandbox.build.clone(),
        // Refused at load when it does not parse; a table built any other
        // way fails closed, with no egress at all.
        hosts: live.sandbox.build_hosts().unwrap_or_default(),
    })
}

/// What a tools image of `layer` on `base` (the pinned stock base, by
/// digest) is keyed on: a new base, a changed step or a host added or taken
/// away is another image.
pub fn key(base: &str, layer: &Layer) -> String {
    let mut hash = Sha256::new();
    let mut part = |text: &str| {
        hash.update(text.as_bytes());
        hash.update([0]);
    };
    part(SCHEME);
    part(base);
    part("build");
    for step in &layer.steps {
        part(step);
    }
    part("egress");
    for host in &layer.hosts {
        part(host);
    }
    hex::encode(hash.finalize())
}

/// What this node's tools images are named under:
/// `localhost/<prefix>-tools`.
pub fn image_name() -> String {
    format!("localhost/{}", crate::config::resource_name("tools"))
}

/// Whether `image` is one of this node's tools images, by its name: in a
/// local store, or under a registry where a cluster's builder pushes it.
pub fn is_tools(image: &str) -> bool {
    let repository = crate::image_gc::repository_of(image);
    let name = crate::config::resource_name("tools");
    repository == image_name() || repository.ends_with(&format!("/{name}"))
}

/// What became of the newest attempt at one key's image.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    /// Built, as this.
    Ready(String),
    /// The steps failed, saying this; not tried again on its own.
    Failed(String),
    /// Nothing was built for a reason that is not the steps' (the runtime
    /// cannot build, or could not just now); the next need tries again.
    Unbuilt(String),
}

fn known() -> &'static Mutex<HashMap<String, Known>> {
    static KNOWN: LazyLock<Mutex<HashMap<String, Known>>> = LazyLock::new(Default::default);
    &KNOWN
}

fn remember(key: &str, outcome: Known) {
    known().lock().unwrap().insert(key.to_string(), outcome);
}

/// Take in what the store recorded of earlier builds, so what repositories
/// and sessions stand on is known before anything is built in this process:
/// each key's newest finished image, else its newest failure. A build a
/// restart cut short is no failure of the steps, and is tried again.
pub fn load(store: &Store) {
    let Ok(rows) = store.repo_image_builds(ROW_PATH, KIND) else {
        return;
    };
    let mut seen = HashMap::new();
    // Newest first: a finished image stands over any later failure.
    for row in rows.iter().filter(|row| row.status == "ready") {
        seen.entry(row.recipe_hash.clone())
            .or_insert_with(|| Known::Ready(row.image.clone()));
    }
    for row in rows
        .iter()
        .filter(|row| row.status == "failed" && row.error != crate::store::RESTARTED)
    {
        seen.entry(row.recipe_hash.clone())
            .or_insert_with(|| Known::Failed(row.error.clone()));
    }
    known().lock().unwrap().extend(seen);
}

/// Why sessions and checks are refused while the steps' last build failed.
fn refusal(error: &str) -> String {
    format!(
        "the node's tools image ([sandbox] build) did not build: {error}; \
         `tracon repo build --tools` tries again"
    )
}

/// What the node's own sessions and every repository's image stand on now:
/// `None` with no `[sandbox] build` (the stock base), the tools image when it
/// is built, and why not when it is not. Only reads: [`ensure`] builds.
pub fn current(cfg: &Config) -> Result<Option<String>, String> {
    let Some(layer) = layer(cfg) else {
        return Ok(None);
    };
    let base = crate::sandbox_images::active_base().ok_or(UNPINNED)?;
    match known().lock().unwrap().get(&key(&base, &layer)) {
        Some(Known::Ready(image)) => Ok(Some(image.clone())),
        Some(Known::Failed(error)) => Err(refusal(error)),
        Some(Known::Unbuilt(why)) => Err(why.clone()),
        None => Err(NOT_BUILT.into()),
    }
}

/// Whether [`ensure`] would build now rather than answer from what it has:
/// steps are configured, the base is pinned, and nothing is known of their
/// image yet. A session says it is waiting for the build.
pub fn will_build(cfg: &Config) -> bool {
    let (Some(layer), Some(base)) = (layer(cfg), crate::sandbox_images::active_base()) else {
        return false;
    };
    !matches!(
        known().lock().unwrap().get(&key(&base, &layer)),
        Some(Known::Ready(_) | Known::Failed(_))
    )
}

/// One tools build at a time: two needs at once wait for one image.
fn build_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &LOCK
}

/// Make sure the tools image for `[sandbox] build` as it stands is built,
/// building it if it is not; `again` builds it even when it is, and tries
/// again steps that failed. `Ok(None)` with no steps configured. `Err` is
/// what every session and check is refused with meanwhile.
pub async fn ensure(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    again: bool,
) -> Result<Option<String>, String> {
    let Some(layer) = layer(cfg) else {
        return Ok(None);
    };
    let base = crate::sandbox_images::active_base().ok_or(UNPINNED)?;
    let key = key(&base, &layer);
    let _building = build_lock().lock().await;
    let unbuilt = |why: String| {
        remember(&key, Known::Unbuilt(why.clone()));
        why
    };
    let lacking = |why: String| {
        unbuilt(format!(
            "[sandbox] build is set, but this node cannot make its tools image: {why}"
        ))
    };
    let Some(images) = backend.image_store() else {
        return Err(lacking(format!(
            "the {} runtime cannot build images",
            backend.kind()
        )));
    };
    if !again {
        let ready = store
            .ready_repo_image_of(ROW_PATH, KIND, &key)
            .map_err(|error| error.to_string())?;
        if let Some(row) = ready {
            // One a registry could not be asked about is used as it stands.
            if images.presence(&row.image).await != Presence::Absent {
                remember(&key, Known::Ready(row.image.clone()));
                return Ok(Some(row.image));
            }
        }
        let latest = store
            .latest_repo_image_of(ROW_PATH, KIND, &key)
            .map_err(|error| error.to_string())?;
        if let Some(row) =
            latest.filter(|row| row.status == "failed" && row.error != crate::store::RESTARTED)
        {
            remember(&key, Known::Failed(row.error.clone()));
            return Err(refusal(&row.error));
        }
    }
    let steps = backend.steps_builder().map_err(lacking)?;
    if let Some(why) = images.unavailable().await {
        return Err(unbuilt(format!(
            "the node's tools image ([sandbox] build) could not be built now: {why}"
        )));
    }
    let id = store
        .start_repo_image(&RepoImageStart {
            repo_path: ROW_PATH,
            kind: KIND,
            recipe_hash: &key,
            source_ref: "",
            source_commit: "",
            parent_image: &base,
        })
        .map_err(|error| error.to_string())?;
    tracing::info!(key = %key, steps = layer.steps.len(), "building the node's tools image");
    let begun = std::time::Instant::now();
    let built = build(images, steps, &base, &layer, &key, &id)
        .await
        .map_err(crate::gc::with_disk_full_hint);
    let outcome = match &built {
        Ok(_) => "built",
        Err(failure) if failure.transient => "transient",
        Err(_) => "failed",
    };
    crate::telemetry::telemetry().image_built(KIND, None, outcome, begun.elapsed());
    match built {
        Ok(built) => {
            let _ = store.finish_repo_image(&id, Ok(&built.image), &built.log_tail, &[]);
            remember(&key, Known::Ready(built.image.clone()));
            tracing::info!(image = %built.image, "built the node's tools image");
            supersede(images, store, Some(&built.image)).await;
            Ok(Some(built.image))
        }
        Err(failure) => {
            let error = described(&failure, &layer.steps);
            tracing::warn!(%error, "the node's tools image build failed");
            match failure.transient {
                true => {
                    let _ = store.abandon_repo_image(&id);
                    Err(unbuilt(format!(
                        "the node's tools image ([sandbox] build) could not be built now: {error}"
                    )))
                }
                false => {
                    let _ = store.finish_repo_image(&id, Err(&error), &failure.log_tail, &[]);
                    remember(&key, Known::Failed(error.clone()));
                    Err(refusal(&error))
                }
            }
        }
    }
}

/// Make `layer`'s steps into the image tagged for build `id`, on `base`, as a
/// repository's `build` steps are made: one `RUN` each as root, then back to
/// the base's own user, home and directory.
async fn build(
    images: &dyn ImageStore,
    builder: &dyn StepsBuilder,
    base: &str,
    layer: &Layer,
    key: &str,
    id: &str,
) -> Result<BuiltImage, BuildFailure> {
    let staged = |error: String| BuildFailure {
        error,
        ..Default::default()
    };
    let stage = crate::repo_image::stage_dir(images).map_err(|e| staged(e.to_string()))?;
    let containerfile = stage.path().join("Tools.Containerfile");
    std::fs::write(
        &containerfile,
        crate::repo_image::steps_containerfile(base, &layer.steps),
    )
    .map_err(|e| staged(e.to_string()))?;
    let empty = stage.path().join("empty");
    std::fs::create_dir_all(&empty).map_err(|e| staged(e.to_string()))?;
    builder
        .build_steps(
            ImageBuild {
                tag: &crate::repo_image::build_tag(&image_name(), key, id),
                containerfile: &containerfile,
                context: &empty,
                labels: &crate::repo_image::build_labels(key),
                timeout: crate::repo_image::BUILD_TIMEOUT,
            },
            &StepsBuild {
                base,
                steps: &layer.steps,
                hosts: &layer.hosts,
            },
        )
        .await
}

/// A failed build in words that name the step: a sandbox's run says it
/// itself; a builder's log is read for the last step it ran and the exit
/// status it reported.
fn described(failure: &BuildFailure, steps: &[String]) -> String {
    if failure.error.starts_with("build step ") {
        return failure.error.clone();
    }
    let Some(step) = failed_step(&failure.log_tail, steps) else {
        return failure.error.clone();
    };
    match exit_status(&failure.log_tail) {
        Some(code) => format!("build step {step} failed (exit {code}): {}", failure.error),
        None => format!("build step {step} failed: {}", failure.error),
    }
}

/// Which of `steps` (from 1) the last line of `log` naming one is about: a
/// builder prints each `RUN` as the Containerfile has it.
fn failed_step(log: &str, steps: &[String]) -> Option<usize> {
    let written: Vec<String> = steps
        .iter()
        .map(|step| serde_json::json!(["/bin/sh", "-ec", step]).to_string())
        .collect();
    log.lines().rev().find_map(|line| {
        written
            .iter()
            .position(|argv| line.contains(argv.as_str()))
            .map(|at| at + 1)
    })
}

/// The exit status the last line of `log` reporting one gives: Podman's
/// `exit status 1`, BuildKit's `exit code: 1`.
fn exit_status(log: &str) -> Option<i32> {
    log.lines().rev().find_map(|line| {
        ["exit status ", "exit code: "].iter().find_map(|said| {
            let at = line.rfind(said)? + said.len();
            let digits: String = line[at..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits.parse().ok()
        })
    })
}

/// The tools images something current stands on: each repository's newest
/// finished build of each kind (its image, a trial, its snapshot), and what
/// each open session started from.
pub fn in_use(store: &Store) -> HashSet<String> {
    in_use_where(store, |_| true)
}

/// [`in_use`], counting only the trials of a repository `named` says no
/// entry names any more, as `tracon gc` does: its other builds are
/// removed, and the tools image under them goes on the pass after.
fn in_use_where(store: &Store, named: impl Fn(&str) -> bool) -> HashSet<String> {
    let mut out = HashSet::new();
    let paths: std::collections::BTreeSet<String> = store
        .repo_images()
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.repo_path)
        .filter(|path| path != ROW_PATH)
        .collect();
    for path in paths {
        let retired = !named(&path);
        let mut kinds = HashSet::new();
        for row in store.ready_repo_images(&path).unwrap_or_default() {
            if retired && row.kind != crate::repo_image::TRIAL {
                continue;
            }
            if kinds.insert(row.kind.clone()) && !row.tools_image.is_empty() {
                out.insert(row.tools_image);
            }
        }
    }
    for session in store.list_sessions(None).unwrap_or_default() {
        if session.archived_ms.is_some() {
            continue;
        }
        let Ok(Some(started)) = store.last_event_payload(&session.id, "session_started") else {
            continue;
        };
        for field in ["image", "toolchain_image"] {
            let Some(image) = started[field].as_str().filter(|i| !i.is_empty()) else {
                continue;
            };
            if is_tools(image) {
                out.insert(image.to_string());
            } else if let Ok(Some(row)) = store.repo_image_built_as(image) {
                if !row.tools_image.is_empty() {
                    out.insert(row.tools_image);
                }
            }
        }
    }
    out
}

/// The tools image `image` is, or stands on as a repository image this node
/// built on one; empty for anything on the stock base.
pub fn under(store: &Store, image: &str) -> String {
    if is_tools(image) {
        return image.to_string();
    }
    store
        .repo_image_built_as(image)
        .ok()
        .flatten()
        .map(|row| row.tools_image)
        .unwrap_or_default()
}

/// How many superseded tools images past the kept ones a pass looks at:
/// anything older an earlier pass removed, or `tracon gc` offers.
const OLD: usize = 3;

/// Remove the tools images a newer build superseded, once nothing current
/// stands on them ([`in_use`]): run after every tools build, and after every
/// repository image or snapshot, whose rebuild on a newer tools image may
/// have been the last thing on an older one. The newest is kept, and on a
/// store that keeps a previous generation (a registry), the one before it;
/// `current` is kept too, whichever it is.
pub(crate) async fn supersede(images: &dyn ImageStore, store: &Store, current: Option<&str>) {
    let Ok(rows) = store.ready_repo_images(ROW_PATH) else {
        return;
    };
    let rows: Vec<_> = rows.into_iter().filter(|row| row.kind == KIND).collect();
    let depth = match images.retains_previous() {
        true => 2,
        false => 1,
    };
    if rows.len() <= depth {
        return;
    }
    let in_use = in_use(store);
    let mut seen = HashSet::new();
    for row in rows.iter().take(depth) {
        seen.insert(row.image.as_str());
    }
    for row in rows.iter().skip(depth).take(OLD) {
        let image = row.image.as_str();
        if image.is_empty()
            || Some(image) == current
            || in_use.contains(image)
            || !seen.insert(image)
        {
            continue;
        }
        images.remove(image).await;
        tracing::info!(%image, "removed a superseded tools image");
    }
}

/// What `tracon gc` keeps of the tools images: the one the node's
/// `[sandbox] build` stands for now (the newest built, until the base is
/// pinned to say which), and each one something current stands on.
pub fn kept(cfg: &Config, store: &Store) -> Vec<crate::image_gc::Kept> {
    let mut kept = Vec::new();
    if let Some(layer) = layer(cfg) {
        let row = match crate::sandbox_images::active_base() {
            Some(base) => store
                .ready_repo_image_of(ROW_PATH, KIND, &key(&base, &layer))
                .ok()
                .flatten(),
            None => store.ready_repo_image(ROW_PATH, KIND).ok().flatten(),
        };
        if let Some(row) = row {
            kept.push(crate::image_gc::Kept {
                reference: row.image,
                why: "the node's current tools image ([sandbox] build)".into(),
            });
        }
    }
    let repos = cfg.repos();
    let named = |path: &str| {
        repos
            .iter()
            .any(|entry| entry.matches(std::path::Path::new(path)))
    };
    let mut standing: Vec<String> = in_use_where(store, named).into_iter().collect();
    standing.sort();
    for image in standing {
        kept.push(crate::image_gc::Kept {
            reference: image,
            why: "a current build or an open session stands on this tools image".into(),
        });
    }
    kept
}

/// The newest build of the tools image `[sandbox] build` names now, for
/// `repo ls` and Settings, with the steps and why nothing runs on it, when
/// nothing can.
pub fn status(cfg: &Config, store: &Store) -> Option<serde_json::Value> {
    let layer = layer(cfg)?;
    let build = crate::sandbox_images::active_base().and_then(|base| {
        store
            .latest_repo_image_of(ROW_PATH, KIND, &key(&base, &layer))
            .ok()
            .flatten()
    });
    Some(serde_json::json!({
        "steps": layer.steps,
        "hosts": layer.hosts,
        "build": build,
        "image": current(cfg).ok().flatten(),
        // Not built yet is no refusal: the next need builds it.
        "refused": current(cfg).err().filter(|why| why != NOT_BUILT),
        // A build under way, or waiting for one: its row may not be there yet.
        "busy": build_lock().try_lock().is_err(),
    }))
}

/// Forget what this process knows of `cfg`'s image, as a restart does.
#[cfg(test)]
pub(crate) fn forget_for_test(cfg: &Config) {
    if let (Some(layer), Some(base)) = (layer(cfg), crate::sandbox_images::active_base()) {
        known().lock().unwrap().remove(&key(&base, &layer));
    }
}

#[cfg(test)]
mod tests;
