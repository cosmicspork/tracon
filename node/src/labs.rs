//! Labs: features that ship turned off, each behind a flag the operator turns
//! on in Settings › Everywhere › Labs.
//!
//! A new feature can land behind a flag ([`FLAGS`]) and be tried before it
//! is promised. A flag is one entry here: its id, a title and a description
//! for its toggle, and the release that added it. Code asks [`on`]; the
//! interface asks `GET /api/labs`. A feature leaves Labs one of two ways,
//! each a pull request that deletes its entry: it graduates (the checks go
//! and it is always on) or it is removed (its code goes too). A feature in
//! Labs carries no stability promise (`docs/reference/stability.md`), but
//! what it stored is kept like anything else in the store.
//!
//! Which flags are on is a mesh-scope setting (#1296): the setting record
//! `labs` on `@mesh`, signed by the operator key and the same on every node,
//! since most features need the node to know, not only a browser. Its value
//! is a JSON object of the ids turned on, each `true`. Outside a mesh, or
//! before the key is pinned, the node keeps the same object in its own
//! store (kv `labs`); a node holding the key starts the first record from
//! it. An id this release does not list is kept, so a node on an older
//! release passes along a flag only a newer one knows, and is otherwise
//! ignored: a flag that graduated or was removed is harmless where it was
//! left on.

use std::collections::BTreeMap;

use proto::frame::MESH_CHANNEL;
use serde::Serialize;

use crate::config::Config;
use crate::store::Store;

/// The key of the mesh's Labs record on `@mesh`, and of a node's own copy
/// in its kv outside a governed mesh.
pub const KEY: &str = "labs";

/// A feature in Labs.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Flag {
    /// Stable for the flag's life: lowercase words joined by `-`.
    pub id: &'static str,
    /// The toggle's title, a few words.
    pub title: &'static str,
    /// What turning it on does, and what to watch for, in a sentence or two.
    pub description: &'static str,
    /// The release that added it, for spotting a flag left in Labs too long.
    pub added_in: &'static str,
}

/// Every feature in Labs, in the order Settings lists them. Add an entry in
/// the pull request that puts a feature behind a flag; delete it in the one
/// that graduates or removes the feature (see `docs/reference/labs.md`).
pub const FLAGS: &[Flag] = &[
    Flag {
        id: crate::local_server::FLAG,
        title: "Local server",
        description: "Adds Local server to Settings, Nodes, Providers, Add a provider: it finds \
                  llama.cpp, Ollama or LM Studio on the node's machine, or takes a URL, and \
                  checks the server before saving it as a provider.",
        added_in: "0.81.0",
    },
    Flag {
        id: crate::embed::FLAG,
        title: "Search model per channel",
        description:
            "Adds Search to Settings, Channels: each channel picks the embedding model its \
                  memories and documents are searched with, or none. Changing it embeds that \
                  channel again, and sends its text to the provider you pick.",
        added_in: "0.81.0",
    },
    Flag {
        id: crate::http::api::APP_LINKS,
        title: "App links",
        description:
            "Adds links to your own apps to Settings, This device, Navigation, and lets a \
                  link from one fill in a new session on Home. A link starts nothing: you read \
                  what it filled in and press Start.",
        added_in: "0.81.0",
    },
];

/// The flag named `id`, if this release lists it.
pub fn flag(id: &str) -> Option<&'static Flag> {
    FLAGS.iter().find(|flag| flag.id == id)
}

/// Whether the Labs feature `id` is on. Off for a flag no one turned on.
/// Ask with an id from [`FLAGS`]: a test build panics on one it does not
/// list, so a typo or a flag deleted too early is caught.
pub fn on(store: &Store, id: &str) -> bool {
    debug_assert!(flag(id).is_some(), "{id:?} is not a Labs flag");
    held(store).get(id).copied().unwrap_or(false)
}

/// The ids turned on, as held: the mesh's record where there is one, else
/// this node's own.
pub fn held(store: &Store) -> BTreeMap<String, bool> {
    let value = match store.setting_record_get(MESH_CHANNEL, KEY).ok().flatten() {
        Some(record) => record.value,
        None => store.kv_get(KEY).ok().flatten(),
    };
    value
        .as_deref()
        .and_then(|value| parse(value).ok())
        .unwrap_or_default()
}

/// A Labs value: a JSON object of flag ids, each `true` or `false`.
pub fn parse(value: &str) -> Result<BTreeMap<String, bool>, String> {
    serde_json::from_str(value)
        .map_err(|_| "the Labs setting is not an object of flag ids, each true or false".into())
}

