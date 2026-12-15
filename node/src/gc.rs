//! Reclaiming runtime storage whose owner is over.
//!
//! The node creates runtime volumes on demand and, apart from a check run's,
//! never removes them itself: a session's workspace outlives it for resume
//! and export, and its harness state for backup and restore. Once nothing can
//! use one, it is only disk. A sweep names every volume of this node's and
//! the host directories that shadow them, says for each whether its owner is
//! over and why, and removes only when asked to. This node's volumes are the
//! ones named with its `[boundary] resource_prefix` (`tracon` unless set,
//! which the names below assume); another node sharing the container host
//! names its own differently, and the sweep never lists them.
//!
//! Ownership is read from the name. `tracon-scratch-<session>` belongs to a
//! session; `tracon-workspace-<id>` to every open session using that
//! workspace; `tracon-cache-w-<id>` to that same workspace, whose sessions
//! installed into it before session caches were kept per repository;
//! `tracon-check-<run>` to a check run, as `tracon-prep-…`, `tracon-warm-…`,
//! a setup trial's `tracon-try-…` and a `fetch_branch`'s bundle
//! `tracon-fetch-…` are to the run that made them;
//! `tracon-svcdata-<hash>` to a repository's catalogue service
//! (`crate::service_volume`): kept while a `[[repo]]` entry names the
//! repository, and otherwise gone with the repository's data;
//! `tracon-cache-<hash>` — a repository's base cache, or as
//! `tracon-cache-r-<hash>` its sessions' build cache — to nobody (it is
//! rebuilt on demand, so it goes only when asked for). The
//! node-wide volumes are never candidates, and neither is a name this node
//! does not recognize. A publication's working repository under
//! `publishers/`, and its bundle beside it, belong to that publication until
//! it is settled.
//!
//! Where sandboxes run from the bundle: a harness bundle under
//! `bundles/` belongs to the node's version, and one of any other version is
//! never mounted again. A download's `.incoming-*` directory a day old was
//! left by a fetch that never finished; a younger one may still be written,
//! by this process or another. On Kubernetes the node serves each bundle as a tar
//! beside them (`served-<key>.tar`, keyed by the bundle directory's path):
//! one of a bundle it serves now stays, any other is another version's, and
//! a `.partial` a day old was left by a pack that never finished. A
//! repository's prepared snapshot (an image) belongs
//! to the repository while it is the latest one prepared, and is otherwise
//! superseded.
//!
//! A container a copy into or out of a volume made (`tracon-transfer-…`)
//! belongs to that copy, which removes it when it ends; one a day old was
//! left by a copy that never finished, and goes first, so the image and the
//! volume it holds as in use go in the same sweep. A workspace's directory
//! goes only with its volume: when the volume could not be removed, the
//! directory stays beside it.
//!
//! A staging copy beside the volumes the node keeps for its sandboxes
//! (`<volume>.staging-<id>`) belongs to the import, clone or sync writing
//! it, and goes once none in this process is and it is an hour old. One a
//! swap moved aside (`…-old`) whose volume is missing is that volume's only
//! copy: it stays, and the node puts it back at its next start.
//!
//! Images on Podman and in Apple's `container` store are swept by
//! `crate::image_gc`: only those carrying this node's owner labels, by class
//! (superseded bases, repository images, snapshots, dangling builds, and with
//! `--legacy` what sandbox images retired, and the stock base tags of other
//! releases), with what each would free.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::boundary::Backend;
use crate::config::Config;
use crate::store::Store;

/// A workspace nothing references yet may be about to be: a browser import
/// is referenced only once a session starts on it.
pub const WORKSPACE_GRACE_MS: i64 = 24 * 60 * 60 * 1000;

/// A staging copy no sync in this process owns may still be an import's or
/// a clone's, which are not registered: one is left this long. A sync
/// gives up after minutes.
pub const STAGING_GRACE_MS: i64 = 60 * 60 * 1000;

/// What `session::materialize` names the volumes every session shares,
/// after the prefix.
const NODE_WIDE: [&str; 2] = ["harness-state", "probe-scratch"];

/// A volume name less this node's prefix and its `-`, or `None` when the
/// volume is not named for a node with `prefix`.
fn own_rest<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    name.strip_prefix(prefix)?.strip_prefix('-')
}

/// Whether a runtime volume is named for this node.
pub fn is_own(name: &str) -> bool {
    own_rest(name, crate::config::resource_prefix()).is_some()
}

/// What a sweep knows about the owners of runtime storage.
#[derive(Debug)]
pub struct Owners {
    /// This node's `[boundary] resource_prefix`: a volume without it is
    /// another node's.
    pub prefix: String,
    /// Sessions on this node that are not archived.
    pub open_sessions: HashSet<String>,
    /// Every session this node has run.
    pub known_sessions: HashSet<String>,
    /// Workspace ids, as their volume names carry them, that an open session
    /// or a retryable import still uses.
    pub used_workspaces: HashSet<String>,
    pub running_checks: HashSet<String>,
    /// Publications neither opened nor failed, whose recovery may still look.
    pub unsettled_publications: HashSet<String>,
    pub now_ms: i64,
    /// Dependency caches are candidates too.
    pub caches: bool,
    /// The snapshot each repository runs now (`name@sha256:…`).
    pub snapshots: HashSet<String>,
    /// The version whose harness bundle this node mounts.
    pub version: String,
    /// Images this node's current builds, snapshots and open sessions name.
    pub kept_images: Vec<crate::image_gc::Kept>,
    /// Repositories (clone paths) open sessions on this node run on.
    pub used_repositories: HashSet<String>,
    /// Repositories with builds recorded that no `[[repo]]` entry names and
    /// no open session runs on: nothing builds or prepares for them again, so
    /// their last builds and snapshots are superseded rather than current.
    /// A managed clone whose entry was removed is one of them.
    pub retired_repositories: HashSet<String>,
    /// The file names under `bundles/` of the tars of the bundles this node
    /// serves now (`crate::provider::kubernetes::served_tar_name`).
    pub served_tars: HashSet<String>,
    /// Each repository's service volumes (`crate::service_volume`), by
    /// volume name, with whether the node still builds for the repository:
    /// a volume whose repository is retired goes with the repository's
    /// data.
    pub service_volumes: std::collections::HashMap<String, ServiceVolumeOwner>,
}

/// Whose data a service volume is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceVolumeOwner {
    pub repo: String,
    pub service: String,
    /// A `[[repo]]` entry still names the repository, or an open session
    /// runs on it.
    pub current: bool,
}

impl Default for Owners {
    fn default() -> Self {
        Owners {
            prefix: crate::config::DEFAULT_RESOURCE_PREFIX.into(),
            open_sessions: HashSet::new(),
            used_repositories: HashSet::new(),
            known_sessions: HashSet::new(),
            used_workspaces: HashSet::new(),
            running_checks: HashSet::new(),
            unsettled_publications: HashSet::new(),
            now_ms: 0,
            caches: false,
            snapshots: HashSet::new(),
            version: String::new(),
            kept_images: Vec::new(),
            retired_repositories: HashSet::new(),
            served_tars: HashSet::new(),
            service_volumes: std::collections::HashMap::new(),
        }
    }
}

impl Owners {
    /// `repos` is the `[[repo]]` table as it stands now.
    pub fn read(
        store: &Store,
        node_id: &str,
        caches: bool,
        repos: &[crate::config::Repo],
    ) -> Result<Self, crate::store::StoreError> {
        let mut owners = Owners {
            prefix: crate::config::resource_prefix().into(),
            now_ms: crate::store::now_ms(),
            caches,
            ..Default::default()
        };
        for session in store.list_sessions(None)? {
            if session.node_id != node_id {
                continue;
            }
            owners.known_sessions.insert(session.id.clone());
            if session.archived_ms.is_some() {
                continue;
            }
            owners.open_sessions.insert(session.id.clone());
            if !session.repo_path.starts_with("workspace://") {
                owners.used_repositories.insert(session.repo_path.clone());
            }
            let workspace = session
                .repo_path
                .strip_prefix("workspace://")
                .unwrap_or(&session.id);
            owners.used_workspaces.insert(workspace_key(workspace));
        }
        for workspace in store.retryable_import_workspaces()? {
            owners.used_workspaces.insert(workspace_key(&workspace));
        }
        owners.running_checks = store.running_check_run_ids()?;
        owners.unsettled_publications = store.publications_unsettled()?;
        owners.version = env!("CARGO_PKG_VERSION").to_string();
        let rows = store.repo_images()?;
        owners.retired_repositories = rows
            .iter()
            .map(|row| row.repo_path.clone())
            .filter(|repo| !owners.repository_is_current(repos, repo))
            .collect();
        // The latest ready snapshot of each repository the node still
        // builds for; rows are newest first within a repository.
        let mut latest = HashSet::new();
        let mut rows: Vec<_> = rows
            .into_iter()
            .filter(|row| row.kind == crate::sandbox_images::SNAPSHOT && row.status == "ready")
            .filter(|row| !owners.retired_repositories.contains(&row.repo_path))
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.started_ms));
        for row in rows {
            if latest.insert(row.repo_path.clone()) {
                owners.snapshots.insert(row.image);
            }
        }
        owners.kept_images = kept_images(store, &owners)?;
        owners.service_volumes = store
            .service_volumes()?
            .into_iter()
            .map(|row| {
                let current = owners.repository_is_current(repos, &row.repo_path);
                (
                    row.volume,
                    ServiceVolumeOwner {
                        repo: row.repo_path,
                        service: row.service,
                        current,
                    },
                )
            })
            .collect();
        Ok(owners)
    }
}

