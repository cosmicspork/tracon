//! The invitations this node has open, kept in the store (#1653).
//!
//! An invitation and the answer taken from the hub for it are the inviting
//! node's, durably: the hub's slot is fetch-and-delete, so an answer kept
//! only in memory was lost on a restart. While one is open and unanswered,
//! the node polls the hub for it ([`crate::mesh::client::MeshClient`]'s
//! invitation loop), not the page that opened it. Once a joining node
//! answers, a card for the mesh is raised (`crate::mesh_cards`): any listed
//! member shows it and may answer it, and the admission runs only here,
//! where the invitation's slot and answer live. It lapses when the joining
//! node stops waiting.

use proto::enroll::EnrollRequest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mesh_cards::MESH_ADMIT_TOOL;
use crate::store::Store;

/// Where each invitation is kept, by code.
const PREFIX: &str = "invitation:";

/// How long a joining node waits to be admitted after it answers
/// (`enroll::accept`'s wait in `start_enroll` and `tracon enroll`).
pub const JOIN_WAIT_MS: i64 = 600_000;

/// Taken off that wait, so the card closes before the joining node gives
/// up rather than after.
const MARGIN_MS: i64 = 30_000;

/// How long a settled invitation stays listed.
const KEEP_SETTLED_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub const WAITING: &str = "waiting";
pub const RECEIVED: &str = "received";
pub const ADMITTED: &str = "admitted";
pub const REJECTED: &str = "rejected";
pub const CANCELLED: &str = "cancelled";
pub const EXPIRED: &str = "expired";

/// One invitation as this node keeps it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Kept {
    pub code: String,
    pub url: String,
    /// What admitting hands over, `@mesh` first.
    pub channels: Vec<String>,
    /// When the hub's slot lapses, in seconds since the epoch.
    pub expires_at: u64,
    pub created_ms: i64,
    pub state: String,
    /// The joining node's answer, once taken from the hub.
    #[serde(default)]
    pub received: Option<EnrollRequest>,
    #[serde(default)]
    pub received_ms: Option<i64>,
    /// The card raised for the answer.
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub settled_ms: Option<i64>,
}

impl Kept {
    /// A new invitation, as the hub opened it.
    pub fn opened(invite: &crate::mesh::enroll::Invite, now: i64) -> Self {
        Self {
            code: invite.code.clone(),
            url: invite.url.clone(),
            channels: invite.channels.clone(),
            expires_at: invite.expires_at,
            created_ms: now,
            state: WAITING.into(),
            received: None,
            received_ms: None,
            card: None,
            settled_ms: None,
        }
    }

    /// When the joining node stops waiting, once it answered.
    pub fn deadline_ms(&self) -> Option<i64> {
        self.received_ms.map(|at| at + JOIN_WAIT_MS - MARGIN_MS)
    }

    /// Its state at `now`: an open one past its slot's lapse, or an answered
    /// one past the joining node's wait, is expired.
    pub fn state_at(&self, now: i64) -> &str {
        match self.state.as_str() {
            WAITING if now >= (self.expires_at as i64).saturating_mul(1000) => EXPIRED,
            RECEIVED if self.deadline_ms().is_some_and(|d| now >= d) => EXPIRED,
            state => state,
        }
    }

    /// Whether it may still be admitted at `now`.
    pub fn admissible(&self, now: i64) -> bool {
        self.state_at(now) == RECEIVED
    }

    /// The code as shown to a human: `7KQ4 M2XA`.
    pub fn display_code(&self) -> String {
        match self.code.len() >= 8 {
            true => format!("{} {}", &self.code[..4], &self.code[4..]),
            false => self.code.clone(),
        }
    }