/// Whether the operator key governs Labs here: a node in a mesh that pins
/// it.
pub fn governed(cfg: &Config) -> bool {
    crate::repo_records::record_mode(cfg)
}

/// Whether this node may turn Labs features on and off, and whether it
/// signs the change. Refused in a governed mesh on a node without the
/// operator key.
pub fn writer(cfg: &Config) -> Result<bool, String> {
    if !governed(cfg) {
        return Ok(false);
    }
    match crate::policy::bundle::holds_key() {
        true => Ok(true),
        false => Err(
            "Labs is signed by the operator key for every node; turn it on or off on a node that holds it"
                .into(),
        ),
    }
}

/// Turn the Labs feature `id` on or off: signed as the mesh's record and
/// queued where the key governs Labs, else kept by this node. An id this
/// release does not list is refused.
pub fn set(cfg: &Config, store: &Store, id: &str, enabled: bool) -> Result<(), String> {
    if flag(id).is_none() {
        return Err(format!("{id:?} is not in Labs on this node's release"));
    }
    let signs = writer(cfg)?;
    let mut flags = held(store);
    match enabled {
        true => flags.insert(id.to_string(), true),
        false => flags.remove(id),
    };
    let value = serde_json::to_string(&flags).map_err(|e| e.to_string())?;
    if signs {
        let record = crate::channel_settings::sign(store, MESH_CHANNEL, KEY, Some(value))?;
        tracing::info!(flag = %id, enabled, "the mesh's Labs record signed");
        cfg.recorded.send_settings(vec![record]);
    } else {
        store.kv_put(KEY, &value).map_err(|e| e.to_string())?;
        tracing::info!(flag = %id, enabled, "Labs changed on this node");
    }
    Ok(())
}

/// What Settings shows: each flag with whether it is on, where the setting
/// applies, and whether this node can change it (with the reason when not).
pub fn view(cfg: &Config, store: &Store) -> serde_json::Value {
    let held = held(store);
    let flags: Vec<_> = FLAGS
        .iter()
        .map(|flag| {
            serde_json::json!({
                "id": flag.id,
                "title": flag.title,
                "description": flag.description,
                "added_in": flag.added_in,
                "on": held.get(flag.id).copied().unwrap_or(false),
            })
        })
        .collect();
    let writer = writer(cfg);
    serde_json::json!({
        "flags": flags,
        "scope": if governed(cfg) { "mesh" } else { "node" },
        "writable": writer.is_ok(),
        "refused": writer.err(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_is_named_and_described_once() {
        let mut seen = std::collections::BTreeSet::new();
        for flag in FLAGS {
            assert!(seen.insert(flag.id), "{:?} is listed twice", flag.id);
            assert!(
                !flag.id.is_empty()
                    && flag
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "{:?}: an id is lowercase words joined by -",
                flag.id
            );
            assert!(!flag.title.trim().is_empty(), "{:?} has no title", flag.id);
            assert!(
                flag.description.trim().ends_with('.'),
                "{:?}: a description is a sentence",
                flag.id
            );
            assert!(
                flag.added_in.split('.').count() == 3
                    && flag
                        .added_in
                        .split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
                "{:?}: added_in is a release, like 0.80.0",
                flag.id
            );
        }
    }

    #[test]
    fn a_value_is_an_object_of_booleans() {
        let flags = parse(r#"{"a": true, "b": false}"#).unwrap();
        assert_eq!(flags.get("a"), Some(&true));
        assert_eq!(flags.get("b"), Some(&false));
        assert!(parse(r#"["a"]"#).is_err());
        assert!(parse(r#"{"a": "yes"}"#).is_err());
    }

    #[test]
    fn a_node_outside_a_mesh_keeps_labs_itself_and_a_record_wins() {
        let store = Store::open_in_memory().unwrap();
        assert!(held(&store).is_empty());
        store.kv_put(KEY, r#"{"kept-here": true}"#).unwrap();
        assert_eq!(held(&store).get("kept-here"), Some(&true));
        // A record on @mesh, once held, is what every node reads.
        let record = proto::setting_record::SettingRecord {
            channel: MESH_CHANNEL.into(),
            key: KEY.into(),
            issued_ms: 1,
            value: Some(r#"{"from-the-mesh": true}"#.into()),
            sig_hex: String::new(),
        };
        store.setting_record_put(&record, "", 1).unwrap();
        let held = held(&store);
        assert_eq!(held.get("from-the-mesh"), Some(&true));
        assert_eq!(held.get("kept-here"), None);
    }
}
