//! A hub member the mesh's signed node list leaves out (#1658).
//!
//! The hub routes for it, but every node parks its frames unopened and
//! grants it no channel ([`crate::node_list`]). Such a member is one the hub
//! holds by its own means (home's own start, an older build, a member
//! calling `POST /v0/admit`), so no operator-key evidence exists for it by
//! construction. What does exist is put in front of the operator on one card
//! for the mesh, each fact labelled by who vouches for it:
//!
//! - its node id, fingerprint and self-chosen name;
//! - its binding signature over its sealing key, checked here;
//! - the frames this node holds from it, each verified against its key, so
//!   possession of that key now;
//! - the hub's word only: who admitted it and when, whether it is connected,
//!   the channels the hub records for it.
//!
//! The card is raised by the mesh's home when home holds the operator key,
//! otherwise by the key holder with the lowest node id ([`raiser`]). Allowing
//! it signs a node list naming the member; declining it signs a record on
//! `@mesh`, beside the node list, of the exact member declined (node id,
//! sealing key, the hub's `admitted_ms`), so every key holder agrees and
//! every node discards what it holds from it. A declined member is raised
//! again only once the hub's record of it changes.

use proto::frame::MESH_CHANNEL;
use proto::setting_record::SettingRecord;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::mesh_cards::UNLISTED_MEMBER_TOOL;
use crate::store::Store;

/// The key of the declined members' record on `@mesh`.
pub const DECLINED_KEY: &str = "declined";

/// Where the hub's last directory entry for each member is kept, by node id.
const HUB_ENTRY_PREFIX: &str = "hub_member:";

/// How long a card waits before it lapses; the next directory refresh
/// raises it again while the member is still unlisted.
const CARD_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// What the hub's directory said of a member at its last refresh. The hub's
/// word only, but for `binding_sig`, which the member itself signed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HubEntry {
    pub node_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub x25519_pub: String,
    #[serde(default)]
    pub binding_sig: String,
    #[serde(default)]
    pub admitted_by: String,
    #[serde(default)]
    pub admitted_ms: i64,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub last_seen_ms: Option<i64>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub role: String,
}

impl HubEntry {
    /// One member of `GET /v0/members`.
    pub fn from_member(member: &Value) -> Option<Self> {
        let text = |key: &str| member[key].as_str().unwrap_or_default().to_string();
        let node_id = text("node_id");
        if node_id.is_empty() {
            return None;
        }
        Some(Self {
            node_id,
            name: text("name"),
            x25519_pub: text("x25519_pub"),
            binding_sig: text("binding_sig"),
            admitted_by: text("admitted_by"),
            admitted_ms: member["admitted_ms"].as_i64().unwrap_or_default(),
            connected: member["connected"].as_bool().unwrap_or(false),
            last_seen_ms: member["last_seen_ms"].as_i64(),
            channels: member["channels"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
            role: text("role"),
        })
    }

    /// Whether its sealing key is signed by its node id: `valid`, `invalid`
    /// or `missing`.
    pub fn binding(&self) -> &'static str {
        if self.binding_sig.is_empty() || self.x25519_pub.is_empty() {
            "missing"
        } else if proto::enroll::verify_binding(&self.node_id, &self.x25519_pub, &self.binding_sig)
        {
            "valid"
        } else {
            "invalid"
        }
    }

    /// What the card for it is about: a new sealing key or a new admission
    /// is a new card.
    fn request_key(&self) -> String {
        format!(
            "unlisted:{}:{}:{}",
            self.node_id.to_ascii_lowercase(),
            self.x25519_pub.to_ascii_lowercase(),
            self.admitted_ms
        )
    }
}

/// Keep the hub's directory as last read, replacing what was kept.
pub fn keep(store: &Store, entries: &[HubEntry]) {
    let kept: Vec<String> = store
        .kv_with_prefix(HUB_ENTRY_PREFIX)
        .unwrap_or_default()
        .into_iter()
        .map(|(key, _, _)| key)
        .collect();
    for key in kept {
        let id = &key[HUB_ENTRY_PREFIX.len()..];
        if !entries.iter().any(|e| e.node_id.eq_ignore_ascii_case(id)) {
            let _ = store.kv_delete(&key);
        }
    }
    for entry in entries {
        let key = format!("{HUB_ENTRY_PREFIX}{}", entry.node_id.to_ascii_lowercase());
        let Ok(value) = serde_json::to_string(entry) else {
            continue;
        };
        if store.kv_get(&key).ok().flatten().as_deref() != Some(value.as_str()) {
            let _ = store.kv_put(&key, &value);
        }
    }
}