impl Owners {
    /// Whether the node still builds for `repo`: a `[[repo]]` entry names
    /// it, or an open session runs on it. A managed clone left behind by a
    /// removed entry is not enough: the clone outlives the entry, so its
    /// images would be kept forever. A setup trial for a repository no entry
    /// names yet keeps its newest build regardless (see `kept_images`).
    fn repository_is_current(&self, repos: &[crate::config::Repo], repo: &str) -> bool {
        repository_is_named(repos, Path::new(repo)) || self.used_repositories.contains(repo)
    }
}

/// Whether a `[[repo]]` entry names `repo`.
fn repository_is_named(repos: &[crate::config::Repo], repo: &Path) -> bool {
    repos.iter().any(|entry| entry.matches(repo))
}

/// What a repository's work runs in now: the newest finished build of each
/// kind (a stale one still stands while its successor fails) and what it
/// was built on, the current snapshots, and the images open sessions
/// started from. A repository the node no longer builds for has no current
/// build, save the newest trial an entry not yet approved would adopt.
fn kept_images(
    store: &Store,
    owners: &Owners,
) -> Result<Vec<crate::image_gc::Kept>, crate::store::StoreError> {
    use crate::image_gc::Kept;
    let mut kept = Vec::new();
    let repos: std::collections::BTreeSet<String> = store
        .repo_images()?
        .into_iter()
        .map(|row| row.repo_path)
        .collect();
    for repo in repos {
        // A setup trial builds for a repository before its entry exists, and
        // the entry the operator approves adopts that build, so a repository
        // no entry names yet still keeps its newest trial.
        let retired = owners.retired_repositories.contains(&repo);
        let mut kinds = HashSet::new();
        for row in store.ready_repo_images(&repo)? {
            // A session layer (`session:<harness>`) is from before sessions
            // ran from the bundle: nothing runs in it, so it keeps nothing.
            if row.kind == crate::sandbox_images::SNAPSHOT
                || row.kind.starts_with("session:")
                || (retired && row.kind != crate::repo_image::TRIAL)
                || !kinds.insert(row.kind.clone())
            {
                continue;
            }
            let why = format!("the current {} build of {repo}", row.kind);
            for reference in [&row.image, &row.parent_image] {
                if !reference.is_empty() {
                    kept.push(Kept {
                        reference: reference.clone(),
                        why: why.clone(),
                    });
                }
            }
        }
    }
    for snapshot in &owners.snapshots {
        kept.push(Kept {
            reference: snapshot.clone(),
            why: "a repository's current prepared snapshot".into(),
        });
    }
    for session in &owners.open_sessions {
        let Some(started) = store.last_event_payload(session, "session_started")? else {
            continue;
        };
        for field in ["image", "toolchain_image"] {
            if let Some(image) = started[field].as_str().filter(|i| !i.is_empty()) {
                kept.push(Kept {
                    reference: image.to_string(),
                    why: format!("session {session} is open and started from it"),
                });
            }
        }
    }
    Ok(kept)
}

/// A workspace id as its volume name and host directories carry it.
fn workspace_key(id: &str) -> String {
    let volume = crate::workspace::volume_name(id);
    volume
        .strip_prefix(&crate::config::resource_name("workspace-"))
        .unwrap_or(&volume)
        .to_string()
}

/// One piece of runtime storage and what the sweep makes of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// `container` (a transfer's), `volume`, `directory`, `file` (a
    /// publication's bundle), or `image`.
    pub kind: &'static str,
    /// The volume name, or the directory relative to the node's state dir.
    pub name: String,
    pub remove: bool,
    pub reason: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// An image's class (`crate::image_gc::Class`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<&'static str>,
    /// About what removing an image frees, in bytes; for a builder, what
    /// its cache takes on the host's disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The host disk a reclaimed builder returned, in bytes, as measured
    /// after it went.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freed: Option<u64>,
}

fn verdict(remove: bool, reason: impl Into<String>) -> (bool, String) {
    (remove, reason.into())
}

fn workspace_verdict(key: &str, created_ms: Option<i64>, owners: &Owners) -> (bool, String) {
    if owners.used_workspaces.contains(key) {
        return verdict(false, "an open session uses this workspace");
    }
    if created_ms.is_some_and(|created| owners.now_ms - created < WORKSPACE_GRACE_MS) {
        return verdict(
            false,
            "created in the last day; a session may be about to use it",
        );
    }
    verdict(true, "no open session uses this workspace")
}

fn session_verdict(id: &str, owners: &Owners, what: &str) -> (bool, String) {
    if owners.open_sessions.contains(id) {
        verdict(false, format!("session {id} is not archived"))
    } else if owners.known_sessions.contains(id) {
        verdict(true, format!("session {id} is archived; {what}"))
    } else {
        verdict(true, format!("no session {id} on this node"))
    }
}

/// Whether a runtime volume's owner is over.
pub fn classify_volume(name: &str, created_ms: Option<i64>, owners: &Owners) -> (bool, String) {
    let Some(name) = own_rest(name, &owners.prefix) else {
        return verdict(false, "not named for this node; another node may own it");
    };
    if NODE_WIDE.contains(&name) {
        return verdict(false, "node-wide; every session uses it");
    }
    if let Some(session) = name.strip_prefix("scratch-") {
        return session_verdict(
            session,
            owners,
            "its harness state can no longer be backed up, upgraded or restored",
        );
    }
    if let Some(key) = name.strip_prefix("workspace-") {
        return workspace_verdict(key, created_ms, owners);
    }
    // A repository a session reads beside its own: `reads-<n>-<session>`.
    if let Some((_, session)) = name
        .strip_prefix("reads-")
        .and_then(|rest| rest.split_once('-'))
    {
        return session_verdict(
            session,
            owners,
            "it is a read-only copy the session read, made again on its next start",
        );
    }
    if let Some(run) = name.strip_prefix("check-") {
        return if owners.running_checks.contains(run) {
            verdict(false, "the check is running")
        } else {
            verdict(true, "the check run has finished")
        };
    }
    // What one check run, one cache warm-up or one fetch_branch made for
    // itself, and removes itself when it ends. One still here a day later was
    // left by a run that did not finish.
    if ["prep-", "warm-", "try-", "fetch-"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return if created_ms.is_some_and(|created| owners.now_ms - created < WORKSPACE_GRACE_MS) {
            verdict(
                false,
                "made by a run in the last day; it may still be using it",
            )
        } else {
            verdict(true, "left by a run that did not finish")
        };
    }
    // A session's own cache lives and dies with its workspace; the
    // repositories' shared ones below go only when caches are asked for.
    if let Some(key) = name.strip_prefix("cache-w-") {
        return workspace_verdict(key, created_ms, owners);
    }
    if name.starts_with("cache-r-") {
        return if owners.caches {
            verdict(true, "session build cache; the next session rebuilds it")
        } else {
            verdict(
                false,
                "session build cache; included only when caches are asked for",
            )
        };
    }
    if name.starts_with("cache-") {
        return if owners.caches {
            verdict(true, "dependency cache; rebuilt when next needed")
        } else {
            verdict(
                false,
                "dependency cache; included only when caches are asked for",
            )
        };
    }
    if name.starts_with("svcdata-") {
        let full = format!("{}-{name}", owners.prefix);
        return match owners.service_volumes.get(&full) {
            None => verdict(
                false,
                "a service's data that no repository is recorded for; kept",
            ),
            Some(owner) if owner.current => verdict(
                false,
                format!(
                    "{}'s {} data, kept between its sessions; only the operator resets it",
                    owner.repo, owner.service
                ),
            ),
            Some(owner) => verdict(
                true,
                format!(
                    "{}'s {} data; no [[repo]] entry names the repository, so it goes with the \
                     repository's data",
                    owner.repo, owner.service
                ),
            ),
        };
    }
    if name.starts_with("provider-") {
        return verdict(
            true,
            "a sign-in container's volume; providers sign in natively now",
        );
    }
    verdict(false, "not a volume this node recognizes")
}

/// Whether a transfer's container is over: one still copying (running, or
/// made in the last day, as a copy holds a stopped container between its
/// steps) stays.
pub fn classify_transfer(
    transfer: &crate::boundary::TransferInfo,
    owners: &Owners,
) -> (bool, String) {
    if own_rest(&transfer.name, &owners.prefix).is_none() {
        return verdict(false, "not named for this node; another node may own it");
    }
    if transfer.running {
        return verdict(false, "running; a copy is under way");
    }
    if transfer
        .created_ms
        .is_none_or(|created| owners.now_ms - created < WORKSPACE_GRACE_MS)
    {
        return verdict(
            false,
            "made in the last day; its copy may still be under way",
        );
    }
    verdict(
        true,
        "left by a copy that did not finish; it holds its image and volume as in use",
    )
}

