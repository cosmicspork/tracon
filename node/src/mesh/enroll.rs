//! Enrollment: how a second node joins.
//!
//! ```text
//! inviter (enrolled)                        hub                         invitee (fresh)
//! open_invite: PUT /v0/enroll/{code} ─────►  slot
//!   prints URL + QR + own fingerprint
//!                                                        accept: POST /v0/enroll/{code} {keys, name}
//!                                                          ◄── {inviter}
//!                                                          prints own and inviter's fingerprints, waits
//! poll_invite: GET /v0/enroll/{code} ◄────  fetch-and-delete
//!   operator compares fingerprints
//! admit: POST /v0/admit; direct frames on @mesh: key_handoff, policy_bundle
//!                                                        opens the handoff, installs, done
//! ```
//!
//! Nothing in the slot is secret — public keys and a name — so the hub holds
//! it in the clear. What defeats a hub that swaps keys is the fingerprint
//! comparison the operator makes before admitting, plus the filler's signature
//! over its own sealing key: the fingerprint covers the node id alone, so the
//! signature is what stops anyone who can write the slot from keeping that id
//! and substituting the key the channel keyrings get wrapped to.
//!
//! The new node has no record of the mesh while it enrolls, so it takes
//! direct frames from the inviter the hub names on fill and nobody else; the
//! fingerprint it prints for that node is what the operator checks against
//! the one the inviter printed.

use std::sync::Arc;
use std::time::Duration;

use proto::enroll::{fingerprint_hex, invite_url, new_code, verify_binding, EnrollRequest};
use proto::frame::{ChannelHandoff, Envelope, Payload, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::{key32, Identity};
use serde::Serialize;
use serde_json::{json, Value};

use crate::store::{now_ms, Store};

#[derive(Debug, thiserror::Error)]
pub enum EnrollError {
    #[error("hub unreachable: {0}")]
    Transport(String),
    #[error("hub refused ({status}): {body}")]
    Refused { status: u16, body: String },
    #[error("{0}")]
    Local(String),
}

fn local(e: impl std::fmt::Display) -> EnrollError {
    EnrollError::Local(e.to_string())
}

/// A node id shortened for a message. By characters, not bytes: the id may be
/// whatever a hub put in an enrollment slot.
fn short_id(node_id: &str) -> String {
    node_id.chars().take(16).collect()
}

/// An invitation this node has open.
#[derive(Clone, Debug, Serialize)]
pub struct Invite {
    pub code: String,
    pub url: String,
    pub channels: Vec<String>,
    pub expires_at: u64,
    /// The invitee's request, once it has answered.
    pub received: Option<EnrollRequest>,
    pub admitted: bool,
}

impl Invite {
    /// The code as shown to a human: `7KQ4 M2XA`.
    pub fn display_code(&self) -> String {
        format!("{} {}", &self.code[..4], &self.code[4..])
    }

    /// The fingerprint of the invitee, once received.
    pub fn received_fingerprint(&self) -> Option<String> {
        self.received
            .as_ref()
            .and_then(|r| fingerprint_hex(&r.node_id))
    }
}

/// Revoke a member on the hub: `DELETE /v0/admit/{node_id}`. The hub allows
/// it for the member itself or the node that admitted it.
pub async fn remove_member(
    identity: &Identity,
    hub_url: &str,
    node_id: &str,
) -> Result<(), EnrollError> {
    let path = format!("/v0/admit/{}", node_id.to_ascii_lowercase());
    let (st, text) = send(identity, hub_url, "DELETE", &path, None).await?;
    if st == 204 {
        Ok(())
    } else {
        Err(EnrollError::Refused {
            status: st,
            body: text,
        })
    }
}

/// Take `channel` off a member's hub record:
/// `DELETE /v0/admit/{node_id}/channels/{channel}`. Allowed for the same
/// callers as [`remove_member`]; leaving a channel already left succeeds.
pub async fn leave_channel(
    identity: &Identity,
    hub_url: &str,
    node_id: &str,
    channel: &str,
) -> Result<(), EnrollError> {
    let path = format!(
        "/v0/admit/{}/channels/{channel}",
        node_id.to_ascii_lowercase()
    );
    let (st, text) = send(identity, hub_url, "DELETE", &path, None).await?;
    if st == 204 {
        Ok(())
    } else {
        Err(EnrollError::Refused {
            status: st,
            body: text,
        })
    }
}

// ----------------------------------------------------------------- transport

async fn send(
    identity: &Identity,
    hub_url: &str,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
) -> Result<(u16, String), EnrollError> {
    let hub_url = hub_url.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(local)?;
    let url = format!("{hub_url}{path}");
    let mut req = match method {
        "PUT" => client.put(&url),
        "POST" => client.post(&url),
        "DELETE" => client.delete(&url),
        _ => client.get(&url),
    };
    let body = body.unwrap_or_default();
    let ts = (now_ms() / 1000).max(0) as u64;
    for (k, v) in super::hub_headers::signed(identity, method, path, &body, ts) {
        req = req.header(k, v);
    }
    let res = req
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| EnrollError::Transport(super::client::error_chain(&e)))?;
    Ok((res.status().as_u16(), res.text().await.unwrap_or_default()))
}

fn ok(status: u16, body: String) -> Result<Value, EnrollError> {
    if (200..300).contains(&status) {
        Ok(serde_json::from_str(&body).unwrap_or(Value::Null))
    } else {
        Err(EnrollError::Refused { status, body })
    }
}

