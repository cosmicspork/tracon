//! Repository setups a channel owns (`proto::repo_record`).
//!
//! A `[[repo]]` entry for a repository a channel owns is not the node's own:
//! it is a record signed by the operator key, which every node that holds the
//! channel keeps and runs that repository with. The node resolves against
//! its file's table with the records laid over it (`Config::repos`): a
//! record replaces the file's entry for the same forge identity, and a
//! removal record removes it.
//!
//! Writing one takes the operator key. An edit to a recorded repository,
//! from Settings, `tracon repo set` or an approved setup proposal, goes
//! through [`split`], which signs a new record on a node that holds the key
//! and refuses the edit on any other. A repository becomes the channel's when
//! the operator shares its entry ([`share`]); from then on its setup is the
//! same on every node of the channel.

use std::collections::BTreeMap;
use std::sync::Arc;

use proto::repo_record::{RepoBuild, RepoRecord};

use crate::config::{Config, Repo};
use crate::store::Store;

/// The records a node holds, as entries, and the ones it signed that are
/// still to be sent. Shared by every clone of the `Config` it is in: unlike
/// the file's table, records are the node's state rather than a copy one
/// caller may change for itself.
#[derive(Debug, Default, Clone)]
pub struct Recorded(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    /// Forge identity to the entry its record sets, or `None` for a removal.
    entries: parking_lot::RwLock<Arc<BTreeMap<String, Option<Repo>>>>,
    outgoing: parking_lot::Mutex<Vec<RepoRecord>>,
    /// Channel settings this node signed, still to send.
    settings: parking_lot::Mutex<Vec<proto::setting_record::SettingRecord>>,
    /// What this node said of its builds, by channel, still to send.
    builds: parking_lot::Mutex<Vec<(String, RepoBuild)>>,
    wake: tokio::sync::Notify,
    /// Told each time the records are read in again.
    loaded: tokio::sync::Notify,
}

impl Recorded {
    /// Whether any record is held.
    pub fn is_empty(&self) -> bool {
        self.0.entries.read().is_empty()
    }

    /// The entry each recorded repository resolves to, `None` for a removal.
    pub fn entries(&self) -> Arc<BTreeMap<String, Option<Repo>>> {
        self.0.entries.read().clone()
    }

    /// Records this node signed and has not yet handed to the mesh.
    pub fn take_outgoing(&self) -> Vec<RepoRecord> {
        std::mem::take(&mut *self.0.outgoing.lock())
    }

    /// Wait until a record is signed here, or a build state said.
    pub async fn signed(&self) {
        self.0.wake.notified().await
    }

    /// Wait until the records are read in again: one was kept or signed.
    pub async fn loaded(&self) {
        self.0.loaded.notified().await
    }

    /// Queue what this node says of its builds of a repository `channel`
    /// owns, for the mesh.
    pub fn say(&self, channel: String, build: RepoBuild) {
        self.0.builds.lock().push((channel, build));
        self.0.wake.notify_one();
    }

    /// Queue channel settings this node signed, for the mesh.
    pub fn send_settings(&self, records: Vec<proto::setting_record::SettingRecord>) {
        if records.is_empty() {
            return;
        }
        self.0.settings.lock().extend(records);
        self.0.wake.notify_one();
    }

    /// Channel settings this node signed and has not yet handed to the mesh.
    pub fn take_settings(&self) -> Vec<proto::setting_record::SettingRecord> {
        std::mem::take(&mut *self.0.settings.lock())
    }

    /// What this node said of its builds and has not yet handed to the
    /// mesh.
    pub fn take_builds(&self) -> Vec<(String, RepoBuild)> {
        std::mem::take(&mut *self.0.builds.lock())
    }

    fn send(&self, records: Vec<RepoRecord>) {
        if records.is_empty() {
            return;
        }
        self.0.outgoing.lock().extend(records);
        self.0.wake.notify_one();
    }
}

