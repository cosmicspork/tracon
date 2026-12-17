//! Snapshots of a replicated plugin's data (#1303): taken on the node that
//! owns it on a channel (`crate::plugin_owner`), and kept as a read copy on
//! each other node of the channel.
//!
//! Taking one runs the plugin's `export` command (`manifest.export`) with
//! `--data <its data dir> --out <an empty dir>`; the plugin writes a
//! consistent copy of its data under `--out` and prints `{"schema": N}`,
//! its data schema version, as the last line of its output. The node packs
//! what it wrote into a gzipped tar with fixed times and owners, so the
//! same data packs to the same bytes and an unchanged snapshot is not sent
//! again. It goes on the channel, sealed to the nodes that hold it, in
//! pieces (`Payload::PluginSnapshot`).
//!
//! The owner takes one a short while after a write to the plugin settles,
//! and checks again every [`PASS`] for writes made another way (its page).
//! A receiver keeps pieces only from the node the channel's record names
//! as the owner, and once a snapshot is whole and hashes to what it says,
//! unpacks it as the plugin's read copy for that channel, in place of an
//! older one. A copy is never taken from the owner's own frames.

use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use proto::frame::Payload;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::config::Config;
use crate::store::Store;

/// One piece of a snapshot, before base64 and sealing.
pub const PIECE_BYTES: usize = 1024 * 1024;
/// The largest snapshot a node takes or keeps.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The most pieces a snapshot can be.
pub const MAX_PIECES: u32 = (MAX_BYTES / PIECE_BYTES) as u32 + 1;
/// How long an export may run.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long after a write the owner waits for more before it takes one.
const SETTLE: Duration = Duration::from_secs(10);
/// How often the owner checks every plugin it owns for a change.
const PASS: Duration = Duration::from_secs(10 * 60);

/// Where a node keeps what this module writes.
fn root(state_dir: &Path) -> PathBuf {
    crate::plugin::install::root(state_dir).join("replica")
}

/// Where the read copy of `plugin`'s data on `channel` is unpacked, by the
/// snapshot's sha256.
pub fn copy_dir(state_dir: &Path, plugin: &str, channel: &str, sha256: &str) -> PathBuf {
    root(state_dir)
        .join("copies")
        .join(plugin)
        .join(channel)
        .join(sha256)
}

fn incoming_dir(state_dir: &Path, plugin: &str, channel: &str, sha256: &str) -> PathBuf {
    root(state_dir)
        .join("incoming")
        .join(plugin)
        .join(channel)
        .join(sha256)
}

/// The read copy a node holds of a plugin's data on a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub sha256: String,
    /// The plugin build that took it.
    pub version: String,
    pub schema: u32,
    pub taken_ms: i64,
    pub received_ms: i64,
    /// The node that sent it, the owner then.
    pub from: String,
}

/// What the owner last sent of a plugin's data on a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub sha256: String,
    pub taken_ms: i64,
    pub pieces: u32,
}

fn copy_key(channel: &str, plugin: &str) -> String {
    format!("plugin_copy:{channel}\u{1f}{plugin}")
}

fn sent_key(channel: &str, plugin: &str) -> String {
    format!("plugin_snapshot_sent:{channel}\u{1f}{plugin}")
}

/// The read copy this node holds of `plugin`'s data on `channel`.
pub fn copy_of(store: &Store, channel: &str, plugin: &str) -> Option<Copy> {
    let text = store.kv_get(&copy_key(channel, plugin)).ok()??;
    serde_json::from_str(&text).ok()
}

/// What this node, as the owner, last sent of `plugin`'s data on `channel`.
pub fn sent_of(store: &Store, channel: &str, plugin: &str) -> Option<Sent> {
    let text = store.kv_get(&sent_key(channel, plugin)).ok()??;
    serde_json::from_str(&text).ok()
}

/// A snapshot taken on the owner.
#[derive(Debug, Clone)]
pub struct Taken {
    pub archive: Vec<u8>,
    pub sha256: String,
    pub version: String,
    pub schema: u32,
    pub taken_ms: i64,
}

