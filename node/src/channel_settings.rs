//! Settings a channel owns (`proto::setting_record`): its shared bindings,
//! each item of its launch manifest (`manifest/<kind>/<name>`), and each of
//! its authority grants that holds for the whole channel (`grant/<id>`,
//! the fetch allow list among them). A grant for one session stays the
//! node's.
//!
//! A channel's bindings used to travel with its key: any member's edit was
//! handed to every other member, which took it as sent, with membership as
//! the only check and no ordering, so two edits resolved by arrival. Once a
//! node in a mesh pins the operator key, the shared bindings are instead a
//! record signed by that key, carried on the channel, and kept by a node
//! only if its pinned key signed it and it is newer than the one it holds.
//! A handoff then carries the keyring alone for a channel with a record.
//!
//! The bindings each node keeps for itself (`mesh::enroll::LOCAL_BINDINGS`:
//! whether external harnesses are stopped here, whether this node notifies)
//! are never in the record, and a record never changes them.
//!
//! The first time a node that holds the operator key finds a channel it
//! holds with no record, it signs the bindings it holds as the channel's
//! ([`settle`]). Until now every handoff carried them whole, so the members
//! already hold the same ones, the last a member edited.

use proto::setting_record::{SettingRecord, BINDINGS};
use serde_json::Value;

use crate::repo_records::Refused;
use crate::store::Store;