/// The volume a workspace's host directory is the shadow of, under `prefix`:
/// the two go together or not at all.
fn workspace_volume(item: &Item, prefix: &str) -> Option<String> {
    let key = item
        .name
        .strip_prefix("workspaces/")
        .or_else(|| item.name.strip_prefix("workspace-staging/"))?;
    Some(format!("{prefix}-workspace-{key}"))
}

/// Keep a workspace's directory whose volume this sweep could not remove.
fn hold_with_volume(item: &mut Item, failed_volumes: &HashSet<String>, prefix: &str) {
    if let Some(volume) = workspace_volume(item, prefix).filter(|v| failed_volumes.contains(v)) {
        item.remove = false;
        item.reason = format!("its volume {volume} could not be removed, so it stays with it");
    }
}

/// Whether a host directory under the state dir is still needed. `area` is
/// the directory it sits in, `entry` its own name.
pub fn classify_directory(
    area: &str,
    entry: &str,
    created_ms: Option<i64>,
    owners: &Owners,
) -> Option<(bool, String)> {
    match area {
        "sessions" => Some(session_verdict(
            entry,
            owners,
            "its staged configuration is unused",
        )),
        "workspaces" | "workspace-staging" => Some(workspace_verdict(entry, created_ms, owners)),
        "bundles" => Some(match entry {
            partial if partial.starts_with("served-") && partial.ends_with(".tar.partial") => {
                if created_ms.is_none_or(|created| owners.now_ms - created < WORKSPACE_GRACE_MS) {
                    verdict(
                        false,
                        "made in the last day; a pack may still be writing it",
                    )
                } else {
                    verdict(
                        true,
                        "left by a pack of a served bundle that did not finish",
                    )
                }
            }
            tar if tar.starts_with("served-") && tar.ends_with(".tar") => {
                if owners.served_tars.contains(tar) {
                    verdict(false, "the tar of a bundle this node serves now")
                } else {
                    verdict(
                        true,
                        "a served bundle of another version; this node never serves it",
                    )
                }
            }
            crate::service_bundle::DIR => verdict(
                false,
                "the release's browser bundles; the node removes other Chrome versions itself",
            ),
            version if version == owners.version => {
                verdict(false, "the harness bundle this node mounts")
            }
            // By age, not by `crate::bundle::fetching`: the download may
            // be another process's (`tracon setup`, or the node while
            // `tracon gc --apply` sweeps).
            incoming if incoming.starts_with(".incoming-") => {
                if created_ms.is_none_or(|created| owners.now_ms - created < WORKSPACE_GRACE_MS) {
                    verdict(
                        false,
                        "made in the last day; a download may still be writing it",
                    )
                } else {
                    verdict(true, "an interrupted download of a harness bundle")
                }
            }
            _ => verdict(
                true,
                "a harness bundle of another version; this node never mounts it",
            ),
        }),
        // Every attempt makes both afresh from the candidate, so once the
        // publication is settled they serve nothing.
        "publishers" => {
            let id = entry.strip_suffix(".bundle").unwrap_or(entry);
            Some(match owners.unsettled_publications.contains(id) {
                true => verdict(
                    false,
                    format!("publication {id} is not settled; its recovery may still look"),
                ),
                false => verdict(
                    true,
                    format!("publication {id} is opened, failed or gone; a retry starts afresh"),
                ),
            })
        }
        _ => None,
    }
}

/// Whether a staging copy beside the volumes (see
/// [`crate::boundary::staging_of`]) is still needed. `old` is a volume's own
/// copy a swap moved aside, `volume_exists` whether that volume is there.
pub fn classify_staging(
    old: bool,
    volume_exists: bool,
    in_flight: bool,
    created_ms: Option<i64>,
    owners: &Owners,
) -> (bool, String) {
    if in_flight {
        return verdict(false, "a sync or copy is writing it now");
    }
    if old && !volume_exists {
        return verdict(
            false,
            "its volume's only copy, left by a swap that did not finish; the node puts it back at start",
        );
    }
    if created_ms.is_none_or(|created| owners.now_ms - created < STAGING_GRACE_MS) {
        return verdict(
            false,
            "made in the last hour; an import or a copy may still be writing it",
        );
    }
    verdict(
        true,
        "left by a sync, import or copy of a volume that did not finish",
    )
}

/// The staging copies beside the volumes under `root`, named by their path
/// under the state dir where they are in it, else by their full path.
fn staging_items(root: &Path, state_dir: &Path, owners: &Owners) -> Vec<(Item, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        let Some((volume, old)) = crate::boundary::staging_of(&entry_name) else {
            continue;
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let (remove, reason) = classify_staging(
            old,
            std::fs::symlink_metadata(root.join(volume)).is_ok(),
            tracon_sandbox::files::in_flight(&path),
            created_ms(&path),
            owners,
        );
        let name = path
            .strip_prefix(state_dir)
            .unwrap_or(&path)
            .display()
            .to_string();
        items.push((item("directory", name, remove, reason), path));
    }
    items
}

/// Top-level directories no current code reads.
const RETIRED_DIRECTORIES: [(&str, &str); 5] = [
    (
        "providers",
        "sign-in container state; providers sign in natively now",
    ),
    (
        "harness-state",
        "harness state from before it moved into the runtime volume",
    ),
    (
        "opencode-ui",
        "the OpenCode web interface bundle; the OpenCode harness was removed",
    ),
    (
        "opencode-state",
        "backups of OpenCode sessions' state; the OpenCode harness was removed",
    ),
    (
        "opencode-state-work",
        "scratch for reading OpenCode sessions' state; the OpenCode harness was removed",
    ),
];

fn created_ms(path: &Path) -> Option<i64> {
    std::fs::metadata(path)
        .and_then(|m| m.created().or_else(|_| m.modified()))
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
}

fn directory_items(state_dir: &Path, owners: &Owners) -> Vec<(Item, PathBuf)> {
    let mut items = Vec::new();
    for (name, reason) in RETIRED_DIRECTORIES {
        let path = state_dir.join(name);
        if path.is_dir() {
            items.push((item("directory", name.into(), true, reason.into()), path));
        }
    }
    for area in [
        "sessions",
        "workspaces",
        "workspace-staging",
        "publishers",
        crate::bundle::DIR,
    ] {
        let Ok(entries) = std::fs::read_dir(state_dir.join(area)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            // The files a sweep looks at: a publication's bundle, and the
            // tars of served bundles.
            let bundle = match area {
                "publishers" => path.extension().is_some_and(|e| e == "bundle"),
                crate::bundle::DIR => is_served_tar(&entry_name),
                _ => false,
            } && path.is_file();
            if !path.is_dir() && !bundle {
                continue;
            }
            let entry = entry_name;
            if let Some((remove, reason)) =
                classify_directory(area, &entry, created_ms(&path), owners)
            {
                let kind = if bundle { "file" } else { "directory" };
                items.push((item(kind, format!("{area}/{entry}"), remove, reason), path));
            }
        }
    }
    items
}

/// Whether a file under `bundles/` is a served bundle's tar, or one being
/// packed.
fn is_served_tar(name: &str) -> bool {
    name.starts_with("served-") && (name.ends_with(".tar") || name.ends_with(".tar.partial"))
}

/// The tars of the bundles this node serves now: its harness bundle and each
/// catalogue service's, as `crate::provider::kubernetes` names them.
fn served_tars(cfg: &Config) -> HashSet<String> {
    crate::bundle::effective(cfg)
        .into_iter()
        .chain(
            crate::service_bundle::named(cfg)
                .into_iter()
                .map(|(_, dir)| dir),
        )
        .map(|dir| crate::provider::kubernetes::served_tar_name(&dir))
        .collect()
}

fn item(kind: &'static str, name: String, remove: bool, reason: String) -> Item {
    Item {
        kind,
        name,
        remove,
        reason,
        removed: false,
        error: None,
        class: None,
        size: None,
        freed: None,
    }
}

/// What a sweep is asked to do.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sweep {
    /// Dependency caches are candidates too.
    pub caches: bool,
    /// The image builder's cache is reclaimed too (`tracon gc --builder`).
    /// Without it a builder is listed and never touched.
    pub builder: bool,
    pub apply: bool,
    /// What older nodes made that nothing runs any more (harness images,
    /// layered and superseded `-src` repository images) is a candidate too.
    pub legacy: bool,
    /// Unlabelled images named as this node's are taken as its own.
    pub adopt_unlabelled: bool,
}