impl Taken {
    /// The pieces that carry it.
    pub fn pieces(&self, plugin: &str) -> Vec<Payload> {
        let chunks: Vec<&[u8]> = if self.archive.is_empty() {
            vec![&[][..]]
        } else {
            self.archive.chunks(PIECE_BYTES).collect()
        };
        let count = chunks.len() as u32;
        chunks
            .into_iter()
            .enumerate()
            .map(|(index, bytes)| Payload::PluginSnapshot {
                plugin: plugin.to_string(),
                version: self.version.clone(),
                schema: self.schema,
                taken_ms: self.taken_ms,
                snapshot_sha256: self.sha256.clone(),
                index: index as u32,
                count,
                data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
            .collect()
    }
}

/// Run `plugin`'s export for `channel` and pack what it wrote.
pub async fn take(
    state_dir: &Path,
    store: &Store,
    plugin: &str,
    channel: &str,
) -> Result<Taken, String> {
    let row = store
        .plugin_get(plugin)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("plugin {plugin} is not installed here"))?;
    let build = row
        .active
        .ok_or_else(|| format!("plugin {plugin} has no active build here"))?;
    let export = build
        .manifest
        .export
        .clone()
        .filter(|_| build.manifest.replica.is_some())
        .ok_or_else(|| format!("plugin {plugin} does not export its data"))?;
    let dir = crate::plugin::install::build_dir(state_dir, plugin, &build.version, &build.digest);
    let program = crate::config::path_guard::plugin_program(&dir.join(&export[0]))
        .map_err(|e| format!("export: {e}"))?;
    let data = crate::plugin::supervisor::data_dir(state_dir, plugin, channel)
        .map_err(|e| format!("data directory: {e}"))?;
    let work = root(state_dir).join("exports");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let out = tempfile::Builder::new()
        .prefix(&format!("{plugin}-"))
        .tempdir_in(&work)
        .map_err(|e| e.to_string())?;
    let mut command = tokio::process::Command::new(&program);
    command
        .args(&export[1..])
        .arg("--data")
        .arg(&data)
        .arg("--out")
        .arg(out.path())
        .env_clear()
        .env(
            "TRACON_CONTRACT",
            crate::plugin::manifest::CONTRACT.to_string(),
        )
        .current_dir(&data)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(EXPORT_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("export did not finish in {}s", EXPORT_TIMEOUT.as_secs()))?
        .map_err(|e| format!("export could not start: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = stderr.lines().rev().take(3).collect();
        return Err(format!(
            "export failed ({}): {}",
            output.status,
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        ));
    }
    let schema = schema_of(&String::from_utf8_lossy(&output.stdout))?;
    let out_path = out.path().to_path_buf();
    let archive = tokio::task::spawn_blocking(move || pack(&out_path))
        .await
        .map_err(|e| e.to_string())??;
    Ok(Taken {
        sha256: hex::encode(Sha256::digest(&archive)),
        archive,
        version: build.version,
        schema,
        taken_ms: crate::store::now_ms(),
    })
}

/// The schema version an export printed: `{"schema": N}` on its last line.
pub fn schema_of(stdout: &str) -> Result<u32, String> {
    #[derive(Deserialize)]
    struct Said {
        schema: u32,
    }
    let last = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or("export printed nothing; it ends with {\"schema\": N}")?;
    serde_json::from_str::<Said>(last.trim())
        .map(|s| s.schema)
        .map_err(|_| {
            format!(
                "export's last line is not {{\"schema\": N}}: {}",
                last.trim()
            )
        })
}

/// A gzipped tar of `dir`'s files and directories, sorted, with fixed
/// times, owners and modes: the same tree packs to the same bytes. A link
/// or any other kind of file is refused.
pub fn pack(dir: &Path) -> Result<Vec<u8>, String> {
    let mut entries = Vec::new();
    walk(dir, dir, &mut entries)?;
    entries.sort();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let mut total = 0usize;
    for (rel, is_dir) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        if is_dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o700);
            header.set_size(0);
            header.set_cksum();
            tar.append_data(&mut header, &rel, std::io::empty())
                .map_err(|e| e.to_string())?;
        } else {
            let bytes = std::fs::read(dir.join(&rel)).map_err(|e| e.to_string())?;
            total += bytes.len();
            if total > MAX_BYTES {
                return Err(format!(
                    "the export is over {} MiB, the most a snapshot holds",
                    MAX_BYTES / (1024 * 1024)
                ));
            }
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o600);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, &rel, bytes.as_slice())
                .map_err(|e| e.to_string())?;
        }
    }
    let gz = tar.into_inner().map_err(|e| e.to_string())?;
    let archive = gz.finish().map_err(|e| e.to_string())?;
    if archive.len() > MAX_BYTES {
        return Err(format!(
            "the snapshot is over {} MiB",
            MAX_BYTES / (1024 * 1024)
        ));
    }
    Ok(archive)
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, bool)>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let rel = path
            .strip_prefix(base)
            .map_err(|e| e.to_string())?
            .to_path_buf();
        if kind.is_dir() {
            out.push((rel, true));
            walk(base, &path, out)?;
        } else if kind.is_file() {
            out.push((rel, false));
        } else {
            return Err(format!(
                "the export wrote {}, which is neither a file nor a directory",
                rel.display()
            ));
        }
    }
    Ok(())
}