// ------------------------------------------------------------------- inviter

/// Open an invitation on the hub. `channels` are what the invitee will be
/// handed; `@mesh` is always included. The invitation names `invited_hub`,
/// the address the invitee reaches the hub at, which for a home node is its
/// public one rather than the local listener it dials itself.
pub async fn open_invite(
    identity: &Identity,
    hub_url: &str,
    invited_hub: &str,
    channels: &[String],
    ttl_secs: Option<u64>,
) -> Result<Invite, EnrollError> {
    let code = new_code();
    let body = serde_json::to_vec(&json!({ "ttl_secs": ttl_secs })).map_err(local)?;
    let (st, text) = send(
        identity,
        hub_url,
        "PUT",
        &format!("/v0/enroll/{code}"),
        Some(body),
    )
    .await?;
    let v = ok(st, text)?;
    let mut chans: Vec<String> = vec![MESH_CHANNEL.to_string()];
    for c in channels {
        if !chans.contains(c) {
            chans.push(c.clone());
        }
    }
    Ok(Invite {
        url: invite_url(invited_hub, &code),
        code,
        channels: chans,
        expires_at: v["expires_at"].as_u64().unwrap_or(0),
        received: None,
        admitted: false,
    })
}

/// Has the invitee answered? `None` until it has; the slot is consumed once
/// it returns `Some`.
pub async fn poll_invite(
    identity: &Identity,
    hub_url: &str,
    code: &str,
) -> Result<Option<EnrollRequest>, EnrollError> {
    let (st, text) = send(
        identity,
        hub_url,
        "GET",
        &format!("/v0/enroll/{code}"),
        None,
    )
    .await?;
    match st {
        204 => Ok(None),
        _ => {
            let v = ok(st, text)?;
            let req: EnrollRequest = serde_json::from_value(v).map_err(local)?;
            // The operator compares the node id's fingerprint, never the
            // sealing key's, so the slot is only as good as the proof tying
            // the two together. Refuse here and nothing downstream — display,
            // admission, wrapping — ever sees an unproven pair.
            if !req.binding_ok() {
                return Err(EnrollError::Local(format!(
                    "the enrolling node's sealing key is not signed by its node id {}; \
                     the invitation was answered or relayed by something that cannot \
                     prove it holds that key",
                    short_id(&req.node_id)
                )));
            }
            Ok(Some(req))
        }
    }
}

pub async fn cancel_invite(
    identity: &Identity,
    hub_url: &str,
    code: &str,
) -> Result<(), EnrollError> {
    let (st, text) = send(
        identity,
        hub_url,
        "DELETE",
        &format!("/v0/enroll/{code}"),
        None,
    )
    .await?;
    ok(st, text).map(|_| ())
}

/// The keyrings this node holds for `channels`, re-wrapped to `grantee`.
pub fn handoff_payload(
    store: &Store,
    identity: &Identity,
    grantee_x25519: &x25519_dalek::PublicKey,
    channels: &[String],
) -> Result<Payload, EnrollError> {
    let mut out = Vec::new();
    for name in channels {
        let row = store.channel_get(name).map_err(local)?.ok_or_else(|| {
            EnrollError::Local(format!("this node holds no key for channel {name}"))
        })?;
        let ring = Keyring::from_bytes(&row.keyring).map_err(local)?;
        let wrapped = ring.wrap_for(identity, grantee_x25519).map_err(local)?;
        out.push(ChannelHandoff {
            name: name.clone(),
            keyring: wrapped,
            bindings_json: row.bindings_json,
        });
    }
    Ok(Payload::KeyHandoff { channels: out })
}

/// Admit a node on the hub and hand it the keys for `channels` plus this
/// node's policy bundle, direct-sealed so the hub relays ciphertext. Posted
/// straight to the hub: the operator is waiting, and the frames must land
/// even if no node is running here.
/// Tell the hub which channels this node holds. The hub's record of a node
/// is routing metadata it learns only from admits, so a channel created after
/// `mesh init` is unknown to it until this runs — and the hub refuses to let
/// a node grant a channel it is not recorded in. A member may always extend
/// its own record (the hub is not the authority on keys), so this is safe to
/// call whenever the local list may have moved: before inviting or admitting,
/// and on `channel create`.
pub async fn sync_own_channels(
    store: &Store,
    identity: &Identity,
    hub_url: &str,
    name: &str,
) -> Result<Vec<String>, EnrollError> {
    let mut chans: Vec<String> = vec![MESH_CHANNEL.to_string()];
    for c in store.channel_list().map_err(local)? {
        if !chans.contains(&c.name) {
            chans.push(c.name);
        }
    }
    let body = serde_json::to_vec(&json!({
        "node_id": identity.node_id(),
        "x25519_pub": identity.x25519_hex(),
        "binding_sig": proto::enroll::sign_binding(identity),
        "name": name,
        "channels": chans,
    }))
    .map_err(local)?;
    let (st, text) = send(identity, hub_url, "POST", "/v0/admit", Some(body)).await?;
    ok(st, text)?;
    Ok(chans)
}