/// The file's table with the records laid over it: each file entry whose
/// path is a recorded forge identity gives way to the record, and the
/// records' entries follow the file's, so an absolute path (one checkout)
/// still comes before them.
pub fn merged(file: &[Repo], recorded: &Recorded) -> Vec<Repo> {
    let entries = recorded.entries();
    let mut out: Vec<Repo> = file
        .iter()
        .filter(|entry| identity(entry).is_none_or(|id| !entries.contains_key(&id)))
        .cloned()
        .collect();
    out.extend(entries.values().flatten().cloned());
    out
}

/// The forge identity an entry's path names by itself, if it does.
pub fn identity(entry: &Repo) -> Option<String> {
    crate::forge::identity_of_path(&entry.path)
}

/// A setup as a record carries it: the entry without its path, which is the
/// record's repository, or its pinned image, which names what one node
/// built. Compact, so it holds no raw newline.
pub fn setup_json(entry: &Repo) -> String {
    let setup = Repo {
        path: Default::default(),
        image: None,
        ..entry.clone()
    };
    let mut value = serde_json::to_value(setup).unwrap_or_default();
    if let Some(map) = value.as_object_mut() {
        map.remove("path");
    }
    value.to_string()
}

/// The entry a record sets, `None` for a removal or a setup that does not
/// read.
pub fn entry_of(record: &RepoRecord) -> Option<Repo> {
    let setup = record.setup.as_deref()?;
    let mut entry: Repo = serde_json::from_str(setup).ok()?;
    entry.path = record.repo.clone().into();
    entry.image = None;
    Some(entry)
}

/// Read the records `store` holds into `cfg`, as the node starts and after
/// each one it keeps.
pub fn load(cfg: &Config, store: &Store) {
    let held = store.repo_records().unwrap_or_default();
    let entries: BTreeMap<String, Option<Repo>> = held
        .into_iter()
        .map(|held| {
            let entry = entry_of(&held.record);
            if held.record.setup.is_some() && entry.is_none() {
                tracing::warn!(repo = %held.record.repo, "a repository record's setup does not read; its repository has no setup here");
            }
            (held.record.repo, entry)
        })
        .collect();
    *cfg.recorded.0.entries.write() = Arc::new(entries);
    cfg.recorded.0.loaded.notify_one();
}

/// Why a record from a peer was not kept.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// This node pins no operator key, so it can check no record.
    NoPin,
    /// The pinned key did not sign it.
    Signature,
    /// It came on a channel other than the one that owns it.
    Channel,
    /// The setup does not read as an entry, or names one the node refuses.
    Setup(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NoPin => write!(f, "this node pins no operator key"),
            Refused::Signature => write!(f, "the operator key this node pins did not sign it"),
            Refused::Channel => write!(f, "it came on a channel that does not own it"),
            Refused::Setup(why) => write!(f, "its setup is refused: {why}"),
        }
    }
}

pub(crate) fn pinned() -> Option<[u8; 32]> {
    let hex_key = crate::policy::bundle::public_identity().ok()?;
    hex::decode(hex_key.trim()).ok()?.try_into().ok()
}

/// Check a record and keep it if it is newer than the one held. `on` is the
/// channel it came on. Whether it was kept; the node then resolves against
/// it.
pub fn accept(
    cfg: &Config,
    store: &Arc<Store>,
    record: &RepoRecord,
    on: &str,
    from_node: &str,
    now: i64,
) -> Result<bool, Refused> {
    if record.channel != on {
        return Err(Refused::Channel);
    }
    let key = pinned().ok_or(Refused::NoPin)?;
    if !record.verifies(&key) {
        return Err(Refused::Signature);
    }
    if record.setup.is_some() {
        let entry = entry_of(record).ok_or_else(|| Refused::Setup("it does not read".into()))?;
        crate::config::validate_repos(std::slice::from_ref(&entry)).map_err(Refused::Setup)?;
    }
    let kept = store
        .repo_record_put(record, from_node, now)
        .map_err(|e| Refused::Setup(e.to_string()))?;
    if kept {
        load(cfg, store);
        crate::repo_migration::record_kept(cfg, store, record);
    }
    Ok(kept)
}

