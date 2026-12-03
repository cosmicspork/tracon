//! Settings a channel owns (`proto::setting_record`), starting with its
//! shared bindings.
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
    if kept && record.key == BINDINGS {
        apply(store, &record.channel, record.value.as_deref()).map_err(Refused::Setup)?;
    }
    Ok(kept)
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
