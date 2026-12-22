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
//!
//! Manifest items and grants were each node's own, so nodes may disagree.
//! A node without the key sends the holders each it holds that no record
//! says, and each the channel's first record overwrote with another value
//! ([`own_proposals`]). A holder signs one that nothing disagrees with, and
//! keeps the rest for the operator to choose ([`waiting`], [`resolve`]):
//! two nodes' items never replace each other silently.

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
    if record.channel == proto::frame::MESH_CHANNEL && record.key == crate::node_list::KEY {
        if let Some(value) = record.value.as_deref() {
            crate::node_list::parse(value).map_err(Refused::Setup)?;
        }
    }
    if record.channel == proto::frame::MESH_CHANNEL
        && record.key == crate::unlisted_members::DECLINED_KEY
    {
        if let Some(value) = record.value.as_deref() {
            crate::unlisted_members::parse(value).map_err(Refused::Setup)?;
        }
    }
    if record.channel == proto::frame::MESH_CHANNEL && record.key == crate::labs::KEY {
        if let Some(value) = record.value.as_deref() {
            crate::labs::parse(value).map_err(Refused::Setup)?;
        }
    }
    if record.key.starts_with(crate::plugin_owner::PREFIX) {
        if record.channel.starts_with('@') {
            return Err(Refused::Setup(
                "a plugin owner is a setting of a channel, not of the mesh".into(),
            ));
        }
        if let Some(value) = record.value.as_deref() {
            crate::plugin_owner::parse(value).map_err(Refused::Setup)?;
        }
    }
    let had = store
        .setting_record_get(&record.channel, &record.key)
        .map_err(|e| Refused::Setup(e.to_string()))?;
    let local = local_value(store, &record.channel, &record.key);
    let kept = store
        .setting_record_put(record, from_node, now)
        .map_err(|e| Refused::Setup(e.to_string()))?;
    if kept {
        let displaced = displaced_key(&record.channel, &record.key);
        match had {
            // The first record of a setting this node held otherwise: what
            // it held goes to the operator, not away.
            None if local.is_some()
                && local != record.value
                && !crate::policy::bundle::holds_key() =>
            {
                if let Some(local) = &local {
                    let _ = store.kv_put(&displaced, local);
                }
            }
            // A later record settles what was displaced.
            Some(_) => {
                let _ = store.kv_delete(&displaced);
            }
            None => {}
        }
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

/// Where a value the channel's first record overwrote here is kept, until
/// a later record settles it.
const DISPLACED_PREFIX: &str = "setting_displaced:";

fn displaced_key(channel: &str, key: &str) -> String {
    format!("{DISPLACED_PREFIX}{channel}\u{1f}{key}")
}

/// What this node holds for a channel's manifest item or channel-wide
/// grant, as a record's value would say it. `None` for anything else.
fn local_value(store: &Store, channel: &str, key: &str) -> Option<String> {
    if let Some(rest) = key.strip_prefix(MANIFEST_PREFIX) {
        let (kind, name) = rest.split_once('/')?;
        let row = store.manifest_item(channel, kind, name).ok().flatten()?;
        return serde_json::to_string(&row).ok();
    }
    if let Some(id) = key.strip_prefix(GRANT_PREFIX) {
        let row = store.authority_grant(id).ok().flatten()?;
        if row.channel != channel || row.session_id.is_some() || row.revoked_ms.is_some() {
            return None;
        }
        return serde_json::to_string(&row).ok();
    }
    None
}

/// On a node without the operator key: each manifest item and channel-wide
/// grant it holds that no record says, and each value the first record of
/// one overwrote here. All of them, each time.
pub fn own_proposals(store: &Store) -> Vec<proto::setting_record::SettingProposal> {
    use proto::setting_record::SettingProposal;
    let mut out = Vec::new();
    let unrecorded = |channel: &str, key: &str| {
        store
            .setting_record_get(channel, key)
            .ok()
            .flatten()
            .is_none()
    };
    for channel in store.channel_list().unwrap_or_default() {
        if channel.name.starts_with('@') {
            continue;
        }
        for row in store.manifest_items(&channel.name).unwrap_or_default() {
            let key = manifest_key(&row.kind, &row.name);
            if unrecorded(&channel.name, &key) {
                if let Ok(value) = serde_json::to_string(&row) {
                    out.push(SettingProposal {
                        channel: channel.name.clone(),
                        key,
                        value,
                    });
                }
            }
        }
    }
    for row in store.authority_grants(false).unwrap_or_default() {
        if row.session_id.is_some() || row.channel.starts_with('@') {
            continue;
        }
        let key = grant_key(&row.id);
        if unrecorded(&row.channel, &key) {
            if let Ok(value) = serde_json::to_string(&row) {
                out.push(SettingProposal {
                    channel: row.channel.clone(),
                    key,
                    value,
                });
            }
        }
    }
    for (kv, value, _) in store.kv_with_prefix(DISPLACED_PREFIX).unwrap_or_default() {
        if let Some((channel, key)) = kv[DISPLACED_PREFIX.len()..].split_once('\u{1f}') {
            out.push(SettingProposal {
                channel: channel.to_string(),
                key: key.to_string(),
                value,
            });
        }
    }
    out.retain(|p| p.value.len() <= proto::setting_record::MAX_VALUE_BYTES);
    out
}

/// On a node that holds the operator key: what `node` proposes now, all of
/// it, in place of what it proposed before; then [`settle_proposals`].
pub fn receive_proposals(
    store: &Store,
    node: &str,
    proposals: &[proto::setting_record::SettingProposal],
    now: i64,
) -> Vec<SettingRecord> {
    let proposals: Vec<_> = proposals
        .iter()
        .filter(|p| {
            !p.channel.starts_with('@')
                && (p.key.starts_with(MANIFEST_PREFIX) || p.key.starts_with(GRANT_PREFIX))
                && p.value.len() <= proto::setting_record::MAX_VALUE_BYTES
        })
        .cloned()
        .collect();
    if let Err(error) = store.setting_proposals_replace(node, &proposals, now) {
        tracing::warn!(%node, %error, "channel setting proposals not kept");
    }
    settle_proposals(store)
}

/// On a node that holds the operator key: drop each proposal the record of
/// its setting already says, and sign each setting with no record that
/// every proposal agrees on and that names what its key says. The rest wait
/// for the operator. What it signed, for the caller to send.
pub fn settle_proposals(store: &Store) -> Vec<SettingRecord> {
    if !crate::policy::bundle::holds_key() {
        return Vec::new();
    }
    let mut groups: std::collections::BTreeMap<(String, String), Vec<String>> = Default::default();
    for row in store.setting_proposals().unwrap_or_default() {
        groups
            .entry((row.proposal.channel, row.proposal.key))
            .or_default()
            .push(row.proposal.value);
    }
    let mut signed = Vec::new();
    for ((channel, key), values) in groups {
        let held = store.setting_record_get(&channel, &key).ok().flatten();
        if let Some(held) = held {
            if values.iter().all(|v| Some(v) == held.value.as_ref()) {
                let _ = store.setting_proposals_drop(&channel, &key, None);
            }
            continue;
        }
        if values.iter().any(|v| *v != values[0]) || !names_its_key(&channel, &key, &values[0]) {
            continue;
        }
        match sign(store, &channel, &key, Some(values[0].clone())) {
            Ok(record) => {
                if let Err(error) = apply_record(store, &record) {
                    tracing::warn!(%channel, %key, %error, "a proposed channel setting could not be applied here");
                }
                let _ = store.setting_proposals_drop(&channel, &key, None);
                signed.push(record);
            }
            Err(error) => {
                tracing::warn!(%channel, %key, %error, "a proposed channel setting could not be signed")
            }
        }
    }
    signed
}

/// Whether `value` reads as the manifest item or grant `key` names on
/// `channel`, as [`apply_record`] would take it.
fn names_its_key(channel: &str, key: &str, value: &str) -> bool {
    if let Some(rest) = key.strip_prefix(MANIFEST_PREFIX) {
        let Some((kind, name)) = rest.split_once('/') else {
            return false;
        };
        return serde_json::from_str::<crate::store::manifest::ManifestItemRow>(value)
            .is_ok_and(|row| row.channel == channel && row.kind == kind && row.name == name);
    }
    if let Some(id) = key.strip_prefix(GRANT_PREFIX) {
        return serde_json::from_str::<crate::store::AuthorityGrantRow>(value)
            .is_ok_and(|row| row.id == id && row.channel == channel && row.session_id.is_none());
    }
    false
}

/// What waits for the operator: each channel setting whose proposals were
/// not signed, the channel's record beside them.
pub fn waiting(store: &Store) -> Vec<Value> {
    let mut groups: std::collections::BTreeMap<(String, String), Vec<Value>> = Default::default();
    for row in store.setting_proposals().unwrap_or_default() {
        let value: Value = serde_json::from_str(&row.proposal.value).unwrap_or(Value::Null);
        groups
            .entry((row.proposal.channel, row.proposal.key))
            .or_default()
            .push(serde_json::json!({
                "node": row.node,
                "value": value,
                "received_ms": row.received_ms,
            }));
    }
    groups
        .into_iter()
        .map(|((channel, key), proposals)| {
            let held = store.setting_record_get(&channel, &key).ok().flatten();
            let why = match &held {
                Some(_) => "differs from what the channel holds",
                None if proposals.iter().any(|p| p["value"] != proposals[0]["value"]) => {
                    "nodes disagree"
                }
                None => "not one the channel could take as it is",
            };
            let kind = if key.starts_with(MANIFEST_PREFIX) {
                "manifest"
            } else {
                "grant"
            };
            serde_json::json!({
                "channel": channel,
                "key": key,
                "kind": kind,
                "why": why,
                "record": held.map(|held| serde_json::json!({
                    "issued_ms": held.issued_ms,
                    "value": held.value.as_deref().and_then(|v| serde_json::from_str::<Value>(v).ok()),
                    "removed": held.value.is_none(),
                })),
                "proposals": proposals,
            })
        })
        .collect()
}

/// The operator's choice for a waiting setting: the value `from` node
/// proposed, signed as the channel's and applied here; or, with no `from`,
/// the record the channel holds, kept. Every proposal for it is dropped.
/// The record signed, for the caller to send.
pub fn resolve(
    store: &Store,
    channel: &str,
    key: &str,
    from: Option<&str>,
) -> Result<Option<SettingRecord>, String> {
    if !crate::policy::bundle::holds_key() {
        return Err(
            "this node does not hold the operator key, which signs a channel's settings".into(),
        );
    }
    let rows = store.setting_proposals().map_err(|e| e.to_string())?;
    let Some(from) = from else {
        if store
            .setting_record_get(channel, key)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err(format!("channel {channel} holds no {key} to keep"));
        }
        store
            .setting_proposals_drop(channel, key, None)
            .map_err(|e| e.to_string())?;
        return Ok(None);
    };
    let value = rows
        .into_iter()
        .find(|row| row.node == from && row.proposal.channel == channel && row.proposal.key == key)
        .map(|row| row.proposal.value)
        .ok_or_else(|| format!("{from} proposes nothing for {channel}'s {key}"))?;
    if !names_its_key(channel, key, &value) {
        return Err(format!("{from}'s {key} does not read as one"));
    }
    let record = sign(store, channel, key, Some(value))?;
    apply_record(store, &record)?;
    store
        .setting_proposals_drop(channel, key, None)
        .map_err(|e| e.to_string())?;
    Ok(Some(record))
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