/// The legacy images' repositories: every harness image an older node named
/// from `[boundary] harness_image` (as its `node.toml` still says, else the
/// default), and its gateway's.
fn legacy_repositories(cfg: &Config) -> Vec<String> {
    use crate::image_gc::repository_of;
    let configured = repository_of(&cfg.retired.harness_image).to_string();
    let stem = configured
        .strip_suffix(&format!("-{}", cfg.harness.id))
        .filter(|stem| !stem.is_empty())
        .unwrap_or("localhost/tracon-harness")
        .to_string();
    let mut out = vec![configured];
    for id in ["claude", "native", "opencode"] {
        out.push(format!("{stem}-{id}"));
    }
    out.push(repository_of(&cfg.retired.gateway_image).to_string());
    out.sort();
    out.dedup();
    out
}

/// `kept`, and with it the local copy of each DigitalOcean template source
/// built from an image in it (`<registry>/<prefix>-do-sandbox:<tag>`, the tag
/// named for that image's digest): the source of a template this node still
/// runs from. Only where the node builds its sources itself.
pub fn with_template_sources(
    cfg: &Config,
    prefix: &str,
    kept: &[crate::image_gc::Kept],
) -> Vec<crate::image_gc::Kept> {
    let mut out = kept.to_vec();
    let settings = &cfg.digitalocean;
    if settings.registry.trim().is_empty() || !settings.image.trim().is_empty() {
        return out;
    }
    for entry in kept {
        if let Ok(tag) = crate::provider::digitalocean::images::tag_for(
            &settings.registry,
            prefix,
            &entry.reference,
        ) {
            if !out.iter().any(|k| k.reference == tag) {
                out.push(crate::image_gc::Kept {
                    reference: tag,
                    why: format!("the DigitalOcean template source of {}", entry.reference),
                });
            }
        }
    }
    out
}

/// What the image sweep knows of this node.
pub fn image_knowledge(
    cfg: &Config,
    owners: &Owners,
    node_id: &str,
    sweep: &Sweep,
) -> crate::image_gc::Knowledge {
    crate::image_gc::Knowledge {
        prefix: owners.prefix.clone(),
        node_id: node_id.to_string(),
        base_repository: Some(
            crate::image_gc::repository_of(&cfg.sandbox.base_image_ref()).to_string(),
        ),
        pinned_base: crate::sandbox_images::active_base(),
        configured_base: Some(cfg.sandbox.base_image_ref()),
        bases_are_ours: owners.prefix == crate::config::DEFAULT_RESOURCE_PREFIX,
        kept: with_template_sources(cfg, &owners.prefix, &owners.kept_images),
        legacy_repositories: legacy_repositories(cfg),
        now_ms: owners.now_ms,
        legacy: sweep.legacy,
        adopt_unlabelled: sweep.adopt_unlabelled,
        departing: Vec::new(),
    }
}

/// The transfers' containers, and with `apply` those whose copy is over
/// removed; with them, the images of those that go and are not removed yet,
/// which an image sweep counts a container fewer. A runtime that cannot list
/// them has none to offer.
async fn sweep_transfers(
    backend: &dyn Backend,
    owners: &Owners,
    apply: bool,
) -> (Vec<Item>, Vec<String>) {
    let transfers = match backend.list_transfers().await {
        Ok(transfers) => transfers,
        Err(error) => {
            tracing::debug!(%error, "could not list transfer containers");
            return (Vec::new(), Vec::new());
        }
    };
    let mut items = Vec::new();
    let mut departing = Vec::new();
    for transfer in transfers {
        let (remove, reason) = classify_transfer(&transfer, owners);
        let mut item = item("container", transfer.name.clone(), remove, reason);
        if remove && apply {
            match backend.remove_transfer(&transfer.name).await {
                Ok(()) => item.removed = true,
                Err(error) => item.error = Some(error.to_string()),
            }
        }
        if remove && !apply && !transfer.image.is_empty() {
            departing.push(transfer.image);
        }
        items.push(item);
    }
    (items, departing)
}

/// The image store `backend` keeps, swept.
async fn sweep_images(
    backend: &dyn Backend,
    cfg: &Config,
    knowledge: &crate::image_gc::Knowledge,
    apply: bool,
) -> Result<Vec<crate::image_gc::Swept>, String> {
    match backend.kind() {
        "apple" => {
            let cli = crate::provider::apple::SystemCli {
                bin: cfg.runtime.apple.container.clone(),
            };
            crate::image_gc::apple::sweep(&cli, knowledge, apply).await
        }
        _ => crate::image_gc::podman::sweep(knowledge, apply).await,
    }
}

/// Say in the node's log how much of the image store is reclaimable, without
/// removing anything: run after the boundary converges.
pub async fn note_reclaimable_images(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    node_id: &str,
) {
    if !matches!(backend.kind(), "podman" | "apple") {
        return;
    }
    let owners = match Owners::read(store, node_id, false, &cfg.repos()) {
        Ok(owners) => owners,
        Err(error) => {
            tracing::debug!(%error, "could not read what this node's images serve");
            return;
        }
    };
    let mut knowledge = image_knowledge(cfg, &owners, node_id, &Sweep::default());
    let (_, departing) = sweep_transfers(backend, &owners, false).await;
    knowledge.departing = departing;
    match sweep_images(backend, cfg, &knowledge, false).await {
        Ok(swept) => log_reclaimable(&swept, false),
        Err(error) => tracing::debug!(%error, "could not list the image store"),
    }
}

fn log_reclaimable(swept: &[crate::image_gc::Swept], applied: bool) {
    let going: Vec<_> = swept.iter().filter(|s| s.remove).collect();
    if going.is_empty() {
        return;
    }
    let bytes: u64 = going.iter().map(|s| s.reclaim).sum();
    let mut classes: Vec<&str> = going.iter().map(|s| s.class.as_str()).collect();
    classes.dedup();
    let classes = classes.join(",");
    match applied {
        true => tracing::info!(
            images = going.len(),
            bytes,
            %classes,
            "removed reclaimable images"
        ),
        false => tracing::info!(
            images = going.len(),
            bytes,
            %classes,
            "images are reclaimable; `tracon gc` lists them and `tracon gc --apply` removes them"
        ),
    }
}

/// The image builder's cache, listed whether or not it is asked for: no
/// owner label ties a builder or its records to this node, so it is taken
/// as shared, and only `Sweep::builder` reclaims it. A preview, or a sweep
/// without `builder`, never starts, stops or changes a builder.
async fn builder_items(backend: &dyn Backend, cfg: &Config, sweep: &Sweep) -> Vec<Item> {
    match backend.kind() {
        "apple" => {
            let cli = crate::provider::apple::SystemCli {
                bin: cfg.runtime.apple.container.clone(),
            };
            vec![apple_builder(&cli, &crate::provider::apple::builder_disk(), sweep).await]
        }
        "podman" => {
            let mut items = Vec::new();
            match crate::image_gc::podman::list().await {
                Ok(images) => items.push(podman_untied(&images)),
                Err(error) => tracing::debug!(%error, "could not list the image store"),
            }
            items.extend(podman_cache_mounts(&buildah_cache_dirs()));
            items
        }
        "kubernetes" => cfg
            .runtime
            .kubernetes
            .builder
            .as_ref()
            .map(kubernetes_builder)
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// Untagged layers in Podman's store that nothing ties to an owner
/// ([`crate::image_gc::untied_layers`]), counted, never removed: no node
/// can tell its own from another's or from your own builds', and a broad
/// prune would take every one. The listing gives the command to remove
/// them by hand.
pub fn podman_untied(images: &[crate::image_gc::Image]) -> Item {
    let untied = crate::image_gc::untied_layers(images);
    let size: u64 = untied
        .iter()
        .map(|at| crate::image_gc::own_size(images, *at))
        .sum();
    let reason = match untied.len() {
        0 => "none: every untagged layer stands under an image with a name, a container \
              or an owner label"
            .to_string(),
        n => format!(
            "{n} untagged layer{s}, about {size}, that no name, container or owner label ties \
             to a node; tracon leaves them, since another node's builds or your own may have \
             left them. Check with `podman images -a --filter dangling=true` and remove what \
             is yours with `podman image rm <id>`",
            s = if n == 1 { "" } else { "s" },
            size = crate::gc_schedule::bytes(size),
        ),
    };
    let mut item = item("builder", "podman untagged layers".into(), false, reason);
    item.size = Some(size);
    item
}

/// Where Buildah keeps `RUN --mount=type=cache` caches for this user:
/// `buildah-cache-<uid>` under `$TMPDIR` and `/var/tmp`.
fn buildah_cache_dirs() -> Vec<std::path::PathBuf> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let name = format!("buildah-cache-{uid}");
    let mut dirs = vec![
        std::env::temp_dir().join(&name),
        Path::new("/var/tmp").join(&name),
    ];
    dirs.dedup();
    dirs
}

/// Each Buildah cache-mount directory that exists, measured and never
/// removed: a build may be using it, and it is shared with your own builds.
pub fn podman_cache_mounts(dirs: &[std::path::PathBuf]) -> Vec<Item> {
    dirs.iter()
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            let size = allocated_under(dir);
            let mut item = item(
                "builder",
                format!("build cache mounts ({})", dir.display()),
                false,
                format!(
                    "{}; Buildah's `RUN --mount=type=cache` caches, shared with your own builds; \
                     tracon leaves them. Remove the directory by hand while no build runs",
                    crate::gc_schedule::bytes(size)
                ),
            );
            item.size = Some(size);
            item
        })
        .collect()
}

