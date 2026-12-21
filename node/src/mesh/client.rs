//! The hub client. Everything outbound goes through a durable outbox and is
//! drained in order; everything inbound is pulled by cursor per channel. The
//! hub's SSE stream is only a hint to pull sooner. A hub outage therefore
//! costs latency, never state.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use parking_lot::RwLock;
use proto::frame::{Envelope, Payload, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::Identity;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch, Notify};

use super::mirror::{Applied, Mirror};
use super::{enroll, frames, HubState, MeshState};
use crate::config::Config;
use crate::store::{now_ms, NodeRow, Store};
use crate::stream::{Bus, Frame};

/// How long an unchanged snapshot goes without being sent again. A peer that
/// fell behind retention, or missed one, has a copy within this long.
pub const SNAPSHOT_REFRESH_MS: i64 = 60 * 60 * 1000;

/// What [`MeshClient::send_snapshots`] last sent on a channel.
struct SentSnapshot {
    hash: [u8; 32],
    sent_ms: i64,
    /// The channel's other members it went to, sorted.
    others: Vec<String>,
}

const OUTBOX_BATCH: i64 = 50;
const PULL_LIMIT: usize = 200;
const SEEN_RETENTION_MS: i64 = 30 * 86_400_000;
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// How often an unanswered invitation is asked after at the hub (#1653).
const INVITATION_POLL: Duration = Duration::from_secs(3);

/// How long a reachable peer may go without confirming a queued policy bundle
/// or credential revoke before it is queued again: long enough for a pull and
/// a receipt, and what catches a frame the hub pruned or lost.
/// kv key prefix: when this node last queued its key rotations to a member.
const ROTATION_SENT_PREFIX: &str = "operator_key_rotation_sent:";
/// kv key prefix: a pin a member offered this node, keyed by that member,
/// waiting for this node's operator.
pub const PIN_OFFER_PREFIX: &str = "policy_pin_offer:";
pub const RESEND_AFTER: Duration = Duration::from_secs(30 * 60);

/// Whether a delivery to one peer is due again, from its durable record:
/// one never queued always is; one queued and unconfirmed is once the peer is
/// reachable and `resend_after` has passed since it was queued. Anything else
/// (confirmed, refused by the receiver, or superseded) is not.
pub fn redelivery_due(
    status: &str,
    last_sent_ms: Option<i64>,
    reachable: bool,
    now: i64,
    resend_after: Duration,
) -> bool {
    match status {
        "pending" | "offline" => true,
        "sent" => {
            reachable && last_sent_ms.is_none_or(|at| now - at > resend_after.as_millis() as i64)
        }
        _ => false,
    }
}

/// What opening and applying one verified envelope came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    /// Local state changed.
    Applied,
    /// Nothing changed: a duplicate, a refusal, or a payload for someone else.
    Ignored,
    /// Its channel key is not here yet; parked for a later replay.
    Held,
}