/// Unpack `archive` into `dest`, which must not exist yet: files and
/// directories only, each under `dest`.
pub fn unpack(archive: &[u8], dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    tar.set_preserve_permissions(false);
    tar.set_preserve_mtime(false);
    let mut total = 0u64;
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err("a snapshot holds only files and directories".into());
        }
        total += entry.header().size().unwrap_or(0);
        if total > MAX_BYTES as u64 {
            return Err("the snapshot unpacks to more than a snapshot holds".into());
        }
        if !entry.unpack_in(dest).map_err(|e| e.to_string())? {
            return Err("a snapshot entry names a path outside it".into());
        }
    }
    Ok(())
}

/// What became of one piece.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    /// Kept; the snapshot is not whole yet.
    Kept,
    /// The snapshot is whole and is now the read copy.
    Complete(Copy),
    /// The copy held is this snapshot or newer.
    Held,
}

/// One piece of a snapshot of `plugin`'s data that arrived on `channel`.
pub fn receive(
    state_dir: &Path,
    store: &Store,
    self_id: &str,
    sender: &str,
    channel: &str,
    piece: &Payload,
    now: i64,
) -> Result<Received, String> {
    let Payload::PluginSnapshot {
        plugin,
        version,
        schema,
        taken_ms,
        snapshot_sha256,
        index,
        count,
        data_b64,
    } = piece
    else {
        return Err("not a snapshot piece".into());
    };
    if !crate::config::namespace_name_ok(plugin) || channel.starts_with('@') {
        return Err("a snapshot names no plugin of a channel".into());
    }
    if snapshot_sha256.len() != 64 || !snapshot_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("a snapshot names itself by its sha256".into());
    }
    if *count == 0 || *count > MAX_PIECES || index >= count {
        return Err(format!(
            "piece {index} of {count} is not a piece a snapshot has"
        ));
    }
    if sender == self_id {
        return Ok(Received::Held);
    }
    match crate::plugin_owner::record_of(store, channel, plugin) {
        Some(owner) if owner.node == sender => {}
        // The last snapshot of the node the data moved from, which may
        // arrive after the record naming the new owner.
        Some(owner)
            if owner
                .from
                .as_ref()
                .is_some_and(|f| f.node == sender && f.snapshot == *snapshot_sha256) => {}
        Some(_) => {
            return Err(format!(
                "{sender} does not own plugin {plugin}'s data on {channel}"
            ))
        }
        None => return Err(format!("plugin {plugin} has no owner on {channel}")),
    }
    for held in [
        copy_of(store, channel, plugin),
        newer_of(store, channel, plugin),
    ]
    .into_iter()
    .flatten()
    {
        if held.sha256 == *snapshot_sha256 || held.taken_ms > *taken_ms {
            return Ok(Received::Held);
        }
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_b64)
        .map_err(|_| "a snapshot piece is not base64".to_string())?;
    if bytes.len() > PIECE_BYTES {
        return Err("a snapshot piece is larger than a piece".into());
    }
    let incoming = incoming_dir(state_dir, plugin, channel, snapshot_sha256);
    std::fs::create_dir_all(&incoming).map_err(|e| e.to_string())?;
    let piece_path = incoming.join(index.to_string());
    let tmp = incoming.join(format!("{index}.part"));
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(&bytes))
        .and_then(|_| std::fs::rename(&tmp, &piece_path))
        .map_err(|e| e.to_string())?;
    let mut archive = Vec::new();
    for i in 0..*count {
        match std::fs::File::open(incoming.join(i.to_string())) {
            Ok(mut f) => {
                f.read_to_end(&mut archive).map_err(|e| e.to_string())?;
            }
            Err(_) => return Ok(Received::Kept),
        }
    }
    let _ = std::fs::remove_dir_all(&incoming);
    if hex::encode(Sha256::digest(&archive)) != *snapshot_sha256 {
        return Err(format!(
            "the snapshot of {plugin} on {channel} does not hash to what it says; dropped"
        ));
    }
    let dest = copy_dir(state_dir, plugin, channel, snapshot_sha256);
    let staging = dest.with_extension("part");
    let _ = std::fs::remove_dir_all(&staging);
    if let Err(error) = unpack(&archive, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&staging, &dest).map_err(|e| e.to_string())?;
    let copy = Copy {
        sha256: snapshot_sha256.clone(),
        version: version.clone(),
        schema: *schema,
        taken_ms: *taken_ms,
        received_ms: now,
        from: sender.to_string(),
    };
    if readable_here(store, plugin, copy.schema) {
        keep(state_dir, store, plugin, channel, &copy)?;
    } else {
        // Kept beside the last copy this build can read, which is still
        // the one served, until an update of the plugin reads it.
        let previous = newer_of(store, channel, plugin);
        put(store, &newer_key(channel, plugin), &copy)?;
        if let Some(previous) = previous.filter(|p| p.sha256 != copy.sha256) {
            let _ = std::fs::remove_dir_all(copy_dir(state_dir, plugin, channel, &previous.sha256));
        }
    }
    Ok(Received::Complete(copy))
}