/// The disk a directory's files take, by allocated blocks.
fn allocated_under(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(here) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&here) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            total += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    total
}

/// The BuildKit daemon a Kubernetes node builds on, listed and never
/// reclaimed: its cache is the daemon's to bound (`gckeepstorage`), and it
/// serves whatever else builds there.
pub fn kubernetes_builder(builder: &crate::config::KubeBuilder) -> Item {
    let addr = builder.addr.trim();
    item(
        "builder",
        format!("BuildKit at {addr}"),
        false,
        format!(
            "not measured; the daemon keeps its own cache and tracon never prunes it. Bound it \
             with `gckeepstorage` in the daemon's buildkitd.toml, or by hand with \
             `buildctl --addr {addr} --tlsdir {} prune --keep-storage <MB>`",
            builder.tls_dir.display()
        ),
    )
}

/// `container`'s builder VM as one item: its disk's allocated size, and
/// with `builder` and `apply`, deleted while it is stopped
/// (`provider::apple::reclaim_builder`).
pub async fn apple_builder(
    cli: &dyn crate::provider::apple::ContainerCli,
    disk: &Path,
    sweep: &Sweep,
) -> Item {
    use crate::provider::apple::{self as apple, BuilderStatus};
    let measured = apple::measure_builder(cli, disk).await;
    let size = match (&measured.on_disk, measured.state) {
        (Some(bytes), _) => format!("{} on this Mac's disk", crate::gc_schedule::bytes(*bytes)),
        (None, BuilderStatus::Absent) => "no builder".to_string(),
        (None, _) => format!("could not measure it: no disk at {}", disk.display()),
    };
    let inside = measured
        .in_buildkit
        .as_ref()
        .map(|total| format!(", {total} counted inside BuildKit"))
        .unwrap_or_default();
    let shared = "container's one builder, shared with your own `container build` and \
                  anything else on this Mac that builds";
    let (remove, why) = match (measured.state, sweep.builder) {
        (BuilderStatus::Absent, _) => (false, "nothing to reclaim".to_string()),
        (_, false) => (
            false,
            "`tracon gc --builder --apply` deletes it while it is stopped".to_string(),
        ),
        (BuilderStatus::Stopped, true) => (
            true,
            "deleted while stopped; the next build makes it again with an empty cache, \
             which drops the cache of your own builds too"
                .to_string(),
        ),
        (BuilderStatus::Running, true) => (
            false,
            "kept: it is running, so a build is using it; ask again once it is stopped".to_string(),
        ),
        (BuilderStatus::Unknown, true) => (
            false,
            "kept: its status could not be read, so it is taken as running".to_string(),
        ),
    };
    let mut item = item(
        "builder",
        format!("container builder ({})", apple::BUILDER_NAME),
        remove,
        format!("{size}{inside}; {shared}; {why}"),
    );
    item.size = measured.on_disk;
    if remove && sweep.apply {
        match apple::reclaim_builder(&apple::BUILDER, cli, disk).await {
            Ok(freed) => {
                item.removed = true;
                item.freed = Some(freed);
            }
            Err(error) => item.error = Some(error),
        }
    }
    item
}

/// What a build that ran out of disk says, besides the builder's words:
/// where to look for space. `tracon gc` lists it, the image builder's cache
/// included, which grows out of sight of everything else (#1410).
pub const DISK_FULL_HINT: &str = "the disk is full: `tracon gc` lists what can be reclaimed, \
     the image builder's cache included (`tracon gc --builder --apply`)";

/// Whether an error says the disk is full (ENOSPC): a failure that trying
/// again will not change until someone makes room.
pub fn is_disk_full(text: &str) -> bool {
    text.contains("No space left on device")
}

/// `failure`, with [`DISK_FULL_HINT`] when it failed for want of disk.
pub fn with_disk_full_hint(
    mut failure: crate::boundary::BuildFailure,
) -> crate::boundary::BuildFailure {
    let full = is_disk_full;
    if (full(&failure.error) || full(&failure.log_tail)) && !failure.error.contains(DISK_FULL_HINT)
    {
        failure.error = format!("{}; {DISK_FULL_HINT}", failure.error.trim_end());
    }
    failure
}

