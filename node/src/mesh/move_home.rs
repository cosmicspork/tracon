//! `tracon mesh move-home --to <url>`: move a mesh from a standalone hub to
//! this node, which is home (`[mesh] home = true`).
//!
//! At the home node, which still dials the old hub and holds the operator
//! key: the key signs a notice naming `to`, the old hub records it (from
//! then on it takes no writes and hands the notice to every member that
//! contacts it), its members and every channel's frames are copied into
//! home at the seqs they had, and this node dials its own listener. Members
//! follow the notice when their pinned operator key verifies it; one that
//! was away learns it on its next contact with the old hub, for as long as
//! that still answers.

use std::sync::{Arc, OnceLock};

use hub::store::{FrameStore, MemberRole, MemberStore};
use serde_json::{json, Value};

use super::client::MeshClient;

/// The stores of the home this node serves, once `serve_home` opened them.
pub struct HomeStores {
    pub frames: Arc<dyn FrameStore>,
    pub members: Arc<dyn MemberStore>,
}

static HOME: OnceLock<HomeStores> = OnceLock::new();

/// Called once, when this node starts serving home.
pub fn set_home(stores: HomeStores) {
    let _ = HOME.set(stores);
}

/// What a move copied.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Moved {
    pub from: String,
    pub to: String,
    pub members: usize,
    pub channels: usize,
    pub frames: usize,
}

/// A signed request to the old hub, outside the client, so the notice its
/// answers carry does not switch this node before the copy is done.
async fn old_hub(
    client: &MeshClient,
    hub_url: &str,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
) -> Result<Value, String> {
    let body = body.unwrap_or_default();
    let ts = (crate::store::now_ms() / 1000).max(0) as u64;
    let mut req = client
        .http
        .request(
            method.parse().map_err(|_| format!("bad method {method}"))?,
            format!("{hub_url}{path}"),
        )
        .header("content-type", "application/json");
    for (k, v) in super::hub_headers::signed(client.identity(), method, path, &body, ts) {
        req = req.header(k, v);
    }
    let res = req.body(body).send().await.map_err(|e| {
        format!(
            "the old hub at {hub_url}: {}",
            super::client::error_chain(&e)
        )
    })?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "the old hub refused {method} {path}: {status}: {text}"
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("the old hub's answer to {path}: {e}"))
}

/// Move the mesh from the hub `client` dials to this node's home, which
/// members reach at `to`.
pub async fn move_home(client: &MeshClient, to: &str) -> Result<Moved, String> {
    let to = to.trim().trim_end_matches('/').to_string();
    if !(to.starts_with("https://") || to.starts_with("http://")) {
        return Err(format!("{to:?} is not an http(s) address"));
    }
    let cfg = client.cfg.clone();
    let Some(home) = HOME.get().filter(|_| cfg.mesh.home) else {
        return Err("this node is not home: set [mesh] home = true and restart first".into());
    };
    if let Some(url) = &cfg.mesh.home_url {
        if url.trim_end_matches('/') != to {
            return Err(format!(
                "[mesh] home_url says members reach home at {url}, not {to}"
            ));
        }
    }
    let local = {
        let mut mesh = cfg.mesh.clone();
        mesh.hub_url = None;
        mesh.hub().ok_or("this node has no home listener")?
    };
    let from = client.hub_url();
    if from == local {
        return Err("this node already dials its own home; there is no hub to move from".into());
    }
    if !crate::policy::bundle::holds_key() {
        return Err(
            "this node does not hold the operator key, which signs the move; share it here first"
                .into(),
        );
    }
    let issued_ms = crate::store::now_ms();
    let sig_hex = crate::policy::bundle::sign_as_operator(&proto::moved::message(&to, issued_ms))
        .map_err(|e| e.to_string())?;

    // Until the copy is done, the notice the old hub now hands out does not
    // switch this node's own client.
    let _hold = client.hold_moves();
    let body = json!({ "to": to, "issued_ms": issued_ms, "sig_hex": sig_hex });
    let recorded = old_hub(
        client,
        &from,
        "POST",
        "/v0/move",
        Some(body.to_string().into_bytes()),
    )
    .await?;

    let mut members = 0;
    for member in recorded["members"].as_array().into_iter().flatten() {
        let Ok(member) = serde_json::from_value::<hub::store::Member>(member.clone()) else {
            continue;
        };
        // The old hub's own replica does not come along: home runs none.
        if member.role == MemberRole::Hub {
            continue;
        }
        home.members.put(&member).map_err(|e| e.to_string())?;
        members += 1;
    }

    let channels: Vec<(String, u64, u64)> = recorded["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some((
                c["channel"].as_str()?.to_string(),
                c["oldest"].as_u64().unwrap_or(0),
                c["latest"].as_u64().unwrap_or(0),
            ))
        })
        .collect();
    // Numbering first, for every channel: a frame a member posts to home
    // from now on takes a seq past everything copied.
    for (channel, _, latest) in &channels {
        home.frames
            .raise_next(channel, latest + 1)
            .map_err(|e| e.to_string())?;
    }
    let mut frames = 0;
    for (channel, oldest, latest) in &channels {
        let mut after = oldest.saturating_sub(1);
        while after < *latest {
            let page = old_hub(
                client,
                &from,
                "GET",
                &format!("/v0/frames?channel={channel}&after={after}&limit=1000"),
                None,
            )
            .await?;
            let got = page["frames"].as_array().cloned().unwrap_or_default();
            if got.is_empty() {
                break;
            }
            for frame in got {
                let Some(seq) = frame["seq"].as_u64() else {
                    continue;
                };
                if !frame["envelope"].is_null() {
                    home.frames
                        .import(
                            channel,
                            seq,
                            &frame["envelope"].to_string(),
                            crate::store::now_ms(),
                        )
                        .map_err(|e| e.to_string())?;
                    frames += 1;
                }
                after = after.max(seq);
            }
        }
    }

    // Home from here: this node dials its own listener, and invitations
    // name the address members reach it at.
    let store = client.store().clone();
    crate::config::update(&store, "tracon mesh move-home", |current| {
        let mut ops = vec![crate::config::Op::remove(crate::config::KeyPath::keys(&[
            "mesh", "hub_url",
        ]))];
        if current.mesh.home_url.is_none() {
            ops.push(crate::config::Op::set(
                crate::config::KeyPath::keys(&["mesh", "home_url"]),
                to.as_str(),
            ));
        }
        Ok::<_, crate::config::EditError>(ops)
    })
    .map_err(|e| format!("the mesh moved, but node.toml was not updated: {e}"))?;
    client.switch_hub(&local);
    tracing::warn!(%from, %to, members, channels = channels.len(), frames, "the mesh moved home");
    Ok(Moved {
        from,
        to,
        members,
        channels: channels.len(),
        frames,
    })
}