    /// How the interface lists it.
    pub fn view(&self, own_node_id: &str, now: i64) -> Value {
        json!({
            "code": self.code,
            "display_code": self.display_code(),
            "url": self.url,
            "qr_svg": crate::mesh::enroll::qr_svg(&self.url),
            "channels": self.channels,
            "expires_at": self.expires_at,
            "created_ms": self.created_ms,
            "state": self.state_at(now),
            "received": self.received,
            "received_ms": self.received_ms,
            "received_fingerprint": self
                .received
                .as_ref()
                .and_then(|r| proto::enroll::fingerprint_hex(&r.node_id)),
            "deadline_ms": self.deadline_ms(),
            "own_fingerprint": proto::enroll::fingerprint_hex(own_node_id),
            "card": self.card,
        })
    }
}

fn key(code: &str) -> String {
    format!("{PREFIX}{code}")
}

/// Keep `kept`, replacing what was kept under its code.
pub fn put(store: &Store, kept: &Kept) -> anyhow::Result<()> {
    store.kv_put(&key(&kept.code), &serde_json::to_string(kept)?)?;
    Ok(())
}

/// The invitation kept under `code`.
pub fn get(store: &Store, code: &str) -> Option<Kept> {
    serde_json::from_str(&store.kv_get(&key(code)).ok().flatten()?).ok()
}

/// Every invitation kept, newest first. Settled ones past
/// [`KEEP_SETTLED_MS`] are forgotten as they are read.
pub fn list(store: &Store, now: i64) -> Vec<Kept> {
    let mut out = Vec::new();
    for (k, value, _) in store.kv_with_prefix(PREFIX).unwrap_or_default() {
        let Ok(kept) = serde_json::from_str::<Kept>(&value) else {
            let _ = store.kv_delete(&k);
            continue;
        };
        let settled_at = kept.settled_ms.or_else(|| match kept.state_at(now) {
            EXPIRED => Some(
                kept.deadline_ms()
                    .unwrap_or((kept.expires_at as i64).saturating_mul(1000)),
            ),
            _ => None,
        });
        if settled_at.is_some_and(|at| now - at > KEEP_SETTLED_MS) {
            let _ = store.kv_delete(&k);
            continue;
        }
        out.push(kept);
    }
    out.sort_by_key(|k| std::cmp::Reverse(k.created_ms));
    out
}

/// The invitations still waiting for a joining node at `now`: the ones the
/// node polls the hub for.
pub fn unanswered(store: &Store, now: i64) -> Vec<Kept> {
    list(store, now)
        .into_iter()
        .filter(|k| k.state_at(now) == WAITING)
        .collect()
}

/// Settle `code` as `state` (admitted, rejected, cancelled), and withdraw
/// its card if it still waits, with `why`. The kept invitation, if any.
pub fn settle(store: &Store, code: &str, state: &str, why: &str, now: i64) -> Option<Kept> {
    let mut kept = get(store, code)?;
    kept.state = state.into();
    kept.settled_ms = Some(now);
    if let Some(card) = &kept.card {
        let _ = store.withdraw_approval(card, why);
    }
    let _ = put(store, &kept);
    Some(kept)
}

/// Take the joining node's answer for `code`: keep it, and raise the card
/// for the mesh. The card, when one was raised.
pub fn take_answer(
    store: &Store,
    self_id: &str,
    code: &str,
    request: EnrollRequest,
    now: i64,
) -> anyhow::Result<Option<crate::store::approvals::ApprovalRow>> {
    let Some(mut kept) = get(store, code) else {
        return Ok(None);
    };
    kept.received = Some(request);
    kept.received_ms = Some(now);
    kept.state = RECEIVED.into();
    let card = raise(store, self_id, &kept)?;
    kept.card = card.as_ref().map(|c| c.id.clone()).or(kept.card);
    put(store, &kept)?;
    Ok(card)
}