impl From<bool> for Opened {
    fn from(applied: bool) -> Self {
        if applied {
            Opened::Applied
        } else {
            Opened::Ignored
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HubError {
    #[error("hub unreachable: {0}")]
    Transport(String),
    #[error("hub refused ({status}): {body}")]
    Refused { status: u16, body: String },
    #[error("{0}")]
    Local(String),
}

impl HubError {
    /// The hub could not be reached or failed in itself. A hub that answered
    /// and said no is up, and a local error says nothing about it either way.
    pub fn is_unreachable(&self) -> bool {
        matches!(
            self,
            HubError::Transport(_)
                | HubError::Refused {
                    status: 500..=599,
                    ..
                }
        )
    }
}

/// Told the names of the credentials a handoff stored.
pub type OnHandoff = Box<dyn Fn(&[String]) + Send + Sync>;

/// Asked whether this node's copy of a credential, by name, is one it can
/// hand a peer that asked for it: not one known to be dead here.
pub type Vouch = Box<dyn Fn(&str) -> bool + Send + Sync>;

pub struct MeshClient {
    identity: Arc<Identity>,
    /// The hub dialled now. It changes at runtime only when the hub says the
    /// mesh moved, under a notice the pinned operator key signed.
    hub_url: RwLock<String>,
    /// The last move notice refused, so one is said once.
    refused_move: Mutex<Option<String>>,
    /// While this node itself moves the mesh home, the notice the old hub
    /// hands out does not switch it early.
    moving: std::sync::atomic::AtomicBool,
    pub(super) store: Arc<Store>,
    pub(super) bus: Bus,
    /// A handle to ourselves for tasks spawned from `&self` paths.
    pub(super) weak: std::sync::Weak<MeshClient>,
    pub(super) cfg: Arc<Config>,
    pub(super) http: reqwest::Client,
    state: watch::Sender<MeshState>,
    mirror: Mirror,
    /// Wakes the pull loop (a poke, or a local reason to check).
    pull_wake: Notify,
    /// Wakes the outbox drain (a frame was queued).
    drain_wake: Notify,
    delivered: AtomicUsize,
    undecryptable: AtomicU64,
    /// Set by a test to stall the outbox, as a hub slow to take this node's
    /// posts would, while its hellos still go out.
    outbox_stalled: std::sync::atomic::AtomicBool,
    /// Peer node id → X25519 public key hex, from the member list and hellos.
    peers: Mutex<HashMap<String, String>>,
    policy: Arc<RwLock<crate::policy::Policy>>,
    /// Invitations this node has open, by code.
    /// Commands this node sent and is waiting on, by command id.
    pub(super) pending: Mutex<HashMap<String, tokio::sync::oneshot::Sender<Result<Value, String>>>>,
    /// Commands this node stopped waiting on, by command id, so an answer
    /// that arrives after all is reconciled rather than dropped.
    pub(super) late: Mutex<HashMap<String, super::forward::Late>>,
    /// Who runs commands addressed to this node. Set once the session manager
    /// exists; until then commands are answered with an error.
    pub(super) executor: std::sync::OnceLock<Arc<dyn super::forward::CommandExecutor>>,
    /// The credential store a handoff writes into. Set once the broker
    /// exists; a handoff arriving before then is dropped and logged.
    broker: std::sync::OnceLock<(crate::broker::SharedBroker, std::path::PathBuf)>,
    /// Told the names of the credentials a handoff stored, so what the node
    /// publishes about its providers follows.
    on_handoff: std::sync::OnceLock<OnHandoff>,
    /// Told the names of the credentials a peer's revoke dropped, for the
    /// same reason.
    on_revoke: std::sync::OnceLock<OnHandoff>,
    /// Whether a copy asked for may be handed over ([`Vouch`]). Unset, any
    /// newer copy is.
    vouch: std::sync::OnceLock<Vouch>,
    /// When the member list was last read again for a sender's refused key
    /// handoff, by sender: at most once a minute each, so a peer sending
    /// handoffs for channels it is not in cannot make this node ask the hub
    /// on every frame.
    handoff_refresh: Mutex<HashMap<String, i64>>,
    /// Peers' reviews being read again from their owner because its listing
    /// left them out, by when each may be asked again: once however many
    /// listings arrive meanwhile, and not on every listing while the owner
    /// cannot be reached.
    rereading: Mutex<HashMap<String, i64>>,
    /// Owners asked again for their listing on a channel (`owner/channel`),
    /// by when each may be asked again: once per return, not once per
    /// trigger when several fire together.
    relisting: Mutex<HashMap<String, i64>>,
    /// Per channel, the snapshot last sent: its hash, when, and to which other
    /// members. A snapshot goes out again only when one of those changed or
    /// [`SNAPSHOT_REFRESH_MS`] has passed.
    snapshots_sent: Mutex<HashMap<String, SentSnapshot>>,
    /// The last repository proposals sent to the key's holders: their hash,
    /// and when.
    proposals_sent: Mutex<Option<([u8; 32], i64)>>,
    /// What this node last proposed of the channels' settings, and when.
    setting_proposals_sent: Mutex<Option<([u8; 32], i64)>>,
    /// The pending repository edits this node last sent, and when.
    edits_sent: Mutex<Option<([u8; 32], i64)>>,
    /// Peers watching this node's reviews, and this node watching peers'.
    watches: Arc<super::review_events::Watches>,
    /// What each channel was last told of this node's reviews, by id: the
    /// next events are what changed since.
    review_sent: Mutex<HashMap<String, super::review_events::ReviewMeta>>,
    /// Watched reviews of this node's whose detail may have changed, waiting
    /// to be pushed; `push_wake` says there are some.
    review_dirty: Mutex<std::collections::HashSet<String>>,
    push_wake: Notify,
    /// Peer node id → whether the hub last listed it connected (holding an
    /// events stream). The hub's word is the only presence there is: a
    /// peer's own frames never mark it reachable.
    hub_presence: Mutex<HashMap<String, bool>>,
    /// Wakes the member refresh (the hub poked `members` or `sync`).
    members_wake: Notify,
    invitations_wake: Notify,
    /// The last hello sent: a hash of what it said, and when.
    hello_sent: Mutex<Option<(u64, i64)>>,
}

/// How often a refused handoff from one sender may have the member list read
/// again.
const HANDOFF_REFRESH_MS: i64 = 60_000;
/// How long an unlisted review the owner could not be read for waits before
/// the next listing asks again.
const REREAD_BACKOFF_MS: i64 = 5 * 60_000;
/// How long after asking an owner for its listing on a channel it is not
/// asked again.
const RELIST_BACKOFF_MS: i64 = 60_000;
/// How many of an owner's reviews held gone here but never confirmed gone
/// one listing starts reading again, so a peer with a long history of them
/// is repaired over several listings rather than all at once.
const GONE_REREADS_PER_LISTING: usize = 8;
/// An unchanged hello is said again this often, so a peer that missed one
/// (pruned past retention, say) still learns this node's state.
const HELLO_REFRESH_MS: i64 = 30 * 60_000;

impl MeshClient {
    pub fn new(
        identity: Identity,
        hub_url: &str,
        store: Arc<Store>,
        bus: Bus,
        cfg: Arc<Config>,
        policy: Arc<RwLock<crate::policy::Policy>>,
    ) -> Arc<Self> {
        let hub_url = hub_url.trim_end_matches('/').to_string();
        let self_id = identity.node_id();
        let (state, _) = watch::channel(MeshState {
            hub: HubState::Unreachable { since_ms: now_ms() },
            hub_url: Some(hub_url.clone()),
            node_id: self_id.clone(),
            fingerprint: proto::enroll::fingerprint_hex(&self_id),
            ..Default::default()
        });
        // What peers hold of this node's reviews from before a restart: the
        // events start from here, and a peer that missed some resyncs from a
        // snapshot.
        let review_sent = store
            .mirrored_reviews()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.node_id == self_id)
            .map(|r| {
                (
                    r.id.clone(),
                    super::review_events::ReviewMeta::of(&r, Vec::new()),
                )
            })
            .collect();
        Arc::new_cyclic(|weak| Self {
            weak: weak.clone(),
            identity: Arc::new(identity),
            hub_url: RwLock::new(hub_url),
            store: store.clone(),
            bus: bus.clone(),
            cfg,
            refused_move: Mutex::new(None),
            moving: std::sync::atomic::AtomicBool::new(false),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                // A pooled connection idle longer than a proxy in front of
                // the hub keeps it is closed under the next request, which
                // then fails as if the hub were down. Pulls run every
                // `poll_secs`, so connections are reused within a burst and
                // rarely across the idle gap between them.
                .pool_idle_timeout(HUB_POOL_IDLE)
                .build()
                .expect("http client"),
            state,
            mirror: Mirror {
                store,
                bus,
                self_id,
                deferred: Default::default(),
            },
            pull_wake: Notify::new(),
            drain_wake: Notify::new(),
            delivered: AtomicUsize::new(0),
            undecryptable: AtomicU64::new(0),
            outbox_stalled: std::sync::atomic::AtomicBool::new(false),
            peers: Mutex::new(HashMap::new()),
            policy,
            pending: Mutex::new(HashMap::new()),
            late: Mutex::new(HashMap::new()),
            executor: std::sync::OnceLock::new(),
            broker: std::sync::OnceLock::new(),
            on_handoff: std::sync::OnceLock::new(),
            on_revoke: std::sync::OnceLock::new(),
            vouch: std::sync::OnceLock::new(),
            handoff_refresh: Mutex::new(HashMap::new()),
            rereading: Mutex::new(HashMap::new()),
            relisting: Mutex::new(HashMap::new()),
            snapshots_sent: Mutex::new(HashMap::new()),
            proposals_sent: Mutex::new(None),
            setting_proposals_sent: Mutex::new(None),
            edits_sent: Mutex::new(None),
            watches: Arc::new(super::review_events::Watches::default()),
            review_sent: Mutex::new(review_sent),
            review_dirty: Mutex::new(std::collections::HashSet::new()),
            push_wake: Notify::new(),
            hub_presence: Mutex::new(HashMap::new()),
            members_wake: Notify::new(),
            invitations_wake: Notify::new(),
            hello_sent: Mutex::new(None),
        })
    }

    /// Peers watching this node's reviews, and this node watching peers'.
    pub fn watches(&self) -> &Arc<super::review_events::Watches> {
        &self.watches
    }

    /// Tell each channel what changed about this node's reviews since it was
    /// last told: opened, revised, claimed or let go, closed. Nothing when
    /// nothing changed, however often the queue is republished.
    pub fn send_review_events(&self) {
        use super::review_events::{events, ReviewClosed, ReviewMeta};
        let self_id = self.node_id();
        let Ok(rows) = self.store.mirrored_reviews() else {
            return;
        };
        let now: Vec<ReviewMeta> = rows
            .iter()
            .filter(|r| r.node_id == self_id)
            .map(|r| ReviewMeta::of(r, self.watches.claimers(&r.id)))
            .collect();
        let mut sent = self.review_sent.lock().unwrap();
        let out = events(&sent, &now, |id| {
            self.store
                .get_review(id)
                .ok()
                .flatten()
                .map(|r| ReviewClosed::of(&r))
        });
        for (channel, event) in out {
            if let proto::frame::ReviewEvent::Closed { outcome } = &event {
                if let Some(id) = outcome["id"].as_str() {
                    self.watches.end(id);
                }
            }
            if let Err(e) = self.enqueue(&channel, None, &Payload::Review { event }) {
                tracing::warn!(channel = %channel, error = %e, "review change not queued for the mesh");
            }
        }
        *sent = now.into_iter().map(|m| (m.id.clone(), m)).collect();
    }

    /// Give handoffs somewhere to land.
    /// Put one credential on each channel it is bound to that this node
    /// holds, sealed to the nodes that hold it: what a sign-in, a share or a
    /// renewal sends. One it lists no nodes for is this node's alone.
    pub fn publish_credential(
        &self,
        name: &str,
        credential: &crate::broker::Credential,
    ) -> Result<(), String> {
        if credential.nodes.is_empty() {
            return Ok(());
        }
        let rows = crate::broker::Broker::handoff_rows(&[(name.to_string(), credential.clone())]);
        let mut sent = false;
        let mut failed = None;
        for channel in &credential.channels {
            if channel.starts_with('@') || self.keyring(channel).is_err() {
                continue;
            }
            match self.enqueue(
                channel,
                None,
                &Payload::CredentialRecords {
                    credentials: rows.clone(),
                },
            ) {
                Ok(()) => sent = true,
                Err(error) => failed = Some(error.to_string()),
            }
        }
        match (sent, failed) {
            (_, Some(error)) => Err(error),
            (false, None) => Err(format!(
                "{name} is bound to no channel this node holds, so it reaches no other node"
            )),
            (true, None) => Ok(()),
        }
    }

    /// The credential records this node sends on `channel` beside its
    /// snapshot ([`crate::broker::Broker::records_in`]), with any sign-in
    /// minted for them sealed to disk first. None when that cannot be done.
    fn credential_records_in(&self, channel: &str) -> Vec<serde_json::Value> {
        let Some((broker, path)) = self.broker.get() else {
            return Vec::new();
        };
        let mut held = broker.write().unwrap();
        let mut staged = held.clone();
        let (rows, minted) = staged.records_in(&self.node_id(), channel);
        if !minted.is_empty() {
            if let Err(error) = staged.save_at(path, &self.identity.credential_store_key()) {
                tracing::error!(%error, "credential store could not be written; credentials not sent");
                return Vec::new();
            }
            *held = staged;
        }
        crate::broker::Broker::handoff_rows(&rows)
    }

    pub fn set_broker(&self, broker: crate::broker::SharedBroker, path: std::path::PathBuf) {
        let _ = self.broker.set((broker, path));
    }

    pub fn set_on_handoff(&self, f: OnHandoff) {
        let _ = self.on_handoff.set(f);
    }

    pub fn set_on_revoke(&self, f: OnHandoff) {
        let _ = self.on_revoke.set(f);
    }

    pub fn set_vouch(&self, f: Vouch) {
        let _ = self.vouch.set(f);
    }

    /// A peer whose copy of a shared sign-in is stale asked for the current
    /// one: hand it this node's copy when it is the same sign-in, newer than
    /// the peer's, bound to the peer, and not known to be dead here.
    fn answer_credential_request(&self, sender: &str, name: &str, grant_id: &str, version: u64) {
        let Some((broker, _)) = self.broker.get() else {
            return;
        };
        let copy = broker.read().unwrap().get(name).cloned();
        let Some(copy) = copy.filter(|c| {
            c.grant_id.as_deref() == Some(grant_id)
                && c.grant_version > version
                && c.nodes.iter().any(|node| node == sender)
                && c.expires_ms.is_none_or(|expires| expires > now_ms())
        }) else {
            tracing::info!(from = %sender, credential = %name, version, "credential request: no newer copy here");
            return;
        };
        if self.vouch.get().is_some_and(|vouch| !vouch(name)) {
            tracing::info!(from = %sender, credential = %name, version, "credential request: this copy cannot be renewed either; not handed over");
            return;
        }
        match self.publish_credential(name, &copy) {
            Ok(()) => tracing::info!(
                to = %sender,
                credential = %name,
                from_version = version,
                version = copy.grant_version,
                "credential request answered with the current copy"
            ),
            Err(error) => {
                tracing::warn!(to = %sender, credential = %name, %error, "credential request could not be answered")
            }
        }
    }

    pub fn set_executor(&self, executor: Arc<dyn super::forward::CommandExecutor>) {
        let _ = self.executor.set(executor);
    }

    /// Hand a staged transfer to the executor (a fork's starts there), off
    /// the receive loop: starting a session reads and writes a workspace.
    fn transfer_staged(&self, sender: &str, transfer_id: &str) {
        let Some(executor) = self.executor.get().cloned() else {
            return;
        };
        let sender = sender.to_string();
        let transfer_id = transfer_id.to_string();
        tokio::spawn(async move {
            executor.transfer_staged(&sender, &transfer_id).await;
        });
    }

    /// Is the hub connected and the peer recently heard from?
    pub fn peer_reachable(&self, node_id: &str) -> bool {
        matches!(self.state.borrow().hub, HubState::Connected)
            && self
                .store
                .get_node(node_id)
                .ok()
                .flatten()
                .is_some_and(|n| n.reachable != 0)
    }

    pub fn hub_url(&self) -> String {
        self.hub_url.read().clone()
    }

    /// Dial `url` from now on: the outbox drains there, the next pull and
    /// member refresh go there, and the event stream reconnects to it.
    pub fn switch_hub(&self, url: &str) {
        let url = url.trim_end_matches('/').to_string();
        *self.hub_url.write() = url.clone();
        self.state.send_modify(|s| s.hub_url = Some(url));
        self.pull_wake.notify_one();
        self.drain_wake.notify_one();
        self.members_wake.notify_one();
    }

    /// A hub's response said the mesh moved (`x-tracon-moved`). Followed
    /// only when the operator key this node pins signed the notice: the new
    /// address is written to `node.toml` (`hub_url`) and dialled at once. A
    /// node that is home itself, moved to its own address, dials its own
    /// listener instead.
    /// Hold off following move notices until the guard drops.
    pub fn hold_moves(&self) -> MovesHeld<'_> {
        self.moving.store(true, Ordering::SeqCst);
        MovesHeld(self)
    }

    fn note_moved(&self, headers: &reqwest::header::HeaderMap) {
        if self.moving.load(Ordering::SeqCst) {
            return;
        }
        let Some(text) = headers
            .get(hub::moved::HEADER)
            .and_then(|v| v.to_str().ok())
        else {
            return;
        };
        let Ok(notice) = serde_json::from_str::<hub::moved::Notice>(text) else {
            return;
        };
        let to = notice.to.trim_end_matches('/').to_string();
        let home_here = self.cfg.mesh.home
            && self
                .cfg
                .mesh
                .home_url
                .as_deref()
                .is_some_and(|url| url.trim_end_matches('/') == to);
        let target = if home_here {
            let mut local = self.cfg.mesh.clone();
            local.hub_url = None;
            local.hub()
        } else {
            Some(to.clone())
        };
        let Some(target) = target else { return };
        if target == self.hub_url() {
            return;
        }
        let pinned: Option<[u8; 32]> = crate::policy::bundle::public_identity()
            .ok()
            .and_then(|hex_key| hex::decode(hex_key).ok())
            .and_then(|b| b.try_into().ok());
        let signed = pinned.is_some_and(|key| {
            proto::moved::verifies(&notice.to, notice.issued_ms, &notice.sig_hex, &key)
        });
        if !signed {
            let mut refused = self.refused_move.lock().unwrap();
            if refused.as_deref() != Some(text) {
                *refused = Some(text.to_string());
                tracing::warn!(to = %to, "the hub says the mesh moved, but the operator key this node pins did not sign it; staying");
                self.note_refusal(format!(
                    "the hub says the mesh moved to {to}, unsigned by the pinned operator key; set [mesh] hub_url by hand if it did"
                ));
            }
            return;
        }
        let from = self.hub_url();
        let written = crate::config::update(&self.store, "mesh moved", |_| {
            Ok::<_, crate::config::EditError>(vec![if home_here {
                crate::config::Op::remove(crate::config::KeyPath::keys(&["mesh", "hub_url"]))
            } else {
                crate::config::Op::set(
                    crate::config::KeyPath::keys(&["mesh", "hub_url"]),
                    to.as_str(),
                )
            }])
        });
        if let Err(error) = written {
            tracing::error!(%error, "the mesh moved, but node.toml could not be updated; dialling the new hub until a restart");
        }
        tracing::warn!(%from, to = %target, "the mesh moved; dialling its new home");
        self.switch_hub(&target);
    }

    /// The configuration the client was started with.
    pub fn config(&self) -> &Arc<Config> {
        &self.cfg
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// A peer's sealing key, if known.
    pub fn peer_key(&self, node_id: &str) -> Option<String> {
        self.peers.lock().unwrap().get(node_id).cloned()
    }

    pub fn node_id(&self) -> String {
        self.identity.node_id()
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The identity, shared, for a task that signs hub requests of its own.
    pub fn identity_shared(&self) -> Arc<Identity> {
        self.identity.clone()
    }

    pub fn state(&self) -> watch::Receiver<MeshState> {
        self.state.subscribe()
    }

    pub fn snapshot(&self) -> MeshState {
        let mut s = self.state.borrow().clone();
        s.queued = self.store.outbox_len().unwrap_or(0);
        s.delivered_since_reconnect = self.delivered.load(Ordering::Relaxed);
        s.undecryptable = self.undecryptable.load(Ordering::Relaxed);
        s.held = self.store.held_len().unwrap_or(0);
        s
    }

    /// Start the background loops. Returns the sender the bus should tap.
    pub fn spawn(self: &Arc<Self>) -> mpsc::Sender<Frame> {
        let (tap_tx, tap_rx) = mpsc::channel::<Frame>(1024);
        let c = self.clone();
        tokio::spawn(async move { c.tap_loop(tap_rx).await });
        let c = self.clone();
        tokio::spawn(async move { c.drain_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.pull_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.sse_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.heartbeat_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.members_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.watch_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.records_loop().await });
        let c = self.clone();
        tokio::spawn(async move { c.invitations_loop().await });
        tap_tx
    }

    /// Queue the exact immutable bundle retained for a rollout to every target
    /// that has not authenticated its installation, been refused by it, or
    /// been superseded. Queuing is recorded as `sent`, never as `applied`;
    /// only [`Payload::PolicyReceipt`] or a matching signed hello changes that.
    /// A peer that is offline still gets the frame: the hub keeps it until
    /// the peer next pulls.
    pub fn dispatch_policy_rollout(&self, rollout_id: &str) -> Result<(), HubError> {
        let rollout = self
            .store
            .policy_rollout(rollout_id)
            .map_err(|e| HubError::Local(e.to_string()))?
            .ok_or_else(|| HubError::Local(format!("unknown policy rollout {rollout_id}")))?;
        for target in self
            .store
            .policy_rollout_retry_targets(rollout_id)
            .map_err(|e| HubError::Local(e.to_string()))?
        {
            if target.status != "rejected" {
                self.queue_policy_bundle(&rollout, &target.node_id);
            }
        }
        Ok(())
    }

    /// Seal a rollout's bundle to one target and record what came of it.
    /// `true` when it was queued.
    fn queue_policy_bundle(&self, rollout: &crate::store::PolicyRolloutRow, node_id: &str) -> bool {
        let payload = Payload::PolicyBundle {
            toml: rollout.toml.clone(),
            sig_hex: rollout.sig_hex.clone(),
            pubkey_hex: rollout.pubkey_hex.clone(),
            rollout_id: Some(rollout.id.clone()),
            bundle_sha256: Some(rollout.bundle_sha256.clone()),
        };
        match self.enqueue_direct(MESH_CHANNEL, node_id, &payload) {
            Ok(()) => {
                let _ = self.store.mark_policy_rollout_sent(&rollout.id, node_id);
                true
            }
            Err(error) => {
                let _ = self.store.mark_policy_rollout_offline(
                    &rollout.id,
                    node_id,
                    &format!(
                        "Not queued: {error}. Retried automatically when the peer is reachable."
                    ),
                );
                false
            }
        }
    }

    /// Bring every peer's newest live rollout up to date (or one peer's, with
    /// `only`): queue it where it never was, and again where it was queued
    /// [`RESEND_AFTER`] ago, the peer is reachable now, and nothing has
    /// confirmed it. Returns how many were queued.
    pub fn reconcile_policy_rollouts(&self, only: Option<&str>) -> usize {
        self.reconcile_policy_rollouts_at(only, now_ms())
    }

    /// [`reconcile_policy_rollouts`](Self::reconcile_policy_rollouts) as of
    /// `now`.
    pub fn reconcile_policy_rollouts_at(&self, only: Option<&str>, now: i64) -> usize {
        let targets = match self.store.policy_rollout_reconcile_targets(only) {
            Ok(targets) => targets,
            Err(error) => {
                tracing::warn!(%error, "policy rollouts not reconciled");
                return 0;
            }
        };
        let mut rollouts: HashMap<String, Option<crate::store::PolicyRolloutRow>> = HashMap::new();
        let mut queued = 0;
        for target in targets {
            let reachable = self.peer_reachable(&target.node_id);
            if !redelivery_due(
                &target.status,
                target.last_sent_ms,
                reachable,
                now,
                RESEND_AFTER,
            ) {
                continue;
            }
            let rollout = rollouts
                .entry(target.rollout_id.clone())
                .or_insert_with(|| self.store.policy_rollout(&target.rollout_id).ok().flatten());
            if let Some(rollout) = rollout {
                if self.queue_policy_bundle(rollout, &target.node_id) {
                    tracing::info!(to = %target.node_id, rollout = %rollout.id, "policy bundle queued again");
                    queued += 1;
                }
            }
        }
        queued
    }

    /// Queue a revoke to every peer it names that has not confirmed it.
    /// Like a rollout, a peer that is offline still gets the frame: the hub
    /// keeps it until the peer next pulls.
    pub fn dispatch_credential_revoke(&self, revoke_id: &str) -> Result<(), HubError> {
        for target in self
            .store
            .credential_revoke_targets(revoke_id)
            .map_err(|e| HubError::Local(e.to_string()))?
        {
            if !target.confirmed() {
                self.queue_credential_revoke(&target);
            }
        }
        Ok(())
    }

    /// Seal one peer's revoke and record what came of it. `true` when it was
    /// queued.
    fn queue_credential_revoke(&self, target: &crate::store::CredentialRevokeTargetRow) -> bool {
        let payload = Payload::CredentialRevoke {
            revoke_id: target.revoke_id.clone(),
            name: target.name.clone(),
            grant_id: target.grant_id.clone(),
            grant_version: target.grant_version.max(0) as u64,
        };
        match self.enqueue_direct(MESH_CHANNEL, &target.node_id, &payload) {
            Ok(()) => {
                let _ = self
                    .store
                    .mark_credential_revoke_sent(&target.revoke_id, &target.node_id);
                true
            }
            Err(error) => {
                let _ = self.store.mark_credential_revoke_offline(
                    &target.revoke_id,
                    &target.node_id,
                    &format!(
                        "Not queued: {error}. Retried automatically when the peer is reachable."
                    ),
                );
                false
            }
        }
    }

    /// Bring every unconfirmed revoke up to date (or one peer's, with
    /// `only`), by the rules rollouts follow: queue it where it never was,
    /// and again where it was queued [`RESEND_AFTER`] ago and the peer is
    /// reachable now. Unlike a rollout nothing supersedes a revoke, so one
    /// sent [`crate::store::REVOKE_MAX_ATTEMPTS`] times unanswered is
    /// abandoned instead. Returns how many were queued.
    pub fn reconcile_credential_revokes(&self, only: Option<&str>) -> usize {
        self.reconcile_credential_revokes_at(only, now_ms())
    }

    /// [`reconcile_credential_revokes`](Self::reconcile_credential_revokes)
    /// as of `now`.
    pub fn reconcile_credential_revokes_at(&self, only: Option<&str>, now: i64) -> usize {
        let targets = match self.store.credential_revoke_reconcile_targets(only) {
            Ok(targets) => targets,
            Err(error) => {
                tracing::warn!(%error, "credential revokes not reconciled");
                return 0;
            }
        };
        let mut queued = 0;
        for target in targets {
            let reachable = self.peer_reachable(&target.node_id);
            if !redelivery_due(
                &target.status,
                target.last_sent_ms,
                reachable,
                now,
                RESEND_AFTER,
            ) {
                continue;
            }
            // A peer that never answers, one that cannot read the frame
            // among them, is not sent it forever.
            if target.attempts >= crate::store::REVOKE_MAX_ATTEMPTS {
                if let Ok(true) = self
                    .store
                    .abandon_credential_revoke(&target.revoke_id, &target.node_id)
                {
                    tracing::warn!(to = %target.node_id, credential = %target.name, attempts = target.attempts, "credential revoke abandoned unanswered");
                }
                continue;
            }
            if self.queue_credential_revoke(&target) {
                tracing::info!(to = %target.node_id, credential = %target.name, "credential revoke queued again");
                queued += 1;
            }
        }
        queued
    }

    /// Everything this node delivers to peers on its own and keeps a durable
    /// record of, brought up to date: for one peer that has just come back,
    /// or for all of them.
    fn reconcile_deliveries(&self, only: Option<&str>) {
        self.reconcile_policy_rollouts(only);
        // A peer that comes back may run a build that reads a revoke it
        // never answered, and the removal cannot be made again here, since
        // the credential is gone: what was abandoned for it is sent anew.
        if let Some(peer) = only {
            match self.store.rearm_credential_revokes(peer) {
                Ok(0) => {}
                Ok(n) => {
                    tracing::info!(to = %peer, revokes = n, "abandoned credential revokes sent again to a returning peer")
                }
                Err(error) => {
                    tracing::warn!(%error, to = %peer, "abandoned credential revokes not re-armed")
                }
            }
        }
        self.reconcile_credential_revokes(only);
        // A member that was away when the operator key rotated takes the
        // rotation when it is back.
        self.send_operator_key_rotations(only, now_ms(), false);
    }

    /// Seal the operator key's private half to `node`, which the operator
    /// chose at this machine. The key travels only direct-sealed to that
    /// node's own key, and only if this node holds it. Returns the share's
    /// id; the peer's receipt says whether it kept it.
    pub fn share_operator_key(&self, node: &str) -> Result<String, HubError> {
        if node == self.node_id() {
            return Err(HubError::Local("this node is the one sharing it".into()));
        }
        let key_hex = crate::policy::bundle::private_key_hex()
            .map_err(|_| HubError::Local("this node does not hold the operator key".into()))?;
        let pubkey_hex =
            crate::policy::bundle::public_identity().map_err(|e| HubError::Local(e.to_string()))?;
        let share_id = uuid::Uuid::now_v7().to_string();
        let payload = Payload::OperatorKey {
            share_id: share_id.clone(),
            key_hex: proto::frame::SecretHex(key_hex),
            pubkey_hex,
        };
        self.enqueue_direct(MESH_CHANNEL, node, &payload)?;
        Ok(share_id)
    }

    /// Rotate the operator key here, on a node that holds it, and send the
    /// rotation to every member that pins a key it moved past. Rollouts still
    /// in flight carry the old key's signature, which those members will no
    /// longer accept, so they are superseded: the rotation carries the
    /// installed bundle, signed again. Returns the record and how many
    /// members it was queued to.
    pub fn rotate_operator_key(
        &self,
    ) -> Result<(crate::policy::bundle::Rotation, usize), HubError> {
        let (rotation, signed) = {
            let mut cached = self.policy.write();
            let (rotation, signed) =
                crate::policy::bundle::rotate().map_err(|e| HubError::Local(e.to_string()))?;
            *cached = signed.policy.clone();
            (rotation, signed)
        };
        let me = self.node_id();
        if let Err(error) = self.store.set_node_policy_metadata(
            &me,
            Some(&signed.pubkey_hex),
            Some(&signed.sha256),
            true,
        ) {
            tracing::error!(%error, "rotated policy identity was not recorded");
        }
        if let Err(error) = self
            .store
            .supersede_policy_rollouts("Superseded: the operator key was rotated.")
        {
            tracing::warn!(%error, "rollouts signed by the old key were not superseded");
        }
        self.note_holds_operator_key();
        let sent = self.send_operator_key_rotations(None, now_ms(), true);
        Ok((rotation, sent))
    }

    /// Queue this node's rotations, with its bundle, to each member that
    /// pins a key they moved past (by its hello), or to `only`. A member
    /// sent one less than [`RESEND_AFTER`] ago is skipped unless `force`.
    pub fn send_operator_key_rotations(&self, only: Option<&str>, now: i64, force: bool) -> usize {
        let chain = crate::policy::bundle::rotations();
        let Some(last) = chain.last() else {
            return 0;
        };
        // Only the node whose pin is where its rotations end sends them: a
        // bundle it sends verifies under that key.
        let Ok(signed) = crate::policy::bundle::current() else {
            return 0;
        };
        if last.new != signed.pubkey_hex {
            return 0;
        }
        let nodes = match self.store.list_nodes() {
            Ok(nodes) => nodes,
            Err(error) => {
                tracing::warn!(%error, "operator key rotations not reconciled");
                return 0;
            }
        };
        let payload = Payload::OperatorKeyRotation {
            records: chain
                .iter()
                .filter_map(|r| serde_json::to_value(r).ok())
                .collect(),
            toml: signed.toml.clone(),
            sig_hex: signed.sig_hex.clone(),
        };
        let mut sent = 0;
        for node in nodes {
            if node.is_self != 0 || only.is_some_and(|only| only != node.id) {
                continue;
            }
            let Some(pin) = node.policy_identity.as_deref() else {
                continue;
            };
            if !crate::policy::bundle::is_rotated_from(pin) {
                continue;
            }
            let key = format!("{ROTATION_SENT_PREFIX}{}", node.id);
            if !force {
                let last_sent = self
                    .store
                    .kv_get(&key)
                    .ok()
                    .flatten()
                    .and_then(|v| v.parse::<i64>().ok());
                if last_sent.is_some_and(|t| now - t < RESEND_AFTER.as_millis() as i64) {
                    continue;
                }
            }
            match self.enqueue_direct(MESH_CHANNEL, &node.id, &payload) {
                Ok(()) => {
                    let _ = self.store.kv_put(&key, &now.to_string());
                    tracing::info!(to = %node.id, "operator key rotation queued");
                    sent += 1;
                }
                Err(error) => {
                    tracing::warn!(to = %node.id, %error, "operator key rotation could not be queued")
                }
            }
        }
        sent
    }

    /// Offer the operator key's public half, with the bundle it signs, to a
    /// member that pins no key. Only from a node that holds the key; the
    /// member's own operator accepts it there.
    pub fn offer_policy_pin(&self, node: &str) -> Result<(), HubError> {
        if !crate::policy::bundle::holds_key() {
            return Err(HubError::Local(
                "this node does not hold the operator key".into(),
            ));
        }
        let signed =
            crate::policy::bundle::current().map_err(|e| HubError::Local(e.to_string()))?;
        let payload = Payload::PolicyPinOffer {
            toml: signed.toml,
            sig_hex: signed.sig_hex,
            pubkey_hex: signed.pubkey_hex,
        };
        self.enqueue_direct(MESH_CHANNEL, node, &payload)
    }

    /// Say in this node's row, and so in its next hello, whether it holds the
    /// operator key now.
    pub fn note_holds_operator_key(&self) {
        let id = self.node_id();
        let holds = crate::policy::bundle::holds_key();
        if self.store.set_node_holds_operator_key(&id, holds).is_ok() {
            if let Ok(Some(row)) = self.store.get_node(&id) {
                self.bus.publish(Frame::Node(row.to_json()));
            }
        }
    }

    /// Send an authenticated receiver result back to the node that sent a
    /// rollout. Old sources omit rollout metadata, so no speculative receipt
    /// is generated for them.
    fn send_policy_receipt(
        &self,
        channel: &str,
        sender: &str,
        rollout_id: Option<&str>,
        bundle_sha256: Option<&str>,
        applied: bool,
        detail: Option<String>,
    ) {
        let (Some(rollout_id), Some(bundle_sha256)) = (rollout_id, bundle_sha256) else {
            return;
        };
        let payload = Payload::PolicyReceipt {
            rollout_id: rollout_id.to_string(),
            bundle_sha256: bundle_sha256.to_string(),
            applied,
            detail,
        };
        if let Err(error) = self.enqueue_direct(channel, sender, &payload) {
            tracing::warn!(to = %sender, error = %error, "policy receipt could not be queued");
        }
    }

    /// Convert a locally published frame into sealed envelopes in the outbox.
    pub fn on_frame(&self, frame: &Frame) {
        if matches!(frame, Frame::Reviews { .. }) {
            self.send_review_events();
        }
        self.note_watched_change(frame);
        for (channel, payload) in frames::to_payloads(frame, &self.store, &self.node_id()) {
            if let Err(e) = self.enqueue(&channel, None, &payload) {
                tracing::warn!(channel = %channel, error = %e, "frame not queued for the mesh");
            }
        }
    }

    /// Seal a payload under the channel's newest epoch and queue it.
    pub fn enqueue(
        &self,
        channel: &str,
        recipient: Option<&str>,
        payload: &Payload,
    ) -> Result<(), HubError> {
        let ring = self.keyring(channel)?;
        let env =
            Envelope::seal_channel(&self.identity, channel, recipient, &ring, payload, now_ms())
                .map_err(|e| HubError::Local(e.to_string()))?;
        self.push_envelope(&env)?;
        if recipient.is_none() {
            self.show_to_non_holders(channel, payload);
        }
        Ok(())
    }

    /// What waits on the operator in `channel`, copied onto `@mesh` for the
    /// members that do not hold the channel (#1297): they show its cards
    /// without its key. Nothing when every member holds it.
    fn show_to_non_holders(&self, channel: &str, payload: &Payload) {
        if channel.starts_with('@') || !payload.is_shown() {
            return;
        }
        let holders = self.store.nodes_in_channel(channel).unwrap_or_default();
        let me = self.node_id();
        let others = self
            .store
            .nodes_in_channel(MESH_CHANNEL)
            .unwrap_or_default()
            .into_iter()
            .any(|node| node != me && !holders.contains(&node));
        if !others {
            return;
        }
        let notify = self
            .store
            .channel_get(channel)
            .ok()
            .flatten()
            .and_then(|row| serde_json::from_str::<Value>(&row.bindings_json).ok())
            .map(|bindings| crate::notify::enabled(&bindings));
        let shown = Payload::Shown {
            channel: channel.to_string(),
            payload: Box::new(payload.clone()),
            notify,
        };
        let sealed = self.keyring(MESH_CHANNEL).and_then(|ring| {
            Envelope::seal_channel(&self.identity, MESH_CHANNEL, None, &ring, &shown, now_ms())
                .map_err(|e| HubError::Local(e.to_string()))
        });
        if let Err(error) = sealed.and_then(|env| self.push_envelope(&env)) {
            tracing::debug!(%channel, %error, "not shown to the nodes that do not hold the channel");
        }
    }

    /// Seal a payload to one peer and queue it. The peer's X25519 key must be
    /// known (from the member list or its hello).
    pub fn enqueue_direct(
        &self,
        channel: &str,
        recipient: &str,
        payload: &Payload,
    ) -> Result<(), HubError> {
        let plaintext = serde_json::to_vec(payload).map_err(|e| HubError::Local(e.to_string()))?;
        self.enqueue_direct_plaintext(channel, recipient, &plaintext, None)
    }

    /// As [`enqueue_direct`](Self::enqueue_direct), over a payload already
    /// serialized. A frame with `expires_ms` is dropped from the outbox
    /// unsent once that time has passed (a command whose sender stopped
    /// waiting); `None` waits until delivered.
    pub(super) fn enqueue_direct_plaintext(
        &self,
        channel: &str,
        recipient: &str,
        plaintext: &[u8],
        expires_ms: Option<i64>,
    ) -> Result<(), HubError> {
        let x = self
            .peers
            .lock()
            .unwrap()
            .get(recipient)
            .cloned()
            .ok_or_else(|| HubError::Local(format!("no sealing key known for {recipient}")))?;
        let pk = proto::keys::key32(&x)
            .map(x25519_dalek_public)
            .ok_or_else(|| HubError::Local("peer sealing key is malformed".into()))?;
        let env = Envelope::seal_direct_plaintext(
            &self.identity,
            channel,
            recipient,
            &pk,
            plaintext,
            now_ms(),
        )
        .map_err(|e| HubError::Local(e.to_string()))?;
        self.push_envelope_until(&env, expires_ms)
    }

    fn push_envelope(&self, env: &Envelope) -> Result<(), HubError> {
        self.push_envelope_until(env, None)
    }

    fn push_envelope_until(&self, env: &Envelope, expires_ms: Option<i64>) -> Result<(), HubError> {
        let json = serde_json::to_string(env).map_err(|e| HubError::Local(e.to_string()))?;
        self.store
            .outbox_push_until(&env.channel, &json, expires_ms)
            .map_err(|e| HubError::Local(e.to_string()))?;
        self.drain_wake.notify_one();
        Ok(())
    }

    pub(super) fn keyring(&self, channel: &str) -> Result<Keyring, HubError> {
        let row = self
            .store
            .channel_get(channel)
            .map_err(|e| HubError::Local(e.to_string()))?
            .ok_or_else(|| HubError::Local(format!("no keyring for channel {channel}")))?;
        Keyring::from_bytes(&row.keyring).map_err(|e| HubError::Local(e.to_string()))
    }

    /// Post queued envelopes in order until the outbox is empty or the hub
    /// refuses. Returns how many were delivered.
    pub async fn drain_once(&self) -> Result<usize, HubError> {
        if self.outbox_stalled.load(Ordering::Relaxed) {
            return Ok(0);
        }
        let mut delivered = 0;
        loop {
            // A command whose sender stopped waiting would only be refused
            // as expired by its owner: it goes unsent.
            match self.store.outbox_drop_expired(now_ms()) {
                Ok(dropped) => {
                    for (channel, expires_ms) in dropped {
                        tracing::debug!(
                            %channel,
                            late_ms = now_ms().saturating_sub(expires_ms),
                            "expired frame dropped from the outbox unsent"
                        );
                    }
                }
                Err(error) => tracing::warn!(%error, "expired frames not dropped from the outbox"),
            }
            let batch = self
                .store
                .outbox_peek(OUTBOX_BATCH)
                .map_err(|e| HubError::Local(e.to_string()))?;
            if batch.is_empty() {
                return Ok(delivered);
            }
            for (id, channel, envelope) in batch {
                match self.post("/v0/frames", envelope.into_bytes()).await {
                    Ok(_) => {
                        let _ = self.store.outbox_delete(id);
                        delivered += 1;
                        self.delivered.fetch_add(1, Ordering::Relaxed);
                        self.set_state_ok();
                    }
                    // A hub whose mesh moved takes no writes: the frame waits
                    // for the new home, which the response named.
                    Err(e @ HubError::Refused { status: 410, .. }) => {
                        self.note_failure(&e);
                        return Err(e);
                    }
                    // The hub understood and said no: a frame it will never
                    // take (bad signature, not a member of that channel). Drop
                    // it rather than block everything behind it.
                    Err(HubError::Refused { status, body }) if status < 500 => {
                        tracing::warn!(channel = %channel, status, body = %body, "hub refused a frame; dropped");
                        let _ = self.store.outbox_delete(id);
                        self.note_refusal(format!("{status}: {body}"));
                    }
                    Err(e) => {
                        self.note_failure(&e);
                        return Err(e);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------- inbound

    /// Pull every member channel from its cursor. Returns frames applied.
    pub async fn pull_once(&self) -> Result<usize, HubError> {
        let channels = self
            .store
            .channel_list()
            .map_err(|e| HubError::Local(e.to_string()))?;
        let mut applied = 0;
        let held = self.store.held_len().unwrap_or(0) > 0;
        for ch in channels {
            applied += self.pull_channel(&ch.name).await?;
            // A key can also arrive outside the mesh (an operator import, a
            // channel created here after frames for it were parked), so the
            // parked frames get one try per pull as well as one per handoff.
            if held {
                applied += self.apply_held(&ch.name);
            }
        }
        let _ = self.store.seen_prune(now_ms() - SEEN_RETENTION_MS);
        let _ = self.store.held_prune(now_ms() - SEEN_RETENTION_MS);
        Ok(applied)
    }

    /// Re-open the frames parked for `channel`, now that a key may have
    /// arrived. A frame that still cannot be opened stays parked.
    pub fn apply_held(&self, channel: &str) -> usize {
        let _batch = self.mirror.batch();
        let mut applied = 0;
        for (id, envelope) in self.store.held_list(channel).unwrap_or_default() {
            let Ok(env) = serde_json::from_str::<Envelope>(&envelope) else {
                let _ = self.store.held_delete(&id);
                continue;
            };
            // Re-verified rather than trusted for having been parked: nothing
            // reaches the mirror on the strength of the local database alone.
            let Ok(sender_key) = env.verify() else {
                let _ = self.store.held_delete(&id);
                continue;
            };
            let sender = hex::encode(sender_key);
            match self.open_and_apply(&env, &sender) {
                Opened::Held => {}
                Opened::Applied => {
                    let _ = self.store.held_delete(&id);
                    applied += 1;
                }
                Opened::Ignored => {
                    let _ = self.store.held_delete(&id);
                }
            }
        }
        applied
    }

    async fn pull_channel(&self, channel: &str) -> Result<usize, HubError> {
        // The queue goes to the bus once, settled, when the whole backlog
        // is applied (or the pull fails partway).
        let _batch = self.mirror.batch();
        let mut applied = 0;
        loop {
            let after = self
                .store
                .cursor_get(channel)
                .map_err(|e| HubError::Local(e.to_string()))?;
            let path = format!("/v0/frames?channel={channel}&after={after}&limit={PULL_LIMIT}");
            let page: Value = match self.get_json(&path).await {
                Ok(v) => v,
                Err(HubError::Refused { status: 410, body }) => {
                    // Behind retention. Jump to what the hub still holds; the
                    // owners' periodic snapshots fill in what was missed.
                    let oldest = serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| v["oldest"].as_u64())
                        .unwrap_or(after + 1);
                    tracing::warn!(
                        channel,
                        after,
                        oldest,
                        "cursor behind hub retention; resyncing"
                    );
                    // Sessions come back with the owners' snapshots; records
                    // come back from each site's own change log.
                    self.request_changes_backfill_all(channel);
                    let _ = self.store.cursor_set(channel, oldest.saturating_sub(1));
                    continue;
                }
                Err(HubError::Refused { status: 403, .. }) => {
                    // Not (yet) a member of this channel on the hub; nothing to
                    // pull and nothing to alarm about.
                    return Ok(0);
                }
                Err(e) => return Err(e),
            };
            self.set_state_ok();
            let frames = page["frames"].as_array().cloned().unwrap_or_default();
            let mut last = after;
            for item in &frames {
                let Some(seq) = item["seq"].as_u64() else {
                    continue;
                };
                last = seq;
                if let Ok(env) = serde_json::from_value::<Envelope>(item["envelope"].clone()) {
                    if self.ingest(&env) {
                        applied += 1;
                    }
                }
            }
            if last > after {
                let _ = self.store.cursor_set(channel, last);
            }
            if page["next"].is_null() || frames.is_empty() {
                return Ok(applied);
            }
        }
    }

    /// Verify, dedupe, open, and apply one envelope. `true` if it changed
    /// local state.
    fn ingest(&self, env: &Envelope) -> bool {
        let sender_key = match env.verify() {
            Ok(k) => k,
            Err(e) => {
                // A build on another wire version is the one verification
                // failure the operator can act on, so it is named rather than
                // left to the log.
                if matches!(e, proto::frame::FrameError::UnsupportedVersion { .. }) {
                    self.note_refusal(format!("frame on {}: {e}", env.channel));
                }
                tracing::warn!(id = %env.id, error = %e, "frame failed verification; dropped");
                return false;
            }
        };
        let sender = hex::encode(sender_key);
        if sender == self.node_id() {
            return false;
        }
        if !self.store.seen_insert(&env.id, now_ms()).unwrap_or(true) {
            return false;
        }
        // A frame that waited minutes in its sender's outbox is said once
        // per episode, naming the sender (#1471).
        super::lag::note_arrival(&sender, &env.channel, env.sent_ms, now_ms());
        matches!(self.open_and_apply(env, &sender), Opened::Applied)
    }

    /// The half of [`ingest`](Self::ingest) after deduplication, so a frame
    /// parked for a missing key can be replayed without being dropped as one
    /// this node has already seen. The caller has verified `sender`.
    fn open_and_apply(&self, env: &Envelope, sender: &str) -> Opened {
        let payload = if env.is_direct() {
            env.open_direct(&self.identity)
        } else {
            match self.keyring(&env.channel) {
                Ok(ring) => env.open_channel(&ring, &self.identity),
                Err(_) => Err(proto::frame::FrameError::UnknownEpoch("no keyring".into())),
            }
        };
        let payload = match payload {
            Ok(p) => p,
            Err(proto::frame::FrameError::NotRecipient) => return Opened::Ignored,
            // No key for this epoch yet. The frame is authentic and the hub
            // will not hold it forever, so park the ciphertext and say so;
            // `apply_held` opens it when the key lands.
            Err(e @ proto::frame::FrameError::UnknownEpoch(_)) => return self.hold(env, &e),
            // Authentic and addressed here, but a payload this build cannot
            // read: a newer peer's command still gets an answer saying why.
            Err(proto::frame::FrameError::Payload(error))
                if env.is_direct() && env.channel == MESH_CHANNEL =>
            {
                self.undecryptable.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(channel = %env.channel, sender = %sender, error = %error, "frame could not be read");
                if let Ok(raw) = env.open_direct_json(&self.identity) {
                    if raw["kind"] == "command" {
                        self.refuse_unreadable_command(sender, &raw, &error.to_string());
                    }
                }
                return Opened::Ignored;
            }
            Err(e) => {
                self.undecryptable.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(channel = %env.channel, sender = %sender, error = %e, "frame could not be opened");
                return Opened::Ignored;
            }
        };
        // A sender the mesh's signed node list does not name is not taken
        // from: the hub routed it, but the operator key never admitted it.
        // Parked rather than dropped, so a list that names it later (one
        // signed as it was admitted, arriving after its first frames) still
        // opens them.
        if !crate::node_list::admits(&self.store, sender) {
            return self.hold_unlisted(env, sender);
        }
        // Learn a peer's sealing key from its hello, so direct frames to it
        // need no member-list round trip.
        if let Payload::Hello { node, .. } = &payload {
            crate::http::mesh_auth::note_hello(&self.store, sender, node, env.sent_ms);
            // How far behind its outbox is. Crossing the line either way, or
            // draining, reads its listings again: its copies here settle
            // without waiting for another decision there.
            if let Some(lag) = super::lag::Lag::from_hello(node, env.sent_ms) {
                if super::lag::record(sender, lag) {
                    tracing::info!(from = %sender, depth = lag.depth, oldest_age_ms = lag.oldest_age_ms, behind = lag.behind, "a peer's outbox crossed the line; reading its listings again");
                    self.relist(Some(sender));
                }
            }
            if let Some(x) = node["x25519_pub"].as_str() {
                self.peers
                    .lock()
                    .unwrap()
                    .insert(sender.to_string(), x.to_string());
            }
        }
        // A channel this node does not hold, shown on `@mesh`: its cards and
        // session rows land in the mirror as if read on the channel. A node
        // that holds the channel reads them there and ignores the copy.
        if let Payload::Shown { channel, .. } = &payload {
            if env.is_direct() || env.channel != MESH_CHANNEL || channel.starts_with('@') {
                return Opened::Ignored;
            }
            if self.store.channel_get(channel).ok().flatten().is_some() {
                return Opened::Ignored;
            }
            let Payload::Shown {
                channel,
                payload,
                notify,
            } = payload
            else {
                unreachable!()
            };
            if let Some(notify) = notify {
                crate::notify::note_shown(&self.store, &channel, notify);
            }
            if !payload.is_shown() {
                tracing::warn!(%sender, %channel, "a shown frame carried what is not shown; dropped");
                return Opened::Ignored;
            }
            return self.apply_mirrored(sender, &channel, *payload);
        }
        // Key and policy handoffs are direct-sealed and change what this node
        // can read and decide; they never go through the mirror.
        match &payload {
            Payload::KeyHandoff { channels } if env.is_direct() => {
                let outcome =
                    enroll::apply_peer_key_handoff(&self.store, &self.node_id(), sender, channels);
                if !outcome.refused.is_empty() {
                    // This node's record of who is in which channel may
                    // predate a channel the sender made since: ask the hub
                    // once, then decide those channels again.
                    let refused: Vec<_> = channels
                        .iter()
                        .filter(|c| outcome.refused.contains(&c.name))
                        .cloned()
                        .collect();
                    self.retry_handoff(sender, refused);
                }
                return Opened::from(self.after_handoff(sender, &outcome.applied) > 0);
            }
            Payload::CandidateTransfer { transfer } if env.is_direct() => {
                match crate::transfers::receive_mesh(
                    &self.store,
                    &self.node_id(),
                    sender,
                    &env.channel,
                    transfer.clone(),
                ) {
                    Ok(id) => {
                        tracing::info!(from = %sender, transfer = %id, "candidate transfer staged for confirmation");
                        self.transfer_staged(sender, &id);
                        return Opened::Applied;
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, error = %error, "candidate transfer refused");
                        self.note_refusal(format!("candidate transfer from {sender}: {error}"));
                        return Opened::Ignored;
                    }
                }
            }
            Payload::CandidateTransferChunk {
                transfer_id,
                index,
                count,
                sha256,
                data_b64,
            } if env.is_direct() => {
                let chunk = crate::transfers::MeshChunk {
                    transfer_id: transfer_id.clone(),
                    index: *index,
                    count: *count,
                    sha256: sha256.clone(),
                    data_b64: data_b64.clone(),
                };
                match crate::transfers::receive_chunk(
                    &self.store,
                    &self.node_id(),
                    sender,
                    &env.channel,
                    chunk,
                ) {
                    Ok(crate::transfers::ChunkOutcome::Staged(id)) => {
                        tracing::info!(from = %sender, transfer = %id, "candidate transfer staged for confirmation");
                        self.transfer_staged(sender, &id);
                        return Opened::Applied;
                    }
                    Ok(outcome) => {
                        tracing::debug!(from = %sender, transfer = %transfer_id, ?outcome, "candidate transfer piece kept");
                        return Opened::Applied;
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, error = %error, "candidate transfer piece refused");
                        self.note_refusal(format!("candidate transfer from {sender}: {error}"));
                        return Opened::Ignored;
                    }
                }
            }

            Payload::PluginWrite { plugin, .. } if env.is_direct() => {
                match crate::plugin_writes::write_arrived(sender, &env.channel, payload.clone()) {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, channel = %env.channel, %plugin, %error, "plugin write not taken");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginPageRequest { plugin, .. } if env.is_direct() => {
                match crate::plugin_pages::request_arrived(sender, &env.channel, payload.clone()) {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, channel = %env.channel, %plugin, %error, "plugin page request not taken");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginPageResponse { .. } if env.is_direct() => {
                match crate::plugin_pages::response_arrived(sender, &payload) {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::debug!(from = %sender, %error, "plugin page response dropped");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginWriteOutcome { .. } if env.is_direct() => {
                match crate::plugin_writes::outcome_arrived(&self.store, sender, &payload) {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, %error, "plugin write outcome dropped");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginMove { plugin, .. } if env.is_direct() => {
                match crate::plugin_move::move_arrived(&self.store, sender, &env.channel, &payload)
                {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, channel = %env.channel, %plugin, %error, "plugin move not taken");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginMoved { plugin, .. } if env.is_direct() => {
                match crate::plugin_move::moved_arrived(sender, &env.channel, &payload) {
                    Ok(()) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, channel = %env.channel, %plugin, %error, "plugin move answer dropped");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PluginSnapshot { plugin, .. } if !env.is_direct() => {
                match crate::plugin_snapshot::receive(
                    &Config::state_dir(),
                    &self.store,
                    &self.node_id(),
                    sender,
                    &env.channel,
                    &payload,
                    now_ms(),
                ) {
                    Ok(crate::plugin_snapshot::Received::Complete(copy)) => {
                        tracing::info!(from = %sender, channel = %env.channel, %plugin, snapshot = %copy.sha256, "plugin read copy taken");
                        // The snapshot a move waited for, or a newer copy.
                        crate::plugin_owner::reconsider(plugin, &env.channel);
                        return Opened::Applied;
                    }
                    Ok(_) => return Opened::Applied,
                    Err(error) => {
                        tracing::warn!(from = %sender, channel = %env.channel, %plugin, %error, "plugin snapshot piece refused");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::CredentialRecords { credentials } if !env.is_direct() => {
                let Some((broker, path)) = self.broker.get() else {
                    tracing::warn!(from = %sender, "credential records before the broker exists; dropped");
                    return Opened::Ignored;
                };
                let stored = {
                    let mut b = broker.write().unwrap();
                    let stored =
                        b.apply_records(&self.node_id(), sender, &env.channel, credentials);
                    if !stored.is_empty() {
                        if let Err(e) = b.save_at(path, &self.identity.credential_store_key()) {
                            tracing::error!(error = %e, "credential store could not be written");
                        }
                    }
                    stored
                };
                if !stored.is_empty() {
                    tracing::info!(from = %sender, channel = %env.channel, credentials = stored.len(), "credential records taken from the channel");
                    if let Some(callback) = self.on_handoff.get() {
                        callback(&stored);
                    }
                }
                return Opened::from(!stored.is_empty());
            }
            Payload::CredentialRequest {
                name,
                grant_id,
                grant_version,
            } if env.is_direct() => {
                self.answer_credential_request(sender, name, grant_id, *grant_version);
                return Opened::Applied;
            }
            Payload::CredentialRevoke {
                revoke_id,
                name,
                grant_id,
                grant_version,
            } if env.is_direct() => {
                let Some((broker, path)) = self.broker.get() else {
                    // Unanswered, so the sender queues it again later.
                    tracing::warn!(from = %sender, "credential revoke before the broker exists; dropped");
                    return Opened::Ignored;
                };
                let outcome = {
                    let mut b = broker.write().unwrap();
                    let mut staged = b.clone();
                    let outcome =
                        staged.apply_revoke(sender, name, grant_id.as_deref(), *grant_version);
                    // Only what is sealed to disk is confirmed; a store that
                    // cannot be written leaves the revoke for a resend.
                    if staged.tombstone(name) != b.tombstone(name)
                        || outcome == crate::broker::Revoked::Dropped
                    {
                        if let Err(e) = staged.save_at(path, &self.identity.credential_store_key())
                        {
                            tracing::error!(error = %e, "credential store could not be written; revoke not confirmed");
                            return Opened::Ignored;
                        }
                    }
                    *b = staged;
                    outcome
                };
                tracing::info!(from = %sender, credential = %name, ?outcome, "credential revoke applied");
                if outcome == crate::broker::Revoked::Dropped {
                    if let Some(callback) = self.on_revoke.get() {
                        callback(std::slice::from_ref(name));
                    }
                }
                let receipt = Payload::CredentialRevokeReceipt {
                    revoke_id: revoke_id.clone(),
                    name: name.clone(),
                    outcome: Some(outcome.outcome()),
                };
                if let Err(error) = self.enqueue_direct(&env.channel, sender, &receipt) {
                    tracing::warn!(to = %sender, error = %error, "credential revoke receipt could not be queued");
                }
                return Opened::from(outcome == crate::broker::Revoked::Dropped);
            }
            Payload::CredentialRevokeReceipt {
                revoke_id,
                name,
                outcome,
            } if env.is_direct() => {
                let outcome = outcome.map(|o| o.as_str());
                match self
                    .store
                    .confirm_credential_revoke(revoke_id, sender, name, outcome)
                {
                    Ok(true) => {
                        tracing::info!(from = %sender, credential = %name, ?outcome, "credential revoke answered");
                        return Opened::Applied;
                    }
                    Ok(false) => return Opened::Ignored,
                    Err(error) => {
                        tracing::warn!(from = %sender, error = %error, "credential revoke receipt could not be recorded");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PolicyBundle {
                toml,
                sig_hex,
                pubkey_hex,
                rollout_id,
                bundle_sha256,
            } if env.is_direct() => {
                let metadata_complete = rollout_id.is_some() == bundle_sha256.is_some();
                let hash_matches = bundle_sha256
                    .as_deref()
                    .is_none_or(|expected| crate::policy::bundle::sha256(toml) == expected);
                if !metadata_complete || !hash_matches {
                    let detail =
                        "rollout metadata is incomplete or does not match the signed bundle";
                    tracing::warn!(from = %sender, "{detail}");
                    self.send_policy_receipt(
                        &env.channel,
                        sender,
                        rollout_id.as_deref(),
                        bundle_sha256.as_deref(),
                        false,
                        Some(detail.into()),
                    );
                    self.note_refusal(format!("policy from {sender}: {detail}"));
                    return Opened::Ignored;
                }
                // Keep the policy cache locked across the on-disk compare and
                // install: policy administration holds the same lock, so
                // neither path can leave a newer file paired with stale rules.
                // Redelivery is routine, so the bundle already installed is
                // answered without a write, and an older one is refused.
                let installed = {
                    let mut cached = self.policy.write();
                    match crate::policy::bundle::offer(toml, pubkey_hex) {
                        crate::policy::bundle::Offer::AlreadyInstalled => Ok(false),
                        crate::policy::bundle::Offer::Refuse(why) => Err(why),
                        crate::policy::bundle::Offer::Install => {
                            match crate::policy::bundle::install(toml, sig_hex, pubkey_hex, false) {
                                Ok(policy) => {
                                    tracing::info!(from = %sender, rules = policy.rules.len(), "policy bundle installed");
                                    *cached = policy;
                                    let sha256 = crate::policy::bundle::sha256(toml);
                                    let identity = pubkey_hex.trim().to_ascii_lowercase();
                                    if let Err(error) = self.store.record_policy_installation(
                                        &sha256,
                                        Some(sender),
                                        rollout_id.as_deref(),
                                    ) {
                                        tracing::error!(error = %error, "installed policy provenance was not recorded");
                                    }
                                    if let Err(error) = self.store.set_node_policy_metadata(
                                        &self.node_id(),
                                        Some(&identity),
                                        Some(&sha256),
                                        true,
                                    ) {
                                        tracing::error!(error = %error, "installed policy compatibility was not recorded");
                                    }
                                    Ok(true)
                                }
                                Err(error) => Err(error.to_string()),
                            }
                        }
                    }
                };
                match installed {
                    Ok(written) => {
                        self.send_policy_receipt(
                            &env.channel,
                            sender,
                            rollout_id.as_deref(),
                            bundle_sha256.as_deref(),
                            true,
                            None,
                        );
                        return Opened::from(written);
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, error = %error, "policy bundle refused");
                        self.send_policy_receipt(
                            &env.channel,
                            sender,
                            rollout_id.as_deref(),
                            bundle_sha256.as_deref(),
                            false,
                            Some(error.clone()),
                        );
                        self.note_refusal(format!("policy from {sender}: {error}"));
                        return Opened::Ignored;
                    }
                }
            }
            Payload::OperatorKey {
                share_id,
                key_hex,
                pubkey_hex,
            } if env.is_direct() => {
                // Under the policy lock, as a bundle install is: the key and
                // the pin it must match are read and written together.
                let kept = {
                    let _policy = self.policy.write();
                    crate::policy::bundle::keep_shared_key(&key_hex.0, pubkey_hex)
                };
                let (stored, detail) = match kept {
                    Ok(kept) => {
                        tracing::info!(from = %sender, ?kept, "operator key kept");
                        self.note_holds_operator_key();
                        (true, None)
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, %error, "operator key refused");
                        self.note_refusal(format!("operator key from {sender}: {error}"));
                        (false, Some(error.to_string()))
                    }
                };
                let receipt = Payload::OperatorKeyReceipt {
                    share_id: share_id.clone(),
                    stored,
                    detail,
                };
                if let Err(error) = self.enqueue_direct(&env.channel, sender, &receipt) {
                    tracing::warn!(to = %sender, %error, "operator key receipt could not be queued");
                }
                return Opened::from(stored);
            }
            Payload::OperatorKeyRotation {
                records,
                toml,
                sig_hex,
            } if env.is_direct() => {
                let chain: Result<Vec<crate::policy::bundle::Rotation>, _> = records
                    .iter()
                    .map(|record| serde_json::from_value(record.clone()))
                    .collect();
                // Under the policy lock, as a bundle install is: the pin, the
                // bundle and the cached rules move together.
                let taken = match chain {
                    Err(error) => Err(format!("a rotation record is unreadable: {error}")),
                    Ok(chain) => {
                        let mut cached = self.policy.write();
                        match crate::policy::bundle::take_rotation(&chain, toml, sig_hex) {
                            Ok(crate::policy::bundle::Rotated::Moved(policy)) => {
                                *cached = policy;
                                Ok(true)
                            }
                            Ok(crate::policy::bundle::Rotated::AlreadyCurrent) => Ok(false),
                            Err(error) => Err(error.to_string()),
                        }
                    }
                };
                match taken {
                    Ok(true) => {
                        let identity = crate::policy::bundle::public_identity().ok();
                        let sha256 = crate::policy::bundle::sha256(toml);
                        tracing::info!(from = %sender, identity = ?identity, "operator key rotation taken");
                        if let Err(error) =
                            self.store
                                .record_policy_installation(&sha256, Some(sender), None)
                        {
                            tracing::error!(%error, "installed policy provenance was not recorded");
                        }
                        if let Err(error) = self.store.set_node_policy_metadata(
                            &self.node_id(),
                            identity.as_deref(),
                            Some(&sha256),
                            true,
                        ) {
                            tracing::error!(%error, "rotated policy identity was not recorded");
                        }
                        self.note_holds_operator_key();
                        return Opened::Applied;
                    }
                    Ok(false) => return Opened::Ignored,
                    Err(why) => {
                        tracing::warn!(from = %sender, %why, "operator key rotation refused");
                        self.note_refusal(format!("operator key rotation from {sender}: {why}"));
                        return Opened::Ignored;
                    }
                }
            }
            Payload::PolicyPinOffer {
                toml,
                sig_hex,
                pubkey_hex,
            } if env.is_direct() => {
                if crate::policy::bundle::public_identity().is_ok() {
                    tracing::info!(from = %sender, "policy pin offered, but this node already pins a key");
                    return Opened::Ignored;
                }
                let key: Option<[u8; 32]> = hex::decode(pubkey_hex.trim())
                    .ok()
                    .and_then(|b| b.try_into().ok());
                let coherent = key.is_some_and(|key| {
                    crate::policy::bundle::verify(toml, sig_hex.trim(), &key).is_ok()
                });
                if !coherent {
                    self.note_refusal(format!(
                        "policy pin from {sender}: the bundle does not verify under the offered key"
                    ));
                    return Opened::Ignored;
                }
                let offer = serde_json::json!({
                    "toml": toml,
                    "sig_hex": sig_hex.trim(),
                    "pubkey_hex": pubkey_hex.trim().to_ascii_lowercase(),
                });
                return match self
                    .store
                    .kv_put(&format!("{PIN_OFFER_PREFIX}{sender}"), &offer.to_string())
                {
                    Ok(()) => {
                        tracing::info!(from = %sender, "policy pin offered; it waits for this node's operator");
                        self.bus.publish_untapped(Frame::PinOffers);
                        Opened::Applied
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, %error, "policy pin offer not kept");
                        Opened::Ignored
                    }
                };
            }
            Payload::OperatorKeyReceipt {
                share_id,
                stored,
                detail,
            } if env.is_direct() => {
                if *stored {
                    tracing::info!(from = %sender, share = %share_id, "operator key kept by the peer");
                    let _ = self.store.set_node_holds_operator_key(sender, true);
                } else {
                    let why = detail.as_deref().unwrap_or("no reason given");
                    tracing::warn!(from = %sender, share = %share_id, why, "operator key refused by the peer");
                    self.note_refusal(format!("operator key refused by {sender}: {why}"));
                }
                return Opened::Applied;
            }
            Payload::PolicyReceipt {
                rollout_id,
                bundle_sha256,
                applied,
                detail,
            } if env.is_direct() => {
                match self.store.record_policy_receipt(
                    rollout_id,
                    sender,
                    bundle_sha256,
                    *applied,
                    detail.as_deref(),
                ) {
                    Ok(true) => {
                        tracing::info!(from = %sender, rollout = %rollout_id, applied, "policy receipt recorded");
                        return Opened::Applied;
                    }
                    Ok(false) => {
                        tracing::warn!(from = %sender, rollout = %rollout_id, "policy receipt did not match a selected target");
                        return Opened::Ignored;
                    }
                    Err(error) => {
                        tracing::warn!(from = %sender, error = %error, "policy receipt could not be recorded");
                        return Opened::Ignored;
                    }
                }
            }
            Payload::Command {
                cmd_id,
                command,
                not_after_ms,
            } if env.is_direct() => {
                self.run_command(
                    sender.to_string(),
                    cmd_id.clone(),
                    command.clone(),
                    *not_after_ms,
                );
                return Opened::Applied;
            }
            Payload::Ack { cmd_id, ok, err } if env.is_direct() => {
                let waiting = self.pending.lock().unwrap().remove(cmd_id);
                match waiting {
                    Some(tx) => {
                        let _ = tx.send(match err {
                            Some(e) => Err(e.clone()),
                            None => Ok(ok.clone().unwrap_or(Value::Null)),
                        });
                    }
                    None => self.late_ack(sender, cmd_id, ok.as_ref(), err.as_deref()),
                }
                return Opened::Applied;
            }
            Payload::ReviewUpdate { review_id, detail } if env.is_direct() => {
                // Only the review's owner pushes it, and only while this node
                // watches it.
                let owner = self
                    .store
                    .get_review(review_id)
                    .ok()
                    .flatten()
                    .is_some_and(|r| r.node_id == sender);
                if owner && self.watches.take_push(review_id, sender, detail.clone()) {
                    self.bus.publish_untapped(Frame::ReviewDetail {
                        review_id: review_id.clone(),
                    });
                    return Opened::Applied;
                }
                return Opened::Ignored;
            }
            Payload::EventsRequest {
                session_id,
                after_origin_seq,
            } if env.is_direct() => {
                self.answer_events_request(sender, session_id, *after_origin_seq);
                return Opened::Applied;
            }
            Payload::EventsBatch {
                session_id, events, ..
            } if env.is_direct() => {
                let n = self.apply_events_batch(sender, session_id, events);
                return Opened::from(n > 0);
            }
            Payload::SettingProposals { proposals } if env.is_direct() => {
                if !crate::policy::bundle::holds_key() {
                    return Opened::Ignored;
                }
                let signed = crate::channel_settings::receive_proposals(
                    &self.store,
                    sender,
                    proposals,
                    now_ms(),
                );
                if !signed.is_empty() {
                    self.cfg.recorded.send_settings(signed);
                    self.send_settings();
                }
                return Opened::Applied;
            }
            Payload::RepoProposals { proposals } if env.is_direct() => {
                if !crate::policy::bundle::holds_key() {
                    return Opened::Ignored;
                }
                let now = now_ms();
                crate::repo_migration::receive(&self.store, sender, proposals, now);
                let signed =
                    crate::repo_migration::settle(&self.cfg, &self.store, &self.node_id(), now);
                if !signed.is_empty() {
                    self.send_signed_records();
                }
                return Opened::Applied;
            }
            Payload::RepoRecords { records } if !env.is_direct() => {
                let now = now_ms();
                let mut kept = 0;
                for record in records {
                    match crate::repo_records::accept(
                        &self.cfg,
                        &self.store,
                        record,
                        &env.channel,
                        sender,
                        now,
                    ) {
                        Ok(true) => {
                            kept += 1;
                            tracing::info!(from = %sender, repo = %record.repo, channel = %record.channel, removed = record.setup.is_none(), "repository setup taken from the channel");
                        }
                        Ok(false) => {}
                        Err(crate::repo_records::Refused::NoPin) => {
                            tracing::debug!(from = %sender, repo = %record.repo, "repository record not kept: this node pins no operator key");
                        }
                        Err(why) => {
                            tracing::warn!(from = %sender, repo = %record.repo, %why, "repository record refused");
                            self.note_refusal(format!(
                                "{}'s setup from {sender}: {why}",
                                record.repo
                            ));
                        }
                    }
                }
                return Opened::from(kept > 0);
            }
            Payload::RepoEdits { edits } if env.is_direct() => {
                if !crate::policy::bundle::holds_key() {
                    return Opened::Ignored;
                }
                let kept =
                    crate::repo_migration::receive_edits(&self.store, sender, edits, now_ms());
                if kept > 0 {
                    tracing::info!(from = %sender, kept, "changes to channels' repository setups wait for the operator");
                }
                return Opened::from(kept > 0);
            }
            Payload::SettingRecords { records } if !env.is_direct() => {
                let now = now_ms();
                let mut kept = 0;
                for record in records {
                    match crate::channel_settings::accept(
                        &self.store,
                        record,
                        &env.channel,
                        sender,
                        now,
                    ) {
                        Ok(true) => {
                            kept += 1;
                            tracing::info!(from = %sender, channel = %record.channel, key = %record.key, "a channel setting taken from the channel");
                            if record.channel == MESH_CHANNEL {
                                self.after_membership_record(&record.key);
                            }
                            if let Some(plugin) =
                                record.key.strip_prefix(crate::plugin_owner::PREFIX)
                            {
                                crate::plugin_owner::reconsider(plugin, &record.channel);
                            }
                        }
                        Ok(false) => {}
                        Err(crate::repo_records::Refused::NoPin) => {
                            tracing::debug!(from = %sender, channel = %record.channel, "channel setting not kept: this node pins no operator key");
                        }
                        Err(why) => {
                            tracing::warn!(from = %sender, channel = %record.channel, key = %record.key, %why, "channel setting refused");
                            self.note_refusal(format!(
                                "channel {}'s {} from {sender}: {why}",
                                record.channel, record.key
                            ));
                        }
                    }
                }
                return Opened::from(kept > 0);
            }
            Payload::RepoBuilds { builds } if !env.is_direct() => {
                let mut kept = 0;
                for build in builds {
                    if !crate::repo_rebuild::receivable(&self.store, &env.channel, build) {
                        tracing::debug!(from = %sender, repo = %build.repo, channel = %env.channel, "repository build state not kept");
                        continue;
                    }
                    if let Ok(true) = self.store.repo_build_put(sender, &env.channel, build) {
                        kept += 1;
                    }
                }
                return Opened::from(kept > 0);
            }
            Payload::ChangesRequest {
                channel,
                after_site_seq,
            } if env.is_direct() => {
                self.answer_changes_request(sender, channel, *after_site_seq);
                return Opened::Applied;
            }
            Payload::ChangesBatch {
                channel, changes, ..
            } if env.is_direct() => {
                let n = self.apply_changes_batch(sender, channel, changes);
                return Opened::from(n > 0);
            }
            Payload::Changes { changes, .. } if !env.is_direct() => {
                // A sequence gap means frames were missed (retention, or a
                // pull that raced): ask the site for what lies between.
                if let Some(first) = changes.first() {
                    let known = self.store.change_log_max(sender, &env.channel).unwrap_or(0);
                    if first.site_seq > known + 1 {
                        self.request_changes_backfill(sender, &env.channel);
                    }
                }
            }
            _ => {}
        }
        self.apply_mirrored(sender, &env.channel, payload)
    }

    /// What a channel's card, session or listing frame does here: lands in
    /// the mirror under `channel`.
    fn apply_mirrored(&self, sender: &str, channel: &str, payload: Payload) -> Opened {
        // The reviews a listing names, read before the payload is consumed:
        // those it leaves out are asked of their owner once it is applied.
        let listed = match &payload {
            Payload::Snapshot { reviews: rows, .. } => Some(
                rows.iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        // A review that left its owner's queue is no longer watched from here.
        let closed = match &payload {
            Payload::Review {
                event: proto::frame::ReviewEvent::Closed { outcome },
            } => outcome["id"].as_str().map(str::to_string),
            _ => None,
        };
        match self.mirror.apply(sender, channel, payload) {
            Applied::Stored => {
                if let Some(id) = closed {
                    if self.watches.release_held(&id) {
                        self.bus
                            .publish_untapped(Frame::ReviewDetail { review_id: id });
                    }
                }
                if let Some(listed) = listed {
                    self.reread_unlisted_reviews(sender, channel, &listed);
                }
                Opened::Applied
            }
            Applied::Duplicate => Opened::Ignored,
            Applied::Impersonation => {
                tracing::warn!(sender = %sender, "peer spoke for another node; dropped");
                self.note_refusal(format!("{sender} spoke for another node"));
                Opened::Ignored
            }
            Applied::Unhandled(kind) => {
                tracing::debug!(kind, sender = %sender, "payload kind not handled here");
                Opened::Ignored
            }
            Applied::Malformed => {
                tracing::warn!(sender = %sender, "malformed payload; dropped");
                Opened::Ignored
            }
        }
    }

    /// Park a verified frame whose channel key is not here yet, counting and
    /// naming it once however often it is replayed to us.
    fn hold(&self, env: &Envelope, reason: &proto::frame::FrameError) -> Opened {
        let Ok(json) = serde_json::to_string(env) else {
            return Opened::Ignored;
        };
        match self.store.held_put(&env.id, &env.channel, &json, now_ms()) {
            Ok(true) => {
                self.undecryptable.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(channel = %env.channel, sender = %env.sender, error = %reason, "frame held until its channel key arrives");
                self.note_refusal(format!(
                    "frame on {} held until its channel key arrives ({reason})",
                    env.channel
                ));
            }
            Ok(false) => {}
            Err(e) => {
                self.undecryptable.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(channel = %env.channel, error = %e, "frame could not be held; dropped");
                return Opened::Ignored;
            }
        }
        Opened::Held
    }

    /// Park a frame from a sender the mesh's node list does not name.
    fn hold_unlisted(&self, env: &Envelope, sender: &str) -> Opened {
        // One the operator declined, as the hub records it now, is not kept
        // waiting for a list that will not name it (#1658).
        if crate::unlisted_members::sender_declined(&self.store, sender) {
            tracing::debug!(channel = %env.channel, %sender, "frame from a declined member; dropped");
            return Opened::Ignored;
        }
        let Ok(json) = serde_json::to_string(env) else {
            return Opened::Ignored;
        };
        match self.store.held_put(&env.id, &env.channel, &json, now_ms()) {
            Ok(true) => {
                tracing::warn!(channel = %env.channel, %sender, "frame from a node the mesh's node list does not name; held");
                self.note_refusal(format!(
                    "frame on {} from {}: the mesh's node list, signed by the operator key, does not name that node",
                    env.channel,
                    sender.chars().take(16).collect::<String>()
                ));
                Opened::Held
            }
            Ok(false) => Opened::Held,
            Err(_) => Opened::Ignored,
        }
    }

    /// After a newer node list or declined record on `@mesh` (#1658): a list
    /// may name a member whose frames are parked here, so they are opened;
    /// a declined member's are discarded. The member cards are settled at
    /// the next directory refresh, which is asked for now.
    pub fn after_membership_record(&self, key: &str) {
        if key == crate::node_list::KEY {
            for channel in self.store.held_channels().unwrap_or_default() {
                self.apply_held(&channel);
            }
        } else if key == crate::unlisted_members::DECLINED_KEY {
            let n = crate::unlisted_members::discard_declined(&self.store);
            if n > 0 {
                tracing::info!(frames = n, "frames from declined members discarded");
            }
        } else {
            return;
        }
        let Some(this) = self.weak.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            if let Err(error) = this.refresh_members().await {
                tracing::debug!(%error, "member list not refreshed after a membership record");
            }
        });
    }

    /// What follows taking a handoff's keys for `applied`: every site on
    /// those channels is asked for the records written before this node could
    /// listen, and frames parked unreadable are opened. Returns how many
    /// channels and frames that came to.
    fn after_handoff(&self, sender: &str, applied: &[String]) -> usize {
        if applied.is_empty() {
            return 0;
        }
        tracing::info!(from = %sender, channels = applied.len(), "channel keys received");
        for c in applied {
            self.request_changes_backfill_all(c);
        }
        self.pull_wake.notify_one();
        let mut n = applied.len();
        for c in applied {
            n += self.apply_held(c);
        }
        n
    }

    /// Decide a handoff's refused channels again once the member list has
    /// been read from the hub (at most once a minute per sender,
    /// [`HANDOFF_REFRESH_MS`]). A channel the sender is still not a member of
    /// is refused for good, and said so.
    fn retry_handoff(&self, sender: &str, channels: Vec<proto::frame::ChannelHandoff>) {
        let Some(this) = self.weak.upgrade() else {
            return;
        };
        let sender = sender.to_string();
        let refresh = {
            let now = now_ms();
            let mut last = self.handoff_refresh.lock().unwrap();
            last.retain(|_, at| now - *at < HANDOFF_REFRESH_MS);
            match last.contains_key(&sender) {
                true => false,
                false => {
                    last.insert(sender.clone(), now);
                    true
                }
            }
        };
        tokio::spawn(async move {
            if refresh {
                if let Err(error) = this.refresh_members().await {
                    tracing::debug!(%error, "member list not refreshed for a key handoff");
                }
            }
            let outcome =
                enroll::apply_peer_key_handoff(&this.store, &this.node_id(), &sender, &channels);
            this.after_handoff(&sender, &outcome.applied);
            if !outcome.refused.is_empty() {
                let names = outcome.refused.join(", ");
                tracing::warn!(from = %sender, channels = %names, "key handoff from a non-member refused");
                this.note_refusal(format!(
                    "key handoff from {sender} refused for {names}: the sender is not a member of \
                     that channel by this node's record"
                ));
            }
        });
    }

    /// Read again from `sender` each review of its on `channel` held open
    /// here that its listing no longer names. Leaving the listing means only
    /// that the review left the owner's queue: approved and published, or
    /// rejected, it is refreshed to what the owner holds, checks and all. It
    /// is gone here only when the owner says it holds no such review; an
    /// owner that cannot be read leaves it as it was, to be asked again at
    /// the next listing.
    ///
    /// Copies an earlier build marked gone on absence alone, never confirmed
    /// by the owner, are read again the same way, a few per listing
    /// ([`GONE_REREADS_PER_LISTING`]): restored to what the owner holds, or
    /// confirmed gone when it refuses, and then not asked about again.
    fn reread_unlisted_reviews(&self, sender: &str, channel: &str, listed: &[String]) {
        let unlisted = match self.store.absent_open_reviews(sender, channel, listed) {
            Ok(unlisted) => unlisted,
            Err(error) => {
                tracing::warn!(%error, "mirrored review absence reconciliation failed");
                return;
            }
        };
        let unconfirmed = self
            .store
            .unconfirmed_gone_reviews(sender, channel)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "unconfirmed gone reviews not read");
                Vec::new()
            });
        let mut gone_asked = 0;
        let asks = unlisted
            .into_iter()
            .map(|id| (id, false))
            .chain(unconfirmed.into_iter().map(|id| (id, true)));
        for (id, gone) in asks {
            if gone && gone_asked >= GONE_REREADS_PER_LISTING {
                break;
            }
            if self.reread(sender, channel, id) {
                gone_asked += usize::from(gone);
            }
        }
    }

    /// A peer heard from again: each of its reviews held here whose reading
    /// again failed while it could not be reached is asked again now, rather
    /// than once its backoff has run out and another listing has come.
    fn reread_after_return(&self, owner: &str) {
        let held = match self.store.rereadable_mirrored_reviews(owner) {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(%error, "mirrored reviews of a returning peer not read");
                return;
            }
        };
        for (id, channel) in held {
            let backed_off = {
                let mut rereading = self.rereading.lock().unwrap();
                match rereading.get(&id) {
                    Some(&after) if after != i64::MAX => rereading.remove(&id).is_some(),
                    _ => false,
                }
            };
            if backed_off {
                self.reread(owner, &channel, id);
            }
        }
    }

    /// Ask each reachable peer that has cards or questions held open here
    /// (only `owner`, when named) for its listing on that channel as it
    /// holds it now, and apply it as a snapshot: what it no longer lists
    /// closes here. A copy decided on its owner while this node slept or
    /// could not pull, or reopened by a frame applied late, then leaves the
    /// queue without waiting for the owner's queue to change or its hourly
    /// snapshot.
    pub fn relist(&self, owner: Option<&str>) {
        let Some(this) = self.weak.upgrade() else {
            return;
        };
        let held = match self.store.open_mirrored_listings(&self.node_id()) {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(%error, "peers' open cards not read for relisting");
                return;
            }
        };
        let now = now_ms();
        for (node, channel) in held {
            if owner.is_some_and(|owner| owner != node) || !self.peer_reachable(&node) {
                continue;
            }
            {
                let key = format!("{node}/{channel}");
                let mut relisting = self.relisting.lock().unwrap();
                if relisting.get(&key).is_some_and(|after| *after > now) {
                    continue;
                }
                relisting.insert(key, now + RELIST_BACKOFF_MS);
            }
            let this = this.clone();
            tokio::spawn(async move { this.relist_from(&node, &channel).await });
        }
    }

    /// [`Self::relist`] for one owner and channel.
    async fn relist_from(&self, owner: &str, channel: &str) {
        let answer = self
            .command(
                owner,
                proto::frame::Command::ListingRead {
                    channel: channel.to_string(),
                },
                Duration::from_secs(self.cfg.mesh.command_timeout_secs.max(1)),
            )
            .await;
        let read = match answer {
            Ok(read) => read,
            // An older owner, one asleep again, or one no longer on the
            // channel: its next listing settles the copies, as before.
            Err(error) => {
                tracing::debug!(%error, from = %owner, %channel, "owner's listing not read");
                return;
            }
        };
        let snapshot = read.get("snapshot").cloned().unwrap_or_default();
        match serde_json::from_value::<Payload>(snapshot) {
            Ok(payload @ Payload::Snapshot { .. }) => {
                let applied = self.mirror.apply(owner, channel, payload);
                if applied != super::mirror::Applied::Stored {
                    tracing::warn!(?applied, from = %owner, %channel, "owner's listing not applied");
                }
            }
            _ => tracing::warn!(from = %owner, %channel, "owner's listing is not a snapshot"),
        }
    }

    /// Hold off reading review `id` again from its owner until `until_ms`,
    /// as a failed read does: for tests that need the owner to have been
    /// unreachable when it was last asked.
    #[doc(hidden)]
    pub fn defer_reread(&self, id: &str, until_ms: i64) {
        self.rereading
            .lock()
            .unwrap()
            .insert(id.to_string(), until_ms);
    }

    /// Ask `owner` for review `id` unless it is being asked already or its
    /// backoff has not run out. Whether it was asked.
    fn reread(&self, owner: &str, channel: &str, id: String) -> bool {
        let Some(this) = self.weak.upgrade() else {
            return false;
        };
        {
            let mut rereading = self.rereading.lock().unwrap();
            if rereading.get(&id).is_some_and(|after| *after > now_ms()) {
                return false;
            }
            rereading.insert(id.clone(), i64::MAX);
        }
        let (owner, channel) = (owner.to_string(), channel.to_string());
        tokio::spawn(async move {
            let settled = this.reread_review(&owner, &channel, &id).await;
            let mut rereading = this.rereading.lock().unwrap();
            match settled {
                true => rereading.remove(&id),
                false => rereading.insert(id, now_ms() + REREAD_BACKOFF_MS),
            };
        });
        true
    }

    /// Whether the owner answered; `false` when it could not be read, to be
    /// asked again after [`REREAD_BACKOFF_MS`].
    async fn reread_review(&self, owner: &str, channel: &str, id: &str) -> bool {
        use super::review_events::{ReviewClosed, ReviewMeta};
        let request = serde_json::json!({ "review_id": id, "channel": channel, "owner": owner });
        let answer = self
            .command(
                owner,
                proto::frame::Command::ReviewRead { request },
                Duration::from_secs(self.cfg.mesh.command_timeout_secs.max(1)),
            )
            .await;
        match answer {
            Ok(read) => {
                let meta = serde_json::from_value::<ReviewMeta>(
                    read.get("review").cloned().unwrap_or_default(),
                );
                match meta {
                    Ok(m) if m.id == id && m.node_id == owner && m.channel == channel => {
                        // The outcome first, onto the copy as it is held (open,
                        // or gone unconfirmed); then the listing as the owner
                        // holds it now.
                        let outcome = read
                            .get("outcome")
                            .cloned()
                            .and_then(|o| serde_json::from_value::<ReviewClosed>(o).ok());
                        let stored = outcome
                            .map(|o| self.store.close_mirrored_review(owner, channel, &o))
                            .unwrap_or(Ok(false))
                            .and_then(|_| self.store.upsert_review_meta(&m));
                        match stored {
                            Ok(true) => self.mirror.publish_queue(),
                            Ok(false) => {
                                tracing::warn!(review = %id, from = %owner, "a reread review names another owner; not stored")
                            }
                            Err(error) => {
                                tracing::warn!(%error, review = %id, "reread review not stored")
                            }
                        }
                    }
                    _ => {
                        tracing::warn!(review = %id, from = %owner, "the owner's answer is not that review; not stored")
                    }
                }
            }
            // The owner holds no such review, or will not give it (a channel
            // it no longer shares): either way it has left the queue there,
            // and asking again changes nothing.
            Err(super::forward::CommandError::Refused(why)) => {
                if why != crate::http::api::NO_SUCH_REVIEW {
                    tracing::info!(review = %id, from = %owner, %why, "the owner refused an unlisted review; marked gone");
                }
                match self.store.gone_mirrored_review(owner, id) {
                    Ok(true) => self.mirror.publish_queue(),
                    Ok(false) => {}
                    Err(error) => tracing::warn!(%error, review = %id, "review not marked gone"),
                }
            }
            Err(error) => {
                tracing::debug!(%error, review = %id, from = %owner, "unlisted review not read from its owner; asked again later");
                return false;
            }
        }
        // The owner has answered for it: a copy still gone here (one it
        // refused, or whose answer could not be stored) is not asked again.
        if let Err(error) = self.store.confirm_gone_mirrored_review(owner, id) {
            tracing::warn!(%error, review = %id, "gone review not confirmed");
        }
        true
    }

    // ------------------------------------------------------------ presence

    /// Announce this node on `@mesh`: posted directly, not queued, because a
    /// stale hello is worse than none.
    /// Say this node's state on `@mesh` when it changed since the last hello,
    /// [`HELLO_REFRESH_MS`] after that one, or after the hub came back.
    /// Returns whether one was sent. Presence does not ride on it: the hub
    /// sees for itself who is connected.
    pub async fn hello(&self) -> Result<bool, HubError> {
        self.hello_at(now_ms()).await
    }

    /// Stall the outbox, or let it drain again: for tests of a peer whose
    /// frames reach the hub late while its hellos do not.
    #[doc(hidden)]
    pub fn stall_outbox(&self, stalled: bool) {
        self.outbox_stalled.store(stalled, Ordering::Relaxed);
        if !stalled {
            self.drain_wake.notify_one();
        }
    }

    /// [`Self::hello`] at a given time, for tests of the refresh.
    #[doc(hidden)]
    pub async fn hello_at(&self, now: i64) -> Result<bool, HubError> {
        let Some(row) = self
            .store
            .get_node(&self.node_id())
            .map_err(|e| HubError::Local(e.to_string()))?
        else {
            return Err(HubError::Local("no self node row yet".into()));
        };
        let ring = self.keyring(MESH_CHANNEL)?;
        let mut node = row.to_json();
        // Where its interface is, and whether it is the mesh's home: where a
        // browser with no session on a peer is sent to sign in (#1298).
        if let Some(origin) = self.cfg.public_origin() {
            node["public_origin"] = serde_json::Value::String(origin);
        }
        if self.cfg.mesh.home {
            node["home"] = serde_json::Value::Bool(true);
            // Its live sessions, so one that ends here ends on every node
            // within a heartbeat: a change makes the hello due.
            node["home_sessions"] =
                serde_json::json!(crate::http::mesh_auth::live_home_sessions(&self.store, now));
        }
        // How far behind its outbox is: listings, commands and answers wait
        // there while this hello goes straight to the hub, so a peer can tell
        // a present node from one whose decisions it will hear of late.
        if let Ok((depth, oldest)) = self.store.outbox_depth() {
            node["outbox"] = super::lag::own(depth, oldest, now);
        }
        let said = hello_hash(&node);
        let due = match *self.hello_sent.lock().unwrap() {
            Some((hash, at)) => hash != said || now - at >= HELLO_REFRESH_MS,
            None => true,
        };
        if !due {
            return Ok(false);
        }
        let payload = Payload::Hello {
            node,
            contract: proto::CONTRACT_VERSION,
        };
        let env = Envelope::seal_channel(
            &self.identity,
            MESH_CHANNEL,
            None,
            &ring,
            &payload,
            now_ms(),
        )
        .map_err(|e| HubError::Local(e.to_string()))?;
        let body = serde_json::to_vec(&env).map_err(|e| HubError::Local(e.to_string()))?;
        match self.post("/v0/frames", body).await {
            Ok(_) => {
                self.set_state_ok();
                *self.hello_sent.lock().unwrap() = Some((said, now));
                Ok(true)
            }
            Err(e) => {
                self.note_failure(&e);
                Err(e)
            }
        }
    }

    /// This node's open state per channel, queued for peers: only on a
    /// channel another node shares, and only when the state or that channel's
    /// members changed since the last one sent there, or it is
    /// [`SNAPSHOT_REFRESH_MS`] old. Unchanged state was resent every ten
    /// minutes before, which filled the hub with copies nobody needed.
    pub fn send_snapshots(&self) {
        self.send_snapshots_at(now_ms());
    }

    /// [`Self::send_snapshots`] as of `now`. Returns the channels sent to.
    pub fn send_snapshots_at(&self, now: i64) -> Vec<String> {
        let me = self.node_id();
        let mut sent = Vec::new();
        for (channel, payload) in frames::snapshots(&self.store, &me) {
            let mut others = self.store.nodes_in_channel(&channel).unwrap_or_default();
            others.retain(|n| *n != me);
            if others.is_empty() {
                // No node to read it. Forget what was sent, so the first
                // snapshot after a node joins goes out.
                self.snapshots_sent.lock().unwrap().remove(&channel);
                continue;
            }
            let Ok(bytes) = serde_json::to_vec(&payload) else {
                continue;
            };
            let hash = Sha256::digest(&bytes).into();
            let due = self
                .snapshots_sent
                .lock()
                .unwrap()
                .get(&channel)
                .is_none_or(|last| {
                    last.hash != hash
                        || last.others != others
                        || now - last.sent_ms >= SNAPSHOT_REFRESH_MS
                });
            if !due {
                continue;
            }
            if self.enqueue(&channel, None, &payload).is_ok() {
                self.snapshots_sent.lock().unwrap().insert(
                    channel.clone(),
                    SentSnapshot {
                        hash,
                        sent_ms: now,
                        others,
                    },
                );
                sent.push(channel);
            }
        }
        // Beside each snapshot, the schedules on its channel: a peer that
        // joined or fell behind learns them without waiting for a change.
        for (channel, payload) in frames::schedules(&self.store, &me) {
            if sent.contains(&channel) {
                let _ = self.enqueue(&channel, None, &payload);
            }
        }
        // And the channel's repository records, signed by the operator key
        // wherever they were: a node that joined, or was away past the hub's
        // retention, learns each repository's setup.
        for channel in &sent {
            let records = self.store.repo_records_in(channel).unwrap_or_default();
            if !records.is_empty() {
                let _ = self.enqueue(channel, None, &Payload::RepoRecords { records });
            }
            // And the credentials bound to it, sealed to its nodes.
            let credentials = self.credential_records_in(channel);
            if !credentials.is_empty() {
                let _ = self.enqueue(channel, None, &Payload::CredentialRecords { credentials });
            }
            // And its settings, signed by the operator key.
            let settings = self.store.setting_records_in(channel).unwrap_or_default();
            if !settings.is_empty() {
                let _ = self.enqueue(
                    channel,
                    None,
                    &Payload::SettingRecords { records: settings },
                );
            }
            // With how this node's builds of them stand.
            let builds = self.store.repo_builds_of(&me, channel).unwrap_or_default();
            if !builds.is_empty() {
                let _ = self.enqueue(channel, None, &Payload::RepoBuilds { builds });
            }
        }
        sent
    }

    /// Move this node's `[[repo]]` entries towards the channels' records
    /// (`crate::repo_migration`): where the operator key is, sign what
    /// nothing disagrees with; elsewhere, send the entries to the nodes that
    /// hold it, when they changed or an hour on. How many records it signed
    /// or proposals it sent.
    pub fn repo_tick_at(&self, now: i64) -> usize {
        if !crate::repo_records::record_mode(&self.cfg) {
            return 0;
        }
        let me = self.node_id();
        if crate::policy::bundle::holds_key() {
            let mut settings = crate::channel_settings::settle(&self.store);
            if let Some(list) = crate::node_list::settle(&self.cfg, &self.store, &me) {
                settings.push(list);
            }
            settings.extend(crate::channel_settings::settle_proposals(&self.store));
            if !settings.is_empty() {
                self.cfg.recorded.send_settings(settings);
                self.send_settings();
            }
            let signed = crate::repo_migration::settle(&self.cfg, &self.store, &me, now);
            if !signed.is_empty() {
                self.send_signed_records();
            }
            return signed.len();
        }
        self.send_edits_at(now, false);
        self.send_setting_proposals_at(now);
        let proposals = crate::repo_migration::proposals(&self.cfg, &self.store, now);
        let Ok(bytes) = serde_json::to_vec(&proposals) else {
            return 0;
        };
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let due = match *self.proposals_sent.lock().unwrap() {
            None => !proposals.is_empty(),
            Some((last, at)) => last != hash || now - at >= 3600 * 1000,
        };
        if !due {
            return 0;
        }
        let holders: Vec<String> = self
            .store
            .list_nodes()
            .unwrap_or_default()
            .into_iter()
            .filter(|node| node.holds_operator_key == Some(true) && node.id != me)
            .map(|node| node.id)
            .collect();
        let mut sent = 0;
        for holder in &holders {
            let payload = Payload::RepoProposals {
                proposals: proposals.clone(),
            };
            match self.enqueue_direct(MESH_CHANNEL, holder, &payload) {
                Ok(()) => sent += 1,
                Err(error) => {
                    tracing::debug!(%holder, %error, "repository proposals not queued")
                }
            }
        }
        if sent > 0 {
            *self.proposals_sent.lock().unwrap() = Some((hash, now));
        }
        sent
    }

    /// Send each repository record this node signs to the channel that owns
    /// it, as it is signed.
    async fn records_loop(&self) {
        loop {
            self.cfg.recorded.signed().await;
            self.send_signed_records();
            self.send_settings();
            self.send_builds();
            self.send_edits_at(now_ms(), true);
        }
    }

    /// Send the channel settings this node holds that no record says, or
    /// that a first record overwrote, to the nodes that hold the operator
    /// key: when they changed, or an hour on. How many nodes they were
    /// queued for.
    pub fn send_setting_proposals_at(&self, now: i64) -> usize {
        if !crate::repo_records::record_mode(&self.cfg) || crate::policy::bundle::holds_key() {
            return 0;
        }
        let proposals = crate::channel_settings::own_proposals(&self.store);
        let Ok(bytes) = serde_json::to_vec(&proposals) else {
            return 0;
        };
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let due = match *self.setting_proposals_sent.lock().unwrap() {
            None => !proposals.is_empty(),
            Some((last, at)) => last != hash || now - at >= 3600 * 1000,
        };
        if !due {
            return 0;
        }
        let mut sent = 0;
        for holder in self.key_holders() {
            let payload = Payload::SettingProposals {
                proposals: proposals.clone(),
            };
            match self.enqueue_direct(MESH_CHANNEL, &holder, &payload) {
                Ok(()) => sent += 1,
                Err(error) => {
                    tracing::debug!(%holder, %error, "channel setting proposals not queued")
                }
            }
        }
        if sent > 0 {
            *self.setting_proposals_sent.lock().unwrap() = Some((hash, now));
        }
        sent
    }

    /// The nodes this one knows hold the operator key, itself aside.
    fn key_holders(&self) -> Vec<String> {
        let me = self.node_id();
        self.store
            .list_nodes()
            .unwrap_or_default()
            .into_iter()
            .filter(|node| node.holds_operator_key == Some(true) && node.id != me)
            .map(|node| node.id)
            .collect()
    }

    /// Send this node's pending edits of the channels' repository setups to
    /// the nodes that hold the operator key: when `now` is asked for, when
    /// they changed, or an hour on. How many nodes they were queued for.
    pub fn send_edits_at(&self, now: i64, force: bool) -> usize {
        if !crate::repo_records::record_mode(&self.cfg) || crate::policy::bundle::holds_key() {
            return 0;
        }
        let edits = crate::repo_records::pending_edits(&self.store);
        if edits.is_empty() {
            return 0;
        }
        let Ok(bytes) = serde_json::to_vec(&edits) else {
            return 0;
        };
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let due = force
            || match *self.edits_sent.lock().unwrap() {
                None => true,
                Some((last, at)) => last != hash || now - at >= 3600 * 1000,
            };
        if !due {
            return 0;
        }
        let mut sent = 0;
        for holder in self.key_holders() {
            let payload = Payload::RepoEdits {
                edits: edits.clone(),
            };
            match self.enqueue_direct(MESH_CHANNEL, &holder, &payload) {
                Ok(()) => sent += 1,
                Err(error) => tracing::debug!(%holder, %error, "repository edits not queued"),
            }
        }
        if sent > 0 {
            *self.edits_sent.lock().unwrap() = Some((hash, now));
        }
        sent
    }

    /// The mesh's own settings (which plugins it runs), signed by the
    /// operator key, on `@mesh`: a node that joined, or was away past the
    /// hub's retention, learns them. Any member passes them along.
    pub fn send_mesh_settings(&self) {
        let records = self
            .store
            .setting_records_in(MESH_CHANNEL)
            .unwrap_or_default();
        if !records.is_empty() {
            let _ = self.enqueue(MESH_CHANNEL, None, &Payload::SettingRecords { records });
        }
    }

    /// Queue the channel settings this node signed and has not yet sent,
    /// each on its own channel. One not queued is not lost: the channel's
    /// settings go beside its next snapshot.
    pub fn send_settings(&self) -> usize {
        let mut by_channel: std::collections::BTreeMap<String, Vec<_>> = Default::default();
        for record in self.cfg.recorded.take_settings() {
            by_channel
                .entry(record.channel.clone())
                .or_default()
                .push(record);
        }
        let mut sent = 0;
        for (channel, records) in by_channel {
            let count = records.len();
            match self.enqueue(&channel, None, &Payload::SettingRecords { records }) {
                Ok(()) => sent += count,
                Err(error) => {
                    tracing::warn!(%channel, %error, "channel settings not queued; they go with the next snapshot")
                }
            }
        }
        sent
    }

    /// Queue what this node said of its builds and has not yet sent, each
    /// on its repository's channel. One not queued is not lost: the
    /// channel's next snapshot carries the latest.
    pub fn send_builds(&self) -> usize {
        let mut by_channel: std::collections::BTreeMap<String, Vec<_>> = Default::default();
        for (channel, build) in self.cfg.recorded.take_builds() {
            let builds = by_channel.entry(channel).or_default();
            // Only the latest for each repository.
            builds.retain(|b: &proto::repo_record::RepoBuild| b.repo != build.repo);
            builds.push(build);
        }
        let mut sent = 0;
        for (channel, builds) in by_channel {
            let count = builds.len();
            match self.enqueue(&channel, None, &Payload::RepoBuilds { builds }) {
                Ok(()) => sent += count,
                Err(error) => {
                    tracing::debug!(%channel, %error, "repository build states not queued; they go with the next snapshot")
                }
            }
        }
        sent
    }

    /// Queue the records this node signed and has not yet sent, each on its
    /// own channel.
    pub fn send_signed_records(&self) -> usize {
        let mut by_channel: std::collections::BTreeMap<String, Vec<_>> = Default::default();
        for record in self.cfg.recorded.take_outgoing() {
            by_channel
                .entry(record.channel.clone())
                .or_default()
                .push(record);
        }
        let mut sent = 0;
        for (channel, records) in by_channel {
            let count = records.len();
            match self.enqueue(&channel, None, &Payload::RepoRecords { records }) {
                Ok(()) => sent += count,
                // Not lost: the channel's records go beside its next snapshot.
                Err(error) => {
                    tracing::warn!(%channel, %error, "repository records not queued; they go with the next snapshot")
                }
            }
        }
        sent
    }

    /// Queue privacy-preserving aggregates only for channels whose members
    /// explicitly shared their key with the hub replica. Failure is local to
    /// the optional rollup: documents, work, and local metrics never depend on
    /// its delivery.
    pub fn send_rollups(&self) {
        for (channel, payload) in frames::rollups(&self.store, &self.node_id()) {
            if let Err(error) = self.enqueue(&channel, None, &payload) {
                tracing::debug!(channel, error = %error, "hub rollup not queued");
            }
        }
    }

    /// Refresh the member list: peers' sealing keys and channel bindings, and
    /// a placeholder node row for any member we have not heard from.
    pub async fn refresh_members(&self) -> Result<usize, HubError> {
        let list: Vec<Value> = serde_json::from_value(self.get_json("/v0/members").await?)
            .map_err(|e| HubError::Local(e.to_string()))?;
        let me = self.node_id();
        let mut n = 0;
        // What the hub says of each member, kept to show beside a member the
        // node list leaves out (#1658).
        let entries: Vec<crate::unlisted_members::HubEntry> = list
            .iter()
            .filter_map(crate::unlisted_members::HubEntry::from_member)
            .collect();
        crate::unlisted_members::keep(&self.store, &entries);
        // A peer's cards on a channel it left are closed here: it lists
        // nothing there any more to close them by.
        let mut closed = 0;
        for m in &list {
            let Some(id) = m["node_id"].as_str() else {
                continue;
            };
            let channels: Vec<String> = m["channels"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if id == me {
                let _ = self.store.node_channels_set(id, &channels);
                continue;
            }
            if let Some(x) = m["x25519_pub"].as_str().filter(|x| !x.is_empty()) {
                self.peers
                    .lock()
                    .unwrap()
                    .insert(id.to_string(), x.to_string());
            }
            // The hub as a replica is a member with a sealing key, never a
            // peer node: it says no hello and runs no session.
            if m["role"].as_str() == Some("hub") {
                continue;
            }
            // A member the hub lists but the mesh's signed node list does
            // not is granted no channel here.
            let channels = if crate::node_list::admits(&self.store, id) {
                channels
            } else {
                Vec::new()
            };
            self.hub_presence
                .lock()
                .unwrap()
                .insert(id.to_string(), m["connected"].as_bool().unwrap_or(false));
            let _ = self.store.node_channels_set(id, &channels);
            closed += self
                .store
                .expire_permissions_off_channels(id)
                .unwrap_or_default();
            n += 1;
            if self.store.get_node(id).ok().flatten().is_none() {
                let _ = self.store.put_node(&NodeRow {
                    id: id.to_string(),
                    name: super::admin::without_hidden(m["name"].as_str().unwrap_or("")),
                    state: "unknown".into(),
                    failed_check: None,
                    failed_detail: None,
                    harness_id: String::new(),
                    harness_pinned: String::new(),
                    harness_found: None,
                    models_json: None,
                    checked_at_ms: None,
                    is_self: 0,
                    x25519_pub: m["x25519_pub"].as_str().map(String::from),
                    last_seen_ms: None,
                    reachable: 0,
                    providers_json: None,
                    app_version: None,
                    wire_contract: None,
                    policy_identity: None,
                    policy_sha256: None,
                    policy_receipt_v1: None,
                    harnesses_json: None,
                    runtimes_json: None,
                    holds_operator_key: None,
                    transfer_version: None,
                });
            }
            let _ = self.store.set_last_seen(id, m["last_seen_ms"].as_i64());
        }
        // A membership response is a snapshot, not an incremental add list.
        // Clear departed peers' channel grants so authorization never trusts a
        // stale row after the hub has revoked a node.
        let current: std::collections::HashSet<&str> = list
            .iter()
            .filter_map(|member| member["node_id"].as_str())
            .collect();
        for node in self.store.list_nodes().unwrap_or_default() {
            if node.is_self == 0 && !current.contains(node.id.as_str()) {
                let _ = self.store.node_channels_set(&node.id, &[]);
                closed += self
                    .store
                    .expire_permissions_off_channels(&node.id)
                    .unwrap_or_default();
                self.peers.lock().unwrap().remove(&node.id);
                self.hub_presence.lock().unwrap().remove(&node.id);
            }
        }
        if closed > 0 {
            if let Ok(waiting) = self.store.open_permission_views() {
                self.bus.publish_untapped(Frame::Queue { waiting });
            }
        }
        // A member the node list leaves out is a card for the mesh, raised
        // here when this node raises them; this node's own cards go out on
        // `@mesh` like any queue it lists.
        if crate::unlisted_members::sweep(&self.cfg, &self.store, &me, &entries) {
            if let Ok(waiting) = self.store.open_permission_views() {
                self.bus.publish(Frame::Queue { waiting });
            }
        }
        self.set_state_ok();
        self.presence_tick();
        Ok(n)
    }

    /// Recompute which peers count as reachable: the hub is up and lists the
    /// peer connected (holding its events stream). Publishes a node frame per
    /// change. A peer becoming reachable is the one moment a returning peer
    /// is caught up: what was held back for it is sent, and its reviews whose
    /// reading failed meanwhile are read again.
    pub fn presence_tick(&self) {
        let hub_up = matches!(self.state.borrow().hub, HubState::Connected);
        let connected = self.hub_presence.lock().unwrap().clone();
        for n in self.store.list_nodes().unwrap_or_default() {
            if n.is_self != 0 {
                continue;
            }
            let reachable = hub_up && connected.get(&n.id).copied().unwrap_or(false);
            if self.store.set_reachable(&n.id, reachable).unwrap_or(false) {
                if let Ok(Some(row)) = self.store.get_node(&n.id) {
                    self.bus.publish_untapped(Frame::Node(row.to_json()));
                }
                if reachable {
                    self.reconcile_deliveries(Some(&n.id));
                    self.reread_after_return(&n.id);
                    self.relist(Some(&n.id));
                }
            }
        }
    }

    /// Set a peer's hub-reported presence and recompute reachability, as a
    /// member list naming it would. For tests that drive a peer's coming and
    /// going without holding real event streams.
    #[doc(hidden)]
    pub fn note_hub_presence(&self, peer: &str, connected: bool) {
        self.hub_presence
            .lock()
            .unwrap()
            .insert(peer.to_string(), connected);
        self.presence_tick();
    }

    pub fn wake_pull(&self) {
        self.pull_wake.notify_one();
    }

    // --------------------------------------------------------------- loops

    async fn tap_loop(&self, mut rx: mpsc::Receiver<Frame>) {
        while let Some(frame) = rx.recv().await {
            self.on_frame(&frame);
        }
    }

    async fn drain_loop(&self) {
        let mut backoff = Duration::from_secs(1);
        loop {
            match self.drain_once().await {
                Ok(_) => {
                    backoff = Duration::from_secs(1);
                    tokio::select! {
                        _ = self.drain_wake.notified() => {}
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    }
                }
                Err(_) => {
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
            }
        }
    }

    async fn pull_loop(&self) {
        let poll = Duration::from_secs(self.cfg.mesh.poll_secs.max(1));
        loop {
            if let Err(e) = self.pull_once().await {
                self.note_failure(&e);
            }
            tokio::select! {
                _ = self.pull_wake.notified() => {}
                _ = tokio::time::sleep(poll) => {}
            }
        }
    }

    async fn sse_loop(&self) {
        let mut backoff = Duration::from_secs(1);
        loop {
            match self.sse_once().await {
                Ok(()) => backoff = Duration::from_secs(1),
                Err(e) => {
                    tracing::debug!(error = %e, "hub event stream ended");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// One connection to `/v0/events`, held until it ends: `frames` wakes a
    /// pull, `members` a member refresh, `sync` both. Holding it is what the
    /// hub counts as this node being connected.
    pub async fn sse_once(&self) -> Result<(), HubError> {
        let path = "/v0/events";
        let ts = now_unix();
        let dialled = self.hub_url();
        let mut req = self.http.get(format!("{dialled}{path}"));
        for (k, v) in super::hub_headers::signed(&self.identity, "GET", path, b"", ts) {
            req = req.header(k, v);
        }
        let res = req.send().await.map_err(|e| transport(&e))?;
        self.note_moved(res.headers());
        if !res.status().is_success() {
            return Err(HubError::Refused {
                status: res.status().as_u16(),
                body: res.text().await.unwrap_or_default(),
            });
        }
        self.set_state_ok();
        let mut stream = res.bytes_stream();
        let mut buf = String::new();
        while let Some(chunk) = stream.next().await {
            // The mesh moved while this stream was open: reconnect there.
            if self.hub_url() != dialled {
                return Ok(());
            }
            let chunk = chunk.map_err(|e| transport(&e))?;
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(i) = buf.find('\n') {
                let line = buf[..i].trim().to_string();
                buf.drain(..=i);
                match line.as_str() {
                    "event: frames" => self.pull_wake.notify_one(),
                    "event: members" => self.members_wake.notify_one(),
                    "event: sync" => {
                        self.pull_wake.notify_one();
                        self.members_wake.notify_one();
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    async fn heartbeat_loop(&self) {
        let every = Duration::from_secs(self.cfg.mesh.heartbeat_secs.max(5));
        let mut n: u64 = 0;
        loop {
            // Says something only when this node's state changed, or after a
            // while, or after the hub came back; presence is the hub's own.
            let _ = self.hello().await;
            let hub_up = matches!(self.state.borrow().hub, HubState::Connected);
            if hub_up && n.is_multiple_of(10) {
                self.send_snapshots();
                self.send_rollups();
                self.repo_tick_at(now_ms());
                self.send_mesh_settings();
                // Also what picks up a rollout `tracon policy push` wrote to
                // the shared database.
                self.reconcile_deliveries(None);
            }
            n += 1;
            tokio::time::sleep(every).await;
        }
    }

    /// Mark the watched reviews a local frame may have changed the detail of:
    /// any, when the queue is republished; the one a reviewer or a
    /// publication is about, when it moves.
    fn note_watched_change(&self, frame: &Frame) {
        let watched = self.watches.watched();
        if watched.is_empty() {
            return;
        }
        let touched: Vec<String> = match frame {
            Frame::Reviews { .. } => watched,
            Frame::Session(row) => row
                .review_id
                .iter()
                .filter(|id| watched.contains(id))
                .cloned()
                .collect(),
            Frame::Publication(v) => v["review_id"]
                .as_str()
                .filter(|id| watched.iter().any(|w| w == id))
                .map(|id| vec![id.to_string()])
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if touched.is_empty() {
            return;
        }
        self.review_dirty.lock().unwrap().extend(touched);
        self.push_wake.notify_one();
    }

    /// Push watched reviews' changes, a moment after the first change so a
    /// burst goes as one; and let go of watches that lapsed.
    async fn watch_loop(&self) {
        const EXPIRE_EVERY: Duration = Duration::from_secs(15);
        let mut expired_at = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = self.push_wake.notified() => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    self.push_dirty().await;
                }
                _ = tokio::time::sleep(EXPIRE_EVERY) => {}
            }
            if expired_at.elapsed() >= EXPIRE_EVERY {
                expired_at = tokio::time::Instant::now();
                self.expire_watches(now_ms());
            }
        }
    }

    /// A review this node owns changed in a way no frame says (its threads,
    /// say): push its watchers what changed.
    pub fn review_changed(&self, id: &str) {
        if self.watches.watchers(id).is_empty() {
            return;
        }
        self.review_dirty.lock().unwrap().insert(id.to_string());
        self.push_wake.notify_one();
    }

    /// Push what is waiting to be pushed, now.
    pub async fn push_dirty(&self) {
        let ids: Vec<String> = self.review_dirty.lock().unwrap().drain().collect();
        if ids.is_empty() {
            return;
        }
        if let Some(executor) = self.executor.get() {
            executor.push_reviews(&ids).await;
        }
    }

    /// Let go of watches on this node's reviews that lapsed unrenewed or
    /// whose watcher cannot be reached, and tell the channels who still
    /// watches. The claim itself is left to the sweeper's grace, as a closed
    /// tab here would be.
    pub fn expire_watches(&self, now: i64) {
        let changed = self.watches.expire(now, |node| self.peer_reachable(node));
        if !changed.is_empty() {
            self.send_review_events();
        }
    }

    /// Poll the hub for each invitation this node has open and unanswered,
    /// every few seconds, whether or not a page is open on it (#1653). The
    /// invitations are in the store, so this resumes after a restart.
    async fn invitations_loop(&self) {
        loop {
            self.poll_invitations().await;
            tokio::select! {
                _ = self.invitations_wake.notified() => {}
                _ = tokio::time::sleep(INVITATION_POLL) => {}
            }
        }
    }

    /// Poll now, as the loop does: after an invitation was opened.
    pub fn wake_invitations(&self) {
        self.invitations_wake.notify_one();
    }

    /// Ask the hub once for each unanswered invitation. An answer is kept
    /// and raises the card for the mesh. How many answers were taken.
    pub async fn poll_invitations(&self) -> usize {
        let now = now_ms();
        let mut taken = 0;
        for kept in crate::invitations::unanswered(&self.store, now) {
            taken += usize::from(self.poll_invitation(&kept.code).await.unwrap_or(false));
        }
        taken
    }

    /// Ask the hub for the invitation `code` once, if it still waits for an
    /// answer: whether an answer was taken now.
    pub async fn poll_invitation(&self, code: &str) -> Result<bool, enroll::EnrollError> {
        let now = now_ms();
        let Some(kept) = crate::invitations::get(&self.store, code) else {
            return Ok(false);
        };
        if kept.state_at(now) != crate::invitations::WAITING {
            return Ok(false);
        }
        let Some(request) = enroll::poll_invite(&self.identity, &self.hub_url(), code).await?
        else {
            return Ok(false);
        };
        let me = self.node_id();
        match crate::invitations::take_answer(&self.store, &me, code, request, now_ms()) {
            Ok(_) => {
                tracing::info!(%code, "a joining node answered an invitation; it waits for the operator");
                if let Ok(waiting) = self.store.open_permission_views() {
                    self.bus.publish(Frame::Queue { waiting });
                }
                Ok(true)
            }
            Err(error) => {
                tracing::warn!(%code, %error, "an invitation's answer could not be kept");
                Err(enroll::EnrollError::Local(error.to_string()))
            }
        }
    }

    /// The member list, read again when the hub pokes `members` (a member
    /// connected or disconnected) or `sync`, and every five heartbeats
    /// regardless. Presence comes from it.
    async fn members_loop(&self) {
        let every = Duration::from_secs(5 * self.cfg.mesh.heartbeat_secs.max(5));
        loop {
            if let Err(e) = self.refresh_members().await {
                self.note_failure(&e);
            }
            tokio::select! {
                _ = self.members_wake.notified() => {}
                _ = tokio::time::sleep(every) => {}
            }
        }
    }

    // ----------------------------------------------------------- transport

    pub(super) async fn post(&self, path: &str, body: Vec<u8>) -> Result<Value, HubError> {
        let ts = now_unix();
        let mut req = self
            .http
            .post(format!("{}{}", self.hub_url(), path))
            .header("content-type", "application/json");
        for (k, v) in super::hub_headers::signed(&self.identity, "POST", path, &body, ts) {
            req = req.header(k, v);
        }
        let res = req.body(body).send().await.map_err(|e| transport(&e))?;
        self.note_moved(res.headers());
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(HubError::Refused {
                status: status.as_u16(),
                body: text,
            });
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// Read the hub's aggregate for one channel. This is deliberately narrower
    /// than exposing the transport helper: callers cannot turn the node into a
    /// signed arbitrary-hub proxy.
    pub async fn rollups(&self, channel: &str) -> Result<Value, HubError> {
        if !proto::frame::valid_channel(channel) || channel == MESH_CHANNEL {
            return Err(HubError::Local("invalid rollup channel".into()));
        }
        let path = format!("/v0/rollups?channel={channel}");
        match self.get_json(&path).await {
            Ok(value) => {
                self.set_state_ok();
                Ok(value)
            }
            Err(error) => {
                if error.is_unreachable() {
                    self.set_state_down(error.to_string());
                }
                Err(error)
            }
        }
    }

    async fn get_json(&self, path: &str) -> Result<Value, HubError> {
        let send = || {
            let ts = now_unix();
            let mut req = self.http.get(format!("{}{}", self.hub_url(), path));
            for (k, v) in super::hub_headers::signed(&self.identity, "GET", path, b"", ts) {
                req = req.header(k, v);
            }
            req.send()
        };
        // A GET is safe to send twice. One that failed before any answer,
        // typically on a pooled connection the far side had just closed, is
        // sent once more, on a fresh connection, before the hub counts as
        // down: otherwise one stale connection dims every peer.
        let res = match send().await {
            Ok(res) => res,
            Err(e) if e.is_connect() || e.is_request() => {
                tracing::debug!(error = %error_chain(&e), path, "hub request failed; retrying once");
                send().await.map_err(|e| transport(&e))?
            }
            Err(e) => return Err(transport(&e)),
        };
        self.note_moved(res.headers());
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(HubError::Refused {
                status: status.as_u16(),
                body: text,
            });
        }
        serde_json::from_str(&text).map_err(|e| HubError::Transport(e.to_string()))
    }

    /// A signed GET for one-shot commands that have no running client.
    pub async fn get_once(
        identity: &Identity,
        hub_url: &str,
        path: &str,
    ) -> Result<Value, HubError> {
        let hub_url = hub_url.trim_end_matches('/');
        let ts = now_unix();
        let mut req = reqwest::Client::new().get(format!("{hub_url}{path}"));
        for (k, v) in super::hub_headers::signed(identity, "GET", path, b"", ts) {
            req = req.header(k, v);
        }
        let res = req.send().await.map_err(|e| transport(&e))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(HubError::Refused {
                status: status.as_u16(),
                body: text,
            });
        }
        serde_json::from_str(&text).map_err(|e| HubError::Transport(e.to_string()))
    }

    // --------------------------------------------------------------- state

    // The watch's modify closure holds its write lock, so nothing that reads
    // the state (`snapshot`, `presence_tick`) may run inside it: the side
    // effects of a transition happen after the closure returns.

    fn set_state_ok(&self) {
        let now = now_ms();
        let mut down_since = None;
        let was_down = self.state.send_if_modified(|s| {
            if let HubState::Unreachable { since_ms } = s.hub {
                down_since = Some(since_ms);
            }
            s.hub = HubState::Connected;
            s.last_ok_ms = Some(now);
            s.last_error = None;
            down_since.is_some()
        });
        if was_down {
            // Every client starts unreachable, so this also marks each start.
            let down_ms = now - down_since.unwrap_or(now);
            tracing::info!(down_ms, "hub reachable");
            self.delivered.store(0, Ordering::Relaxed);
            // Say hello again at the next heartbeat: frames may have been
            // lost while the hub was away.
            *self.hello_sent.lock().unwrap() = None;
            self.bus
                .publish_untapped(Frame::Mesh(serde_json::json!(self.snapshot())));
            self.pull_wake.notify_one();
            self.drain_wake.notify_one();
            // Who is connected may have changed while the hub was away: read
            // the member list again, and until then count peers reachable as
            // the hub last listed them.
            self.members_wake.notify_one();
            self.presence_tick();
            self.reconcile_deliveries(None);
            // Cards a peer decided while this node could not pull may still
            // show waiting here; ask each owner for what it holds now.
            self.relist(None);
        }
    }

    fn set_state_down(&self, error: String) {
        let now = now_ms();
        let was_up = self.state.send_if_modified(|s| {
            let was_up = matches!(s.hub, HubState::Connected);
            if was_up {
                tracing::warn!(error = %error, "hub unreachable");
                s.hub = HubState::Unreachable { since_ms: now };
            }
            s.last_error = Some(error);
            was_up
        });
        if was_up {
            self.bus
                .publish_untapped(Frame::Mesh(serde_json::json!(self.snapshot())));
            self.presence_tick();
        }
    }

    /// A request to the hub failed. Only an unreachable hub is marked down; a
    /// refusal is recorded, and logged when it differs from the last one so a
    /// refusal repeated every heartbeat is not repeated in the log.
    fn note_failure(&self, error: &HubError) {
        match error {
            HubError::Refused { status, body } if *status < 500 => {
                let what = format!("{status}: {body}");
                if self.state.borrow().last_refusal.as_deref() != Some(what.as_str()) {
                    tracing::warn!(status, body = %body, "hub refused a request");
                }
                self.note_refusal(what);
            }
            HubError::Local(e) => tracing::warn!(error = %e, "mesh request not sent"),
            _ => self.set_state_down(error.to_string()),
        }
    }

    pub(crate) fn note_refusal(&self, what: String) {
        self.state.send_modify(|s| s.last_refusal = Some(what));
    }
}

/// How long an idle connection to the hub is kept for reuse.
const HUB_POOL_IDLE: Duration = Duration::from_secs(20);

/// A transport failure with its causes. reqwest's own message is only
/// "error sending request for url (…)"; why (a reset, a closed connection,
/// DNS, TLS, a timeout) is in the source chain, and the log needs it.
fn transport(e: &reqwest::Error) -> HubError {
    HubError::Transport(error_chain(e))
}

/// `e` and each of its sources, joined with ": ", skipping a source whose
/// message repeats the one before it.
pub(crate) fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut last = out.clone();
    let mut source = e.source();
    while let Some(s) = source {
        let msg = s.to_string();
        if msg != last && !last.ends_with(&msg) {
            out.push_str(": ");
            out.push_str(&msg);
        }
        last = msg;
        source = s.source();
    }
    out
}

/// What a hello says, hashed without the fields that change with no news for
/// a peer: the receiver sets presence itself, and the boundary check's time
/// moves on every check.
fn hello_hash(node: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut said = node.clone();
    if let Some(o) = said.as_object_mut() {
        for volatile in ["checked_at_ms", "reachable", "last_seen_ms", "is_self"] {
            o.remove(volatile);
        }
        // Its outbox only as far as it is news: behind or not, and by how
        // many minutes while it is.
        if let Some(outbox) = o.get_mut("outbox") {
            *outbox = super::lag::hashed(outbox);
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    said.to_string().hash(&mut h);
    proto::CONTRACT_VERSION.hash(&mut h);
    h.finish()
}

fn now_unix() -> u64 {
    (now_ms() / 1000).max(0) as u64
}

fn x25519_dalek_public(k: [u8; 32]) -> x25519_dalek::PublicKey {
    x25519_dalek::PublicKey::from(k)
}

/// While held, this node does not follow a move notice (it is the one
/// moving the mesh).
pub struct MovesHeld<'a>(&'a MeshClient);

impl Drop for MovesHeld<'_> {
    fn drop(&mut self) {
        self.0.moving.store(false, Ordering::SeqCst);
    }
}
