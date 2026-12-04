//! Which plugins the mesh runs, at which release: a mesh-scope setting
//! (#1296), signed by the operator key and the same on every node.
//!
//! Each plugin installed from a release is a setting record on `@mesh`
//! (`proto::setting_record`, key `plugin/<name>`) whose value is a [`Pin`]:
//! the repository, the release tag, its version, and the sha256 of the
//! release's `checksums.txt`, which pins the archive of every target at
//! once. A removed plugin's record has no value. A plugin from a local
//! archive is its node's alone and has no record.
//!
//! Where the key is held, allowing an install card, rolling back and
//! removing sign the plugin's new record ([`publish`]), and a pass signs
//! each release plugin installed there with no record yet. Every node in a
//! mesh that pins the key follows the records ([`reconcile`]): it fetches
//! the pinned release for its own target, checks `checksums.txt` against
//! the pin and the archive against `checksums.txt`, and installs it with no
//! card, since the record is the operator's approval; it removes a plugin
//! whose record says so, keeping its data. A node without the key refuses
//! `tracon plugin add`, `update`, `rollback` and `rm` of a release plugin,
//! naming where to make the change. `[plugins] owners` still holds on every
//! node: a record naming an owner a node does not allow is refused there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use proto::frame::MESH_CHANNEL;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::plugin::install::{self, Releases};
use crate::store::Store;

/// Keys of the mesh's plugin records: `plugin/<name>`.
pub const PREFIX: &str = "plugin/";

/// Where how this node followed each record is kept, by plugin name.
pub const FOLLOW_PREFIX: &str = "plugin_follow:";

/// How often a pass runs when no record changed.
const PASS: Duration = Duration::from_secs(15 * 60);

/// How long a record this node failed to follow waits before another try.
const RETRY_MS: i64 = 60 * 60 * 1000;

/// The release a mesh's plugin record pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    /// `owner/repo`.
    pub repo: String,
    pub tag: String,
    pub version: String,
    /// The sha256 of the release's `checksums.txt`.
    pub checksums_sha256: String,
}

/// How this node last followed a plugin's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Follow {
    pub issued_ms: i64,
    /// `installed`, `removed`, or `failed`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at_ms: i64,
}

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// A plugin record was kept: run a pass now.
pub fn wake() {
    WAKE.notify_one();
}

pub fn key(name: &str) -> String {
    format!("{PREFIX}{name}")
}

/// Whether the operator key governs which plugins run here: a node in a
/// mesh that pins it.
pub fn governed(cfg: &Config) -> bool {
    crate::repo_records::record_mode(cfg)
}

/// Whether this node may change which release plugins it runs, and whether
/// it signs the change. Refused in a governed mesh on a node without the
/// operator key.
pub fn writer(cfg: &Config) -> Result<bool, String> {
    if !governed(cfg) {
        return Ok(false);
    }
    match crate::policy::bundle::holds_key() {
        true => Ok(true),
        false => Err(
            "which plugins the mesh runs is signed by the operator key; change it on a node that holds it, and this node follows"
                .into(),
        ),
    }
}

/// How this node last followed `name`'s record.
pub fn follow_of(store: &Store, name: &str) -> Option<Follow> {
    let text = store.kv_get(&format!("{FOLLOW_PREFIX}{name}")).ok()??;
    serde_json::from_str(&text).ok()
}

fn note_follow(store: &Store, name: &str, follow: &Follow) {
    if let Ok(text) = serde_json::to_string(follow) {
        let _ = store.kv_put(&format!("{FOLLOW_PREFIX}{name}"), &text);
    }
}

/// The record held for `name`, and its pin (`None` for a removal).
pub fn held(store: &Store, name: &str) -> Option<(i64, Option<Pin>)> {
    let record = store
        .setting_record_get(MESH_CHANNEL, &key(name))
        .ok()
        .flatten()?;
    let pin = record
        .value
        .as_deref()
        .and_then(|v| serde_json::from_str(v).ok());
    Some((record.issued_ms, pin))
}