/// The card for an answered invitation: what the joining node said of
/// itself, both fingerprints, the channels it will be handed and the
/// deadline, to compare with what the joining node printed.
fn raise(
    store: &Store,
    self_id: &str,
    kept: &Kept,
) -> anyhow::Result<Option<crate::store::approvals::ApprovalRow>> {
    let (Some(request), Some(deadline)) = (&kept.received, kept.deadline_ms()) else {
        return Ok(None);
    };
    let clean = |text: &str, max: usize| -> String {
        crate::mesh::admin::without_hidden(text)
            .chars()
            .take(max)
            .collect()
    };
    let name = clean(&request.name, 64);
    let fingerprint = proto::enroll::fingerprint_hex(&request.node_id);
    let shared: Vec<&String> = kept
        .channels
        .iter()
        .filter(|c| c.as_str() != proto::frame::MESH_CHANNEL)
        .collect();
    let title = format!(
        "{} answered invitation {}",
        if name.is_empty() { "A node" } else { &name },
        kept.display_code()
    );
    crate::mesh_cards::raise(
        store,
        crate::mesh_cards::Raise {
            node_id: self_id,
            tool: MESH_ADMIT_TOOL,
            request_key: &format!("invitation:{}:{}", kept.code, request.node_id),
            title,
            arguments: json!({
                "code": kept.code,
                "display_code": kept.display_code(),
                "node_id": request.node_id,
                "name": name,
                "facts": clean(&request.facts, 120),
                "fingerprint": fingerprint,
                "own_fingerprint": proto::enroll::fingerprint_hex(self_id),
                "channels": shared,
                "deadline_ms": deadline,
            }),
            expires_ms: deadline,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(state: &str) -> Kept {
        Kept {
            code: "7KQ4M2XA".into(),
            url: "https://hub/#enroll=7KQ4M2XA".into(),
            channels: vec!["@mesh".into(), "work".into()],
            expires_at: 1_000,
            created_ms: 0,
            state: state.into(),
            received: None,
            received_ms: None,
            card: None,
            settled_ms: None,
        }
    }

    fn request() -> EnrollRequest {
        EnrollRequest {
            node_id: "a".repeat(64),
            x25519_pub: "b".repeat(64),
            name: "garage\u{202e}-nuc".into(),
            contract: 1,
            facts: "x86_64 linux".into(),
            binding_sig: String::new(),
        }
    }

    #[test]
    fn an_answer_expires_when_the_joining_node_stops_waiting() {
        let mut k = kept(RECEIVED);
        k.received_ms = Some(10_000);
        assert_eq!(k.deadline_ms(), Some(10_000 + JOIN_WAIT_MS - MARGIN_MS));
        assert_eq!(k.state_at(10_000), RECEIVED);
        assert!(k.admissible(10_000));
        assert_eq!(k.state_at(10_000 + JOIN_WAIT_MS - MARGIN_MS), EXPIRED);
        // Unanswered, it lapses with the hub's slot.
        assert_eq!(kept(WAITING).state_at(999_999), WAITING);
        assert_eq!(kept(WAITING).state_at(1_000_000), EXPIRED);
        assert_eq!(kept(ADMITTED).state_at(i64::MAX), ADMITTED);
    }

    #[test]
    fn an_answer_is_kept_and_raises_one_card_for_the_mesh() {
        let store = Store::open_in_memory().unwrap();
        put(&store, &kept(WAITING)).unwrap();
        assert_eq!(unanswered(&store, 0).len(), 1);
        let card = take_answer(&store, &"c".repeat(64), "7KQ4M2XA", request(), 5)
            .unwrap()
            .expect("a card");
        assert_eq!(card.channel, proto::frame::MESH_CHANNEL);
        assert_eq!(card.expires_ms, 5 + JOIN_WAIT_MS - MARGIN_MS);
        let args: Value = serde_json::from_str(&card.arguments).unwrap();
        assert_eq!(args["name"], "garage-nuc", "a name is cleaned");
        assert_eq!(args["channels"], json!(["work"]));
        let again = get(&store, "7KQ4M2XA").unwrap();
        assert_eq!(again.state, RECEIVED);
        assert_eq!(again.card.as_deref(), Some(card.id.as_str()));
        assert!(unanswered(&store, 6).is_empty());
        // Cancelled from the page: the card leaves with it.
        settle(&store, "7KQ4M2XA", CANCELLED, "cancelled", 7).unwrap();
        assert_eq!(
            store.get_approval(&card.id).unwrap().unwrap().state,
            "withdrawn"
        );
    }
}
