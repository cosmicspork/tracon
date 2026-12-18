//! A channel's changed repository record, built where the repository was.
//!
//! When the record a repository runs with changes (`crate::repo_records`),
//! each node that built that repository rebuilds what it built from the old
//! one: the repository's image (`repo_image::ensure_base`), and the prepared
//! snapshot its runs start from (`repo_image::try_warm_base_cache`). Then it
//! removes the images built from the old record, each once no open session
//! started from it; one still in use is tried again on a later pass. A
//! session already running keeps its sandbox.
//!
//! A node says how its builds stand on the repository's channel
//! (`Payload::RepoBuilds`): rebuilding, built, or failed at a step. It keeps
//! what every node said (`repo_build`), so Settings shows, per repository,
//! where the current record is built, rebuilding, failed, or still to be
//! built on a node that is away.
//!
//! One pass at a time, in one task: a pass compares each record with what
//! this node last said of it, so a pass after a restart picks up a rebuild a
//! stop cut short, and one on a node that already built the current record
//! does nothing. A failed rebuild is not retried on its own, as
//! `ensure_base` does not retry a failed recipe: the operator rebuilds it.
//!
//! A repository built from `build` steps has no recipe until the boundary
//! has pinned the stock base the steps stand on. A pass before that holds
//! it back without saying anything (#1384), and the pass the pin wakes
//! builds it.
//!
//! A node whose runtime cannot build images (a Kubernetes node with no
//! builder, say, that built on the cluster before) does not try: it says
//! `no_builder` for the current record, once, so no node lists it as failed
//! or pending there (#1385).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use proto::repo_record::{RepoBuild, RepoRecord};

use crate::boundary::{Backend, Presence};
use crate::config::Config;
use crate::repo_image::{Ensured, BASE};
use crate::sandbox_images::SNAPSHOT;
use crate::store::Store;

/// How often a pass runs when no record changed: to retry removing what a
/// session still used.
const PASS: Duration = Duration::from_secs(10 * 60);

/// Where the images still to remove are kept: a JSON list of references.
const RETIRED_KEY: &str = "repo_retired_images";

/// How many builds of each kind older than the current one a rebuild looks
/// at for removal. Anything older the build that superseded it removed.
const OLD_PER_KIND: usize = 3;

/// Run passes for as long as the node runs: one now, one after each record
/// the node keeps or signs, and one every [`PASS`].
pub async fn run(manager: crate::session::Manager, cfg: Arc<Config>) {
    loop {
        reconcile(
            manager.backend().as_ref(),
            &cfg,
            manager.store(),
            manager.node_id(),
        )
        .await;
        tokio::select! {
            _ = cfg.recorded.loaded() => {}
            _ = crate::sandbox_images::pinned() => {}
            _ = tokio::time::sleep(PASS) => {}
        }
    }
}

/// One pass: retry removing what a session held, then rebuild each
/// repository whose record changed since this node last built it. How many
/// repositories it rebuilt.
pub async fn reconcile(backend: &dyn Backend, cfg: &Config, store: &Store, me: &str) -> usize {
    retry_retired(backend, store).await;
    let mut rebuilt = 0;
    for held in store.repo_records().unwrap_or_default() {
        let record = held.record;
        if record.setup.is_none() {
            continue;
        }
        let clones = built_clones(cfg, store, &record.repo);
        if clones.is_empty() {
            continue;
        }
        let own = store.repo_build_get(&record.repo, me).ok().flatten();
        // `no_builder` stands only while there is still no builder: one
        // added since builds the current record.
        let can_build = backend.image_store().is_some();
        let settled = own.is_some_and(|row| {
            row.build.issued_ms == record.issued_ms
                && row.build.state != "rebuilding"
                && !(row.build.state == "no_builder" && can_build)
        });
        if settled {
            continue;
        }
        if !can_build
            && clones
                .iter()
                .any(|clone| crate::repo_image::building_entry(cfg, clone).is_some())
        {
            say(cfg, store, me, &record, "no_builder", None, None);
            continue;
        }
        if waits_for_pinned_base(cfg, &clones) {
            tracing::debug!(repo = %record.repo, "rebuild held until the boundary pins the stock base");
            continue;
        }
        rebuild(backend, cfg, store, me, &record, &clones).await;
        rebuilt += 1;
    }
    rebuilt
}