#[allow(clippy::too_many_arguments)]
pub async fn admit(
    store: &Store,
    identity: &Identity,
    hub_url: &str,
    node_id: &str,
    x25519_pub: &str,
    binding_sig: &str,
    name: &str,
    channels: &[String],
    credentials: &[(String, crate::broker::Credential)],
) -> Result<(), EnrollError> {
    // No channel key is wrapped to a sealing key its owner has not signed for:
    // the fingerprint the operator compared covers the node id alone, so this
    // is what makes the two one identity.
    if !node_id.eq_ignore_ascii_case(&identity.node_id())
        && !verify_binding(node_id, x25519_pub, binding_sig)
    {
        return Err(EnrollError::Local(format!(
            "{}'s sealing key is not signed by its node id; refusing to hand it channel keys",
            short_id(node_id)
        )));
    }
    // The hub must know this node holds what it is about to grant.
    let own_name = crate::config::Config::load().map_err(local)?.node_name;
    sync_own_channels(store, identity, hub_url, &own_name).await?;
    if node_id.eq_ignore_ascii_case(&identity.node_id()) {
        // Extending our own record is the whole job; there is no one to hand
        // keys to.
        return Ok(());
    }
    let grantee = key32(x25519_pub)
        .map(x25519_dalek::PublicKey::from)
        .ok_or_else(|| EnrollError::Local("the node's sealing key is malformed".into()))?;
    let mut chans: Vec<String> = vec![MESH_CHANNEL.to_string()];
    for c in channels {
        if !chans.contains(c) {
            chans.push(c.clone());
        }
    }
    // Keys are built before the hub is touched: a channel this node cannot
    // hand off should fail here, not after the member record exists.
    let keys = handoff_payload(store, identity, &grantee, &chans)?;

    let body = serde_json::to_vec(&json!({
        "node_id": node_id, "x25519_pub": x25519_pub, "binding_sig": binding_sig,
        "name": name, "channels": chans,
    }))
    .map_err(local)?;
    let (st, text) = send(identity, hub_url, "POST", "/v0/admit", Some(body)).await?;
    ok(st, text)?;

    post_direct(identity, hub_url, node_id, &grantee, &keys).await?;
    if let Some((toml, sig, key)) = crate::policy::bundle::export() {
        let p = Payload::PolicyBundle {
            toml,
            sig_hex: sig,
            pubkey_hex: key,
            rollout_id: None,
            bundle_sha256: None,
        };
        post_direct(identity, hub_url, node_id, &grantee, &p).await?;
    }
    // Credentials pinned to the new node travel with its keys, sealed the
    // same way; the hub relays ciphertext it cannot open.
    if !credentials.is_empty() {
        let p = Payload::CredentialHandoff {
            credentials: crate::broker::Broker::handoff_rows(credentials),
        };
        post_direct(identity, hub_url, node_id, &grantee, &p).await?;
    }
    // Record the new member locally too, so the interface lists it before
    // its first hello arrives.
    let _ = store.ensure_peer_node(node_id);
    let _ = store.node_channels_set(node_id, &chans);
    Ok(())
}

pub async fn post_direct(
    identity: &Identity,
    hub_url: &str,
    recipient: &str,
    recipient_key: &x25519_dalek::PublicKey,
    payload: &Payload,
) -> Result<(), EnrollError> {
    let env = Envelope::seal_direct(
        identity,
        MESH_CHANNEL,
        recipient,
        recipient_key,
        payload,
        now_ms(),
    )
    .map_err(local)?;
    let body = serde_json::to_vec(&env).map_err(local)?;
    let (st, text) = send(identity, hub_url, "POST", "/v0/frames", Some(body)).await?;
    ok(st, text).map(|_| ())
}