/// The shared part of a bindings object: all of it but the bindings each
/// node keeps for itself.
pub fn shared_of(bindings: &Value) -> Value {
    let mut out = match bindings {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    for key in crate::mesh::enroll::LOCAL_BINDINGS {
        out.remove(*key);
    }
    Value::Object(out)
}

/// Whether `channel`'s shared bindings are a signed record on this node:
/// then only a newer record changes them, never a handoff.
pub fn governed(store: &Store, channel: &str) -> bool {
    store
        .setting_record_get(channel, BINDINGS)
        .ok()
        .flatten()
        .is_some()
}

/// Lay `shared` (a record's value, `None` for none) over the bindings this
/// node holds for `channel`, keeping its own.
fn apply(store: &Store, channel: &str, shared: Option<&str>) -> Result<(), String> {
    let Some(row) = store.channel_get(channel).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let merged =
        crate::mesh::enroll::merged_bindings(Some(&row.bindings_json), shared.unwrap_or("{}"));
    if merged != row.bindings_json {
        store
            .channel_put(channel, &row.keyring, &merged)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Check a record from a peer and keep it if it is newer than the one held.
/// `on` is the channel it came on. A setting this node does not know is
/// kept, to pass along, and applied by a node that does. Whether it was
/// kept.
pub fn accept(
    store: &Store,
    record: &SettingRecord,
    on: &str,
    from_node: &str,
    now: i64,
) -> Result<bool, Refused> {
    if record.channel != on {
        return Err(Refused::Channel);
    }
    let key = crate::repo_records::pinned().ok_or(Refused::NoPin)?;
    if !record.verifies(&key) {
        return Err(Refused::Signature);
    }
    if record.key == BINDINGS {
        let reads = record
            .value
            .as_deref()
            .is_none_or(|value| matches!(serde_json::from_str(value), Ok(Value::Object(_))));
        if !reads {
            return Err(Refused::Setup("its bindings are not an object".into()));
        }
    }
    let kept = store
        .setting_record_put(record, from_node, now)
        .map_err(|e| Refused::Setup(e.to_string()))?;
    if kept {
        apply_record(store, record).map_err(Refused::Setup)?;
        if record.key.starts_with(crate::plugin_records::PREFIX) {
            crate::plugin_records::wake();
        }
    }
    Ok(kept)
}

/// The key a manifest item's record is kept under.
pub fn manifest_key(kind: &str, name: &str) -> String {
    format!("{MANIFEST_PREFIX}{kind}/{name}")
}

/// The key a grant's record is kept under.
pub fn grant_key(id: &str) -> String {
    format!("{GRANT_PREFIX}{id}")
}

/// Keys of a channel's launch manifest items: `manifest/<kind>/<name>`.
pub const MANIFEST_PREFIX: &str = "manifest/";
/// Keys of a channel's grants: `grant/<id>`.
pub const GRANT_PREFIX: &str = "grant/";

/// Lay a kept record over what this node holds. A setting it does not know
/// is left to a node that does.
fn apply_record(store: &Store, record: &SettingRecord) -> Result<(), String> {
    let value = record.value.as_deref();
    if record.key == BINDINGS {
        return apply(store, &record.channel, value);
    }
    if let Some(rest) = record.key.strip_prefix(MANIFEST_PREFIX) {
        let Some((kind, name)) = rest.split_once('/') else {
            return Err(format!("{} names no manifest item", record.key));
        };
        return match value {
            None => store
                .manifest_remove(&record.channel, kind, name)
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Some(value) => {
                let row: crate::store::manifest::ManifestItemRow =
                    serde_json::from_str(value).map_err(|e| e.to_string())?;
                if row.channel != record.channel || row.kind != kind || row.name != name {
                    return Err(format!("{} holds another item", record.key));
                }
                store.manifest_put_item(&row).map_err(|e| e.to_string())
            }
        };
    }
    if let Some(id) = record.key.strip_prefix(GRANT_PREFIX) {
        let Some(value) = value else {
            return store
                .authority_grant_revoke(id)
                .map(|_| ())
                .map_err(|e| e.to_string());
        };
        let row: crate::store::AuthorityGrantRow =
            serde_json::from_str(value).map_err(|e| e.to_string())?;
        if row.id != id || row.channel != record.channel || row.session_id.is_some() {
            return Err(format!("{} holds another grant", record.key));
        }
        return store.authority_grant_put(&row).map_err(|e| e.to_string());
    }
    Ok(())
}

/// Who may change a channel's replicated settings here.
pub enum Writer {
    /// Outside a mesh with a pinned key: the node's own tables.
    Local,
    /// This node holds the operator key: it signs each change.
    Holder,
}

/// Whether this node may change `channel`'s replicated settings, and how.
/// Refused where the operator key governs them and this node does not hold
/// it.
pub fn writer(cfg: &crate::config::Config, store: &Store, channel: &str) -> Result<Writer, String> {
    if !crate::repo_records::record_mode(cfg) && !governed(store, channel) {
        return Ok(Writer::Local);
    }
    match crate::policy::bundle::holds_key() {
        true => Ok(Writer::Holder),
        false => Err(format!(
            "channel {channel}'s settings are signed by the operator key; change them on a node that holds it"
        )),
    }
}

/// After this node changed one item of `channel`'s manifest: sign what it
/// holds now (`None` once removed) and queue it, where the key governs it.
pub fn publish_manifest(
    cfg: &crate::config::Config,
    store: &Store,
    channel: &str,
    kind: &str,
    name: &str,
) -> Result<(), String> {
    if let Writer::Local = writer(cfg, store, channel)? {
        return Ok(());
    }
    let row = store
        .manifest_item(channel, kind, name)
        .map_err(|e| e.to_string())?;
    let value = row
        .map(|row| serde_json::to_string(&row))
        .transpose()
        .map_err(|e| e.to_string())?;
    let record = sign(store, channel, &manifest_key(kind, name), value)?;
    cfg.recorded.send_settings(vec![record]);
    Ok(())
}

/// After this node made or revoked grant `id`: sign it as it stands and
/// queue it, where the key governs its channel. A grant for one session is
/// the node's alone.
pub fn publish_grant(cfg: &crate::config::Config, store: &Store, id: &str) -> Result<(), String> {
    let Some(row) = store.authority_grant(id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    if row.session_id.is_some() {
        return Ok(());
    }
    if let Writer::Local = writer(cfg, store, &row.channel)? {
        return Ok(());
    }
    let value = serde_json::to_string(&row).map_err(|e| e.to_string())?;
    let record = sign(store, &row.channel, &grant_key(id), Some(value))?;
    cfg.recorded.send_settings(vec![record]);
    Ok(())
}

/// Sign `value` (`None` removes it) for `channel`'s setting `key`, newer
/// than any held, and keep it. Only on a node that holds the operator key.
pub fn sign(
    store: &Store,
    channel: &str,
    key: &str,
    value: Option<String>,
) -> Result<SettingRecord, String> {
    let held = store
        .setting_record_get(channel, key)
        .map_err(|e| e.to_string())?;
    let issued_ms = crate::store::now_ms().max(held.map_or(0, |h| h.issued_ms + 1));
    let message = proto::setting_record::message(channel, key, issued_ms, value.as_deref());
    let sig_hex = crate::policy::bundle::sign_as_operator(&message).map_err(|e| e.to_string())?;
    let record = SettingRecord {
        channel: channel.to_string(),
        key: key.to_string(),
        issued_ms,
        value,
        sig_hex,
    };
    store
        .setting_record_put(&record, "", crate::store::now_ms())
        .map_err(|e| e.to_string())?;
    Ok(record)
}

/// Make `shared` the channel's shared bindings: signed, kept, and laid over
/// this node's own. The record, for the caller to send to the channel.
pub fn set_shared(store: &Store, channel: &str, shared: &Value) -> Result<SettingRecord, String> {
    let value = shared_of(shared).to_string();
    let record = sign(store, channel, BINDINGS, Some(value))?;
    apply(store, channel, record.value.as_deref())?;
    Ok(record)
}

/// On a node that holds the operator key: sign the bindings it holds for
/// each ordinary channel that has no record yet. What it signed, for the
/// caller to send.
pub fn settle(store: &Store) -> Vec<SettingRecord> {
    if !crate::policy::bundle::holds_key() {
        return Vec::new();
    }
    let mut signed = Vec::new();
    for channel in store.channel_list().unwrap_or_default() {
        if channel.name.starts_with('@') || governed(store, &channel.name) {
            continue;
        }
        let bindings: Value = serde_json::from_str(&channel.bindings_json).unwrap_or_default();
        match set_shared(store, &channel.name, &bindings) {
            Ok(record) => {
                tracing::info!(channel = %channel.name, "the channel's bindings are now its signed record");
                signed.push(record);
            }
            Err(error) => {
                tracing::warn!(channel = %channel.name, %error, "the channel's bindings could not be signed")
            }
        }
    }
    // Each manifest item and channel-wide grant held with no record yet.
    let mut unsigned: Vec<(String, String, String)> = Vec::new();
    for channel in store.channel_list().unwrap_or_default() {
        if channel.name.starts_with('@') {
            continue;
        }
        for row in store.manifest_items(&channel.name).unwrap_or_default() {
            let key = manifest_key(&row.kind, &row.name);
            if let Ok(value) = serde_json::to_string(&row) {
                unsigned.push((channel.name.clone(), key, value));
            }
        }
    }
    for row in store.authority_grants(false).unwrap_or_default() {
        if row.session_id.is_none() && !row.channel.starts_with('@') {
            if let Ok(value) = serde_json::to_string(&row) {
                unsigned.push((row.channel.clone(), grant_key(&row.id), value));
            }
        }
    }
    for (channel, key, value) in unsigned {
        if store
            .setting_record_get(&channel, &key)
            .ok()
            .flatten()
            .is_some()
        {
            continue;
        }
        if value.len() > proto::setting_record::MAX_VALUE_BYTES {
            tracing::warn!(%channel, %key, "too large to sign as the channel's; it stays this node's");
            continue;
        }
        match sign(store, &channel, &key, Some(value)) {
            Ok(record) => signed.push(record),
            Err(error) => {
                tracing::warn!(%channel, %key, %error, "a channel setting could not be signed")
            }
        }
    }
    signed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_part_leaves_out_what_each_node_keeps() {
        let bindings = serde_json::json!({
            "budget_usd": 5, "notify": true, "external_stopped": true, "archived": 1
        });
        assert_eq!(
            shared_of(&bindings),
            serde_json::json!({ "budget_usd": 5, "archived": 1 })
        );
    }

    /// A record lays the channel's bindings over the node's, keeping its
    /// own; a handoff's no longer change a channel that has one.
    #[test]
    fn a_record_sets_the_shared_bindings_and_keeps_the_nodes_own() {
        let store = Store::open_in_memory().unwrap();
        store
            .channel_put(
                "personal",
                b"ring",
                &serde_json::json!({ "budget_usd": 1, "notify": true }).to_string(),
            )
            .unwrap();
        assert!(!governed(&store, "personal"));
        apply(
            &store,
            "personal",
            Some(r#"{"budget_usd":9,"notify":false}"#),
        )
        .unwrap();
        let row = store.channel_get("personal").unwrap().unwrap();
        let held: Value = serde_json::from_str(&row.bindings_json).unwrap();
        assert_eq!(held, serde_json::json!({ "budget_usd": 9, "notify": true }));
    }
}