/// What `name` runs here, as a pin: `None` with nothing installed or a
/// local archive. The release is the tag this node staged the build from,
/// or else `v<version>` or `<version>`, whichever release's `checksums.txt`
/// names the active build's digest.
pub async fn pin_of(store: &Store, releases: &Releases, name: &str) -> Result<Option<Pin>, String> {
    let Some(row) = store.plugin_get(name).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Some(active) = row.active.filter(|_| !row.repo.starts_with("local:")) else {
        return Ok(None);
    };
    let (owner, repo) = install::parse_repo(&row.repo).map_err(|e| e.to_string())?;
    let mut tags: Vec<String> = crate::plugin::tag_of(store, &active.digest)
        .into_iter()
        .collect();
    for tag in [format!("v{}", active.version), active.version.clone()] {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    let mut last = None;
    for tag in tags {
        match releases.checksums(owner, repo, &tag).await {
            Ok((text, sha)) if names_digest(&text, &active.digest) => {
                return Ok(Some(Pin {
                    repo: row.repo.clone(),
                    tag,
                    version: active.version.clone(),
                    checksums_sha256: sha,
                }))
            }
            Ok(_) => {}
            Err(error) => last = Some(error.to_string()),
        }
    }
    Err(format!(
        "no release of {} names {name} {}'s archive{}",
        row.repo,
        active.version,
        last.map(|e| format!(" ({e})")).unwrap_or_default()
    ))
}

/// Whether a `checksums.txt` lists `digest`.
fn names_digest(text: &str, digest: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|sum| sum.eq_ignore_ascii_case(digest))
}

/// After this node changed `name` (installed, rolled back or removed it):
/// sign what it runs now as the mesh's record and queue it, where the
/// operator key is held in a governed mesh. Nothing for a plugin with no
/// record that runs nothing here, or a local archive.
pub async fn publish(
    cfg: &Config,
    store: &Store,
    releases: &Releases,
    name: &str,
) -> Result<(), String> {
    if !writer(cfg)? {
        return Ok(());
    }
    let local = store
        .plugin_get(name)
        .map_err(|e| e.to_string())?
        .is_some_and(|row| {
            row.repo.starts_with("local:") && row.state != crate::store::plugins::REMOVED
        });
    if local {
        return Ok(());
    }
    let pin = pin_of(store, releases, name).await?;
    let was = held(store, name);
    if was.is_none() && pin.is_none() {
        return Ok(());
    }
    if was.as_ref().is_some_and(|(_, held)| *held == pin) {
        return Ok(());
    }
    let value = pin
        .map(|pin| serde_json::to_string(&pin))
        .transpose()
        .map_err(|e| e.to_string())?;
    let record = crate::channel_settings::sign(store, MESH_CHANNEL, &key(name), value)?;
    tracing::info!(plugin = %name, "the mesh's plugin record signed");
    cfg.recorded.send_settings(vec![record]);
    Ok(())
}