/// Share channels with the hub's replica: admit the hub's own id as a member
/// of them (role `hub`) and hand it the keyrings with a `processing: "hub"`
/// binding, so the hub — and only the hub — batches them.
pub async fn share_with_hub(
    store: &Store,
    identity: &Identity,
    hub_url: &str,
    channels: &[String],
) -> Result<Vec<String>, EnrollError> {
    let (st, text) = send(identity, hub_url, "GET", "/v0/info", None).await?;
    let info = ok(st, text)?;
    let hub_id = info["hub_node_id"]
        .as_str()
        .ok_or_else(|| EnrollError::Local("this hub runs no replica".into()))?
        .to_string();
    let hub_x25519 = info["hub_x25519_pub"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let grantee = key32(&hub_x25519)
        .map(x25519_dalek::PublicKey::from)
        .ok_or_else(|| EnrollError::Local("the hub's sealing key is malformed".into()))?;
    // The replica signs the pair it advertises, like any other grantee.
    let hub_sig = info["hub_binding_sig"].as_str().unwrap_or_default();
    if !verify_binding(&hub_id, &hub_x25519, hub_sig) {
        return Err(EnrollError::Local(
            "the hub's sealing key is not signed by its node id; refusing to share channels with it"
                .into(),
        ));
    }
    let own_name = crate::config::Config::load().map_err(local)?.node_name;
    sync_own_channels(store, identity, hub_url, &own_name).await?;
    let chans: Vec<String> = channels
        .iter()
        .filter(|c| c.as_str() != MESH_CHANNEL)
        .cloned()
        .collect();
    if chans.is_empty() {
        return Err(EnrollError::Local("name at least one channel".into()));
    }
    let Payload::KeyHandoff { mut channels } = handoff_payload(store, identity, &grantee, &chans)?
    else {
        unreachable!("handoff_payload builds a key handoff");
    };
    for h in &mut channels {
        let mut b: Value = serde_json::from_str(&h.bindings_json).unwrap_or(json!({}));
        b["processing"] = json!("hub");
        h.bindings_json = b.to_string();
        // A channel whose settings the operator key signs takes the change
        // as a new record, which goes to the members beside the channel's
        // next snapshot; a handoff's bindings no longer reach them.
        if crate::channel_settings::governed(store, &h.name) {
            crate::channel_settings::set_shared(store, &h.name, &b).map_err(|error| {
                EnrollError::Local(format!(
                    "channel {}'s settings are signed by the operator key: {error}",
                    h.name
                ))
            })?;
            continue;
        }
        // Recorded locally too, so this node knows not to batch it.
        if let Ok(Some(row)) = store.channel_get(&h.name) {
            let _ = store.channel_put(&h.name, &row.keyring, &h.bindings_json);
        }
    }
    let body = serde_json::to_vec(&json!({
        "node_id": hub_id, "x25519_pub": hub_x25519, "binding_sig": hub_sig,
        "name": "hub", "channels": chans, "role": "hub",
    }))
    .map_err(local)?;
    let (st, text) = send(identity, hub_url, "POST", "/v0/admit", Some(body)).await?;
    ok(st, text)?;
    post_direct(
        identity,
        hub_url,
        &hub_id,
        &grantee,
        &Payload::KeyHandoff { channels },
    )
    .await?;
    // Every existing member must learn the changed binding too. Otherwise only
    // the sharing node emits rollups and the hub correctly reports a channel
    // as partial forever.
    for channel in &chans {
        rehand_channel(store, identity, hub_url, channel).await?;
    }
    Ok(chans)
}

/// Is the sealing key the hub reports for this member signed by the member?
/// The directory is the hub's own answer, so nothing is sealed to a key in it
/// that its owner has not claimed — a hub that rewrites a member's key finds
/// the substituted key skipped rather than wrapped to.
fn member_binding_ok(node_id: &str, x25519_pub: &str, member: &Value) -> bool {
    let sig = member["binding_sig"].as_str().unwrap_or_default();
    if verify_binding(node_id, x25519_pub, sig) {
        return true;
    }
    tracing::warn!(
        node_id = %node_id,
        "member's sealing key is not signed by its node id; nothing sealed to it"
    );
    false
}

/// Hand a channel again to every member the hub records in it (and the hub
/// itself when it holds the channel), so a bindings change lands everywhere.
/// Members merge the keyring by union and take the bindings as sent.
pub async fn rehand_channel(
    store: &Store,
    identity: &Identity,
    hub_url: &str,
    channel: &str,
) -> Result<usize, EnrollError> {
    let (st, text) = send(identity, hub_url, "GET", "/v0/members", None).await?;
    let members: Vec<Value> = serde_json::from_value(ok(st, text)?).map_err(local)?;
    let me = identity.node_id();
    let mut n = 0;
    for m in members {
        let (Some(id), Some(x)) = (m["node_id"].as_str(), m["x25519_pub"].as_str()) else {
            continue;
        };
        if id == me || x.is_empty() {
            continue;
        }
        let in_channel = m["channels"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(channel)));
        if !in_channel {
            continue;
        }
        if !member_binding_ok(id, x, &m) {
            continue;
        }
        let Some(pk) = key32(x).map(x25519_dalek::PublicKey::from) else {
            continue;
        };
        let payload = handoff_payload(store, identity, &pk, &[channel.to_string()])?;
        post_direct(identity, hub_url, id, &pk, &payload).await?;
        n += 1;
    }
    Ok(n)
}

/// One peer `tracon policy push` hands the bundle to, as it found it.
#[derive(Debug, Clone)]
pub struct PolicyPushTarget {
    pub node_id: String,
    /// The node's name, else the hub's name for the member, else a short id.
    pub name: String,
    /// Its signed sealing key, or why there is none to seal to.
    pub key: Result<x25519_dalek::PublicKey, String>,
}

/// What came of handing the bundle to one target.
#[derive(Debug, Clone)]
pub struct PolicyPushOutcome {
    pub node_id: String,
    pub name: String,
    /// `Err` names why it was not queued at the hub.
    pub queued: Result<(), String>,
}

/// A `tracon policy push`: the durable rollout and each target's outcome.
#[derive(Debug, Clone)]
pub struct PolicyPush {
    pub rollout_id: String,
    pub targets: Vec<PolicyPushOutcome>,
}

impl PolicyPush {
    pub fn all_queued(&self) -> bool {
        self.targets.iter().all(|t| t.queued.is_ok())
    }
}