/// Sign a record of `setup` (`None` removes it) for `repo`, owned by
/// `channel`, newer than any held for it, keep it, and queue it for the
/// mesh.
fn sign_and_keep(
    store: &Store,
    channel: &str,
    repo: &str,
    setup: Option<&Repo>,
) -> Result<RepoRecord, String> {
    sign_setup(store, channel, repo, setup.map(setup_json))
}

/// [`sign_and_keep`] over a setup already in a record's form.
pub(crate) fn sign_setup(
    store: &Store,
    channel: &str,
    repo: &str,
    setup: Option<String>,
) -> Result<RepoRecord, String> {
    let held = store.repo_record_get(repo).map_err(|e| e.to_string())?;
    let issued_ms = crate::store::now_ms().max(held.map_or(0, |h| h.record.issued_ms + 1));
    let message = proto::repo_record::message(channel, repo, issued_ms, setup.as_deref());
    let sig_hex = crate::policy::bundle::sign_as_operator(&message).map_err(|e| e.to_string())?;
    let record = RepoRecord {
        channel: channel.to_string(),
        repo: repo.to_string(),
        issued_ms,
        setup,
        sig_hex,
    };
    let me = crate::mesh::identity::load_or_generate()
        .map(|(identity, _)| identity.node_id())
        .unwrap_or_default();
    store
        .repo_record_put(&record, &me, crate::store::now_ms())
        .map_err(|e| e.to_string())?;
    Ok(record)
}

/// Queue records this node signed for the mesh, once kept and loaded.
pub(crate) fn send(cfg: &Config, records: Vec<RepoRecord>) {
    cfg.recorded.send(records);
}

/// Whether repository setups are the channels' on this node: it is in a
/// mesh and pins an operator key, which is what signs and checks them.
pub fn record_mode(cfg: &Config) -> bool {
    cfg.mesh.hub().is_some() && pinned().is_some()
}

/// What an edit of the merged table comes to: the file's entries, and each
/// recorded repository whose setup it changes (`None` removes it).
pub struct Plan {
    pub file: Vec<Repo>,
    pub changes: Vec<Planned>,
}

/// One record an edit would sign.
pub struct Planned {
    pub channel: String,
    pub repo: String,
    pub entry: Option<Repo>,
}

impl Planned {
    /// One line for a confirmation prompt.
    pub fn describe(&self) -> String {
        match self.entry {
            Some(_) => format!("{}: the setup channel {} owns", self.repo, self.channel),
            None => format!("{}: removed from channel {}", self.repo, self.channel),
        }
    }
}

/// Divide `after`, the merged table as an edit left it, into the file's
/// entries and the channels' records: an entry for a recorded repository is
/// a new record when it changed, and a recorded repository the edit left
/// out is a removal. Signs nothing.
pub fn plan(store: &Store, after: &[Repo]) -> Result<Plan, String> {
    let held: BTreeMap<String, RepoRecord> = store
        .repo_records()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|held| (held.record.repo.clone(), held.record))
        .collect();
    let mut file = Vec::new();
    let mut changes = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for entry in after {
        let Some((id, record)) = identity(entry).and_then(|id| held.get(&id).map(|r| (id, r)))
        else {
            file.push(entry.clone());
            continue;
        };
        if kept.contains(&id) {
            // The first entry for a repository wins, as when resolving.
            continue;
        }
        kept.push(id.clone());
        if record.setup.as_deref() != Some(setup_json(entry).as_str()) {
            changes.push(Planned {
                channel: record.channel.clone(),
                repo: id,
                entry: Some(entry.clone()),
            });
        }
    }
    for (id, record) in &held {
        if record.setup.is_some() && !kept.contains(id) {
            changes.push(Planned {
                channel: record.channel.clone(),
                repo: id.clone(),
                entry: None,
            });
        }
    }
    Ok(Plan { file, changes })
}