/// Drop the copies this node holds of `plugin`'s data on `channel`: it
/// owns that data now.
pub fn forget(state_dir: &Path, store: &Store, plugin: &str, channel: &str) {
    for (key, held) in [
        (copy_key(channel, plugin), copy_of(store, channel, plugin)),
        (newer_key(channel, plugin), newer_of(store, channel, plugin)),
    ] {
        if let Some(held) = held {
            let _ = store.kv_delete(&key);
            let _ = std::fs::remove_dir_all(copy_dir(state_dir, plugin, channel, &held.sha256));
        }
    }
}

fn put(store: &Store, key: &str, copy: &Copy) -> Result<(), String> {
    store
        .kv_put(
            key,
            &serde_json::to_string(copy).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
}

/// Make `copy` the one served, dropping the one it replaces, and a newer
/// one waiting that it is.
fn keep(
    state_dir: &Path,
    store: &Store,
    plugin: &str,
    channel: &str,
    copy: &Copy,
) -> Result<(), String> {
    let previous = copy_of(store, channel, plugin);
    put(store, &copy_key(channel, plugin), copy)?;
    if let Some(previous) = previous.filter(|p| p.sha256 != copy.sha256) {
        let _ = std::fs::remove_dir_all(copy_dir(state_dir, plugin, channel, &previous.sha256));
    }
    if let Some(newer) = newer_of(store, channel, plugin).filter(|n| n.taken_ms <= copy.taken_ms) {
        let _ = store.kv_delete(&newer_key(channel, plugin));
        if newer.sha256 != copy.sha256 {
            let _ = std::fs::remove_dir_all(copy_dir(state_dir, plugin, channel, &newer.sha256));
        }
    }
    Ok(())
}

fn newer_key(channel: &str, plugin: &str) -> String {
    format!("plugin_copy_newer:{channel}\u{1f}{plugin}")
}

/// A copy this node holds of `plugin`'s data on `channel` whose schema its
/// build cannot read yet, newer than the one it serves.
pub fn newer_of(store: &Store, channel: &str, plugin: &str) -> Option<Copy> {
    let text = store.kv_get(&newer_key(channel, plugin)).ok()??;
    serde_json::from_str(&text).ok()
}

/// Whether the build of `plugin` active here reads data of `schema`: its
/// manifest's `data_schema` is at least that. With none installed, nothing
/// says it cannot.
pub fn readable_here(store: &Store, plugin: &str, schema: u32) -> bool {
    match store
        .plugin_get(plugin)
        .ok()
        .flatten()
        .and_then(|row| row.active)
    {
        Some(build) => build.manifest.data_schema.is_some_and(|s| s >= schema),
        None => true,
    }
}

/// How this node answers `plugin` on `channel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// Its own data, as every plugin that is not replicated, and a
    /// replicated one with no owner named yet.
    Local,
    /// The owner: its own data, written here.
    Owner,
    /// Another node owns the data; this one serves its read copy, read-only.
    Copy {
        owner: String,
        copy: Copy,
        dir: PathBuf,
    },
    /// Another node owns the data and no copy this build reads has arrived.
    NoCopy { owner: String },
    /// The owner, moving the data to `to`: reads are answered from its own
    /// data, and writes wait for the move.
    Moving { to: String },
    /// The owner, the data moved here from `from`, and the last snapshot
    /// that node sent has not arrived in a form this build reads.
    Arriving { from: String },
}