/// Who a push goes to: every peer in this node's own record of the mesh that
/// the hub still lists, and every other hub member whose sealing key is signed
/// by its id. Never this
/// node, and never the hub's own member identity, which is a replica and runs
/// no policy. `members` is the hub's member list, or why it could not be read.
pub fn policy_push_targets(
    me: &str,
    nodes: &[crate::store::NodeRow],
    members: &Result<Vec<Value>, String>,
) -> Vec<PolicyPushTarget> {
    let listed = members.as_ref().map(Vec::as_slice).unwrap_or_default();
    let member = |id: &str| listed.iter().find(|m| m["node_id"].as_str() == Some(id));
    let key_of = |id: &str| -> Result<x25519_dalek::PublicKey, String> {
        let m = match (members, member(id)) {
            (Err(error), _) => return Err(error.clone()),
            (Ok(_), None) => return Err("not a member of the hub".into()),
            (Ok(_), Some(m)) => m,
        };
        let x = m["x25519_pub"].as_str().unwrap_or_default();
        if x.is_empty() {
            return Err("the hub holds no sealing key for it".into());
        }
        if !member_binding_ok(id, x, m) {
            return Err("its sealing key is not signed by its node id".into());
        }
        key32(x)
            .map(x25519_dalek::PublicKey::from)
            .ok_or_else(|| "its sealing key is malformed".into())
    };
    let hub_member = |m: &Value| m["role"].as_str() == Some("hub");
    let mut targets: Vec<PolicyPushTarget> = Vec::new();
    for node in nodes {
        if node.is_self != 0 || node.id == me || member(&node.id).is_some_and(hub_member) {
            continue;
        }
        // A node row outlives its membership: one the hub no longer lists has
        // left the mesh, and is no target. Without the list there is no
        // telling, so every known peer stays in, reported as not queued.
        if members.is_ok() && member(&node.id).is_none() {
            continue;
        }
        let name = match node.name.trim() {
            "" => member(&node.id)
                .and_then(|m| m["name"].as_str())
                .filter(|n| !n.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| crate::names::node(&node.id, None)),
            name => name.to_string(),
        };
        targets.push(PolicyPushTarget {
            key: key_of(&node.id),
            node_id: node.id.clone(),
            name,
        });
    }
    for m in listed {
        let Some(id) = m["node_id"].as_str() else {
            continue;
        };
        if id == me || hub_member(m) || targets.iter().any(|t| t.node_id == id) {
            continue;
        }
        // A member this node has no record of is a target only once its key
        // checks out: otherwise there is nothing to say it is a node at all.
        let Ok(key) = key_of(id) else {
            continue;
        };
        targets.push(PolicyPushTarget {
            node_id: id.to_string(),
            name: m["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| crate::names::node(id, None)),
            key: Ok(key),
        });
    }
    targets
}

/// Post to every target in turn, each through `post`, carrying on past any
/// that fails: one peer's trouble never costs the rest their bundle.
pub async fn post_each<F, Fut>(
    targets: Vec<PolicyPushTarget>,
    mut post: F,
) -> Vec<PolicyPushOutcome>
where
    F: FnMut(String, x25519_dalek::PublicKey) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let mut outcomes = Vec::with_capacity(targets.len());
    for target in targets {
        let queued = match target.key {
            Ok(key) => post(target.node_id.clone(), key).await,
            Err(why) => Err(why),
        };
        outcomes.push(PolicyPushOutcome {
            node_id: target.node_id,
            name: target.name,
            queued,
        });
    }
    outcomes
}

/// Hand this node's installed policy bundle to every peer as a durable
/// rollout, recorded in the database the running node shares. Each target is
/// marked `sent` when the hub took its sealed copy and `offline`, with the
/// reason, when it did not; the running node retries those when the peer
/// reconnects, and takes the receipts, because it has this same identity.
pub async fn push_policy(
    store: &Store,
    identity: &Identity,
    hub_url: &str,
) -> Result<PolicyPush, EnrollError> {
    let (toml, sig, key) = crate::policy::bundle::export()
        .ok_or_else(|| EnrollError::Local("this node has no policy bundle to push".into()))?;
    let policy: crate::policy::Policy = toml::from_str(&toml).map_err(|e| {
        EnrollError::Local(format!("the installed bundle is not valid policy: {e}"))
    })?;
    let bundle_sha256 = crate::policy::bundle::sha256(&toml);
    let members = match send(identity, hub_url, "GET", "/v0/members", None).await {
        Ok((st, text)) => ok(st, text)
            .and_then(|v| serde_json::from_value::<Vec<Value>>(v).map_err(local))
            .map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    let me = identity.node_id();
    let nodes = store.list_nodes().map_err(local)?;
    let targets = policy_push_targets(&me, &nodes, &members);

    let now = now_ms();
    let rollout = crate::store::PolicyRolloutRow {
        id: uuid::Uuid::now_v7().to_string(),
        bundle_sha256: bundle_sha256.clone(),
        policy_version: i64::from(policy.version),
        toml: toml.clone(),
        sig_hex: sig.clone(),
        pubkey_hex: key.clone(),
        source_node: me,
        created_ms: now,
        updated_ms: now,
    };
    let ids: Vec<String> = targets.iter().map(|t| t.node_id.clone()).collect();
    store.create_policy_rollout(&rollout, &ids).map_err(local)?;

    let payload = Payload::PolicyBundle {
        toml,
        sig_hex: sig,
        pubkey_hex: key,
        rollout_id: Some(rollout.id.clone()),
        bundle_sha256: Some(bundle_sha256),
    };
    let outcomes = post_each(targets, |id, pk| {
        let payload = &payload;
        async move {
            post_direct(identity, hub_url, &id, &pk, payload)
                .await
                .map_err(|e| e.to_string())
        }
    })
    .await;
    for outcome in &outcomes {
        let _ = match &outcome.queued {
            Ok(()) => store.mark_policy_rollout_sent(&rollout.id, &outcome.node_id),
            Err(why) => store.mark_policy_rollout_offline(
                &rollout.id,
                &outcome.node_id,
                &format!("Not queued: {why}. Retried automatically when the peer is reachable."),
            ),
        };
    }
    Ok(PolicyPush {
        rollout_id: rollout.id,
        targets: outcomes,
    })
}

// ------------------------------------------------------------------- invitee

/// Channel bindings a node keeps for itself, which no handoff changes:
/// whether external harnesses may use the channel here (stopped at this
/// node, and reopened only at it or with its passkey) and whether this node
/// pushes the channel's events to its own devices. Every other binding is the
/// channel's, shared by its members, and a member's handoff carries it.
pub const LOCAL_BINDINGS: &[&str] = &["external_stopped", "external_paused", "notify"];

/// The bindings a handoff leaves a channel with: the channel's shared
/// bindings as `sent`, and this node's own value (or absence) for each of
/// [`LOCAL_BINDINGS`], whatever the sender said of them. `local` is what
/// this node holds now, `None` for a channel new to it.
pub fn merged_bindings(local: Option<&str>, sent: &str) -> String {
    let parse = |text: &str| -> serde_json::Map<String, Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        }
    };
    let mine = local.map(parse).unwrap_or_default();
    let mut merged = parse(sent);
    for key in LOCAL_BINDINGS {
        match mine.get(*key) {
            Some(value) => merged.insert((*key).to_string(), value.clone()),
            None => merged.remove(*key),
        };
    }
    Value::Object(merged).to_string()
}