/// Sign, keep and send what `plan` changes. On a node in a mesh that does
/// not hold the operator key, each change is sent to the nodes that do, for
/// their operator to confirm ([`forward`]), and nothing is signed here;
/// outside a mesh it is refused.
pub fn sign(cfg: &Config, store: &Store, plan: &Plan) -> Result<Vec<RepoRecord>, String> {
    let Some(first) = plan.changes.first() else {
        return Ok(Vec::new());
    };
    if !crate::policy::bundle::holds_key() {
        if record_mode(cfg) {
            let edits = plan
                .changes
                .iter()
                .map(|change| {
                    (
                        change.repo.clone(),
                        Some(change.channel.clone()),
                        change.entry.as_ref().map(setup_json),
                    )
                })
                .collect();
            forward(cfg, store, edits)?;
            return Ok(Vec::new());
        }
        return Err(format!(
            "{}'s setup belongs to channel {}; change it on a node that holds the operator key",
            first.repo, first.channel
        ));
    }
    let mut signed = Vec::with_capacity(plan.changes.len());
    for change in &plan.changes {
        signed.push(sign_and_keep(
            store,
            &change.channel,
            &change.repo,
            change.entry.as_ref(),
        )?);
    }
    load(cfg, store);
    cfg.recorded.send(signed.clone());
    Ok(signed)
}

/// [`plan`] then [`sign`]: the file's entries `after` leaves.
pub fn split(cfg: &Config, store: &Store, after: &[Repo]) -> Result<Vec<Repo>, String> {
    let mut plan = plan(store, after)?;
    if record_mode(cfg) && !crate::policy::bundle::holds_key() {
        // A new or changed entry a channel would own is the operator key's
        // to sign; this node's file is not where it goes. It is sent to the
        // nodes that hold the key, for the channel its sessions here use.
        let before = cfg.file_repos();
        let (added, file): (Vec<Repo>, Vec<Repo>) = std::mem::take(&mut plan.file)
            .into_iter()
            .partition(|entry| {
                identity(entry).is_some()
                    && !before
                        .iter()
                        .any(|was| was.path == entry.path && setup_json(was) == setup_json(entry))
            });
        plan.file = file;
        if !added.is_empty() {
            let edits = added
                .iter()
                .filter_map(|entry| {
                    let id = identity(entry)?;
                    let channel = crate::repo_migration::owner_for(store, &id);
                    Some((id, channel, Some(setup_json(entry))))
                })
                .collect();
            forward(cfg, store, edits)?;
        }
    }
    sign(cfg, store, &plan)?;
    Ok(plan.file)
}

/// The node an edit this node made is kept under: its own edits are the
/// ones with no sender.
pub const OWN_EDITS: &str = "";

/// Keep each edit (repository, channel, setup or `None` for a removal) as
/// this node's, to send to the nodes that hold the operator key until a
/// record settles it, and wake the sender.
fn forward(
    cfg: &Config,
    store: &Store,
    edits: Vec<(String, Option<String>, Option<String>)>,
) -> Result<(), String> {
    let now = crate::store::now_ms();
    for (repo, channel, setup) in edits {
        let held = store
            .repo_edits_of(OWN_EDITS)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|edit| edit.repo == repo)
            .map_or(0, |edit| edit.made_ms);
        let edit = proto::repo_record::RepoEdit {
            repo,
            channel,
            setup,
            made_ms: now.max(held + 1),
        };
        store
            .repo_edit_put(OWN_EDITS, &edit, now)
            .map_err(|e| e.to_string())?;
        tracing::info!(repo = %edit.repo, removed = edit.setup.is_none(), "a change to a channel's repository setup is sent to the operator key");
    }
    cfg.recorded.0.wake.notify_one();
    Ok(())
}

/// This node's own edits still waiting for the operator key.
pub fn pending_edits(store: &Store) -> Vec<proto::repo_record::RepoEdit> {
    store.repo_edits_of(OWN_EDITS).unwrap_or_default()
}

