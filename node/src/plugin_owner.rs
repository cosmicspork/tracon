//! Which node owns a plugin's data on a channel (#1303): a channel setting
//! (`proto::setting_record`, key `plugin_owner/<plugin>`), signed by the
//! operator key and the same on every node that holds the channel.
//!
//! Only a plugin whose manifest says `replica = "snapshot"` has an owner.
//! One that does not keeps its data on each node, as before, and a record
//! naming it changes nothing there. The owner is where the plugin's writes
//! happen; the channel's other nodes hold a read copy of its data and send
//! their writes to it.
//!
//! The record's value is `{"node": "<id>"}`, a node that holds the channel.
//! Where the key is held, the operator names the first owner of each
//! plugin ([`set`]). Moving the data to another owner is its own step
//! ([`crate::plugin_move`]): the old owner stops taking writes and sends a
//! last snapshot, and only then does the record change, to
//! `{"node": "<new>", "from": {"node": "<old>", "snapshot": "<sha256>"}}`,
//! so the new owner starts from that snapshot.

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::store::Store;

/// Keys of a channel's plugin owners: `plugin_owner/<plugin>`.
pub const PREFIX: &str = "plugin_owner/";

pub fn key(plugin: &str) -> String {
    format!("{PREFIX}{plugin}")
}

/// A plugin owner record's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Owner {
    pub node: String,
    /// Where the data came from when it moved here: the node that owned it,
    /// and the snapshot it sent last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<From>,
}

/// The owner a plugin's data moved from, and its last snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct From {
    pub node: String,
    pub snapshot: String,
}

fn hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Read a record's value, refusing one that names no node.
pub fn parse(value: &str) -> Result<Owner, String> {
    let owner: Owner = serde_json::from_str(value)
        .map_err(|_| "a plugin owner record does not name a node".to_string())?;
    if !hex64(&owner.node) {
        return Err("a plugin owner record names a node by its 64-character id".into());
    }
    if let Some(from) = &owner.from {
        if !hex64(&from.node) || !hex64(&from.snapshot) || from.node == owner.node {
            return Err(
                "a plugin owner record names the node its data moved from and that node's last snapshot"
                    .into(),
            );
        }
    }
    Ok(owner)
}

/// The record naming `plugin`'s owner on `channel`, when there is one.
pub fn record_of(store: &Store, channel: &str, plugin: &str) -> Option<Owner> {
    let record = store
        .setting_record_get(channel, &key(plugin))
        .ok()
        .flatten()?;
    parse(record.value.as_deref()?).ok()
}

/// The node that owns `plugin`'s data on `channel`, when one is recorded.
pub fn owner_of(store: &Store, channel: &str, plugin: &str) -> Option<String> {
    record_of(store, channel, plugin).map(|owner| owner.node)
}

/// Every plugin owner recorded on `channel`: plugin, node, and when the
/// record was signed.
pub fn owners(store: &Store, channel: &str) -> Vec<(String, String, i64)> {
    store
        .setting_records_in(channel)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| {
            let plugin = record.key.strip_prefix(PREFIX)?.to_string();
            let owner = parse(record.value.as_deref()?).ok()?;
            Some((plugin, owner.node, record.issued_ms))
        })
        .collect()
}

/// Name `node` the owner of `plugin`'s data on `channel`: signed, kept, and
/// returned for the caller to send to the channel. Only where the operator
/// key is held, for a plugin installed here that opts in, a node that holds
/// the channel, and a plugin with no owner yet.
pub fn set(
    cfg: &Config,
    store: &Store,
    channel: &str,
    plugin: &str,
    node: &str,
) -> Result<proto::setting_record::SettingRecord, String> {
    if let Some(held) = check(cfg, store, channel, plugin, node)? {
        return Err(format!(
            "plugin {plugin} already has an owner on {channel}, node {held}; move its data instead"
        ));
    }
    sign(store, channel, plugin, node, None)
}