/// The hub's last directory entry for `node_id`.
pub fn entry(store: &Store, node_id: &str) -> Option<HubEntry> {
    let key = format!("{HUB_ENTRY_PREFIX}{}", node_id.to_ascii_lowercase());
    serde_json::from_str(&store.kv_get(&key).ok().flatten()?).ok()
}

/// One declined member: exactly the node id, sealing key and admission the
/// operator declined.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Declined {
    pub node_id: String,
    pub x25519_pub: String,
    pub admitted_ms: i64,
}

impl Declined {
    fn of(entry: &HubEntry) -> Self {
        Self {
            node_id: entry.node_id.to_ascii_lowercase(),
            x25519_pub: entry.x25519_pub.to_ascii_lowercase(),
            admitted_ms: entry.admitted_ms,
        }
    }
}

/// A declined record's value: a JSON array of [`Declined`].
pub fn parse(value: &str) -> Result<Vec<Declined>, String> {
    let list: Vec<Declined> = serde_json::from_str(value)
        .map_err(|_| "the declined members are not a list of members")?;
    if let Some(bad) = list
        .iter()
        .find(|d| d.node_id.len() != 64 || !d.node_id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(format!(
            "the declined members name {:?}, which is not a node id",
            bad.node_id.chars().take(16).collect::<String>()
        ));
    }
    Ok(list)
}

/// The members the operator declined, as the held record says.
pub fn declined(store: &Store) -> Vec<Declined> {
    store
        .setting_record_get(MESH_CHANNEL, DECLINED_KEY)
        .ok()
        .flatten()
        .and_then(|record| record.value)
        .and_then(|value| parse(&value).ok())
        .unwrap_or_default()
}

/// Whether the operator declined this member as the hub records it now.
pub fn is_declined(store: &Store, entry: &HubEntry) -> bool {
    declined(store).contains(&Declined::of(entry))
}

/// Whether frames from `sender` are dropped rather than held: it was
/// declined as the hub last recorded it (or, with no entry kept, under any
/// record).
pub fn sender_declined(store: &Store, sender: &str) -> bool {
    let list = declined(store);
    if list.is_empty() {
        return false;
    }
    match entry(store, sender) {
        Some(entry) => list.contains(&Declined::of(&entry)),
        None => list.iter().any(|d| d.node_id.eq_ignore_ascii_case(sender)),
    }
}

/// Whether this node raises the cards for unlisted members: it holds the
/// operator key in a governed mesh, and is the mesh's home, or no home
/// holding the key is known and no listed key holder has a lower node id.
pub fn raiser(cfg: &Config, store: &Store, self_id: &str) -> bool {
    if !crate::node_list::governed(cfg) || !crate::policy::bundle::holds_key() {
        return false;
    }
    if cfg.mesh.home {
        return true;
    }
    let holds = |id: &str| {
        crate::node_list::admits(store, id)
            && store
                .get_node(id)
                .ok()
                .flatten()
                .is_some_and(|n| n.holds_operator_key == Some(true))
    };
    let home = store
        .kv_get(crate::http::mesh_auth::HOME_KEY)
        .ok()
        .flatten();
    if home.as_deref().is_some_and(|h| h != self_id && holds(h)) {
        return false;
    }
    !store
        .list_nodes()
        .unwrap_or_default()
        .iter()
        .any(|n| n.is_self == 0 && n.id.as_str() < self_id && holds(&n.id))
}

/// What this node holds from `sender`: how many frames, the first and the
/// latest time one was parked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub count: usize,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
}

fn sent_by(envelope: &str, sender: &str) -> bool {
    serde_json::from_str::<Value>(envelope)
        .ok()
        .and_then(|v| v["sender"].as_str().map(|s| s.eq_ignore_ascii_case(sender)))
        .unwrap_or(false)
}

/// The frames parked here from `sender`. Each passed the sender's signature
/// before it was parked.
pub fn held_from(store: &Store, sender: &str) -> Held {
    let mut held = Held::default();
    for (_, envelope, at_ms) in store.held_all().unwrap_or_default() {
        if !sent_by(&envelope, sender) {
            continue;
        }
        held.count += 1;
        held.first_ms = Some(held.first_ms.map_or(at_ms, |f| f.min(at_ms)));
        held.last_ms = Some(held.last_ms.map_or(at_ms, |l| l.max(at_ms)));
    }
    held
}