/// Make the file's entry for `repo` (a forge identity) the setup `channel`
/// owns: signed as a record, sent to every node of the channel, and taken
/// out of `node.toml`. Only on a node that holds the operator key and the
/// channel. Returns the record.
pub fn share(
    cfg: &Config,
    store: &Arc<Store>,
    repo: &str,
    channel: &str,
) -> Result<RepoRecord, String> {
    crate::forge::valid_identity(repo)?;
    if channel.starts_with('@') || !proto::frame::valid_channel(channel) {
        return Err(format!(
            "{channel:?} is not a channel a repository can belong to"
        ));
    }
    if store
        .channel_get(channel)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err(format!("this node does not hold channel {channel}"));
    }
    if !crate::policy::bundle::holds_key() {
        return Err(
            "this node does not hold the operator key, which signs a channel's repository setups"
                .into(),
        );
    }
    if let Some(held) = store.repo_record_get(repo).map_err(|e| e.to_string())? {
        if held.record.setup.is_some() {
            return Err(format!(
                "{repo}'s setup already belongs to channel {}",
                held.record.channel
            ));
        }
    }
    let actor = format!("tracon repo share ({repo} to {channel})");
    let (record, _) = crate::config::edit::update_repos(cfg, store, &actor, |entries| {
        let at = entries
            .iter()
            .position(|entry| identity(entry).as_deref() == Some(repo))
            .ok_or_else(|| format!("no [[repo]] entry has path = \"{repo}\"; set one up first"))?;
        let entry = entries.remove(at);
        let record = sign_and_keep(store, channel, repo, Some(&entry))?;
        load(cfg, store);
        // Back in place, now as the record's: the split leaves it out of
        // the file and signs nothing more, since the record already says it.
        entries.insert(at, entry);
        Ok::<_, String>(record)
    })?;
    cfg.recorded.send(vec![record.clone()]);
    Ok(record)
}

/// The repositories `store` holds records for, as Settings and the CLI list
/// them.
pub fn view(store: &Store) -> Vec<serde_json::Value> {
    store
        .repo_records()
        .unwrap_or_default()
        .into_iter()
        .map(|held| {
            serde_json::json!({
                "repo": held.record.repo,
                "channel": held.record.channel,
                "issued_ms": held.record.issued_ms,
                "removed": held.record.setup.is_none(),
                "entry": entry_of(&held.record),
                "received_ms": held.received_ms,
                "from_node": held.from_node,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, checks: &[&str]) -> Repo {
        Repo {
            path: path.into(),
            checks: Some(checks.iter().map(|c| c.to_string()).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn a_record_replaces_the_files_entry_for_its_repository_and_follows_the_rest() {
        let recorded = Recorded::default();
        *recorded.0.entries.write() = Arc::new(BTreeMap::from([
            (
                "github.com/acme/orbit".to_string(),
                Some(entry("github.com/acme/orbit", &["just check"])),
            ),
            ("github.com/acme/gone".to_string(), None),
        ]));
        let file = vec![
            entry("github.com/acme/orbit", &["make"]),
            entry("/home/me/orbit", &["local"]),
            entry("github.com/acme/gone", &["x"]),
            entry("github.com/acme/other", &["y"]),
        ];
        let merged = merged(&file, &recorded);
        let paths: Vec<_> = merged
            .iter()
            .map(|e| e.path.display().to_string())
            .collect();
        assert_eq!(
            paths,
            [
                "/home/me/orbit",
                "github.com/acme/other",
                "github.com/acme/orbit"
            ]
        );
        assert_eq!(
            merged[2].checks.as_deref(),
            Some(&["just check".to_string()][..])
        );
    }

    #[test]
    fn a_setup_leaves_out_the_path_and_the_pinned_image_and_reads_back() {
        let mut repo = entry("github.com/acme/orbit", &["just check"]);
        repo.image = Some("example/img@sha256:00".into());
        repo.prepare = vec!["bun install".into()];
        let setup = setup_json(&repo);
        assert!(!setup.contains("path") && !setup.contains("image") && !setup.contains('\n'));
        let record = RepoRecord {
            channel: "personal".into(),
            repo: "github.com/acme/orbit".into(),
            issued_ms: 1,
            setup: Some(setup),
            sig_hex: String::new(),
        };
        let back = entry_of(&record).unwrap();
        assert_eq!(back.path, std::path::PathBuf::from("github.com/acme/orbit"));
        assert_eq!(back.image, None);
        assert_eq!(back.prepare, ["bun install"]);
    }
}