/// Whether `node` may be named the owner of `plugin`'s data on `channel`
/// here: the checks [`set`] makes, and the owner held now, if any.
pub fn check(
    cfg: &Config,
    store: &Store,
    channel: &str,
    plugin: &str,
    node: &str,
) -> Result<Option<String>, String> {
    if channel.starts_with('@') {
        return Err(format!("{channel} is not a channel a plugin keeps data on"));
    }
    if !crate::repo_records::record_mode(cfg) {
        return Err(
            "a plugin's owner is a setting of a mesh that pins the operator key; a node on its own owns all its plugins' data"
                .into(),
        );
    }
    if !crate::policy::bundle::holds_key() {
        return Err(format!(
            "channel {channel}'s settings are signed by the operator key; name the owner on a node that holds it"
        ));
    }
    let row = store
        .plugin_get(plugin)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("plugin {plugin} is not installed on this node"))?;
    let build = row
        .active
        .as_ref()
        .ok_or_else(|| format!("plugin {plugin} has no active build on this node"))?;
    if build.manifest.replica.is_none() {
        return Err(format!(
            "plugin {plugin} keeps its data on each node: its manifest does not declare replica = \"snapshot\""
        ));
    }
    let holders = store.nodes_in_channel(channel).map_err(|e| e.to_string())?;
    if !holders.iter().any(|h| h == node) {
        return Err(format!("node {node} does not hold channel {channel}"));
    }
    match owner_of(store, channel, plugin) {
        Some(held) if held == node => Err(format!(
            "node {node} already owns plugin {plugin}'s data on {channel}"
        )),
        held => Ok(held),
    }
}

/// Sign the record naming `node` the owner of `plugin`'s data on `channel`,
/// moved `from` another node when it is given.
pub fn sign(
    store: &Store,
    channel: &str,
    plugin: &str,
    node: &str,
    from: Option<From>,
) -> Result<proto::setting_record::SettingRecord, String> {
    let value = serde_json::to_string(&Owner {
        node: node.to_string(),
        from,
    })
    .map_err(|e| e.to_string())?;
    let record = crate::channel_settings::sign(store, channel, &key(plugin), Some(value))?;
    reconsider(plugin, channel);
    Ok(record)
}

// ---- a running instance follows its role (#1393) ----

static RECONSIDER: std::sync::Mutex<std::collections::BTreeSet<(String, String)>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// How this node answers `plugin` on `channel` may have changed: its owner
/// record changed, or a snapshot it waited for arrived. [`run`] looks again
/// and restarts a running instance whose data is no longer what it serves.
/// A role is otherwise looked at only when an instance starts, so a read
/// copy running when its node became the owner stayed one until it was
/// restarted by hand.
pub fn reconsider(plugin: &str, channel: &str) {
    RECONSIDER
        .lock()
        .unwrap()
        .insert((plugin.to_string(), channel.to_string()));
    WAKE.notify_one();
}

/// Each `(plugin, channel)` [`reconsider`] was given since the last take.
pub fn take_reconsidered() -> Vec<(String, String)> {
    std::mem::take(&mut *RECONSIDER.lock().unwrap())
        .into_iter()
        .collect()
}

/// Look at each plugin's role again, for as long as the node runs: the new
/// owner takes the data that moved to it (whether or not an instance runs),
/// and a running instance on the wrong data stops, so its next start serves
/// what this node's role is now.
pub async fn run(manager: crate::session::Manager) {
    loop {
        WAKE.notified().await;
        for (plugin, channel) in take_reconsidered() {
            manager.plugins().follow_role(&plugin, &channel).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_names_one_node_by_its_id() {
        let id = "a".repeat(64);
        assert_eq!(parse(&format!(r#"{{"node":"{id}"}}"#)).unwrap().node, id);
        assert!(parse(r#"{"node":"laptop"}"#).is_err());
        assert!(parse(r#"{"node":"x","also":1}"#).is_err());
        assert!(parse("[]").is_err());
        let old = "c".repeat(64);
        let moved = parse(&format!(
            r#"{{"node":"{id}","from":{{"node":"{old}","snapshot":"{}"}}}}"#,
            "d".repeat(64)
        ))
        .unwrap();
        assert_eq!(moved.from.unwrap().node, old);
        assert!(parse(&format!(
            r#"{{"node":"{id}","from":{{"node":"{id}","snapshot":"{}"}}}}"#,
            "d".repeat(64)
        ))
        .is_err());
    }

    #[test]
    fn owners_are_read_from_the_channels_records() {
        let store = Store::open_in_memory().unwrap();
        let id = "b".repeat(64);
        let record = proto::setting_record::SettingRecord {
            channel: "personal".into(),
            key: key("hours"),
            issued_ms: 5,
            value: Some(format!(r#"{{"node":"{id}"}}"#)),
            sig_hex: String::new(),
        };
        store.setting_record_put(&record, "", 5).unwrap();
        assert_eq!(owner_of(&store, "personal", "hours"), Some(id.clone()));
        assert_eq!(owner_of(&store, "work", "hours"), None);
        assert_eq!(owners(&store, "personal"), vec![("hours".into(), id, 5)]);
    }
}