/// [`publish`], logged rather than returned: for callers whose own change
/// stands either way.
pub async fn publish_or_warn(cfg: &Config, store: &Store, name: &str) {
    let result = match Releases::github() {
        Ok(releases) => publish(cfg, store, &releases, name).await,
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = result {
        tracing::warn!(plugin = %name, %error, "the mesh's plugin record was not signed");
    }
}

/// Run passes for as long as the node runs: one now, one after each plugin
/// record the node keeps, and one every [`PASS`].
pub async fn run(manager: crate::session::Manager, cfg: Arc<Config>) {
    let mut tried: BTreeMap<(String, i64), i64> = BTreeMap::new();
    loop {
        if let Ok(releases) = Releases::github() {
            reconcile(&manager, &cfg, &releases, &mut tried).await;
        }
        tokio::select! {
            _ = WAKE.notified() => {}
            _ = tokio::time::sleep(PASS) => {}
        }
    }
}

/// One pass. Where the key is held, sign each release plugin installed
/// here that has no record. Then follow each record this node does not
/// run yet, a failed one at most once an hour. How many plugins it
/// installed or removed.
pub async fn reconcile(
    manager: &crate::session::Manager,
    cfg: &Config,
    releases: &Releases,
    tried: &mut BTreeMap<(String, i64), i64>,
) -> usize {
    if !governed(cfg) {
        return 0;
    }
    let store = manager.store();
    if crate::policy::bundle::holds_key() {
        for row in store.plugins_list().unwrap_or_default() {
            if row.active.is_some() && held(store, &row.name).is_none() {
                if let Err(error) = publish(cfg, store, releases, &row.name).await {
                    tracing::warn!(plugin = %row.name, %error, "an installed plugin could not be signed as the mesh's");
                }
            }
        }
    }
    let mut changed = 0;
    let records = store
        .setting_records_in(MESH_CHANNEL)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| r.key.strip_prefix(PREFIX).map(str::to_string));
    for name in records.collect::<Vec<_>>() {
        let Some((issued_ms, pin)) = held(store, &name) else {
            continue;
        };
        let now = crate::store::now_ms();
        if tried
            .get(&(name.clone(), issued_ms))
            .is_some_and(|at| now - at < RETRY_MS)
        {
            continue;
        }
        match follow(manager, cfg, releases, &name, pin.as_ref()).await {
            Ok(None) => {}
            Ok(Some(state)) => {
                changed += 1;
                tried.remove(&(name.clone(), issued_ms));
                note_follow(
                    store,
                    &name,
                    &Follow {
                        issued_ms,
                        state: state.into(),
                        error: None,
                        at_ms: now,
                    },
                );
            }
            Err(error) => {
                tracing::warn!(plugin = %name, %error, "the mesh's plugin record could not be followed");
                tried.insert((name.clone(), issued_ms), now);
                note_follow(
                    store,
                    &name,
                    &Follow {
                        issued_ms,
                        state: "failed".into(),
                        error: Some(error),
                        at_ms: now,
                    },
                );
            }
        }
    }
    changed
}