/// How this node (`self_id`) answers `plugin` on `channel` now. A newer
/// copy that waited for an update of the plugin is served once the build
/// here reads it.
pub fn role(state_dir: &Path, store: &Store, self_id: &str, plugin: &str, channel: &str) -> Role {
    let replicated = store
        .plugin_get(plugin)
        .ok()
        .flatten()
        .and_then(|row| row.active)
        .is_some_and(|build| build.manifest.replica.is_some());
    if !replicated {
        return Role::Local;
    }
    let Some(owner) = crate::plugin_owner::owner_of(store, channel, plugin) else {
        return Role::Local;
    };
    if owner == self_id {
        return crate::plugin_move::as_owner(state_dir, store, plugin, channel);
    }
    crate::plugin_move::moved_away(store, plugin, channel);
    if let Some(newer) = newer_of(store, channel, plugin) {
        if readable_here(store, plugin, newer.schema) {
            let _ = keep(state_dir, store, plugin, channel, &newer);
        }
    }
    match copy_of(store, channel, plugin).filter(|c| readable_here(store, plugin, c.schema)) {
        Some(copy) => Role::Copy {
            owner,
            dir: copy_dir(state_dir, plugin, channel, &copy.sha256),
            copy,
        },
        None => Role::NoCopy { owner },
    }
}

/// A tool's result answered from a read copy, with a line saying so: how
/// old the copy is and which node owns the data.
pub fn from_copy(
    mut result: serde_json::Value,
    copy: &Copy,
    owner: &str,
    now: i64,
) -> serde_json::Value {
    let age = age(now.saturating_sub(copy.taken_ms));
    let line =
        format!("Answered from this node's read copy of the data {owner} owns, taken {age} ago.");
    match result.get_mut("content").and_then(|c| c.as_array_mut()) {
        Some(content) => content.push(serde_json::json!({ "type": "text", "text": line })),
        None => {
            if let Some(map) = result.as_object_mut() {
                map.insert(
                    "content".into(),
                    serde_json::json!([{ "type": "text", "text": line }]),
                );
            }
        }
    }
    result
}

/// A span in ms as the card says it: "40s", "3m", "2h", "5d".
fn age(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

static WRITING: Mutex<std::collections::BTreeMap<(String, String), usize>> =
    Mutex::new(std::collections::BTreeMap::new());

/// A write to `plugin` on `channel` running on this node, until dropped.
pub struct Writing(String, String);

impl Drop for Writing {
    fn drop(&mut self) {
        let mut writing = WRITING.lock().unwrap();
        let key = (std::mem::take(&mut self.0), std::mem::take(&mut self.1));
        if let Some(n) = writing.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                writing.remove(&key);
            }
        }
    }
}