fn store_handoff(store: &Store, self_id: &str, h: &ChannelHandoff) -> bool {
    let existing = store.channel_get(&h.name).ok().flatten();
    let ring = match &existing {
        Some(existing) => match Keyring::from_bytes(&existing.keyring) {
            Ok(mine) => Keyring::merge(&mine, &h.keyring),
            Err(_) => h.keyring.clone(),
        },
        None => h.keyring.clone(),
    };
    // A channel whose shared bindings are a signed record keeps them: only
    // a newer record changes them (`crate::channel_settings`).
    let bindings = match (&existing, crate::channel_settings::governed(store, &h.name)) {
        (Some(row), true) => row.bindings_json.clone(),
        _ => merged_bindings(
            existing.as_ref().map(|row| row.bindings_json.as_str()),
            &h.bindings_json,
        ),
    };
    if store
        .channel_put(&h.name, &ring.to_bytes(), &bindings)
        .is_ok()
    {
        let _ = store.node_channel_add(self_id, &h.name);
        true
    } else {
        false
    }
}

/// Merge handed-off keyrings into the channel table while enrolling, before
/// this node has any record of who is in which channel; returns how many
/// channels this node now holds keys for from this handoff. The bindings
/// this node keeps for itself are not taken from it ([`merged_bindings`]).
pub fn apply_key_handoff(store: &Store, self_id: &str, channels: &[ChannelHandoff]) -> usize {
    channels
        .iter()
        .filter(|h| store_handoff(store, self_id, h))
        .count()
}

/// What a peer's handoff came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HandoffOutcome {
    /// Channels whose keys and shared bindings were taken.
    pub applied: Vec<String>,
    /// Channels the sender is not a member of by this node's records, left
    /// as they were.
    pub refused: Vec<String>,
}

/// Merge a running peer's handoff: only for channels `sender` (the frame's
/// verified sender) is a member of by this node's own record of the mesh.
/// A key from anyone else could add an epoch this node would then seal the
/// channel's frames under, and bindings from anyone else could rewrite the
/// channel's shared settings here. The bindings this node keeps for itself
/// are never taken from a handoff ([`merged_bindings`]).
pub fn apply_peer_key_handoff(
    store: &Store,
    self_id: &str,
    sender: &str,
    channels: &[ChannelHandoff],
) -> HandoffOutcome {
    let mut outcome = HandoffOutcome::default();
    for h in channels {
        let member = store
            .nodes_in_channel(&h.name)
            .is_ok_and(|members| members.iter().any(|m| m == sender));
        if !member {
            outcome.refused.push(h.name.clone());
        } else if store_handoff(store, self_id, h) {
            outcome.applied.push(h.name.clone());
        }
    }
    outcome
}

/// What `tracon enroll` reports as it goes.
pub trait Progress: Sync {
    fn say(&self, line: &str);
}

