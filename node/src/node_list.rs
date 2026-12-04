//! Who is in the mesh: a mesh-scope setting (#1296), signed by the operator
//! key and the same on every node.
//!
//! The hub's member list says who the hub routes frames for, and the hub is
//! not trusted with that: a hub (or anyone who takes it over) could admit a
//! node of its own. So once a node in a mesh pins the operator key, the mesh
//! has a node list, the setting record `nodes` on `@mesh`, whose value is
//! the sorted node ids of its members. A node takes no frame from a sender
//! the list does not name: it parks the frame, as it parks one sealed to a
//! key it does not hold yet, and opens it if a newer list names the sender
//! before the hub's retention runs out. It also grants a member the hub
//! lists, but the list does not, no channel.
//!
//! Where the key is held, admitting a node signs a list that adds it, and
//! removing a member signs one without it, before the hub is asked. A node
//! without the key refuses both, naming where to make the change. The first
//! time a node that holds the key finds the mesh with no list, it signs the
//! members it holds then ([`settle`]), itself among them.

use proto::frame::MESH_CHANNEL;
use proto::setting_record::SettingRecord;

use crate::config::Config;
use crate::store::Store;

/// The key of the mesh's node list on `@mesh`.
pub const KEY: &str = "nodes";

/// Whether the operator key governs who is in the mesh here: a node in a
/// mesh that pins it.
pub fn governed(cfg: &Config) -> bool {
    crate::repo_records::record_mode(cfg)
}

/// Whether this node may change who is in the mesh, and whether it signs
/// the change. Refused in a governed mesh on a node without the operator
/// key.
pub fn writer(cfg: &Config) -> Result<bool, String> {
    if !governed(cfg) {
        return Ok(false);
    }
    match crate::policy::bundle::holds_key() {
        true => Ok(true),
        false => Err(
            "who is in the mesh is signed by the operator key; admit or remove the node on a node that holds it"
                .into(),
        ),
    }
}

/// The node ids the held list names, or `None` with no list.
pub fn listed(store: &Store) -> Option<Vec<String>> {
    let record = store.setting_record_get(MESH_CHANNEL, KEY).ok().flatten()?;
    Some(parse(record.value.as_deref()?).unwrap_or_default())
}

/// A list's value: a JSON array of node ids, each 64 hex characters.
pub fn parse(value: &str) -> Result<Vec<String>, String> {
    let ids: Vec<String> =
        serde_json::from_str(value).map_err(|_| "the node list is not a list of node ids")?;
    if let Some(bad) = ids.iter().find(|id| !is_node_id(id)) {
        return Err(format!(
            "the node list names {:?}, which is not a node id",
            bad.chars().take(16).collect::<String>()
        ));
    }
    Ok(ids)
}

fn is_node_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether frames from `sender` are taken here: with no list, from anyone
/// the hub routes; with one, from the nodes it names.
pub fn admits(store: &Store, sender: &str) -> bool {
    match listed(store) {
        None => true,
        Some(ids) => ids.iter().any(|id| id.eq_ignore_ascii_case(sender)),
    }
}

/// Sign `ids` (sorted, deduplicated, lowercase) as the mesh's node list and
/// keep it. Only on a node that holds the operator key.
fn sign(store: &Store, ids: impl IntoIterator<Item = String>) -> Result<SettingRecord, String> {
    let mut ids: Vec<String> = ids.into_iter().map(|id| id.to_ascii_lowercase()).collect();
    ids.sort();
    ids.dedup();
    let value = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
    crate::channel_settings::sign(store, MESH_CHANNEL, KEY, Some(value))
}

/// The members to start a list from: the list held, or else every node
/// this node records in `@mesh`, itself among them.
fn current(store: &Store, self_id: &str) -> Vec<String> {
    listed(store).unwrap_or_else(|| {
        let mut ids = store.nodes_in_channel(MESH_CHANNEL).unwrap_or_default();
        ids.push(self_id.to_string());
        ids
    })
}

/// Before admitting `node_id`: where this node signs who is in the mesh,
/// sign a list that names it. `Ok(None)` outside a governed mesh; an error
/// on a node without the operator key in one.
pub fn add(
    cfg: &Config,
    store: &Store,
    self_id: &str,
    node_id: &str,
) -> Result<Option<SettingRecord>, String> {
    if !writer(cfg)? {
        return Ok(None);
    }
    let mut ids = current(store, self_id);
    if ids.iter().any(|id| id.eq_ignore_ascii_case(node_id)) && listed(store).is_some() {
        return Ok(None);
    }
    ids.push(node_id.to_string());
    sign(store, ids).map(Some)
}

/// Before removing `node_id`: where this node signs who is in the mesh,
/// sign a list without it. As [`add`] otherwise.
pub fn remove(
    cfg: &Config,
    store: &Store,
    self_id: &str,
    node_id: &str,
) -> Result<Option<SettingRecord>, String> {
    if !writer(cfg)? {
        return Ok(None);
    }
    let ids: Vec<String> = current(store, self_id)
        .into_iter()
        .filter(|id| !id.eq_ignore_ascii_case(node_id))
        .collect();
    sign(store, ids).map(Some)
}

/// On a node that holds the operator key, in a governed mesh with no list
/// yet: sign the members it holds as the list. What it signed, for the
/// caller to send.
pub fn settle(cfg: &Config, store: &Store, self_id: &str) -> Option<SettingRecord> {
    if !governed(cfg) || !crate::policy::bundle::holds_key() || listed(store).is_some() {
        return None;
    }
    match sign(store, current(store, self_id)) {
        Ok(record) => {
            tracing::info!("who is in the mesh is now its signed node list");
            Some(record)
        }
        Err(error) => {
            tracing::warn!(%error, "the mesh's node list could not be signed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_names_only_node_ids() {
        let id = "a".repeat(64);
        assert_eq!(parse(&format!("[\"{id}\"]")).unwrap(), vec![id]);
        assert!(parse("[\"hub\"]").is_err());
        assert!(parse("{}").is_err());
    }

    #[test]
    fn with_no_list_every_sender_is_taken() {
        let store = Store::open_in_memory().unwrap();
        assert!(admits(&store, &"b".repeat(64)));
    }
}