/// Whether a clone of the repository is built from `build` steps, or on the
/// node's tools image, while the stock base they stand on is not pinned yet:
/// not a failure of the recipe, only a boundary still converging.
fn waits_for_pinned_base(cfg: &Config, clones: &[PathBuf]) -> bool {
    let tools = crate::tools_image::layer(cfg).is_some();
    crate::sandbox_images::active_base().is_none()
        && clones.iter().any(|clone| {
            crate::repo_image::building_entry(cfg, clone)
                .is_some_and(|entry| tools || !entry.build.is_empty())
        })
}

/// The clones of `repo` this node built for that run with its record: each
/// clone a build row names whose first matching entry is the record's.
pub fn built_clones(cfg: &Config, store: &Store, repo: &str) -> Vec<PathBuf> {
    let repos = cfg.repos();
    let mut out: Vec<PathBuf> = store
        .repo_images()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.kind == BASE || row.kind == SNAPSHOT)
        .map(|row| PathBuf::from(row.repo_path))
        .filter(|path| {
            repos
                .iter()
                .find(|entry| entry.matches(path))
                .and_then(crate::repo_records::identity)
                .is_some_and(|identity| identity == repo)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Rebuild each clone of `record`'s repository, saying how it goes, and
/// remove what the old record built once it is rebuilt.
async fn rebuild(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    me: &str,
    record: &RepoRecord,
    clones: &[PathBuf],
) {
    tracing::info!(repo = %record.repo, channel = %record.channel, clones = clones.len(), "rebuilding for a changed repository record");
    for clone in clones {
        let began_ms = crate::store::now_ms();
        say(cfg, store, me, record, "rebuilding", Some("image"), None);
        let failed = |error: String| (Some("image"), error);
        let outcome = match crate::repo_image::ensure_base(backend, cfg, store, clone, false).await
        {
            Ensured::Stale { error, .. } => Err(failed(error)),
            Ensured::Unavailable { reason } => Err(failed(reason)),
            Ensured::Unconfigured | Ensured::Current(_) | Ensured::Rebuilt(_) => Ok(()),
        };
        let outcome = match outcome {
            Ok(()) => {
                say(cfg, store, me, record, "rebuilding", Some("snapshot"), None);
                crate::repo_image::try_warm_base_cache(backend, cfg, store, clone)
                    .await
                    .map_err(|error| (Some("snapshot"), error))
            }
            failed => failed,
        };
        if let Err((step, error)) = outcome {
            tracing::warn!(repo = %record.repo, clone = %clone.display(), step = step.unwrap_or_default(), %error, "rebuild for a changed repository record failed");
            say(cfg, store, me, record, "failed", step, Some(error));
            return;
        }
        say(cfg, store, me, record, "rebuilding", Some("cleanup"), None);
        retire(backend, cfg, store, clone, began_ms).await;
    }
    say(cfg, store, me, record, "built", None, None);
}

/// Keep and send what this node says of its builds of `record`'s
/// repository. Each says a later `at_ms` than the last, so a receiver keeps
/// the newest even within one millisecond.
fn say(
    cfg: &Config,
    store: &Store,
    me: &str,
    record: &RepoRecord,
    state: &str,
    step: Option<&str>,
    error: Option<String>,
) {
    let last = store
        .repo_build_get(&record.repo, me)
        .ok()
        .flatten()
        .map_or(0, |row| row.build.at_ms);
    let build = RepoBuild {
        repo: record.repo.clone(),
        issued_ms: record.issued_ms,
        state: state.to_string(),
        step: step.map(str::to_string),
        error: error.map(|e| cut(&e)),
        at_ms: crate::store::now_ms().max(last + 1),
    };
    if let Err(error) = store.repo_build_put(me, &record.channel, &build) {
        tracing::warn!(repo = %record.repo, %error, "a repository build's state was not kept");
        return;
    }
    cfg.recorded.say(record.channel.clone(), build);
}

fn cut(error: &str) -> String {
    let max = proto::repo_record::MAX_BUILD_ERROR;
    if error.len() <= max {
        return error.to_string();
    }
    let mut end = max;
    while !error.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &error[..end])
}

/// Whether `build`, from `node` on `channel`, is one to keep: its state is
/// one this node knows and the channel owns the repository's record.
pub fn receivable(store: &Store, channel: &str, build: &RepoBuild) -> bool {
    proto::repo_record::BUILD_STATES.contains(&build.state.as_str())
        && store
            .repo_record_get(&build.repo)
            .ok()
            .flatten()
            .is_some_and(|held| held.record.channel == channel)
}

/// Remove the images `clone`'s builds from before `began_ms` left, other
/// than what its current builds still name: each repository image and the
/// image it was built from (never the stock base), and each prepared
/// snapshot. One an open session
/// started from, or that the runtime would not remove, is kept to try again.
async fn retire(backend: &dyn Backend, cfg: &Config, store: &Store, clone: &Path, began_ms: i64) {
    let Ok(rows) = store.ready_repo_images(&clone.to_string_lossy()) else {
        return;
    };
    let kept = kept_images(store);
    let mut seen: std::collections::HashMap<&str, usize> = Default::default();
    let mut doomed = Vec::new();
    for row in &rows {
        let count = seen.entry(row.kind.as_str()).or_default();
        *count += 1;
        if *count == 1 || *count > OLD_PER_KIND + 1 || row.started_ms >= began_ms {
            continue;
        }
        if row.kind == BASE {
            doomed.push(row.image.clone());
            doomed.push(row.parent_image.clone());
        } else if row.kind == SNAPSHOT {
            doomed.push(row.image.clone());
        }
    }
    // A build-steps image stands on the stock base, which is no build's.
    let stock = crate::image_gc::repository_of(&cfg.sandbox.base_image_ref()).to_string();
    doomed.retain(|image| {
        !image.is_empty() && !kept.contains(image) && crate::image_gc::repository_of(image) != stock
    });
    doomed.sort();
    doomed.dedup();
    if doomed.is_empty() {
        return;
    }
    let mut retired = read_retired(store);
    retired.extend(doomed);
    retired.sort();
    retired.dedup();
    write_retired(store, &remove_unused(backend, store, retired).await);
}

/// Try again to remove what an earlier rebuild could not.
async fn retry_retired(backend: &dyn Backend, store: &Store) {
    let retired = read_retired(store);
    if retired.is_empty() {
        return;
    }
    write_retired(store, &remove_unused(backend, store, retired).await);
}

/// Remove each image nothing current names and no open session started
/// from. Those that stay: still in use, or still there after removing.
async fn remove_unused(backend: &dyn Backend, store: &Store, images: Vec<String>) -> Vec<String> {
    let Some(held) = backend.image_store() else {
        return Vec::new();
    };
    let kept = kept_images(store);
    let in_use = images_in_use(store);
    let mut left = Vec::new();
    for image in images {
        // Built again since (a record changed back): it is current now.
        if kept.contains(&image) {
            continue;
        }
        if in_use.contains(&image) {
            left.push(image);
            continue;
        }
        held.remove(&image).await;
        if held.presence(&image).await == Presence::Present {
            left.push(image);
        } else {
            tracing::info!(%image, "removed an image an older repository record built");
        }
    }
    left
}

/// What every repository's current builds name: the newest ready build of
/// each kind, and the image it was built from.
fn kept_images(store: &Store) -> HashSet<String> {
    let mut kept = HashSet::new();
    let paths: std::collections::BTreeSet<String> = store
        .repo_images()
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.repo_path)
        .collect();
    for path in paths {
        let mut kinds = HashSet::new();
        for row in store.ready_repo_images(&path).unwrap_or_default() {
            if kinds.insert(row.kind.clone()) {
                kept.insert(row.image);
                kept.insert(row.parent_image);
            }
        }
    }
    kept.remove("");
    kept
}

/// The images each session not yet archived started from.
fn images_in_use(store: &Store) -> HashSet<String> {
    let mut out = HashSet::new();
    for session in store.list_sessions(None).unwrap_or_default() {
        if session.archived_ms.is_some() {
            continue;
        }
        let Ok(Some(started)) = store.last_event_payload(&session.id, "session_started") else {
            continue;
        };
        for field in ["image", "toolchain_image"] {
            if let Some(image) = started[field].as_str().filter(|i| !i.is_empty()) {
                out.insert(image.to_string());
            }
        }
    }
    out
}

fn read_retired(store: &Store) -> Vec<String> {
    store
        .kv_get(RETIRED_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_retired(store: &Store, images: &[String]) {
    let written = match images.is_empty() {
        true => store.kv_delete(RETIRED_KEY).map(|_| ()),
        false => store.kv_put(
            RETIRED_KEY,
            &serde_json::to_string(images).unwrap_or_default(),
        ),
    };
    if let Err(error) = written {
        tracing::warn!(%error, "the images still to remove were not kept");
    }
}