/// Bring `name` to what its record pins (`None`: removed). What changed,
/// `None` when it ran that already.
async fn follow(
    manager: &crate::session::Manager,
    cfg: &Config,
    releases: &Releases,
    name: &str,
    pin: Option<&Pin>,
) -> Result<Option<&'static str>, String> {
    let store = manager.store();
    let row = store.plugin_get(name).map_err(|e| e.to_string())?;
    let local = row
        .as_ref()
        .is_some_and(|r| r.repo.starts_with("local:") && r.state != crate::store::plugins::REMOVED);
    if local {
        // The operator's own archive here wins over the mesh's release.
        return Ok(None);
    }
    let Some(pin) = pin else {
        let installed = row.as_ref().is_some_and(|r| r.active.is_some());
        if !installed {
            return Ok(None);
        }
        manager.plugins().stop_plugin(name).await;
        let store_ = store.clone();
        let name_ = name.to_string();
        tokio::task::spawn_blocking(move || {
            crate::plugin::remove(&store_, &Config::state_dir(), &name_, false)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        manager.plugins().stop_plugin(name).await;
        manager.plugin_uis().stop(name);
        tracing::info!(plugin = %name, "removed: the mesh's record says so");
        return Ok(Some("removed"));
    };
    let runs = row.as_ref().is_some_and(|r| {
        r.repo == pin.repo && r.active.as_ref().is_some_and(|a| a.version == pin.version)
    });
    if runs {
        return Ok(None);
    }
    let live = cfg.live();
    let owners = live.plugins.owners.clone();
    let mcp_servers: Vec<String> = live.mcp_server.iter().map(|m| m.name.clone()).collect();
    drop(live);
    let state_dir = Config::state_dir();
    let staged = install::fetch_release(releases, &state_dir, &owners, &pin.repo, Some(&pin.tag))
        .await
        .map_err(|e| e.to_string())?;
    let mismatch = if staged.checksums_sha256.as_deref() != Some(pin.checksums_sha256.as_str()) {
        Some(format!(
            "{} {}'s checksums.txt is not the one the mesh's record pins",
            pin.repo, pin.tag
        ))
    } else if staged.build.manifest.name != name || staged.build.version != pin.version {
        Some(format!(
            "{} {} is {} {}, not {name} {}",
            pin.repo, pin.tag, staged.build.manifest.name, staged.build.version, pin.version
        ))
    } else {
        None
    };
    let store_ = store.clone();
    if let Some(why) = mismatch {
        let _ = tokio::task::spawn_blocking(move || {
            crate::plugin::discard(&store_, &Config::state_dir(), staged)
        })
        .await;
        return Err(why);
    }
    let (followed, superseded) = tokio::task::spawn_blocking(move || {
        crate::plugin::install_signed(&store_, &Config::state_dir(), &mcp_servers, staged)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    if let Some(id) = superseded {
        if let Ok(Some(card)) = store.get_approval(&id) {
            manager
                .approval_decided(&card, crate::store::approvals::EXPIRED)
                .await;
        }
    }
    match followed {
        crate::plugin::Followed::UpToDate(_) => Ok(None),
        crate::plugin::Followed::Installed(_) => {
            // What ran the build before stops; the next use starts this one.
            manager.plugins().stop_plugin(name).await;
            Ok(Some("installed"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::install::tests::{archive, manifest, owners, release, serve, Published};

    /// What a plugin runs here, as the mesh's record would pin it: the
    /// release it was staged from, found again by `v<version>` once the tag
    /// it was staged from is forgotten, with that release's checksums.
    #[tokio::test]
    async fn an_installed_release_is_pinned_by_its_tag_and_checksums() {
        if install::target().is_none() {
            return;
        }
        let state = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let published = std::sync::Arc::new(std::sync::Mutex::new(Published::from([(
            "cosmicspork/hours".to_string(),
            (
                "v0.4.0".to_string(),
                String::new(),
                release(
                    "hours",
                    "0.4.0",
                    archive(&manifest("hours", "0.4.0", &[]), &[]),
                ),
            ),
        )])));
        let (api, _) = serve(published).await;
        let releases = Releases::at(&api).unwrap();
        let staged = install::fetch_release(
            &releases,
            state.path(),
            &owners(),
            "cosmicspork/hours",
            Some("v0.4.0"),
        )
        .await
        .unwrap();
        let sums = staged.checksums_sha256.clone().unwrap();
        let digest = staged.build.digest.clone();
        crate::plugin::install_signed(&store, state.path(), &[], staged).unwrap();
        let want = Pin {
            repo: "cosmicspork/hours".into(),
            tag: "v0.4.0".into(),
            version: "0.4.0".into(),
            checksums_sha256: sums,
        };
        assert_eq!(
            pin_of(&store, &releases, "hours").await.unwrap(),
            Some(want.clone())
        );
        store
            .kv_delete(&format!("{}{digest}", crate::plugin::TAG_PREFIX))
            .unwrap();
        assert_eq!(
            pin_of(&store, &releases, "hours").await.unwrap(),
            Some(want)
        );
        assert_eq!(pin_of(&store, &releases, "other").await.unwrap(), None);
    }

    #[test]
    fn a_checksums_file_names_a_digest_in_its_first_column() {
        let text = "abc123  hours-x86_64-unknown-linux-musl.tar.gz\nDEF456  hours-aarch64.tar.gz\n";
        assert!(names_digest(text, "abc123"));
        assert!(names_digest(text, "def456"));
        assert!(!names_digest(text, "hours-aarch64.tar.gz"));
        assert!(!names_digest(text, "abc"));
    }
}