/// Name every piece of runtime storage and, with `apply`, remove the ones
/// whose owner is over. A volume a harness still mounts is refused by the
/// backend and reported, not forced.
pub async fn sweep(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    node_id: &str,
    sweep: Sweep,
) -> Result<Vec<Item>, String> {
    let Sweep { caches, apply, .. } = sweep;
    let mut owners =
        Owners::read(store, node_id, caches, &cfg.repos()).map_err(|e| e.to_string())?;
    owners.served_tars = served_tars(cfg);
    // Transfers first: one left behind holds its volume and its image.
    let (mut items, departing) = sweep_transfers(backend, &owners, apply).await;
    let volumes = backend.list_volumes().await.map_err(|e| e.to_string())?;
    let mut failed_volumes = HashSet::new();
    for volume in volumes {
        let (remove, reason) = classify_volume(&volume.name, volume.created_ms, &owners);
        let mut item = item("volume", volume.name, remove, reason);
        if apply && remove {
            let lock = crate::workspace::volume_lock(&item.name);
            let _guard = lock.lock().await;
            match backend.remove_volume(&item.name).await {
                Ok(()) if crate::runner::sandbox_files::is_service_data(&item.name) => {
                    item.removed = true;
                    if let Err(error) = store.forget_service_volume(&item.name) {
                        tracing::warn!(volume = %item.name, %error, "could not forget a removed service volume");
                    }
                }
                Ok(()) => item.removed = true,
                Err(error) => {
                    failed_volumes.insert(item.name.clone());
                    item.error = Some(error.to_string());
                }
            }
        }
        items.push(item);
    }
    if matches!(backend.kind(), "podman" | "apple") {
        let mut knowledge = image_knowledge(cfg, &owners, node_id, &sweep);
        knowledge.departing = departing;
        let swept = sweep_images(backend, cfg, &knowledge, apply).await?;
        log_reclaimable(&swept, apply);
        for image in swept {
            items.push(Item {
                removed: image.removed,
                error: image.error,
                class: Some(image.class.as_str()),
                size: Some(image.reclaim),
                ..item("image", image.name, image.remove, image.reason)
            });
        }
    }
    items.extend(builder_items(backend, cfg, &sweep).await);
    let state_dir = Config::state_dir();
    let staging = backend
        .sandbox_files_store()
        .map(|files| staging_items(files.root(), &state_dir, &owners))
        .unwrap_or_default();
    for (mut item, path) in directory_items(&state_dir, &owners)
        .into_iter()
        .chain(staging)
    {
        hold_with_volume(&mut item, &failed_volumes, &owners.prefix);
        if apply && item.remove {
            let removed = match path.is_dir() {
                true => std::fs::remove_dir_all(&path),
                false => std::fs::remove_file(&path),
            };
            match removed {
                Ok(()) => item.removed = true,
                Err(error) => item.error = Some(error.to_string()),
            }
        }
        items.push(item);
    }
    items.sort_by(|a, b| b.remove.cmp(&a.remove).then_with(|| a.name.cmp(&b.name)));
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `container` answering for a builder in `state`; `delete` removes
    /// its disk.
    struct AppleBuilder {
        state: std::sync::Mutex<&'static str>,
        disk: PathBuf,
        deleted: std::sync::Mutex<bool>,
    }

    #[async_trait::async_trait]
    impl crate::provider::apple::ContainerCli for AppleBuilder {
        async fn run(&self, args: &[String]) -> Result<String, crate::provider::apple::CliError> {
            match args[1].as_str() {
                "status" => Ok(serde_json::json!([
                    {"id": "buildkit", "status": {"state": *self.state.lock().unwrap()}}
                ])
                .to_string()),
                "delete" => {
                    *self.deleted.lock().unwrap() = true;
                    std::fs::remove_file(&self.disk).unwrap();
                    Ok(String::new())
                }
                _ => Ok(String::new()),
            }
        }
    }

    fn apple_builder_in(state: &'static str) -> (AppleBuilder, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().join("rootfs.ext4");
        std::fs::write(&disk, vec![1u8; 128 * 1024]).unwrap();
        (
            AppleBuilder {
                state: std::sync::Mutex::new(state),
                disk,
                deleted: std::sync::Mutex::new(false),
            },
            dir,
        )
    }

    /// The builder is always listed with its size, and nothing short of
    /// `--builder --apply` touches it.
    #[tokio::test]
    async fn the_builder_is_listed_and_only_reclaimed_when_asked() {
        let (cli, _dir) = apple_builder_in("stopped");
        let plain = Sweep {
            apply: true,
            caches: true,
            ..Default::default()
        };
        let listed = apple_builder(&cli, &cli.disk, &plain).await;
        assert_eq!(listed.kind, "builder");
        assert!(!listed.remove && !listed.removed, "{listed:?}");
        assert!(listed.size.unwrap() > 0);
        assert!(listed.reason.contains("--builder"), "{}", listed.reason);
        assert!(listed.reason.contains("shared"), "{}", listed.reason);
        assert!(!*cli.deleted.lock().unwrap());

        let preview = Sweep {
            builder: true,
            ..Default::default()
        };
        let previewed = apple_builder(&cli, &cli.disk, &preview).await;
        assert!(previewed.remove && !previewed.removed);
        assert!(!*cli.deleted.lock().unwrap(), "a preview deletes nothing");

        let asked = Sweep {
            builder: true,
            apply: true,
            ..Default::default()
        };
        let size = previewed.size;
        let reclaimed = apple_builder(&cli, &cli.disk, &asked).await;
        assert!(reclaimed.removed, "{reclaimed:?}");
        assert_eq!(reclaimed.freed, size);
    }

    /// A running builder is kept with the reason, even when asked.
    #[tokio::test]
    async fn a_running_builder_is_kept_when_asked() {
        let (cli, _dir) = apple_builder_in("running");
        let asked = Sweep {
            builder: true,
            apply: true,
            ..Default::default()
        };
        let item = apple_builder(&cli, &cli.disk, &asked).await;
        assert!(!item.remove && !item.removed, "{item:?}");
        assert!(item.reason.contains("running"), "{}", item.reason);
        assert!(!*cli.deleted.lock().unwrap());
    }

    #[test]
    fn a_build_out_of_disk_points_at_gc() {
        let failure = with_disk_full_hint(crate::boundary::BuildFailure {
            error: "build failed".into(),
            log_tail: "write /var/lib/x: No space left on device".into(),
            ..Default::default()
        });
        assert!(
            failure.error.contains("tracon gc --builder --apply"),
            "{}",
            failure.error
        );
        let again = with_disk_full_hint(failure.clone());
        assert_eq!(again.error, failure.error, "said once");
        let other = with_disk_full_hint(crate::boundary::BuildFailure {
            error: "exit 1".into(),
            ..Default::default()
        });
        assert_eq!(other.error, "exit 1");
    }

    fn owners() -> Owners {
        let mut owners = Owners {
            now_ms: 10 * WORKSPACE_GRACE_MS,
            ..Default::default()
        };
        owners
            .known_sessions
            .extend(["open".into(), "archived".into()]);
        owners.open_sessions.insert("open".into());
        owners.used_workspaces.insert("open".into());
        owners.used_workspaces.insert("shared".into());
        owners.running_checks.insert("live".into());
        owners.unsettled_publications.insert("pending".into());
        owners
    }

    #[test]
    fn only_the_current_bundle_stays() {
        let mut o = owners();
        o.version = "1.2.0".into();
        assert!(!classify_directory("bundles", "1.2.0", None, &o).unwrap().0);
        assert!(classify_directory("bundles", "1.1.0", None, &o).unwrap().0);
        assert!(
            !classify_directory("bundles", "browser", None, &o)
                .unwrap()
                .0
        );
    }

    /// A download's `.incoming-*` stays while it may still be written, as a
    /// pack's `.partial` does, and goes once it is a day old.
    #[test]
    fn a_bundle_download_stays_for_a_day() {
        let o = owners();
        let made_now = Some(o.now_ms - 1000);
        let made_long_ago = Some(o.now_ms - WORKSPACE_GRACE_MS - 1);
        let (remove, reason) = classify_directory("bundles", ".incoming-x", made_now, &o).unwrap();
        assert!(!remove);
        assert_eq!(
            reason,
            "made in the last day; a download may still be writing it"
        );
        assert!(
            !classify_directory("bundles", ".incoming-x", None, &o)
                .unwrap()
                .0
        );
        let (remove, reason) =
            classify_directory("bundles", ".incoming-x", made_long_ago, &o).unwrap();
        assert!(remove);
        assert_eq!(reason, "an interrupted download of a harness bundle");
    }

    /// A sweep that runs while the node's bundle is downloading, as the
    /// first scheduled one does on a freshly upgraded node, leaves the
    /// download be, and the bundle installs.
    #[tokio::test]
    async fn a_sweep_during_a_bundle_download_leaves_it_to_finish() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let release = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (tar, sums) = crate::bundle::tests::tarball(
            release.path(),
            "8.1.0",
            "amd64",
            crate::bundle::tests::FILES,
        );
        let (tar, sums) = (std::fs::read(tar).unwrap(), std::fs::read(sums).unwrap());
        // The .sha256 whole; the tarball half, then the rest once the sweep
        // is done.
        let (swept_tx, swept_rx) = tokio::sync::oneshot::channel::<()>();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut swept = Some(swept_rx);
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut request = vec![0u8; 4096];
                let n = conn.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..n]).to_string();
                let body = if request.contains(".sha256 ") {
                    &sums
                } else {
                    &tar
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                conn.write_all(head.as_bytes()).await.unwrap();
                if body == &tar {
                    let half = tar.len() / 2;
                    conn.write_all(&tar[..half]).await.unwrap();
                    conn.flush().await.unwrap();
                    if let Some(swept) = swept.take() {
                        let _ = swept.await;
                    }
                    conn.write_all(&tar[half..]).await.unwrap();
                } else {
                    conn.write_all(body).await.unwrap();
                }
            }
        });
        let state_dir = state.path().to_path_buf();
        let fetch = tokio::spawn(async move {
            crate::bundle::ensure_at(&reqwest::Client::new(), &url, &state_dir, "8.1.0", "amd64")
                .await
        });

        // Once the tarball is being written into its `.incoming-*`, sweep.
        let bundles = state.path().join(crate::bundle::DIR);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let incoming = loop {
            let writing = std::fs::read_dir(&bundles).ok().and_then(|entries| {
                entries.flatten().map(|e| e.path()).find(|path| {
                    path.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(".incoming-"))
                        && path.join("tracon-bundle-8.1.0-amd64.tar.gz").is_file()
                })
            });
            if let Some(path) = writing {
                break path;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the download never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let o = Owners {
            version: "8.1.0".into(),
            now_ms: crate::store::now_ms(),
            ..Default::default()
        };
        let items = directory_items(state.path(), &o);
        let name = format!(
            "bundles/{}",
            incoming.file_name().unwrap().to_string_lossy()
        );
        let (item, _) = items.iter().find(|(item, _)| item.name == name).unwrap();
        assert!(!item.remove, "{}", item.reason);
        // What `sweep --apply` does with the rest.
        for (item, path) in &items {
            if item.remove {
                std::fs::remove_dir_all(path).unwrap();
            }
        }
        swept_tx.send(()).unwrap();

        let installed = fetch.await.unwrap().unwrap();
        assert!(matches!(installed, crate::bundle::Ensured::Fetched(_)));
        assert_eq!(
            std::fs::read(installed.path().join("bin/tracon-sandbox")).unwrap(),
            b"sandbox"
        );
    }

    /// On Kubernetes each release's bundle directory is served as its own
    /// tar: only those of the bundles served now stay, and a pack's
    /// `.partial` goes once it is a day old.
    #[test]
    fn only_the_tars_of_bundles_served_now_stay() {
        use crate::provider::kubernetes::served_tar_name;
        let state = tempfile::tempdir().unwrap();
        let bundles = state.path().join(crate::bundle::DIR);
        let current = bundles.join("1.2.0").join("amd64");
        let older = bundles.join("1.1.0").join("amd64");
        let service = bundles.join(crate::service_bundle::DIR).join("chrome");
        std::fs::create_dir_all(&current).unwrap();
        let (current_tar, older_tar, service_tar) = (
            served_tar_name(&current),
            served_tar_name(&older),
            served_tar_name(&service),
        );
        let partial = served_tar_name(&older).replace(".tar", ".tar.partial");
        for name in [&current_tar, &older_tar, &service_tar, &partial] {
            std::fs::write(bundles.join(name), b"tar").unwrap();
        }
        // Neither a directory nor a served tar: not the sweep's.
        std::fs::write(bundles.join("notes.txt"), b"").unwrap();

        let mut o = owners();
        o.version = "1.2.0".into();
        o.served_tars = HashSet::from([current_tar.clone(), service_tar.clone()]);
        // Every file here is just made, so the `.partial` is too new to go
        // until the clock is a day on.
        o.now_ms = created_ms(&bundles.join(&partial)).unwrap() + 1000;
        let verdicts = |o: &Owners| -> std::collections::BTreeMap<String, (bool, &'static str)> {
            directory_items(state.path(), o)
                .into_iter()
                .map(|(item, _)| (item.name, (item.remove, item.kind)))
                .collect()
        };
        let at = |name: &str| format!("bundles/{name}");
        let seen = verdicts(&o);
        assert_eq!(seen[&at("1.2.0")], (false, "directory"));
        assert_eq!(seen[&at(&current_tar)], (false, "file"));
        assert_eq!(seen[&at(&service_tar)], (false, "file"));
        assert_eq!(seen[&at(&older_tar)], (true, "file"));
        assert_eq!(seen[&at(&partial)], (false, "file"));
        assert!(!seen.contains_key(&at("notes.txt")));
        let (_, reason) = classify_directory("bundles", &older_tar, None, &o).unwrap();
        assert_eq!(
            reason,
            "a served bundle of another version; this node never serves it"
        );

        o.now_ms += WORKSPACE_GRACE_MS;
        let seen = verdicts(&o);
        assert_eq!(seen[&at(&partial)], (true, "file"));
        assert_eq!(seen[&at(&current_tar)], (false, "file"));
    }

    /// A staging copy goes once nothing in the process writes it and it is
    /// an hour old; a volume's only copy, moved aside by a swap cut short,
    /// stays for the node's start to put back.
    #[test]
    fn a_staging_copy_goes_once_nothing_writes_it() {
        let o = owners();
        let old = Some(o.now_ms - 2 * STAGING_GRACE_MS);
        let new = Some(o.now_ms - 60_000);
        assert!(classify_staging(false, true, false, old, &o).0);
        assert!(classify_staging(true, true, false, old, &o).0);
        assert!(!classify_staging(false, true, false, new, &o).0);
        assert!(!classify_staging(false, true, true, old, &o).0);
        assert!(!classify_staging(true, false, false, old, &o).0);
        assert!(!classify_staging(false, true, false, None, &o).0);
    }

    /// The sweep lists them under the store's root, by their path under the
    /// state dir.
    #[test]
    fn staging_copies_are_listed_by_where_they_are() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path().join("sandbox-files");
        let volume = crate::config::resource_name("workspace-a");
        std::fs::create_dir_all(root.join(&volume)).unwrap();
        std::fs::create_dir_all(root.join(format!("{volume}.staging-x"))).unwrap();
        let mut o = owners();
        o.now_ms = created_ms(&root).unwrap() + 2 * STAGING_GRACE_MS;
        let items = staging_items(&root, state.path(), &o);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0.name, format!("sandbox-files/{volume}.staging-x"));
        assert!(items[0].0.remove, "{}", items[0].0.reason);
    }

    #[test]
    fn a_session_s_volumes_go_once_it_is_archived_or_unknown() {
        let o = owners();
        assert!(!classify_volume("tracon-scratch-open", None, &o).0);
        assert!(classify_volume("tracon-scratch-archived", None, &o).0);
        // A repository a session reads goes with the session.
        assert!(!classify_volume("tracon-reads-0-open", None, &o).0);
        assert!(classify_volume("tracon-reads-1-archived", None, &o).0);
        let (remove, reason) = classify_volume("tracon-scratch-gone", None, &o);
        assert!(remove);
        assert!(reason.contains("no session gone"));
    }

    #[test]
    fn a_workspace_stays_while_an_open_session_uses_it_or_it_is_new() {
        let o = owners();
        let old = Some(0);
        assert!(!classify_volume("tracon-workspace-open", old, &o).0);
        assert!(!classify_volume("tracon-workspace-shared", old, &o).0);
        assert!(classify_volume("tracon-workspace-archived", old, &o).0);
        assert!(!classify_volume("tracon-workspace-imported", Some(o.now_ms - 1000), &o).0);
        assert!(classify_volume("tracon-workspace-imported", None, &o).0);
        // A run's own volumes are its to remove; one a day old was left.
        for left in [
            "tracon-prep-0199",
            "tracon-prep-cache-0199",
            "tracon-warm-0199",
            "tracon-try-0199",
            "tracon-fetch-0199",
        ] {
            assert!(classify_volume(left, old, &o).0, "{left}");
            assert!(
                !classify_volume(left, Some(o.now_ms - 1000), &o).0,
                "{left}"
            );
        }
        // What its sessions installed goes when it does, caches asked for or
        // not, and never before.
        assert!(!classify_volume("tracon-cache-w-open", old, &o).0);
        assert!(classify_volume("tracon-cache-w-archived", old, &o).0);
    }

    #[test]
    fn node_wide_caches_and_unknown_volumes_stay_unless_asked() {
        let mut o = owners();
        for name in [
            "tracon-harness-state",
            "tracon-probe-scratch",
            "tracon-something-new",
        ] {
            assert!(!classify_volume(name, None, &o).0, "{name}");
        }
        assert!(!classify_volume("tracon-cache-abc", None, &o).0);
        // A repository's session build cache outlives every session, so
        // only asking for caches takes it.
        assert!(!classify_volume("tracon-cache-r-abc", None, &o).0);
        o.caches = true;
        assert!(classify_volume("tracon-cache-abc", None, &o).0);
        assert!(classify_volume("tracon-cache-r-abc", None, &o).0);
        assert!(classify_volume("tracon-provider-anthropic", None, &o).0);
    }

    /// A repository's service data stays while the repository has an entry,
    /// whatever else is asked for, and goes with the repository's data once
    /// none names it.
    #[test]
    fn a_service_volume_goes_only_with_its_repositorys_data() {
        let mut o = owners();
        o.caches = true;
        let owner = |current| ServiceVolumeOwner {
            repo: "/src/app".into(),
            service: "postgres".into(),
            current,
        };
        o.service_volumes
            .insert("tracon-svcdata-kept".into(), owner(true));
        o.service_volumes
            .insert("tracon-svcdata-retired".into(), owner(false));
        let (remove, reason) = classify_volume("tracon-svcdata-kept", None, &o);
        assert!(!remove, "{reason}");
        assert!(reason.contains("only the operator resets it"), "{reason}");
        let (remove, reason) = classify_volume("tracon-svcdata-retired", None, &o);
        assert!(remove, "{reason}");
        assert!(
            reason.contains("goes with the repository's data"),
            "{reason}"
        );
        // One no row names is never guessed at.
        assert!(!classify_volume("tracon-svcdata-unknown", None, &o).0);
    }

    #[test]
    fn owners_say_whether_a_service_volumes_repository_is_current() {
        let store = Store::open_in_memory().unwrap();
        store
            .service_volume_used("tracon-svcdata-a", "/src/app", "postgres", 1)
            .unwrap();
        store
            .service_volume_used("tracon-svcdata-b", "/src/gone", "redis", 1)
            .unwrap();
        let repos = vec![crate::config::Repo {
            path: "/src/app".into(),
            ..Default::default()
        }];
        let owners = Owners::read(&store, "n1", false, &repos).unwrap();
        assert!(owners.service_volumes["tracon-svcdata-a"].current);
        assert!(!owners.service_volumes["tracon-svcdata-b"].current);
    }

    /// A second node on the same container host names its volumes with its
    /// own prefix, and neither node's sweep ever offers the other's.
    #[test]
    fn a_sweep_offers_only_volumes_named_for_this_node() {
        let mut o = owners();
        o.caches = true;
        o.prefix = "spike-s".into();
        for theirs in [
            "tracon-scratch-gone",
            "tracon-workspace-archived",
            "tracon-check-done",
            "tracon-cache-abc",
            "tracon-harness-state",
            "spike-scratch-gone",
            "spike-sx-scratch-gone",
        ] {
            let (remove, reason) = classify_volume(theirs, None, &o);
            assert!(!remove, "{theirs}");
            assert!(reason.contains("not named for this node"), "{reason}");
        }
        assert!(classify_volume("spike-s-scratch-gone", None, &o).0);
        assert!(classify_volume("spike-s-check-done", None, &o).0);
        assert!(!classify_volume("spike-s-harness-state", None, &o).0);
        assert!(!classify_volume("spike-s-probe-scratch", None, &o).0);
        // And the default node does not take the other's for its own.
        let o = owners();
        assert!(!classify_volume("spike-s-scratch-gone", None, &o).0);
    }

    #[test]
    fn a_check_volume_goes_once_its_run_is_over() {
        let o = owners();
        assert!(!classify_volume("tracon-check-live", None, &o).0);
        assert!(classify_volume("tracon-check-done", None, &o).0);
    }

    #[test]
    fn host_directories_follow_their_owners() {
        let o = owners();
        assert_eq!(
            classify_directory("sessions", "open", None, &o).map(|v| v.0),
            Some(false)
        );
        assert_eq!(
            classify_directory("sessions", "archived", None, &o).map(|v| v.0),
            Some(true)
        );
        assert_eq!(
            classify_directory("workspaces", "shared", Some(0), &o).map(|v| v.0),
            Some(false)
        );
        assert_eq!(
            classify_directory("workspace-staging", "archived", Some(0), &o).map(|v| v.0),
            Some(true)
        );
        assert_eq!(
            classify_directory("opencode-state", "archived", None, &o),
            None
        );
    }

    /// A publication's working repository and bundle are made afresh by every
    /// attempt, so they stay only while a recovery may still look at them.
    #[test]
    fn a_publishers_repository_and_bundle_go_once_the_publication_is_settled() {
        let o = owners();
        for entry in ["pending", "pending.bundle"] {
            assert_eq!(
                classify_directory("publishers", entry, None, &o).map(|v| v.0),
                Some(false)
            );
        }
        for entry in ["opened", "opened.bundle"] {
            assert_eq!(
                classify_directory("publishers", entry, None, &o).map(|v| v.0),
                Some(true)
            );
        }
    }

    /// A transfer's container outlives its copy only when the node stopped
    /// mid-copy; one a day old goes, one copying now stays.
    #[test]
    fn a_transfer_s_container_goes_once_its_copy_is_over() {
        let o = owners();
        let transfer =
            |name: &str, running: bool, created_ms: Option<i64>| crate::boundary::TransferInfo {
                name: name.into(),
                running,
                created_ms,
                image: "harness".into(),
            };
        let (remove, reason) =
            classify_transfer(&transfer("tracon-transfer-01a1", false, Some(0)), &o);
        assert!(remove, "{reason}");
        assert!(!classify_transfer(&transfer("tracon-transfer-01a1", true, Some(0)), &o).0);
        let recent = Some(o.now_ms - 1000);
        assert!(!classify_transfer(&transfer("tracon-transfer-01a1", false, recent), &o).0);
        assert!(!classify_transfer(&transfer("tracon-transfer-01a1", false, None), &o).0);
        assert!(!classify_transfer(&transfer("spike-transfer-01a1", false, Some(0)), &o).0);
    }

    /// A workspace's directory and its volume go together: when the volume
    /// could not be removed, its directory stays, and others are untouched.
    #[test]
    fn a_workspace_directory_stays_with_a_volume_that_could_not_go() {
        let failed: HashSet<String> = ["tracon-workspace-01a14200".to_string()].into();
        let directory = |name: &str| item("directory", name.into(), true, "no open session".into());
        for held in ["workspaces/01a14200", "workspace-staging/01a14200"] {
            let mut it = directory(held);
            hold_with_volume(&mut it, &failed, "tracon");
            assert!(!it.remove, "{held}");
            assert!(
                it.reason.contains("tracon-workspace-01a14200"),
                "{}",
                it.reason
            );
        }
        for free in ["workspaces/01a14201", "sessions/01a14200"] {
            let mut it = directory(free);
            hold_with_volume(&mut it, &failed, "tracon");
            assert!(it.remove, "{free}");
        }
    }

    /// A build of a repository no `[[repo]]` entry names any more (and no
    /// open session runs on) is superseded: it keeps neither its image, nor
    /// what that was built on, nor its snapshot.
    #[test]
    fn a_build_of_a_repository_the_node_no_longer_names_is_superseded() {
        let store = Store::open_in_memory().unwrap();
        let built = |repo: &str, kind: &str, image: &str, parent: &str| {
            let id = store
                .start_repo_image(&crate::store::RepoImageStart {
                    repo_path: repo,
                    kind,
                    recipe_hash: "r",
                    source_ref: "",
                    source_commit: "c",
                    parent_image: parent,
                })
                .unwrap();
            store.finish_repo_image(&id, Ok(image), "", &[]).unwrap();
        };
        built(
            "/src/kept",
            crate::repo_image::BASE,
            "localhost/kept:1",
            "localhost/kept-src:1",
        );
        built(
            "/src/gone",
            crate::repo_image::BASE,
            "localhost/gone:1",
            "localhost/gone-src:1",
        );
        built(
            "/src/kept",
            crate::sandbox_images::SNAPSHOT,
            "localhost/kept-snap:1",
            "",
        );
        built(
            "/src/gone",
            crate::sandbox_images::SNAPSHOT,
            "localhost/gone-snap:1",
            "",
        );
        built(
            "/src/trying",
            crate::repo_image::TRIAL,
            "localhost/trying:1",
            "localhost/trying-src:1",
        );
        let repos = vec![crate::config::Repo {
            path: "/src/kept".into(),
            ..Default::default()
        }];
        assert!(repository_is_named(&repos, Path::new("/src/kept")));
        assert!(!repository_is_named(&repos, Path::new("/src/gone")));

        let o = Owners::read(&store, "node-a", false, &repos).unwrap();
        assert_eq!(
            o.retired_repositories,
            HashSet::from(["/src/gone".to_string(), "/src/trying".to_string()])
        );
        assert_eq!(
            o.snapshots,
            HashSet::from(["localhost/kept-snap:1".to_string()])
        );
        let kept: Vec<&str> = o.kept_images.iter().map(|k| k.reference.as_str()).collect();
        assert_eq!(
            kept,
            [
                "localhost/kept:1",
                "localhost/kept-src:1",
                "localhost/trying:1",
                "localhost/trying-src:1",
                "localhost/kept-snap:1"
            ]
        );
    }

    /// Removing the entry for a managed clone retires it, though the clone
    /// stays on disk: its builds are listed for removal like any other
    /// retired repository's, unless an open session still runs on it.
    #[test]
    fn a_managed_clone_whose_entry_is_removed_is_retired() {
        let root = crate::forge::managed_root(&crate::config::Config::state_dir());
        let clone = root.join("github.com/gc-test/retired-clone");
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        let clone = clone.canonicalize().unwrap().to_string_lossy().into_owned();
        assert!(crate::forge::managed_clone(Path::new(&clone)).is_ok());
        let store = Store::open_in_memory().unwrap();
        let id = store
            .start_repo_image(&crate::store::RepoImageStart {
                repo_path: &clone,
                kind: crate::repo_image::BASE,
                recipe_hash: "r",
                source_ref: "",
                source_commit: "c",
                parent_image: "localhost/clone-src:1",
            })
            .unwrap();
        store
            .finish_repo_image(&id, Ok("localhost/clone:1"), "", &[])
            .unwrap();

        let o = Owners::read(&store, "node-a", false, &[]).unwrap();
        assert_eq!(o.retired_repositories, HashSet::from([clone.clone()]));
        assert!(o.kept_images.is_empty(), "{:?}", o.kept_images);

        // An open session on the clone keeps it current.
        let mut o = Owners::default();
        assert!(!o.repository_is_current(&[], &clone));
        o.used_repositories.insert(clone.clone());
        assert!(o.repository_is_current(&[], &clone));
        // And an entry naming it does too.
        let named = vec![crate::config::Repo {
            path: clone.clone().into(),
            ..Default::default()
        }];
        assert!(Owners::default().repository_is_current(&named, &clone));
    }

    #[test]
    fn the_template_source_of_a_kept_image_is_kept() {
        const DIGEST: &str =
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let kept = vec![
            crate::image_gc::Kept {
                reference: format!("localhost/tracon-snapshot-app@{DIGEST}"),
                why: "a repository's current prepared snapshot".into(),
            },
            crate::image_gc::Kept {
                reference: "localhost/tracon-repo-app:1".into(),
                why: "no digest, so no template is named for it".into(),
            },
        ];
        let mut cfg = Config::default();
        assert_eq!(with_template_sources(&cfg, "tracon", &kept).len(), 2);
        cfg.digitalocean.registry = "registry.digitalocean.com/acme".into();
        let out = with_template_sources(&cfg, "tracon", &kept);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[2].reference,
            "registry.digitalocean.com/acme/tracon-do-sandbox:aaaaaaaaaaaaaaaa"
        );
        // The operator's own image: nothing is built locally.
        cfg.digitalocean.image = format!("registry.example.com/x@{DIGEST}");
        assert_eq!(with_template_sources(&cfg, "tracon", &kept).len(), 2);
    }

    #[test]
    fn podman_lists_what_it_cannot_tie_and_never_removes_it() {
        use crate::image_gc::Image;
        let images = vec![
            Image {
                id: "f1".into(),
                size: 120,
                ..Default::default()
            },
            Image {
                id: "named".into(),
                names: vec!["localhost/x:1".into()],
                ..Default::default()
            },
        ];
        let item = podman_untied(&images);
        assert_eq!(
            (item.kind, item.remove, item.size),
            ("builder", false, Some(120))
        );
        assert!(item.reason.contains("1 untagged layer,"), "{}", item.reason);
        assert!(item.reason.contains("podman image rm"), "{}", item.reason);
        assert!(podman_untied(&images[1..]).reason.starts_with("none"));

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("buildah-cache-1000");
        std::fs::create_dir_all(cache.join("a")).unwrap();
        std::fs::write(cache.join("a/f"), vec![1u8; 10_000]).unwrap();
        let items = podman_cache_mounts(&[cache.clone(), dir.path().join("missing")]);
        assert_eq!(items.len(), 1);
        assert!(!items[0].remove);
        assert!(items[0].size.unwrap() >= 10_000);
        assert!(items[0].name.contains(&cache.display().to_string()));
    }

    #[test]
    fn a_kubernetes_builder_is_report_only() {
        let builder = crate::config::KubeBuilder {
            addr: "tcp://buildkitd.tracon-build.svc:1234".into(),
            tls_dir: "/etc/tracon/buildkit".into(),
            ..Default::default()
        };
        let item = kubernetes_builder(&builder);
        assert_eq!((item.kind, item.remove), ("builder", false));
        assert!(item.reason.contains("gckeepstorage"), "{}", item.reason);
        assert!(
            item.reason.contains(
                "buildctl --addr tcp://buildkitd.tracon-build.svc:1234 --tlsdir /etc/tracon/buildkit prune --keep-storage"
            ),
            "{}",
            item.reason
        );
    }
}