/// Discard the frames parked here from `sender`; how many.
pub fn discard_held_from(store: &Store, sender: &str) -> usize {
    let mut n = 0;
    for (id, envelope, _) in store.held_all().unwrap_or_default() {
        if sent_by(&envelope, sender) && store.held_delete(&id).is_ok() {
            n += 1;
        }
    }
    n
}

/// Discard what is parked from every declined member; how many frames.
pub fn discard_declined(store: &Store) -> usize {
    let list = declined(store);
    let mut n = 0;
    for d in &list {
        if sender_declined(store, &d.node_id) {
            n += discard_held_from(store, &d.node_id);
        }
    }
    n
}

/// Who admitted it, as the hub says: a member's name and id, the hub itself
/// as it started, the member itself, or the raw value.
fn admitted_by_line(store: &Store, admitted_by: &str) -> String {
    match admitted_by {
        "" => "not recorded".into(),
        "env" => "the hub itself, as it started".into(),
        "self" => "itself".into(),
        id if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let name = store
                .get_node(id)
                .ok()
                .flatten()
                .map(|n| crate::mesh::admin::without_hidden(&n.name))
                .filter(|n| !n.is_empty());
            match name {
                Some(name) => format!("{name} ({})", &id[..16]),
                None => format!("node {}", &id[..16]),
            }
        }
        raw => crate::mesh::admin::without_hidden(raw)
            .chars()
            .take(64)
            .collect(),
    }
}

/// What the card shows, as its arguments: every fact with its source.
fn arguments(store: &Store, self_id: &str, entry: &HubEntry) -> Value {
    let held = held_from(store, &entry.node_id);
    let name: String = crate::mesh::admin::without_hidden(&entry.name)
        .chars()
        .take(64)
        .collect();
    json!({
        "node_id": entry.node_id,
        "fingerprint": proto::enroll::fingerprint_hex(&entry.node_id),
        "name": name,
        "x25519_pub": entry.x25519_pub,
        "binding": entry.binding(),
        "held": {
            "count": held.count,
            "first_ms": held.first_ms,
            "last_ms": held.last_ms,
            "as_of_ms": crate::store::now_ms(),
        },
        "hub": {
            "admitted_by": entry.admitted_by,
            "admitted_by_line": admitted_by_line(store, &entry.admitted_by),
            "admitted_ms": entry.admitted_ms,
            "connected": entry.connected,
            "last_seen_ms": entry.last_seen_ms,
            "channels": entry.channels,
        },
        // This node may remove it from the hub only where it admitted it
        // there (the hub's `may_remove`).
        "removable": entry.admitted_by.eq_ignore_ascii_case(self_id),
    })
}

/// Whether `entry` is a member the list leaves out and that waits for the
/// operator: not this node, not an old hub's replica, with a list, and not named
/// on it, and not declined as it stands.
fn waits(store: &Store, self_id: &str, entry: &HubEntry) -> bool {
    let Some(listed) = crate::node_list::listed(store) else {
        return false;
    };
    !entry.node_id.eq_ignore_ascii_case(self_id)
        && entry.role != "hub"
        && !listed
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&entry.node_id))
        && !is_declined(store, entry)
}

/// After a directory refresh: raise a card for each member that waits, on
/// the raiser, and withdraw this node's cards for those that no longer do.
/// Whether the queue changed.
pub fn sweep(cfg: &Config, store: &Store, self_id: &str, entries: &[HubEntry]) -> bool {
    let mut changed = false;
    let waiting: Vec<&HubEntry> = entries
        .iter()
        .filter(|e| waits(store, self_id, e))
        .collect();
    let raises = raiser(cfg, store, self_id);
    for card in crate::mesh_cards::pending(store, self_id, UNLISTED_MEMBER_TOOL) {
        let still = raises && waiting.iter().any(|e| e.request_key() == card.request_key);
        if !still {
            let why = match raises {
                true => "the member is listed, declined, gone from the hub, or changed",
                false => "another node raises the mesh's cards for unlisted members",
            };
            changed |= store.withdraw_approval(&card.id, why).unwrap_or(false);
        }
    }
    if !raises {
        return changed;
    }
    for entry in waiting {
        match raise_for(store, self_id, entry) {
            Ok(Some(_)) => {
                tracing::info!(member = %entry.node_id, "a hub member the node list leaves out waits for the operator");
                changed = true;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(member = %entry.node_id, %error, "no card raised for an unlisted member")
            }
        }
    }
    changed
}