/// Count a write to `plugin` on `channel` as running until the guard drops,
/// so a move waits for it before its last snapshot.
pub fn writing(plugin: &str, channel: &str) -> Writing {
    *WRITING
        .lock()
        .unwrap()
        .entry((plugin.to_string(), channel.to_string()))
        .or_default() += 1;
    Writing(plugin.to_string(), channel.to_string())
}

/// Wait until no write to `plugin` on `channel` runs here, up to `limit`.
/// Whether none does.
pub async fn settled(plugin: &str, channel: &str, limit: Duration) -> bool {
    let key = (plugin.to_string(), channel.to_string());
    let until = tokio::time::Instant::now() + limit;
    loop {
        if !WRITING.lock().unwrap().contains_key(&key) {
            return true;
        }
        if tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

static CHANGED: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// A write reached `plugin` on `channel` here: if this node owns its data,
/// a snapshot follows once writes settle.
pub fn changed(plugin: &str, channel: &str) {
    CHANGED
        .lock()
        .unwrap()
        .insert((plugin.to_string(), channel.to_string()));
    WAKE.notify_one();
}

/// Every plugin and channel whose data this node owns.
fn owned(store: &Store, self_id: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for channel in store.channel_list().unwrap_or_default() {
        if channel.name.starts_with('@') {
            continue;
        }
        for (plugin, node, _) in crate::plugin_owner::owners(store, &channel.name) {
            if node == self_id {
                out.push((plugin, channel.name.clone()));
            }
        }
    }
    out
}

/// Take a snapshot of `plugin` on `channel` and send it, unless this node
/// does not own it or it is what was sent last. Whether it was sent.
pub async fn publish(
    manager: &crate::session::Manager,
    plugin: &str,
    channel: &str,
) -> Result<bool, String> {
    let store = manager.store();
    let Some(mesh) = manager.mesh() else {
        return Ok(false);
    };
    let self_id = mesh.node_id();
    if crate::plugin_owner::owner_of(store, channel, plugin).as_deref() != Some(&*self_id) {
        return Ok(false);
    }
    if !exports(store, plugin) {
        return Ok(false);
    }
    send(manager, plugin, channel).await.map(|(_, sent)| sent)
}

/// Whether `plugin`'s active build copies its data for the other nodes. One
/// whose every call is sent to the owner keeps none a copy would serve, and
/// declares no `export` (#1605): its owner sends no snapshots.
pub fn exports(store: &Store, plugin: &str) -> bool {
    store
        .plugin_get(plugin)
        .ok()
        .flatten()
        .and_then(|row| row.active)
        .is_some_and(|build| build.manifest.replica.is_some() && build.manifest.export.is_some())
}

/// Take a snapshot of `plugin` on `channel` and send it to the channel
/// unless it is what was sent last: the snapshot, and whether it was sent.
pub async fn send(
    manager: &crate::session::Manager,
    plugin: &str,
    channel: &str,
) -> Result<(Sent, bool), String> {
    let store = manager.store();
    let mesh = manager
        .mesh()
        .ok_or("this node is not part of a mesh to send a snapshot to")?;
    let taken = take(&Config::state_dir(), store, plugin, channel).await?;
    if let Some(sent) = sent_of(store, channel, plugin).filter(|s| s.sha256 == taken.sha256) {
        return Ok((sent, false));
    }
    let pieces = taken.pieces(plugin);
    for piece in &pieces {
        mesh.enqueue(channel, None, piece)
            .map_err(|e| e.to_string())?;
    }
    let sent = Sent {
        sha256: taken.sha256.clone(),
        taken_ms: taken.taken_ms,
        pieces: pieces.len() as u32,
    };
    store
        .kv_put(
            &sent_key(channel, plugin),
            &serde_json::to_string(&sent).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    Ok((sent, true))
}

/// Run for as long as the node runs: a snapshot of each plugin written to
/// once writes settle, and of every plugin this node owns each [`PASS`].
pub async fn run(manager: crate::session::Manager, _cfg: Arc<Config>) {
    loop {
        let due: Vec<(String, String)> = tokio::select! {
            _ = WAKE.notified() => {
                tokio::time::sleep(SETTLE).await;
                std::mem::take(&mut *CHANGED.lock().unwrap()).into_iter().collect()
            }
            _ = tokio::time::sleep(PASS) => {
                let self_id = manager.mesh().map(|m| m.node_id().to_string());
                match self_id {
                    Some(id) => owned(manager.store(), &id),
                    None => Vec::new(),
                }
            }
        };
        for (plugin, channel) in due {
            match publish(&manager, &plugin, &channel).await {
                Ok(true) => tracing::info!(%plugin, %channel, "plugin snapshot sent"),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%plugin, %channel, %error, "plugin snapshot not sent")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(store: &Store, data_schema: u32) {
        use crate::store::plugins::{Build, Pending};
        let text = format!(
            "name = \"hours\"\nversion = \"0.{data_schema}.0\"\ncontract = 1\nexec = [\"bin/hours\"]\nreplica = \"snapshot\"\nexport = [\"bin/hours\", \"export\"]\ndata_schema = {data_schema}\n"
        );
        let pending = Pending {
            build: Build {
                version: format!("0.{data_schema}.0"),
                digest: format!("{data_schema}").repeat(64),
                tree_digest: "t".repeat(64),
                manifest: crate::plugin::manifest::Manifest::parse(&text).unwrap(),
            },
            approval_id: format!("card-{data_schema}"),
            tag: None,
            changelog: None,
        };
        store
            .plugin_stage_pending("hours", "o/hours", &pending)
            .unwrap();
        store
            .plugin_activate_pending("hours", &pending.approval_id)
            .unwrap()
            .unwrap();
    }

    /// An owner exports its data only when the build says how; a plugin
    /// whose every call goes to the owner keeps none a copy serves, so its
    /// owner sends no snapshot (#1605).
    #[test]
    fn only_a_build_with_an_export_sends_snapshots() {
        use crate::store::plugins::{Build, Pending};
        let store = Store::open_in_memory().unwrap();
        assert!(!exports(&store, "hours"), "not installed");
        install(&store, 1);
        assert!(exports(&store, "hours"));

        let text = "name = \"mail\"\nversion = \"0.1.0\"\ncontract = 1\nexec = [\"bin/mail\"]\nreplica = \"snapshot\"\n\n[[credential]]\nname = \"token\"\npattern = \"mail-*\"\n\n[[tool]]\nname = \"send\"\nhint = \"write\"\nreplica = \"queue\"\n";
        let pending = Pending {
            build: Build {
                version: "0.1.0".into(),
                digest: "m".repeat(64),
                tree_digest: "t".repeat(64),
                manifest: crate::plugin::manifest::Manifest::parse(text).unwrap(),
            },
            approval_id: "card-mail".into(),
            tag: None,
            changelog: None,
        };
        store
            .plugin_stage_pending("mail", "o/mail", &pending)
            .unwrap();
        store
            .plugin_activate_pending("mail", &pending.approval_id)
            .unwrap()
            .unwrap();
        assert!(!exports(&store, "mail"));
    }

    /// Off the owner, the copy this build reads is served; a newer schema
    /// waits beside it until an update of the plugin reads it.
    #[test]
    fn a_copy_of_a_newer_schema_waits_for_a_build_that_reads_it() {
        let state = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let (me, owner) = ("a".repeat(64), "b".repeat(64));
        install(&store, 1);
        assert_eq!(
            role(state.path(), &store, &me, "hours", "personal"),
            Role::Local
        );
        store
            .setting_record_put(
                &proto::setting_record::SettingRecord {
                    channel: "personal".into(),
                    key: crate::plugin_owner::key("hours"),
                    issued_ms: 1,
                    value: Some(format!(r#"{{"node":"{owner}"}}"#)),
                    sig_hex: String::new(),
                },
                "",
                1,
            )
            .unwrap();
        assert_eq!(
            role(state.path(), &store, &owner, "hours", "personal"),
            Role::Owner
        );
        assert_eq!(
            role(state.path(), &store, &me, "hours", "personal"),
            Role::NoCopy {
                owner: owner.clone()
            }
        );

        let snapshot = |schema: u32, taken_ms: i64, file: &[u8]| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("data"), file).unwrap();
            let archive = pack(dir.path()).unwrap();
            Taken {
                sha256: hex::encode(Sha256::digest(&archive)),
                archive,
                version: "0.2.0".into(),
                schema,
                taken_ms,
            }
        };
        let take_in = |taken: &Taken| {
            for piece in taken.pieces("hours") {
                receive(state.path(), &store, &me, &owner, "personal", &piece, 50).unwrap();
            }
        };
        let first = snapshot(1, 10, b"one");
        take_in(&first);
        let Role::Copy { dir, copy, .. } = role(state.path(), &store, &me, "hours", "personal")
        else {
            panic!("the copy is served");
        };
        assert_eq!(copy.sha256, first.sha256);
        assert_eq!(std::fs::read(dir.join("data")).unwrap(), b"one");

        let second = snapshot(2, 20, b"two");
        take_in(&second);
        assert_eq!(
            newer_of(&store, "personal", "hours").unwrap().sha256,
            second.sha256
        );
        let Role::Copy { copy, .. } = role(state.path(), &store, &me, "hours", "personal") else {
            panic!("the last readable copy is still served");
        };
        assert_eq!(copy.sha256, first.sha256);

        install(&store, 2);
        let Role::Copy { dir, copy, .. } = role(state.path(), &store, &me, "hours", "personal")
        else {
            panic!("the update reads the newer copy");
        };
        assert_eq!(copy.sha256, second.sha256);
        assert_eq!(std::fs::read(dir.join("data")).unwrap(), b"two");
        assert!(newer_of(&store, "personal", "hours").is_none());
        assert!(!copy_dir(state.path(), "hours", "personal", &first.sha256).exists());
    }

    #[test]
    fn an_answer_from_a_copy_says_so() {
        let copy = Copy {
            sha256: "a".repeat(64),
            version: "0.1.0".into(),
            schema: 1,
            taken_ms: 1_000,
            received_ms: 2_000,
            from: "b".repeat(64),
        };
        let out = from_copy(
            serde_json::json!({ "content": [{ "type": "text", "text": "3h" }] }),
            &copy,
            "home",
            121_000,
        );
        assert_eq!(
            out["content"][1]["text"],
            "Answered from this node's read copy of the data home owns, taken 2m ago."
        );
    }

    #[test]
    fn the_schema_is_the_last_line_an_export_prints() {
        assert_eq!(schema_of("copying\n{\"schema\": 3}\n\n").unwrap(), 3);
        assert!(schema_of("").is_err());
        assert!(schema_of("{\"schema\": \"3\"}").is_err());
    }

    #[test]
    fn the_same_tree_packs_to_the_same_bytes_and_unpacks_whole() {
        let a = tempfile::tempdir().unwrap();
        std::fs::create_dir(a.path().join("db")).unwrap();
        std::fs::write(a.path().join("db/hours.sqlite"), b"rows").unwrap();
        std::fs::write(a.path().join("notes.txt"), b"hi").unwrap();
        let first = pack(a.path()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(a.path().join("notes.txt"), b"hi").unwrap();
        assert_eq!(first, pack(a.path()).unwrap(), "times do not change it");

        let b = tempfile::tempdir().unwrap();
        let dest = b.path().join("copy");
        unpack(&first, &dest).unwrap();
        assert_eq!(
            std::fs::read(dest.join("db/hours.sqlite")).unwrap(),
            b"rows"
        );
        assert_eq!(std::fs::read(dest.join("notes.txt")).unwrap(), b"hi");
    }

    #[test]
    fn a_link_in_an_export_is_refused() {
        let a = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", a.path().join("passwd")).unwrap();
        assert!(pack(a.path()).unwrap_err().contains("neither a file"));
    }

    #[test]
    fn a_large_snapshot_goes_in_pieces() {
        let taken = Taken {
            archive: vec![7; PIECE_BYTES * 2 + 5],
            sha256: "a".repeat(64),
            version: "0.1.0".into(),
            schema: 1,
            taken_ms: 9,
        };
        let pieces = taken.pieces("hours");
        assert_eq!(pieces.len(), 3);
        assert!(matches!(
            &pieces[2],
            Payload::PluginSnapshot {
                index: 2,
                count: 3,
                ..
            }
        ));
    }
}