/// Join a hub: announce this node's keys under the invitation code, then wait
/// for the inviter to admit it and hand off keys. Blocks up to `timeout`.
#[allow(clippy::too_many_arguments)]
pub async fn accept(
    store: Arc<Store>,
    identity: &Identity,
    hub_url: &str,
    code: &str,
    name: &str,
    facts: &str,
    timeout: Duration,
    progress: &dyn Progress,
) -> Result<Vec<String>, EnrollError> {
    let hub_url = hub_url.trim_end_matches('/');
    let req = EnrollRequest::signed(identity, name, facts);
    let client = reqwest::Client::new();
    let mut post = client.post(format!("{hub_url}/v0/enroll/{code}"));
    for (k, v) in super::hub_headers::extra() {
        post = post.header(k, v);
    }
    let res = post
        .json(&req)
        .send()
        .await
        .map_err(|e| EnrollError::Transport(super::client::error_chain(&e)))?;
    if !res.status().is_success() {
        return Err(EnrollError::Refused {
            status: res.status().as_u16(),
            body: res.text().await.unwrap_or_default(),
        });
    }
    // The hub names the node that opened the invitation. This node has no
    // record of the mesh yet, so that is the one sender it can take keys
    // from: the operator compares its fingerprint with the one the inviter
    // printed, as the inviter compares this node's.
    let filled: Value = res.json().await.unwrap_or(Value::Null);
    let inviter = filled["inviter"]
        .as_str()
        .filter(|id| key32(id).is_some())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| {
            EnrollError::Local(
                "the hub did not say which node opened the invitation, so there is no \
                 inviter to take keys from; update the hub and run tracon enroll again"
                    .into(),
            )
        })?;
    progress.say(&format!(
        "sent; this node's fingerprint is {} — confirm it on the inviting node",
        proto::enroll::fingerprint(&identity.verifying_key().to_bytes())
    ));
    progress.say(&format!(
        "the inviting node's fingerprint is {} — confirm it matches what it printed; \
         keys are taken from that node alone",
        fingerprint_hex(&inviter).unwrap_or_default()
    ));

    // Wait for admission, then for the direct handoff on @mesh. Nothing here
    // needs a channel key: handoffs are sealed to this identity.
    let deadline = tokio::time::Instant::now() + timeout;
    let mut announced = false;
    let mut cursor: u64 = 0;
    let mut got: Vec<String> = Vec::new();
    loop {
        if tokio::time::Instant::now() > deadline {
            return Err(EnrollError::Local(
                "timed out waiting to be admitted; run tracon enroll again with a fresh invitation"
                    .into(),
            ));
        }
        let path = format!("/v0/frames?channel=@mesh&after={cursor}&limit=200");
        match send(identity, hub_url, "GET", &path, None).await {
            Ok((403, _)) | Ok((401, _)) => {}
            Ok((410, body)) => {
                let oldest = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v["oldest"].as_u64())
                    .unwrap_or(cursor + 1);
                cursor = oldest.saturating_sub(1);
                continue;
            }
            Ok((st, text)) => {
                let page = ok(st, text)?;
                if !announced {
                    progress.say("admitted; waiting for channel keys");
                    announced = true;
                }
                for item in page["frames"].as_array().cloned().unwrap_or_default() {
                    if let Some(seq) = item["seq"].as_u64() {
                        cursor = seq;
                    }
                    let Ok(env) = serde_json::from_value::<Envelope>(item["envelope"].clone())
                    else {
                        continue;
                    };
                    let Ok(sender_key) = env.verify() else {
                        continue;
                    };
                    if !env.is_direct() {
                        continue;
                    }
                    let sender = hex::encode(sender_key);
                    if sender != inviter {
                        // Anyone else's handoff waits for the running node,
                        // which judges it by its records of the mesh; it is
                        // not marked seen here so that it still can.
                        if env.recipient.as_deref() == Some(identity.node_id().as_str()) {
                            progress.say(&format!(
                                "ignored a handoff from {}: only the inviting node's is taken while enrolling",
                                short_id(&sender)
                            ));
                        }
                        continue;
                    }
                    let _ = store.seen_insert(&env.id, now_ms());
                    match env.open_direct(identity) {
                        Ok(Payload::KeyHandoff { channels }) => {
                            apply_key_handoff(&store, &identity.node_id(), &channels);
                            got.extend(channels.iter().map(|c| c.name.clone()));
                            progress.say(&format!(
                                "keys received for {}",
                                channels
                                    .iter()
                                    .map(|c| c.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                        Ok(Payload::CredentialHandoff { credentials }) => {
                            let key = identity.credential_store_key();
                            match crate::broker::Broker::load(&key) {
                                Ok(mut b) => {
                                    let n = b
                                        .apply_handoff(&identity.node_id(), &sender, &credentials)
                                        .len();
                                    if n > 0 {
                                        if let Err(e) = b.save(&key) {
                                            progress
                                                .say(&format!("credential store not written: {e}"));
                                        } else {
                                            progress.say(&format!(
                                                "{n} credential{} received",
                                                if n == 1 { "" } else { "s" }
                                            ));
                                        }
                                    }
                                }
                                Err(e) => {
                                    progress.say(&format!("credential store not opened: {e}"))
                                }
                            }
                        }
                        Ok(Payload::PolicyBundle {
                            toml,
                            sig_hex,
                            pubkey_hex,
                            rollout_id,
                            bundle_sha256,
                        }) => {
                            if rollout_id.is_some() != bundle_sha256.is_some()
                                || bundle_sha256.as_deref().is_some_and(|expected| {
                                    crate::policy::bundle::sha256(&toml) != expected
                                })
                            {
                                progress
                                    .say("policy bundle refused: rollout metadata does not match");
                                continue;
                            }
                            match crate::policy::bundle::offer(&toml, &pubkey_hex) {
                                crate::policy::bundle::Offer::Install => {}
                                crate::policy::bundle::Offer::AlreadyInstalled => {
                                    progress.say("policy bundle already installed");
                                    continue;
                                }
                                crate::policy::bundle::Offer::Refuse(why) => {
                                    progress.say(&format!("policy bundle refused: {why}"));
                                    continue;
                                }
                            }
                            match crate::policy::bundle::install(&toml, &sig_hex, &pubkey_hex, true)
                            {
                                Ok(p) => {
                                    if let Err(error) = store.record_policy_installation(
                                        &crate::policy::bundle::sha256(&toml),
                                        Some(&sender),
                                        rollout_id.as_deref(),
                                    ) {
                                        progress.say(&format!(
                                            "policy installed but source could not be recorded: {error}"
                                        ));
                                    } else {
                                        progress.say(&format!(
                                            "policy bundle installed ({} rules)",
                                            p.rules.len()
                                        ));
                                    }
                                }
                                Err(e) => progress.say(&format!("policy bundle refused: {e}")),
                            }
                        }
                        _ => {}
                    }
                }
                let _ = store.cursor_set(MESH_CHANNEL, cursor);
                if got.iter().any(|c| c == MESH_CHANNEL) {
                    return Ok(got);
                }
                // A full page means the backlog is still ahead of the cursor,
                // so read the next one now. This starts at seq 0 and @mesh
                // carries every node's traffic, which puts tens of thousands
                // of frames between here and a handoff that is always at the
                // head; at one page per poll interval a months-old mesh
                // spends the whole deadline crawling to it. Seeking to the
                // head instead would race the handoff, which is posted
                // before the first poll this node is a member for.
                if page["next"].is_u64() {
                    continue;
                }
            }
            Err(EnrollError::Transport(e)) => {
                progress.say(&format!("hub unreachable, retrying: {e}"))
            }
            Err(e) => return Err(e),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// A QR of the invitation URL as terminal text; `None` if it does not fit.
pub fn qr_text(url: &str) -> Option<String> {
    use qrcode::render::unicode;
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    Some(code.render::<unicode::Dense1x2>().quiet_zone(true).build())
}

/// A QR of the invitation URL as inline SVG, for the interface.
pub fn qr_svg(url: &str) -> Option<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    Some(
        code.render::<svg::Color>()
            .min_dimensions(132, 132)
            .dark_color(svg::Color("#000000"))
            .light_color(svg::Color("#ffffff"))
            .build(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NodeRow;

    fn node(id: &str, name: &str, is_self: bool) -> NodeRow {
        let mut row = NodeRow::from_json(&json!({ "id": id, "name": name })).unwrap();
        row.is_self = i64::from(is_self);
        row
    }

    fn member(identity: &Identity, name: &str, role: Option<&str>) -> Value {
        json!({
            "node_id": identity.node_id(),
            "x25519_pub": identity.x25519_hex(),
            "binding_sig": proto::enroll::sign_binding(identity),
            "name": name,
            "role": role,
        })
    }

    #[test]
    fn a_push_targets_every_peer_and_never_the_hub_or_this_node() {
        let me = Identity::from_seed(&[1; 32]);
        let peer = Identity::from_seed(&[2; 32]);
        let stranger = Identity::from_seed(&[3; 32]);
        let hub = Identity::from_seed(&[4; 32]);
        let unsigned = Identity::from_seed(&[5; 32]);
        let mut forged = member(&unsigned, "forged", None);
        forged["binding_sig"] = json!("00");
        let members = Ok(vec![
            member(&me, "me", None),
            member(&peer, "peer", None),
            member(&stranger, "stranger", None),
            member(&hub, "hub", Some("hub")),
            forged,
        ]);
        let gone = "f".repeat(64);
        let nodes = vec![
            node(&me.node_id(), "me", true),
            node(&peer.node_id(), "mac", false),
            node(&gone, "", false),
        ];

        let targets = policy_push_targets(&me.node_id(), &nodes, &members);
        let named: Vec<(&str, bool)> = targets
            .iter()
            .map(|t| (t.name.as_str(), t.key.is_ok()))
            .collect();
        // The forged member is no node of ours, and a node the hub no longer
        // has has left the mesh, so neither is listed.
        assert_eq!(named, vec![("mac", true), ("stranger", true)]);
    }

    #[test]
    fn a_push_with_no_member_list_still_lists_every_known_peer_as_not_queued() {
        let me = Identity::from_seed(&[1; 32]);
        let nodes = vec![node("peer", "mac", false)];
        let targets = policy_push_targets(&me.node_id(), &nodes, &Err("hub unreachable".into()));
        assert_eq!(targets.len(), 1);
        assert_eq!(
            targets[0].key.as_ref().err().map(String::as_str),
            Some("hub unreachable")
        );
    }

    #[tokio::test]
    async fn a_push_keeps_going_past_a_failed_post_and_reports_it() {
        let key = x25519_dalek::PublicKey::from([9; 32]);
        let target = |id: &str, key: Result<x25519_dalek::PublicKey, String>| PolicyPushTarget {
            node_id: id.into(),
            name: id.into(),
            key,
        };
        let targets = vec![
            target("a", Ok(key)),
            target("b", Err("no key".into())),
            target("c", Ok(key)),
        ];
        let mut posted = Vec::new();
        let outcomes = post_each(targets, |id, _| {
            posted.push(id.clone());
            async move {
                if id == "a" {
                    Err("hub refused (500)".to_string())
                } else {
                    Ok(())
                }
            }
        })
        .await;
        assert_eq!(posted, vec!["a", "c"]);
        let queued: Vec<_> = outcomes.iter().map(|o| o.queued.clone()).collect();
        assert_eq!(
            queued,
            vec![
                Err("hub refused (500)".to_string()),
                Err("no key".to_string()),
                Ok(())
            ]
        );
        let push = PolicyPush {
            rollout_id: "r".into(),
            targets: outcomes,
        };
        assert!(!push.all_queued());
    }
}