/// Raise this node's card for `entry`, unless one for it as the hub
/// records it now already waits.
pub fn raise_for(
    store: &Store,
    self_id: &str,
    entry: &HubEntry,
) -> anyhow::Result<Option<crate::store::approvals::ApprovalRow>> {
    let name = crate::mesh::admin::without_hidden(&entry.name);
    let short: String = entry.node_id.chars().take(8).collect();
    let title = match name.is_empty() {
        true => format!("Node {short} is in the hub but not in the node list"),
        false => format!("{name} ({short}) is in the hub but not in the node list"),
    };
    crate::mesh_cards::raise(
        store,
        crate::mesh_cards::Raise {
            node_id: self_id,
            tool: UNLISTED_MEMBER_TOOL,
            request_key: &entry.request_key(),
            title,
            arguments: arguments(store, self_id, entry),
            expires_ms: crate::store::now_ms() + CARD_TTL_MS,
        },
    )
}

/// Why the member a card names may not be added now, if so.
pub fn refuse_allow(entry: &HubEntry) -> Option<String> {
    match entry.binding() {
        "valid" => None,
        state => Some(format!(
            "its binding signature is {state}: nothing proves its sealing key is its own, so it is \
             not added"
        )),
    }
}

/// Sign the declined record with `entry` added. Only where the operator key
/// is held.
pub fn decline(store: &Store, entry: &HubEntry) -> Result<SettingRecord, String> {
    if !crate::policy::bundle::holds_key() {
        return Err("declining a member signs a record with the operator key, which this node does not hold".into());
    }
    let mut list = declined(store);
    let this = Declined::of(entry);
    // One entry per node: a member declined again replaces its older entry.
    list.retain(|d| d.node_id != this.node_id);
    list.push(this);
    list.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    let value = serde_json::to_string(&list).map_err(|e| e.to_string())?;
    crate::channel_settings::sign(store, MESH_CHANNEL, DECLINED_KEY, Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: char) -> HubEntry {
        HubEntry {
            node_id: id.to_string().repeat(64),
            x25519_pub: "b".repeat(64),
            admitted_ms: 5,
            ..Default::default()
        }
    }

    #[test]
    fn a_binding_reads_as_missing_or_invalid_without_a_valid_signature() {
        let mut e = entry('a');
        assert_eq!(e.binding(), "missing");
        e.binding_sig = "00".repeat(64);
        assert_eq!(e.binding(), "invalid");
    }

    #[test]
    fn a_new_admission_or_sealing_key_is_a_new_card() {
        let e = entry('a');
        let mut readmitted = e.clone();
        readmitted.admitted_ms = 6;
        let mut rekeyed = e.clone();
        rekeyed.x25519_pub = "c".repeat(64);
        assert_ne!(e.request_key(), readmitted.request_key());
        assert_ne!(e.request_key(), rekeyed.request_key());
        assert_ne!(Declined::of(&e), Declined::of(&readmitted));
    }

    #[test]
    fn a_declined_list_names_only_node_ids() {
        assert!(parse(r#"[{"node_id":"x","x25519_pub":"","admitted_ms":0}]"#).is_err());
        let ok = format!(
            r#"[{{"node_id":"{}","x25519_pub":"","admitted_ms":0}}]"#,
            "a".repeat(64)
        );
        assert_eq!(parse(&ok).unwrap().len(), 1);
    }

    #[test]
    fn held_frames_are_counted_and_discarded_by_sender() {
        let store = Store::open_in_memory().unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let env = |sender: &str| json!({ "sender": sender }).to_string();
        store.held_put("f1", "@mesh", &env(&a), 10).unwrap();
        store.held_put("f2", "work", &env(&a), 30).unwrap();
        store.held_put("f3", "work", &env(&b), 20).unwrap();
        assert_eq!(
            held_from(&store, &a),
            Held {
                count: 2,
                first_ms: Some(10),
                last_ms: Some(30)
            }
        );
        assert_eq!(discard_held_from(&store, &a), 2);
        assert_eq!(held_from(&store, &a).count, 0);
        assert_eq!(held_from(&store, &b).count, 1);
    }

    #[test]
    fn a_member_the_hub_admitted_as_it_started_reads_as_such() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(
            admitted_by_line(&store, "env"),
            "the hub itself, as it started"
        );
        assert_eq!(admitted_by_line(&store, "self"), "itself");
    }
}
