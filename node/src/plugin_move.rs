//! Moving a replicated plugin's data to another owner (#1303).
//!
//! A node that holds the operator key asks the owner to hand the data over
//! ([`start`], [`Payload::PluginMove`]). The owner stops taking writes, waits
//! for those running to finish, and sends a last snapshot to the channel
//! ([`hand_over`]), then answers with its digest ([`Payload::PluginMoved`]).
//! The key holder signs the record naming the new owner, with the node the
//! data came from and that snapshot. The new owner starts from that
//! snapshot: once it has arrived, it becomes the node's own data
//! ([`as_owner`]), and the new owner sends snapshots from then on.
//!
//! While the data moves, the old owner answers reads from its own data and
//! refuses writes, those other nodes send it included. Between the record
//! changing and the last snapshot arriving at the new owner, the new owner
//! answers neither. A move the owner does not finish within [`LIMIT`] is
//! dropped, and the owner takes writes again.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use proto::frame::Payload;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::config::Config;
use crate::plugin_snapshot::Role;
use crate::store::Store;

/// How long a move may take before the old owner takes writes again and
/// the key holder may ask again.
pub const LIMIT: Duration = Duration::from_secs(15 * 60);
/// How long the owner waits for writes already running before its last
/// snapshot.
const WRITES: Duration = Duration::from_secs(60);

/// On the old owner: the data is moving to `to`, asked by `holder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moving {
    pub to: String,
    pub holder: String,
    pub started_ms: i64,
}

/// On the key holder: a move it asked for and has not signed yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub started_ms: i64,
}

fn moving_key(channel: &str, plugin: &str) -> String {
    format!("plugin_moving:{channel}\u{1f}{plugin}")
}

fn pending_key(channel: &str, plugin: &str) -> String {
    format!("plugin_move:{channel}\u{1f}{plugin}")
}

fn imported_key(channel: &str, plugin: &str) -> String {
    format!("plugin_imported:{channel}\u{1f}{plugin}")
}

fn get<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Option<T> {
    serde_json::from_str(&store.kv_get(key).ok()??).ok()
}

fn put<T: Serialize>(store: &Store, key: &str, value: &T) -> Result<(), String> {
    store
        .kv_put(
            key,
            &serde_json::to_string(value).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
}

fn current(started_ms: i64, now: i64) -> bool {
    now.saturating_sub(started_ms) < LIMIT.as_millis() as i64
}

/// The move of `plugin`'s data on `channel` this node, the owner, is making.
pub fn moving_of(store: &Store, channel: &str, plugin: &str) -> Option<Moving> {
    get(store, &moving_key(channel, plugin))
}

/// The move of `plugin`'s data on `channel` this node, a key holder, asked
/// for and has not signed yet, while it is within [`LIMIT`].
pub fn pending_of(store: &Store, channel: &str, plugin: &str) -> Option<Pending> {
    get::<Pending>(store, &pending_key(channel, plugin))
        .filter(|p| current(p.started_ms, crate::store::now_ms()))
}

/// How this node, named the owner of `plugin`'s data on `channel`, answers
/// it: moving it away, waiting for it to arrive, or as its own.
pub fn as_owner(state_dir: &Path, store: &Store, plugin: &str, channel: &str) -> Role {
    if let Some(moving) = moving_of(store, channel, plugin) {
        if current(moving.started_ms, crate::store::now_ms()) {
            return Role::Moving { to: moving.to };
        }
        let _ = store.kv_delete(&moving_key(channel, plugin));
    }
    let Some(from) = crate::plugin_owner::record_of(store, channel, plugin).and_then(|o| o.from)
    else {
        return Role::Owner;
    };
    if store.kv_get(&imported_key(channel, plugin)).ok().flatten() == Some(from.snapshot.clone()) {
        return Role::Owner;
    }
    match import(state_dir, store, plugin, channel, &from.snapshot) {
        Ok(true) => {
            tracing::info!(%plugin, %channel, from = %from.node, snapshot = %from.snapshot, "plugin data moved here");
            crate::plugin_snapshot::changed(plugin, channel);
            Role::Owner
        }
        Ok(false) => Role::Arriving { from: from.node },
        Err(error) => {
            tracing::warn!(%plugin, %channel, %error, "plugin data that moved here not taken");
            Role::Arriving { from: from.node }
        }
    }
}

/// This node no longer owns `plugin`'s data on `channel`: a move it was
/// making is over.
pub fn moved_away(store: &Store, plugin: &str, channel: &str) {
    let key = moving_key(channel, plugin);
    if store.kv_get(&key).ok().flatten().is_some() {
        let _ = store.kv_delete(&key);
    }
}

/// Make the copy of `snapshot` this node holds its own data of `plugin` on
/// `channel`. Whether it held one this build reads.
fn import(
    state_dir: &Path,
    store: &Store,
    plugin: &str,
    channel: &str,
    snapshot: &str,
) -> Result<bool, String> {
    use crate::plugin_snapshot::{copy_dir, copy_of, newer_of, readable_here};
    let Some(copy) = [
        copy_of(store, channel, plugin),
        newer_of(store, channel, plugin),
    ]
    .into_iter()
    .flatten()
    .find(|c| c.sha256 == snapshot) else {
        return Ok(false);
    };
    if !readable_here(store, plugin, copy.schema) {
        return Ok(false);
    }
    let source = copy_dir(state_dir, plugin, channel, &copy.sha256);
    let dest = crate::plugin::supervisor::data_dir(state_dir, plugin, channel)
        .map_err(|e| format!("data directory: {e}"))?;
    let staging = dest.with_extension("moved");
    let _ = std::fs::remove_dir_all(&staging);
    copy_tree(&source, &staging).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    std::fs::rename(&staging, &dest).map_err(|e| e.to_string())?;
    crate::plugin::supervisor::data_dir(state_dir, plugin, channel)
        .map_err(|e| format!("data directory: {e}"))?;
    store
        .kv_put(&imported_key(channel, plugin), snapshot)
        .map_err(|e| e.to_string())?;
    crate::plugin_snapshot::forget(state_dir, store, plugin, channel);
    Ok(true)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

/// Something that arrived for this module.
#[derive(Debug)]
enum Inbound {
    /// As the owner: hand the data over to `to`, asked by `holder`.
    Move {
        holder: String,
        channel: String,
        plugin: String,
        to: String,
    },
    /// As the key holder: the owner's answer.
    Moved {
        sender: String,
        channel: String,
        plugin: String,
        to: String,
        snapshot: Option<String>,
        error: Option<String>,
    },
}

static INBOX: OnceLock<mpsc::UnboundedSender<Inbound>> = OnceLock::new();

fn send(inbound: Inbound) -> Result<(), String> {
    INBOX
        .get()
        .ok_or("this node does not move plugin data yet")?
        .send(inbound)
        .map_err(|_| "this node stopped moving plugin data".to_string())
}

/// Ask the owner of `plugin`'s data on `channel` to move it to `to`. Made
/// where the operator key is held, after the same checks as naming the
/// first owner. The node the data moves from.
pub fn start(
    cfg: &Config,
    store: &Store,
    mesh: Option<&crate::mesh::client::MeshClient>,
    channel: &str,
    plugin: &str,
    to: &str,
) -> Result<String, String> {
    let from = crate::plugin_owner::check(cfg, store, channel, plugin, to)?.ok_or_else(|| {
        format!("plugin {plugin} has no owner on {channel} yet; name one instead")
    })?;
    if let Some(pending) = pending_of(store, channel, plugin) {
        return Err(format!(
            "plugin {plugin}'s data on {channel} is already moving to node {}",
            pending.to
        ));
    }
    // A plugin that keeps no data a copy serves has none to hand over: the
    // move is the record naming the new owner, signed now (#1605).
    if !crate::plugin_snapshot::exports(store, plugin) {
        let record = crate::plugin_owner::sign(store, channel, plugin, to, None)?;
        cfg.recorded.send_settings(vec![record]);
        if let Some(mesh) = mesh {
            mesh.send_settings();
        }
        return Ok(from);
    }
    let mesh = mesh.ok_or("this node is not connected to the mesh the data moves in")?;
    let self_id = mesh.node_id().to_string();
    if from != self_id && !mesh.peer_reachable(&from) {
        return Err(format!(
            "node {from} owns plugin {plugin}'s data on {channel} and is away; its data can move once it is back"
        ));
    }
    put(
        store,
        &pending_key(channel, plugin),
        &Pending {
            from: from.clone(),
            to: to.to_string(),
            started_ms: crate::store::now_ms(),
        },
    )?;
    let asked = if from == self_id {
        send(Inbound::Move {
            holder: self_id,
            channel: channel.to_string(),
            plugin: plugin.to_string(),
            to: to.to_string(),
        })
    } else {
        mesh.enqueue_direct(
            channel,
            &from,
            &Payload::PluginMove {
                plugin: plugin.to_string(),
                to: to.to_string(),
            },
        )
        .map_err(|e| e.to_string())
    };
    if let Err(error) = asked {
        let _ = store.kv_delete(&pending_key(channel, plugin));
        return Err(error);
    }
    Ok(from)
}

/// A request to move data this node owns arrived from `sender`, which must
/// hold the operator key.
pub fn move_arrived(
    store: &Store,
    sender: &str,
    channel: &str,
    payload: &Payload,
) -> Result<(), String> {
    let Payload::PluginMove { plugin, to } = payload else {
        return Err("not a move".into());
    };
    let holds = store
        .get_node(sender)
        .ok()
        .flatten()
        .and_then(|n| n.holds_operator_key)
        .unwrap_or(false);
    if !holds {
        return Err(format!(
            "node {sender} does not hold the operator key a move is asked with"
        ));
    }
    send(Inbound::Move {
        holder: sender.to_string(),
        channel: channel.to_string(),
        plugin: plugin.clone(),
        to: to.clone(),
    })
}

/// The owner's answer to a move this node asked for arrived from `sender`.
pub fn moved_arrived(sender: &str, channel: &str, payload: &Payload) -> Result<(), String> {
    let Payload::PluginMoved {
        plugin,
        to,
        snapshot_sha256,
        error,
    } = payload
    else {
        return Err("not a move's answer".into());
    };
    send(Inbound::Moved {
        sender: sender.to_string(),
        channel: channel.to_string(),
        plugin: plugin.clone(),
        to: to.clone(),
        snapshot: snapshot_sha256.clone(),
        error: error.clone(),
    })
}

/// Make the moves asked of this node and sign those it asked for, for as
/// long as the node runs.
pub async fn run(manager: crate::session::Manager, cfg: Arc<Config>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    if INBOX.set(tx).is_err() {
        return;
    }
    while let Some(inbound) = rx.recv().await {
        match inbound {
            Inbound::Move {
                holder,
                channel,
                plugin,
                to,
            } => {
                let manager = manager.clone();
                tokio::spawn(async move {
                    let answer = hand_over(&manager, &holder, &channel, &plugin, &to).await;
                    let (snapshot, error) = match answer {
                        Ok(sha) => (Some(sha), None),
                        Err(error) => {
                            tracing::warn!(%plugin, %channel, %to, %error, "plugin data not moved");
                            (None, Some(error))
                        }
                    };
                    answer_holder(&manager, &holder, &channel, &plugin, &to, snapshot, error);
                });
            }
            Inbound::Moved {
                sender,
                channel,
                plugin,
                to,
                snapshot,
                error,
            } => {
                if let Err(error) = settle(
                    &manager, &cfg, &sender, &channel, &plugin, &to, snapshot, error,
                )
                .await
                {
                    tracing::warn!(%sender, %plugin, %channel, %error, "a plugin move's answer dropped");
                }
            }
        }
    }
}

fn answer_holder(
    manager: &crate::session::Manager,
    holder: &str,
    channel: &str,
    plugin: &str,
    to: &str,
    snapshot: Option<String>,
    error: Option<String>,
) {
    let Some(mesh) = manager.mesh() else { return };
    if holder == mesh.node_id() {
        let _ = send(Inbound::Moved {
            sender: holder.to_string(),
            channel: channel.to_string(),
            plugin: plugin.to_string(),
            to: to.to_string(),
            snapshot,
            error,
        });
        return;
    }
    let payload = Payload::PluginMoved {
        plugin: plugin.to_string(),
        to: to.to_string(),
        snapshot_sha256: snapshot,
        error,
    };
    if let Err(error) = mesh.enqueue_direct(channel, holder, &payload) {
        tracing::warn!(%holder, %plugin, %channel, %error, "a plugin move's answer was not sent");
    }
}

/// As the owner: stop taking writes to `plugin` on `channel`, wait for
/// those running, and send a last snapshot. Its digest.
pub async fn hand_over(
    manager: &crate::session::Manager,
    holder: &str,
    channel: &str,
    plugin: &str,
    to: &str,
) -> Result<String, String> {
    let store = manager.store();
    let self_id = manager
        .mesh()
        .map(|m| m.node_id().to_string())
        .ok_or("this node is not part of a mesh")?;
    if crate::plugin_owner::owner_of(store, channel, plugin).as_deref() != Some(&*self_id) {
        return Err(format!(
            "this node does not own plugin {plugin}'s data on {channel}"
        ));
    }
    if to == self_id {
        return Err(format!("this node already owns plugin {plugin}'s data"));
    }
    if !store
        .nodes_in_channel(channel)
        .unwrap_or_default()
        .iter()
        .any(|n| n == to)
    {
        return Err(format!("node {to} does not hold channel {channel}"));
    }
    put(
        store,
        &moving_key(channel, plugin),
        &Moving {
            to: to.to_string(),
            holder: holder.to_string(),
            started_ms: crate::store::now_ms(),
        },
    )?;
    let sent = async {
        if !crate::plugin_snapshot::settled(plugin, channel, WRITES).await {
            return Err(format!(
                "a write to plugin {plugin} on {channel} was still running after {}s",
                WRITES.as_secs()
            ));
        }
        crate::plugin_snapshot::send(manager, plugin, channel).await
    }
    .await;
    match sent {
        Ok((sent, _)) => Ok(sent.sha256),
        Err(error) => {
            let _ = store.kv_delete(&moving_key(channel, plugin));
            Err(error)
        }
    }
}

/// As the key holder: the owner `sender` answered a move this node asked
/// for. Its last snapshot is named in the record naming the new owner; an
/// error ends the move, and the operator hears why.
#[allow(clippy::too_many_arguments)]
async fn settle(
    manager: &crate::session::Manager,
    cfg: &Config,
    sender: &str,
    channel: &str,
    plugin: &str,
    to: &str,
    snapshot: Option<String>,
    error: Option<String>,
) -> Result<(), String> {
    let store = manager.store();
    let pending = pending_of(store, channel, plugin)
        .filter(|p| p.from == sender && p.to == to)
        .ok_or_else(|| format!("no move of {plugin} on {channel} from {sender} was asked"))?;
    let _ = store.kv_delete(&pending_key(channel, plugin));
    let snapshot = match (snapshot, error) {
        (Some(snapshot), None) => snapshot,
        (_, error) => {
            let reason = error.unwrap_or_else(|| "no reason given".into());
            let _ = crate::notify::send_operator(
                store,
                cfg,
                &format!("plugin-move-{channel}-{plugin}"),
                format!("{plugin}: its data did not move"),
                format!("Plugin {plugin}'s data on {channel} stays where it was: {reason}."),
                "/settings#channels".into(),
                &[],
            )
            .await;
            return Ok(());
        }
    };
    let record = crate::plugin_owner::sign(
        store,
        channel,
        plugin,
        &pending.to,
        Some(crate::plugin_owner::From {
            node: pending.from,
            snapshot,
        }),
    )?;
    cfg.recorded.send_settings(vec![record]);
    if let Some(mesh) = manager.mesh() {
        mesh.send_settings();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_takes_no_writes_while_its_data_moves() {
        let state = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let moving = |started_ms| Moving {
            to: "b".repeat(64),
            holder: "c".repeat(64),
            started_ms,
        };
        assert_eq!(
            as_owner(state.path(), &store, "hours", "personal"),
            Role::Owner
        );
        put(
            &store,
            &moving_key("personal", "hours"),
            &moving(crate::store::now_ms()),
        )
        .unwrap();
        assert_eq!(
            as_owner(state.path(), &store, "hours", "personal"),
            Role::Moving { to: "b".repeat(64) }
        );
        moved_away(&store, "hours", "personal");
        assert!(moving_of(&store, "personal", "hours").is_none());

        // One that did not finish in time is dropped.
        put(&store, &moving_key("personal", "hours"), &moving(1)).unwrap();
        assert_eq!(
            as_owner(state.path(), &store, "hours", "personal"),
            Role::Owner
        );
        assert!(moving_of(&store, "personal", "hours").is_none());
    }

    #[test]
    fn a_move_is_asked_only_by_a_key_holder() {
        let store = Store::open_in_memory().unwrap();
        let payload = Payload::PluginMove {
            plugin: "hours".into(),
            to: "b".repeat(64),
        };
        let error = move_arrived(&store, &"c".repeat(64), "personal", &payload).unwrap_err();
        assert!(error.contains("does not hold the operator key"), "{error}");
    }

    #[test]
    fn a_move_is_current_for_its_limit() {
        let limit = LIMIT.as_millis() as i64;
        assert!(current(1_000, 1_000 + limit - 1));
        assert!(!current(1_000, 1_000 + limit));
    }
}
