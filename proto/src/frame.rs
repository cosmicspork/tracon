//! The mesh frame: what nodes post to the hub and pull from it.
//!
//! ```text
//! { v, id, channel, sender, recipient?, sealing, sent_ms, body, sig }
//! ```
//!
//! - `channel` is the routing key; the hub reads it and nothing else.
//! - `sender` is the node id (Ed25519 public key, hex); the frame is signed by it.
//! - `sealing` is `Channel { epoch }` (body sealed under the channel's epoch key,
//!   readable by every member) or `Direct` (body sealed to `recipient`'s X25519
//!   key, readable by that node only).
//! - `id` is `SHA256(domain ‖ canonical bytes)`; `sig` covers the id.
//!
//! **Sealed then signed.** The hub and every peer verify authorship before any
//! decrypt path runs; a tampered frame is dropped without being opened. The
//! sealing metadata (channel, epoch or sender/recipient) is bound into the AEAD
//! associated data, so a frame the hub re-labels onto another channel fails to
//! open there.

use std::collections::BTreeMap;

use serde_json::Value;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::PublicKey;

use crate::envelope::{seal_to, EnvelopeError, Sealed, SealedBox};
use crate::keyring::{channel_aad, Keyring, EPOCH_ID_LEN};
use crate::keys::{key32, Identity};
use crate::operator_assertion::OperatorAssertion;
use crate::{put_bytes, put_str};

/// The channel every node is a member of: presence, enrollment handoffs,
/// policy distribution.
pub const MESH_CHANNEL: &str = "@mesh";

/// Hard cap on a serialized frame the hub will accept.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Version-independent domain tag for the frame id, so an id is stable across
/// contract builds.
const DOMAIN_FRAME_ID: &[u8] = b"tracon/frame-id\0";

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("malformed frame field: {0}")]
    Malformed(&'static str),
    /// Said in full, because this is the one verification failure an operator
    /// can act on: a peer or hub is running a different build of the contract.
    #[error("frame wire version {got} is not this build's contract version {expected}")]
    UnsupportedVersion { got: u32, expected: u32 },
    #[error("frame id does not match its contents")]
    BadId,
    #[error("frame signature does not verify")]
    BadSignature,
    #[error("frame is not sealed the way this open expects")]
    WrongSealing,
    #[error("frame is not addressed to this node")]
    NotRecipient,
    #[error("no key for epoch {0}")]
    UnknownEpoch(String),
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error("payload is not valid JSON: {0}")]
    Payload(#[from] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Sealing {
    Channel { epoch: String },
    Direct,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub id: String,
    pub channel: String,
    pub sender: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    pub sealing: Sealing,
    pub sent_ms: i64,
    /// base64 (standard, padded) of the sealed bytes.
    pub body: String,
    pub sig: String,
}

/// What happened to one review, as its owner tells the review's channel.
/// `review` is the owner's metadata row (id, owner, channel, kind, title,
/// state, provider, target, head, line counts, file list, claim); `outcome`
/// is `{ id, state, verdict_reason, publish_result, updated_ms }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ReviewEvent {
    /// A review the owner's channel has not been told of.
    Opened { review: Value },
    /// A review whose listing changed: resubmitted, retitled, its state or
    /// publication failure moved.
    Revised { review: Value },
    /// Someone began watching or claimed it; `claimers` is who watches now.
    Claimed {
        review_id: String,
        claimers: Vec<String>,
        claimed_ms: Option<i64>,
    },
    /// A watcher or claim let go; `claimers` is who still watches.
    Unclaimed {
        review_id: String,
        claimers: Vec<String>,
        claimed_ms: Option<i64>,
    },
    /// It left the owner's queue: decided, withdrawn or lost.
    Closed { outcome: Value },
}

/// Is `name` an acceptable channel name? Lowercase, digits, `@._-`, 1–64 chars.
/// `AAD_SEP` (0x1f) is outside this set by construction.
pub fn valid_channel(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"@._-".contains(&b))
}

/// What a [`Payload::CredentialRevoke`] came to at the peer that applied it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevokeOutcome {
    /// Its copy was dropped.
    Dropped,
    /// It holds a credential of that name and kept it: another node's
    /// sign-in, its own among them, or a later one.
    Kept,
    /// It holds nothing of that name.
    NotHeld,
    /// An outcome a newer peer sent that this build does not know. The
    /// receipt still confirms the revoke.
    #[serde(other)]
    Unknown,
}

impl RevokeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dropped => "dropped",
            Self::Kept => "kept",
            Self::NotHeld => "not_held",
            Self::Unknown => "unknown",
        }
    }
}

/// The private half of the operator key, as hex, in a
/// [`Payload::OperatorKey`]. Its `Debug` says nothing of it, so a payload
/// logged whole never carries the key into a log line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretHex(pub String);

impl std::fmt::Debug for SecretHex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretHex(redacted)")
    }
}

/// The plaintext inside a frame. Rows travel as JSON values so this crate has
/// no dependency on node types.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Payload {
    /// Presence, on `@mesh`. `node` is the node's public description.
    Hello {
        node: Value,
        contract: u32,
    },
    /// The sender's full open state on one channel. `reviews` lists each open
    /// review (and each acknowledged report) as its metadata, never its diff
    /// or description: a peer resyncs its listing from it and reads detail
    /// from the owner on demand.
    Snapshot {
        sessions: Vec<Value>,
        waiting: Vec<Value>,
        reviews: Vec<Value>,
        /// The sender's open operator questions on the channel. Additive: an
        /// older sender names none, and an older receiver ignores the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        questions: Vec<Value>,
        /// What became of the sender's code reviews on the channel decided
        /// lately: the outcome only.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        decided: Vec<Value>,
    },
    Session(Value),
    Event {
        origin_seq: i64,
        session_id: String,
        event_kind: String,
        #[serde(default)]
        ref_id: Option<String>,
        payload: Value,
        at_ms: i64,
    },
    Queue {
        waiting: Vec<Value>,
    },
    /// Contract 5: one change to one of the sender's reviews, on the review's
    /// channel. Metadata only: a review's diff and description stay with its
    /// owner, which a peer reads them from when its operator opens it.
    Review {
        event: ReviewEvent,
    },
    /// Contract 5, direct only: the owner's detail of a review the recipient
    /// is watching (see [`Command::ReviewWatch`]), pushed when what only the
    /// owner holds changes: its reviewer, checks, staleness, publication.
    /// `detail.review.diff` is null with `diff_omitted: true` when the
    /// recipient already holds the diff of that head.
    ReviewUpdate {
        review_id: String,
        detail: Value,
    },
    /// The sender's open operator questions on one channel, possibly none: an
    /// empty list is how a peer learns one it mirrored was answered. An older
    /// receiver cannot read this kind and drops it.
    Questions {
        waiting: Vec<Value>,
    },
    /// The sender's schedules on one channel, possibly none, each with its
    /// last runs: sent when one changes or fires, and beside each snapshot.
    /// An empty list is how a peer learns the last one was removed. An
    /// older receiver cannot read this kind and drops it.
    Schedules {
        schedules: Vec<Value>,
    },
    /// A bounded, aggregate view for an opt-in hub replica. It deliberately
    /// contains no transcript, file path, prompt, credential, or work payload.
    /// The envelope sender is repeated in `node_id` so a replica can reject a
    /// frame that tries to write another node's summary.
    Rollup {
        channel: String,
        rollup: Rollup,
    },
    Node(Value),
    Command {
        cmd_id: String,
        command: Command,
        /// The sender's wall-clock deadline: past it the sender has stopped
        /// waiting and told its operator the command failed, so the owner
        /// refuses it rather than running it late. A sender on an older build
        /// names none, and a command it sends runs whenever it arrives, as
        /// before; an older owner ignores the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        not_after_ms: Option<i64>,
    },
    Ack {
        cmd_id: String,
        ok: Option<Value>,
        err: Option<String>,
    },
    EventsRequest {
        session_id: String,
        after_origin_seq: i64,
    },
    EventsBatch {
        session_id: String,
        events: Vec<Value>,
        done: bool,
    },
    /// Direct only.
    KeyHandoff {
        channels: Vec<ChannelHandoff>,
    },
    /// Direct only. Older peers ignore the optional rollout metadata and still
    /// receive the exact signed bundle; they simply cannot confirm installation.
    PolicyBundle {
        toml: String,
        sig_hex: String,
        pubkey_hex: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rollout_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bundle_sha256: Option<String>,
    },
    /// Direct only. The envelope identity authenticates the receiving node;
    /// this is an acknowledgement of a particular immutable bundle, not a
    /// claim inferred from successful delivery to the hub.
    PolicyReceipt {
        rollout_id: String,
        bundle_sha256: String,
        applied: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Direct only. A signed, bounded candidate/context package; the receiver
    /// stages it and requires an operator-confirmed import before it can start
    /// an independent session.
    CandidateTransfer {
        transfer: Value,
    },
    /// Direct only. One piece of a [`Payload::CandidateTransfer`] package too
    /// large for one frame: bytes `index` of `count` of the package's JSON,
    /// with this piece's own sha256. `transfer_id` is the package's signed
    /// sha256, which the reassembled package must verify to. The receiver
    /// keeps the pieces it has, so a piece sent again completes it and one it
    /// already holds changes nothing. An older peer cannot read this payload
    /// and drops it.
    CandidateTransferChunk {
        transfer_id: String,
        index: u32,
        count: u32,
        sha256: String,
        data_b64: String,
    },
    /// On a channel, sealed to the nodes that hold it: one piece of a
    /// snapshot of a replicated plugin's data (#1303), sent by the node the
    /// channel's `plugin_owner/<plugin>` record names. `snapshot_sha256` is
    /// the sha256 of the whole archive (a gzipped tar of what the plugin's
    /// `export` wrote), which the reassembled pieces must hash to; each
    /// piece is bytes `index` of `count`. `version` is the plugin build that
    /// took it and `schema` the data schema version its export printed. A
    /// receiver keeps the latest whole snapshot from the owner and drops
    /// one from any other sender. An older node cannot read this payload
    /// and drops it.
    PluginSnapshot {
        plugin: String,
        version: String,
        schema: u32,
        taken_ms: i64,
        snapshot_sha256: String,
        index: u32,
        count: u32,
        data_b64: String,
    },
    /// Direct only, to the node that owns a replicated plugin's data on the
    /// envelope's channel (#1303): a write tool's call made on the sender,
    /// which holds only a read copy. The owner applies it through its own
    /// policy, cards and plugin gates, attributed to `caller` (`session`,
    /// `harness`) on the sender, at `called_ms`, and answers with a
    /// [`Payload::PluginWriteOutcome`] of the same `op_id`. Sent again, it
    /// is answered with the outcome it had. `queued` says the caller was
    /// told it waits for the owner. An older owner drops it.
    PluginWrite {
        op_id: String,
        plugin: String,
        tool: String,
        arguments: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness: Option<String>,
        called_ms: i64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        queued: bool,
    },
    /// Direct only, from a plugin's owner: what became of a
    /// [`Payload::PluginWrite`]. `state` is `done` (with the tool's
    /// `result`), `refused` (with `reason`), or `held` for the operator on
    /// the owner (with `approval_id`).
    PluginWriteOutcome {
        op_id: String,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_id: Option<String>,
    },
    /// Direct, from a node that holds the operator key to the node that owns
    /// `plugin`'s data on the envelope's channel: move that data to `to`.
    /// The owner stops taking writes, sends a last snapshot, and answers
    /// with [`Payload::PluginMoved`]; the key holder then names `to` the
    /// owner, and `to` starts from that snapshot.
    PluginMove {
        plugin: String,
        to: String,
    },
    /// Direct, the owner's answer to [`Payload::PluginMove`]: the last
    /// snapshot it sent (`snapshot_sha256`), or why it could not (`error`).
    PluginMoved {
        plugin: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_sha256: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Direct only, to the node that owns a replicated plugin's data on the
    /// envelope's channel (#1394): one `api/...` request a plugin page made
    /// on the sender, which holds only a read copy. `path` is the request's
    /// path under the page (`/api/...` with its query), `headers` only the
    /// ones a page's request passes on, `body_b64` its body. The owner
    /// hands it to its own instance's page API, under its policy and the
    /// plugin's gates, attributed to the sender at `called_ms`, and answers
    /// with a [`Payload::PluginPageResponse`] of the same `req_id`. An older
    /// owner drops it, and the sender's page falls back to its read copy.
    PluginPageRequest {
        req_id: String,
        plugin: String,
        method: String,
        path: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body_b64: String,
        called_ms: i64,
    },
    /// Direct only, the owner's answer to a [`Payload::PluginPageRequest`]:
    /// the page API's `status`, the headers a page may see, and its body;
    /// or `error`, why it was not asked (the status then says how).
    PluginPageResponse {
        req_id: String,
        status: u16,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// On a channel, sealed to the nodes that hold it: credentials bound to
    /// that channel, each `{ "name": …, "credential": … }` in the broker's
    /// own row shape. Sent by a sign-in's origin when it signs in, shares or
    /// renews, by a holder that renewed it, and beside each snapshot. A
    /// receiver keeps one only if it is bound to the channel it came on,
    /// lists the receiver, and is the sender's to write: its origin's, or a
    /// renewal of the sign-in the receiver holds. Replaces the direct
    /// credential handoff, which an older node still sends and this one
    /// drops.
    CredentialRecords {
        credentials: Vec<Value>,
    },
    /// Direct only: the sender removed a credential whose sign-in it is the
    /// origin of. The receiver drops its copy only when the sender is that
    /// copy's origin and the copy is not of a newer grant; keeps any other,
    /// its own among them; and answers with
    /// [`Payload::CredentialRevokeReceipt`] either way. Redelivery is
    /// routine, so applying one twice changes nothing.
    CredentialRevoke {
        revoke_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant_id: Option<String>,
        #[serde(default)]
        grant_version: u64,
    },
    /// Direct only. The envelope identity authenticates the node that applied
    /// the revoke; nothing else confirms one. `outcome` says what it came
    /// to there; a receipt without one says nothing about it.
    CredentialRevokeReceipt {
        revoke_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<RevokeOutcome>,
    },
    /// Direct only: the operator key's private half, which the sender's
    /// operator chose, at the sender's own machine, to give the recipient.
    /// The recipient keeps it only if `pubkey_hex` is the operator key it
    /// already pins and the private half is that key's, and answers with
    /// [`Payload::OperatorKeyReceipt`] either way.
    OperatorKey {
        share_id: String,
        key_hex: SecretHex,
        pubkey_hex: String,
    },
    /// Direct only. The envelope identity authenticates the node that kept
    /// (or refused) a [`Payload::OperatorKey`].
    OperatorKeyReceipt {
        share_id: String,
        stored: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Direct only: the operator key's rotations, oldest first, each a
    /// record `{old, new, issued_ms, old_sig, new_sig}` signed by both keys,
    /// with the sender's policy bundle signed by the newest key. A receiver
    /// that pins a key the chain starts from moves its pin along it and
    /// installs the bundle; any other chain is refused whole.
    OperatorKeyRotation {
        records: Vec<serde_json::Value>,
        toml: String,
        sig_hex: String,
    },
    /// Direct only: the operator key's public half and the bundle it signs,
    /// offered to a node that pins no key yet (it joined before any policy
    /// existed). The receiver only keeps the offer; its own operator accepts
    /// it, at that node, before it becomes the pin.
    PolicyPinOffer {
        toml: String,
        sig_hex: String,
        pubkey_hex: String,
    },
    /// Direct only: the sender's copy of a shared sign-in is at
    /// `grant_version` and could not be renewed (the hub called it stale, or
    /// the provider refused its refresh token). A receiver holding a newer
    /// copy of the same sign-in, one it would hand the sender anyway, answers
    /// with a [`Payload::CredentialRecords`] of it on the credential's
    /// channels; otherwise nothing.
    CredentialRequest {
        name: String,
        grant_id: String,
        grant_version: u64,
    },
    /// Record changes on a channel, from one site. Every change's `site` must
    /// be the frame's sender; `channel` is repeated so the applier can hold it
    /// against the envelope's.
    Changes {
        channel: String,
        changes: Vec<Change>,
    },
    /// Direct only: ask one site for its own changes on a channel after a
    /// sequence number (the record-level twin of `EventsRequest`).
    ChangesRequest {
        channel: String,
        after_site_seq: i64,
    },
    /// Direct only: the answer, in pages.
    ChangesBatch {
        channel: String,
        changes: Vec<Change>,
        done: bool,
    },
    /// Repository setups owned by this channel, each signed by the operator
    /// key: sent when one changes, and beside each snapshot so a node that
    /// joined or fell behind learns them. Any member may pass them along;
    /// each receiver keeps a record only if its own pinned key signed it and
    /// it is newer than the one it holds. An older receiver drops this kind.
    RepoRecords {
        records: Vec<crate::repo_record::RepoRecord>,
    },
    /// Direct only, to a node that holds the operator key: the sender's own
    /// `[[repo]]` entries for repositories it would have a channel own, all
    /// of them each time, so the latest list replaces the last. The holder
    /// signs one no other node or record disagrees with, and shows its
    /// operator the rest. An older receiver drops this kind.
    RepoProposals {
        proposals: Vec<crate::repo_record::RepoProposal>,
    },
    /// On the channel that owns the repositories: how the sender's builds of
    /// each one's current record stand. Only the sender's own; a receiver
    /// keeps one only for a repository whose record that channel owns. Sent
    /// as a state changes and beside each snapshot. An older receiver drops
    /// this kind.
    RepoBuilds {
        builds: Vec<crate::repo_record::RepoBuild>,
    },
    /// Direct only, to a node that holds the operator key: changes to the
    /// channels' repository setups made on the sender, which does not hold
    /// it, each waiting there for the operator to confirm or decline. All of
    /// the sender's pending edits each time; a receiver keeps a repository's
    /// edit only if it is newer than the one it holds from that sender. An
    /// older receiver drops this kind.
    RepoEdits {
        edits: Vec<crate::repo_record::RepoEdit>,
    },
    /// The channel's settings, each signed by the operator key: sent as each
    /// is signed and again beside each snapshot, so a node that joined or
    /// fell behind learns them. Any member may pass them along; each
    /// receiver keeps one only if its own pinned key signed it and it is
    /// newer than the one it holds. An older receiver drops this kind.
    SettingRecords {
        records: Vec<crate::setting_record::SettingRecord>,
    },
    /// Direct only, to a node that holds the operator key: the channel
    /// settings the sender holds that no record says, or that the first
    /// record overwrote with another value, all of them each time, so the
    /// latest list replaces the last. The holder shows the ones that differ
    /// for the operator to choose; it signs nothing on a sender's word
    /// unless nothing else disagrees. An older receiver drops this kind.
    SettingProposals {
        proposals: Vec<crate::setting_record::SettingProposal>,
    },
    /// On `@mesh`: what the sender said on `channel` of what waits on the
    /// operator (a session row, its queue, its questions, a review's
    /// metadata, a listing), copied for the nodes that do not hold the
    /// channel and so cannot read it there. Never a transcript, record,
    /// credential, document or memory. An older receiver cannot read this
    /// kind and drops it.
    Shown {
        channel: String,
        payload: Box<Payload>,
        /// Whether the channel pushes to the operator's devices, which a
        /// node without its bindings cannot read for itself. Absent from an
        /// older sender: pushes, as for a channel with no bindings.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notify: Option<bool>,
    },
}

impl Payload {
    /// Whether a node that does not hold a channel is shown this payload of
    /// it (see [`Payload::Shown`]).
    pub fn is_shown(&self) -> bool {
        matches!(
            self,
            Payload::Session(_)
                | Payload::Queue { .. }
                | Payload::Questions { .. }
                | Payload::Review { .. }
                | Payload::Snapshot { .. }
        )
    }
}

/// A node's aggregate state for one channel, for an opted-in hub replica.
/// `seq` is monotonic per `(node_id, channel)`: replicas keep only newer
/// frames, which makes delayed out-of-order delivery harmless.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollup {
    pub node_id: String,
    pub seq: u64,
    pub captured_ms: i64,
    /// False means the source could only construct a partial view; consumers
    /// must never present it as a complete channel state.
    pub complete: bool,
    /// Terminal and live state counts, not session rows.
    #[serde(default)]
    pub session_counts: BTreeMap<String, u64>,
    pub queued_permissions: u64,
    pub queued_reviews: u64,
    pub work_items: u64,
    pub documents: u64,
    pub memories: u64,
}

/// One record-level change, as the sync layer stamps it. `site` is the
/// writer's node id and `site_seq` its own monotonic write counter, which
/// together make a change idempotent; `(hlc_ms, hlc_ctr, site)` is the
/// last-writer-wins key. `row` is the whole record for an upsert and null for
/// a delete.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub table: String,
    pub op: ChangeOp,
    pub id: String,
    pub site: String,
    pub site_seq: i64,
    pub hlc_ms: i64,
    pub hlc_ctr: u32,
    #[serde(default)]
    pub row: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeOp {
    Upsert,
    Delete,
}

fn shares() -> bool {
    true
}

/// What a DigitalOcean template key is made from, part by part
/// ([`Command::DoTemplatePrepare`]): none of it is secret, and a repository's
/// recipe travels only as its part's digest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateParts {
    /// The stock base, `name@sha256:<digest>`.
    pub base: String,
    /// The harness bundle's release.
    pub harness: String,
    /// Each catalogue service with a bundle, `(name, version)`, by name.
    #[serde(default)]
    pub services: Vec<(String, String)>,
    /// The repository part's digest; absent for the stock base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    Create {
        spec: Value,
        /// A self-authored causal prerequisite, applied before starting a
        /// composed task. Older senders omit it; no other record may ride here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work_item: Option<Change>,
    },
    Prompt {
        session_id: String,
        text: String,
    },
    Answer {
        permission_id: String,
        option_id: String,
        /// The operator's rewrite of a brokered tool call's arguments.
        /// Additive and optional, so a peer that predates it answers as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<Value>,
        /// Why the operator refused, and what they asked to change. Additive
        /// like `arguments`: an older peer drops them and answers as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<String>,
        /// The hash of the arguments the operator read, so the owner decides
        /// the call only if it still holds exactly those. Additive: an older
        /// peer sends none and is decided as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments_hash: Option<String>,
        /// The hash of the plugin preview's token the operator's card
        /// showed, so the owner decides only while it keeps that preview.
        /// Additive like `arguments_hash`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hash: Option<String>,
        /// The [`OperatorAssertion`] for an answer the owner counts as an
        /// admin action (allowing a setup proposal, a Dockerfile trial, a
        /// plugin install or update, a host for the repository's egress, or a
        /// fetch pattern for the channel's allow list): signed by the
        /// operator key for exactly this answer on exactly this owner
        /// (`admin::op_hash`). The owner requires it for those answers alone.
        /// Boxed, as most answers carry none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<Box<OperatorAssertion>>,
    },
    /// Answer an operator question the receiver holds: a choice it offered,
    /// the operator's own words, or both. The owner answers it as a local
    /// request would and releases the session waiting on it. An older peer
    /// cannot read this op and answers that it runs an older build.
    AnswerQuestion {
        question_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Kill {
        session_id: String,
    },
    Pause {
        session_id: String,
        reason: String,
    },
    Resume {
        session_id: String,
        reason: String,
    },
    Verdict {
        review_id: String,
        verdict: String,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        body: Option<String>,
        /// A hand-edited diff accompanying "revise". Additive and optional, so
        /// a node on an older build reads the rest of the verdict unchanged.
        #[serde(default)]
        patch: Option<String>,
        /// The commit the deciding operator was reading. The owning node
        /// refuses the verdict if its review has moved to a newer revision
        /// since, so a decision made on one node is never applied to bytes
        /// another node's resubmission replaced. Additive and optional: a
        /// peer on an older build simply names none.
        #[serde(default)]
        head_sha: Option<String>,
        /// The review revision the deciding operator actually inspected. The
        /// commit alone does not identify it: a resubmission may carry the
        /// same `head_sha` with different requirements or prose, and a
        /// verdict written against the old screen must not settle the new
        /// one. The owning node compares this atomically as it records the
        /// decision. Additive and optional: a peer on an older build names
        /// none and is held to the commit alone, as before.
        #[serde(default)]
        revision_id: Option<String>,
        /// The operator's edits to what an approval sends to the forge (the
        /// owning node's `Outputs`), carried opaquely. Additive and optional:
        /// a peer on an older build sends none, and the revision's own
        /// outputs are published.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outputs: Option<serde_json::Value>,
        /// The operator's opener for a description published under the
        /// owning node's `[review] generated_details`. Additive and optional:
        /// a peer on an older build sends none, and the owner refuses an
        /// approval it needs one for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opener: Option<String>,
    },
    /// Contract 3: a peer's providers, driven from another node's interface.
    /// The paste-back flow is request/response shaped — start the login and
    /// get the sign-in URL back, send the pasted code, disconnect — so it
    /// rides the command path; the login subprocess stays on the owner.
    ///
    /// Each carries an [`OperatorAssertion`]: the operator key signed this
    /// very command for the owner, which the owner requires.
    ProviderConnect {
        name: String,
        #[serde(default)]
        channels: Vec<String>,
        /// Share the credential with the other members in `channels` once
        /// signed in. A peer on an older build names nothing, which shares.
        #[serde(default = "shares")]
        share: bool,
        /// Sign in again for the sign-in the owner holds under this
        /// credential, in its place: its own channels and sharing, which
        /// `channels` and `share` then only repeat. Additive: an older owner
        /// does not know it, and refuses the assertion, which covers it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replace: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<OperatorAssertion>,
    },
    ProviderCode {
        name: String,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<OperatorAssertion>,
    },
    ProviderDisconnect {
        name: String,
        /// The sign-in to remove, by its credential: the only one, or one
        /// in progress, when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sign_in: Option<String>,
        /// Go ahead although channels on the owner lose the provider, as
        /// the asking interface showed before it sent this.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<OperatorAssertion>,
    },
    /// An intentional notification that the destination node delivers only to
    /// its own subscribed devices. The sender waits for this node's attempt
    /// acknowledgement; an older node rejects this unknown command.
    OperatorNotify {
        channel: String,
        notification_id: String,
        title: String,
        body: String,
        path: String,
        #[serde(default)]
        device_ids: Vec<String>,
    },
    /// A bounded, read-only detail view from the node that captured one
    /// candidate. The request binds both the owner and ordinary channel so the
    /// receiver can reject a third-node relay or cross-channel lookup.
    EvidenceCandidate {
        request: Value,
    },
    /// A bounded read of immutable candidate evidence from the node that
    /// captured it. The owner validates the request shape and shared-channel
    /// membership before returning any rows; an older peer rejects this
    /// additive command rather than treating it as a local lookup.
    EvidenceCandidates {
        query: Value,
    },
    /// Contract 5: watch a review the receiver holds. The request
    /// `{ review_id, channel, owner, renew }` names the owner and the review's
    /// channel, so the receiver refuses a third-node relay or a lookup across
    /// channels. Without `renew` the answer is the owner's whole detail, its
    /// diff included; after that the owner pushes [`Payload::ReviewUpdate`]
    /// while the watch holds. A watch lapses unless renewed, when the watcher
    /// goes unreachable, or when the review leaves the queue.
    ReviewWatch {
        request: Value,
    },
    /// Contract 5: stop watching a review (same request shape, `renew`
    /// ignored). Answered whether or not a watch was held.
    ReviewUnwatch {
        request: Value,
    },
    /// Contract 5: a review's metadata and, once decided, its outcome, as its
    /// owner holds it now: `{ review, outcome }`. How a peer settles a review
    /// a snapshot no longer lists.
    ReviewRead {
        request: Value,
    },
    /// The operator's change to a review thread on a review the receiver
    /// holds: open one, reply to one, resolve or reopen one. `change` is the
    /// owner's thread operation, carried opaquely; the owner checks the
    /// sender is on the review's channel and anchors a new thread itself.
    /// An older peer cannot read this op and answers that it runs an older
    /// build.
    ReviewThread {
        review_id: String,
        change: Value,
    },
    /// Read the owner's `node.toml` as its own `GET /api/config` shows it:
    /// no secret, no value of a key it does not know, no comment. Answered
    /// for any member of the mesh its signed node list names. An older peer
    /// cannot read this op and answers that it runs an older build.
    ConfigRead,
    /// Edit the owner's `node.toml`: `ops` in `PATCH /api/config`'s own
    /// shape, decided against `expected_hash`. Run only with the
    /// [`OperatorAssertion`] signed for exactly this edit on exactly this
    /// owner, and never after `not_after_ms`. Never queued for later.
    ConfigPatch {
        expected_hash: String,
        ops: Vec<Value>,
        statement: OperatorAssertion,
        not_after_ms: i64,
    },
    /// Run one of the owner's own admin routes for an admin peer, as its own
    /// operator would from its interface: `method` and `path` (no query) name
    /// the route, `body` is its JSON body. The owner runs only the routes it
    /// lets a peer reach (`http::peer_routes`), and, for anything but a
    /// read, only with the [`OperatorAssertion`] signed for exactly this
    /// request on exactly this owner. Answered as `{ status, body }`, the route's own
    /// answer. An older peer cannot read this op and answers that it runs an
    /// older build.
    AdminRequest {
        method: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<Box<OperatorAssertion>>,
    },
    /// Start a fresh reviewer on a review the owner holds, as its own
    /// operator would from the review page. It spends the owner's models and
    /// budget, so it is an admin command: run only with the
    /// [`OperatorAssertion`] signed for exactly this start. `revision_id` is the revision the
    /// operator was looking at; the owner refuses the start once it holds a
    /// newer one. An older peer cannot read this op and answers that it runs
    /// an older build.
    StartReviewer {
        review_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statement: Option<OperatorAssertion>,
    },
    /// Ask a node that builds DigitalOcean templates to make one for a
    /// portable template key: `repository` (a forge identity, empty for the
    /// stock base) prepared at its default branch, which the sender read at
    /// `commit`. The builder computes its own key for the repository and
    /// refuses when it differs, so it never registers a template the sender
    /// did not describe. Answered at once; the build is reported in the
    /// builder's hello. A repeat for a key it holds marks it still wanted.
    /// An older peer cannot read this op and answers that it runs an older
    /// build. `parts` is what the sender's key is made from, per part, so a
    /// builder whose key differs can name the part; an older sender leaves
    /// it off and is refused in general terms.
    DoTemplatePrepare {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        repository: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        commit: String,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parts: Option<TemplateParts>,
    },
    /// From the node that imported a moved session's transfer package, to
    /// the package's origin: the import is confirmed and `session_id` is the
    /// session there that carries the work on, so the origin closes the
    /// session the package moved. The origin checks the transfer is one it
    /// exported as a move and that the sender may hold it. An older peer
    /// cannot read this op and answers that it runs an older build; its
    /// source session is then left for the operator to stop.
    TransferImported {
        transfer_id: String,
        session_id: String,
    },
    /// The receiver's open state on `channel` as it holds it now, answered
    /// `{ snapshot }` with the same `snapshot` payload it lists there, for a
    /// co-member of the channel. How a peer settles cards and questions of
    /// the receiver's it still shows waiting after a resume or a hub
    /// reconnect, rather than waiting for the receiver's queue to change or
    /// its hourly snapshot. An older peer cannot read this op and answers
    /// that it runs an older build.
    ListingRead {
        channel: String,
    },
    /// A schedule kept on the receiver, made or changed from a co-member of
    /// its channel: `action` is `create` (`body` is the new schedule), `update`
    /// (`body` the changes), `delete`, `run`, `pause` or `resume`, the last
    /// four on `schedule_id`. Answered with the schedule as the receiver now
    /// holds it (the run, for `run`). An older peer cannot read this op and
    /// answers that it runs an older build.
    Schedule {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule_id: Option<String>,
        #[serde(default)]
        body: Value,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelHandoff {
    pub name: String,
    /// A [`Keyring`] wrapped to the recipient, as hex container bytes.
    pub keyring: Keyring,
    #[serde(default = "default_bindings")]
    pub bindings_json: String,
}

fn default_bindings() -> String {
    "{}".into()
}

impl PartialEq for Keyring {
    fn eq(&self, other: &Self) -> bool {
        self.to_bytes() == other.to_bytes()
    }
}

/// Everything about a frame that is not the body: used to build one and, on
/// receipt, to recompute its id.
struct Header<'a> {
    channel: &'a str,
    sender: [u8; 32],
    recipient: Option<[u8; 32]>,
    epoch: Option<[u8; EPOCH_ID_LEN]>,
    sent_ms: i64,
}

fn canonical_bytes(h: &Header, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&crate::CONTRACT_VERSION.to_be_bytes());
    put_str(&mut out, h.channel);
    out.extend_from_slice(&h.sender);
    match h.recipient {
        Some(r) => {
            out.push(1);
            out.extend_from_slice(&r);
        }
        None => out.push(0),
    }
    match h.epoch {
        Some(e) => {
            out.push(1);
            out.extend_from_slice(&e);
        }
        None => out.push(0),
    }
    out.extend_from_slice(&h.sent_ms.to_be_bytes());
    put_bytes(&mut out, body);
    out
}

fn frame_id(canon: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_FRAME_ID);
    h.update(canon);
    h.finalize().into()
}

fn signing_bytes(id: &[u8; 32]) -> Vec<u8> {
    let mut out = crate::version_label("frame").into_bytes();
    out.extend_from_slice(id);
    out
}

fn direct_aad(channel: &str, sender: &[u8; 32], recipient: &[u8; 32]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(channel.len() + 65);
    aad.extend_from_slice(channel.as_bytes());
    aad.push(crate::keyring::AAD_SEP);
    aad.extend_from_slice(sender);
    aad.extend_from_slice(recipient);
    aad
}

impl Envelope {
    fn assemble(sender: &Identity, h: Header, body: Vec<u8>) -> Envelope {
        use base64::Engine;
        let id = frame_id(&canonical_bytes(&h, &body));
        let sig = sender.sign(&signing_bytes(&id));
        Envelope {
            v: crate::CONTRACT_VERSION,
            id: hex::encode(id),
            channel: h.channel.to_string(),
            sender: hex::encode(h.sender),
            recipient: h.recipient.map(hex::encode),
            sealing: match h.epoch {
                Some(e) => Sealing::Channel {
                    epoch: hex::encode(e),
                },
                None => Sealing::Direct,
            },
            sent_ms: h.sent_ms,
            body: base64::engine::general_purpose::STANDARD.encode(body),
            sig: hex::encode(sig.to_bytes()),
        }
    }

    /// Seal `payload` under the newest epoch of `keyring` (which must be wrapped
    /// to `sender`). `recipient` is a routing hint for addressed payloads that
    /// every member may still read (commands, acks).
    pub fn seal_channel(
        sender: &Identity,
        channel: &str,
        recipient: Option<&str>,
        keyring: &Keyring,
        payload: &Payload,
        sent_ms: i64,
    ) -> Result<Envelope, FrameError> {
        let entry = keyring.newest();
        let key = keyring.key_for(entry, sender)?;
        let plaintext = serde_json::to_vec(payload)?;
        let body = key
            .seal(&plaintext, &channel_aad(channel, &entry.id()))
            .to_bytes();
        Ok(Self::assemble(
            sender,
            Header {
                channel,
                sender: sender.verifying_key().to_bytes(),
                recipient: match recipient {
                    Some(r) => Some(key32(r).ok_or(FrameError::Malformed("recipient"))?),
                    None => None,
                },
                epoch: Some(entry.id()),
                sent_ms,
            },
            body,
        ))
    }

    /// Seal `payload` to one node's X25519 key. Only that node can open it; the
    /// hub relays ciphertext.
    pub fn seal_direct(
        sender: &Identity,
        channel: &str,
        recipient_node_id: &str,
        recipient_x25519: &PublicKey,
        payload: &Payload,
        sent_ms: i64,
    ) -> Result<Envelope, FrameError> {
        let plaintext = serde_json::to_vec(payload)?;
        Self::seal_direct_plaintext(
            sender,
            channel,
            recipient_node_id,
            recipient_x25519,
            &plaintext,
            sent_ms,
        )
    }

    /// As [`seal_direct`](Self::seal_direct), over a body already serialized:
    /// how a test sends a payload a newer build would, which this build's
    /// [`Payload`] cannot express.
    #[doc(hidden)]
    pub fn seal_direct_plaintext(
        sender: &Identity,
        channel: &str,
        recipient_node_id: &str,
        recipient_x25519: &PublicKey,
        plaintext: &[u8],
        sent_ms: i64,
    ) -> Result<Envelope, FrameError> {
        let recipient = key32(recipient_node_id).ok_or(FrameError::Malformed("recipient"))?;
        let s = sender.verifying_key().to_bytes();
        let body = seal_to(
            recipient_x25519,
            plaintext,
            &direct_aad(channel, &s, &recipient),
        )
        .to_bytes();
        Ok(Self::assemble(
            sender,
            Header {
                channel,
                sender: s,
                recipient: Some(recipient),
                epoch: None,
                sent_ms,
            },
            body,
        ))
    }

    fn parsed(&self) -> Result<(Header<'_>, Vec<u8>), FrameError> {
        use base64::Engine;
        if !valid_channel(&self.channel) {
            return Err(FrameError::Malformed("channel"));
        }
        let sender = key32(&self.sender).ok_or(FrameError::Malformed("sender"))?;
        let recipient = match &self.recipient {
            Some(r) => Some(key32(r).ok_or(FrameError::Malformed("recipient"))?),
            None => None,
        };
        let epoch = match &self.sealing {
            Sealing::Channel { epoch } => {
                let e: [u8; EPOCH_ID_LEN] = hex::decode(epoch)
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or(FrameError::Malformed("epoch"))?;
                Some(e)
            }
            Sealing::Direct => {
                if recipient.is_none() {
                    return Err(FrameError::Malformed("direct frame without recipient"));
                }
                None
            }
        };
        let body = base64::engine::general_purpose::STANDARD
            .decode(&self.body)
            .map_err(|_| FrameError::Malformed("body"))?;
        Ok((
            Header {
                channel: &self.channel,
                sender,
                recipient,
                epoch,
                sent_ms: self.sent_ms,
            },
            body,
        ))
    }

    /// Recompute the id from the contents and check the signature. Returns the
    /// sender's key on success. Never trusts the stored id.
    pub fn verify(&self) -> Result<[u8; 32], FrameError> {
        if self.v != crate::CONTRACT_VERSION {
            return Err(FrameError::UnsupportedVersion {
                got: self.v,
                expected: crate::CONTRACT_VERSION,
            });
        }
        let (h, body) = self.parsed()?;
        let id = frame_id(&canonical_bytes(&h, &body));
        if hex::encode(id) != self.id {
            return Err(FrameError::BadId);
        }
        let sig: [u8; 64] = hex::decode(&self.sig)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or(FrameError::Malformed("sig"))?;
        let vk =
            VerifyingKey::from_bytes(&h.sender).map_err(|_| FrameError::Malformed("sender"))?;
        if !crate::keys::verify(&vk, &signing_bytes(&id), &Signature::from_bytes(&sig)) {
            return Err(FrameError::BadSignature);
        }
        Ok(h.sender)
    }

    /// Open a channel-sealed frame with a keyring wrapped to `me`. Does not
    /// verify; call [`verify`](Self::verify) first.
    pub fn open_channel(&self, keyring: &Keyring, me: &Identity) -> Result<Payload, FrameError> {
        let (h, body) = self.parsed()?;
        let Some(epoch) = h.epoch else {
            return Err(FrameError::WrongSealing);
        };
        let entry = keyring
            .entry(&epoch)
            .ok_or_else(|| FrameError::UnknownEpoch(hex::encode(epoch)))?;
        let key = keyring.key_for(entry, me)?;
        let plaintext = key.open(&Sealed::from_bytes(&body)?, &channel_aad(h.channel, &epoch))?;
        Ok(serde_json::from_slice(&plaintext)?)
    }

    /// Open a direct-sealed frame addressed to `me`. Does not verify; call
    /// [`verify`](Self::verify) first.
    pub fn open_direct(&self, me: &Identity) -> Result<Payload, FrameError> {
        Ok(serde_json::from_slice(&self.open_direct_plaintext(me)?)?)
    }

    /// Open a direct-sealed frame to its JSON without reading it as a
    /// [`Payload`]: what a node falls back to when its build cannot parse a
    /// newer peer's payload, so it can still answer a command it cannot run.
    pub fn open_direct_json(&self, me: &Identity) -> Result<Value, FrameError> {
        Ok(serde_json::from_slice(&self.open_direct_plaintext(me)?)?)
    }

    fn open_direct_plaintext(&self, me: &Identity) -> Result<Vec<u8>, FrameError> {
        let (h, body) = self.parsed()?;
        if h.epoch.is_some() {
            return Err(FrameError::WrongSealing);
        }
        let recipient = h.recipient.ok_or(FrameError::Malformed("recipient"))?;
        if recipient != me.verifying_key().to_bytes() {
            return Err(FrameError::NotRecipient);
        }
        let plaintext = me.open_sealed_box(
            &SealedBox::from_bytes(&body)?,
            &direct_aad(h.channel, &h.sender, &recipient),
        )?;
        Ok(plaintext)
    }

    pub fn is_direct(&self) -> bool {
        matches!(self.sealing, Sealing::Direct)
    }
}

/// Inputs the spec-vector generator needs that are otherwise private:
/// `(channel_canon, channel_id, direct_canon, direct_id, signing_prefix)` for a
/// plaintext body. Not part of the wire API.
#[doc(hidden)]
#[allow(clippy::type_complexity)]
pub fn vector_support(
    sender: &Identity,
    recipient: &Identity,
    channel: &str,
    sent_ms: i64,
    payload: &Payload,
) -> (Vec<u8>, [u8; 32], Vec<u8>, [u8; 32], Vec<u8>) {
    let body = serde_json::to_vec(payload).unwrap();
    let s = sender.verifying_key().to_bytes();
    let ch = canonical_bytes(
        &Header {
            channel,
            sender: s,
            recipient: None,
            epoch: Some([0u8; EPOCH_ID_LEN]),
            sent_ms,
        },
        &body,
    );
    let dh = canonical_bytes(
        &Header {
            channel,
            sender: s,
            recipient: Some(recipient.verifying_key().to_bytes()),
            epoch: None,
            sent_ms,
        },
        &body,
    );
    let prefix = crate::version_label("frame").into_bytes();
    (ch.clone(), frame_id(&ch), dh.clone(), frame_id(&dh), prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::DataKey;

    fn ids() -> (Identity, Identity, Identity) {
        (
            Identity::from_seed(&[21u8; 32]),
            Identity::from_seed(&[22u8; 32]),
            Identity::from_seed(&[23u8; 32]),
        )
    }

    fn hello() -> Payload {
        Payload::Hello {
            node: serde_json::json!({"name": "laptop"}),
            contract: crate::CONTRACT_VERSION,
        }
    }

    #[test]
    fn an_answer_without_a_reason_is_the_frame_an_older_peer_sends() {
        let old = serde_json::json!({ "op": "answer", "permission_id": "p", "option_id": "o" });
        let Command::Answer { reason, notes, .. } = serde_json::from_value(old.clone()).unwrap()
        else {
            panic!("not an answer");
        };
        assert_eq!((reason, notes), (None, None));
        let plain = Command::Answer {
            permission_id: "p".into(),
            option_id: "o".into(),
            arguments: None,
            reason: None,
            notes: None,
            arguments_hash: None,
            preview_hash: None,
            statement: None,
        };
        assert_eq!(serde_json::to_value(&plain).unwrap(), old);
        let said = Command::Answer {
            permission_id: "p".into(),
            option_id: "request_changes".into(),
            arguments: None,
            reason: None,
            notes: Some("shorter".into()),
            arguments_hash: None,
            preview_hash: None,
            statement: None,
        };
        assert_eq!(serde_json::to_value(&said).unwrap()["notes"], "shorter");
    }

    #[test]
    fn channel_frame_round_trip_and_tamper() {
        let (a, b, c) = ids();
        let key = DataKey::generate();
        let ring_a = Keyring::genesis(&a.x25519_public(), &key);
        let ring_b = ring_a.wrap_for(&a, &b.x25519_public()).unwrap();

        let f = Envelope::seal_channel(&a, "personal", None, &ring_a, &hello(), 1).unwrap();
        // Serde round trip, then verify and open as B.
        let json = serde_json::to_string(&f).unwrap();
        let f: Envelope = serde_json::from_str(&json).unwrap();
        assert_eq!(f.verify().unwrap(), a.verifying_key().to_bytes());
        assert_eq!(f.open_channel(&ring_b, &b).unwrap(), hello());
        // C has no keyring for the channel.
        let ring_c = Keyring::genesis(&c.x25519_public(), &DataKey::generate());
        assert!(matches!(
            f.open_channel(&ring_c, &c),
            Err(FrameError::Envelope(_))
        ));

        // Re-labelled channel: id no longer matches.
        let mut t = f.clone();
        t.channel = "work".into();
        assert!(matches!(t.verify(), Err(FrameError::BadId)));
        // Body swapped: id mismatch.
        let mut t = f.clone();
        t.body = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"xx");
        assert!(matches!(t.verify(), Err(FrameError::BadId)));
        // Signature from another key over the same id.
        let mut t = f.clone();
        let id = hex::decode(&f.id).unwrap().try_into().unwrap();
        t.sig = hex::encode(b.sign(&signing_bytes(&id)).to_bytes());
        assert!(matches!(t.verify(), Err(FrameError::BadSignature)));
        // Unknown epoch.
        let mut t = f.clone();
        t.sealing = Sealing::Channel {
            epoch: hex::encode([9u8; 16]),
        };
        assert!(matches!(
            t.open_channel(&ring_b, &b),
            Err(FrameError::UnknownEpoch(_))
        ));
        // Wrong open path.
        assert!(matches!(f.open_direct(&b), Err(FrameError::WrongSealing)));
    }

    #[test]
    fn direct_frame_round_trip() {
        let (a, b, c) = ids();
        let p = Payload::Command {
            cmd_id: "x".into(),
            command: Command::Kill {
                session_id: "s1".into(),
            },
            not_after_ms: Some(2_000),
        };
        let f = Envelope::seal_direct(&a, MESH_CHANNEL, &b.node_id(), &b.x25519_public(), &p, 2)
            .unwrap();
        assert!(f.is_direct());
        f.verify().unwrap();
        assert_eq!(f.open_direct(&b).unwrap(), p);
        assert!(matches!(f.open_direct(&c), Err(FrameError::NotRecipient)));
        // Channel open on a direct frame is refused before any key use.
        let ring = Keyring::genesis(&b.x25519_public(), &DataKey::generate());
        assert!(matches!(
            f.open_channel(&ring, &b),
            Err(FrameError::WrongSealing)
        ));
        // Recipient swap fails the id.
        let mut t = f.clone();
        t.recipient = Some(c.node_id());
        assert!(matches!(t.verify(), Err(FrameError::BadId)));
    }

    /// A command's deadline is additive: a sender on an older build names
    /// none and its command still parses, and a command with no deadline is
    /// written without the field, byte for byte what that build sends.
    #[test]
    fn a_command_without_a_deadline_is_the_older_shape() {
        let older: Payload = serde_json::from_value(serde_json::json!({
            "kind": "command",
            "cmd_id": "c1",
            "command": { "op": "kill", "session_id": "s1" },
        }))
        .unwrap();
        assert_eq!(
            older,
            Payload::Command {
                cmd_id: "c1".into(),
                command: Command::Kill {
                    session_id: "s1".into()
                },
                not_after_ms: None,
            }
        );
        let v = serde_json::to_value(&older).unwrap();
        assert!(v.get("not_after_ms").is_none(), "{v}");
        let dated = Payload::Command {
            cmd_id: "c1".into(),
            command: Command::Kill {
                session_id: "s1".into(),
            },
            not_after_ms: Some(42),
        };
        assert_eq!(serde_json::to_value(&dated).unwrap()["not_after_ms"], 42);
    }

    /// A payload this build cannot parse still opens to its JSON, so the
    /// receiver can answer a newer peer's command instead of dropping it.
    #[test]
    fn a_direct_frame_this_build_cannot_parse_still_opens_to_json() {
        let (a, b, _) = ids();
        let newer = serde_json::json!({
            "kind": "command",
            "cmd_id": "c2",
            "command": { "op": "from_a_newer_build" },
        });
        let f = Envelope::seal_direct_plaintext(
            &a,
            MESH_CHANNEL,
            &b.node_id(),
            &b.x25519_public(),
            &serde_json::to_vec(&newer).unwrap(),
            3,
        )
        .unwrap();
        f.verify().unwrap();
        assert!(matches!(f.open_direct(&b), Err(FrameError::Payload(_))));
        assert_eq!(f.open_direct_json(&b).unwrap(), newer);
    }

    /// A frame from a build on another wire version is refused by name, before
    /// any key is touched, so the operator is told what to fix rather than
    /// reading "malformed".
    #[test]
    fn an_unsupported_wire_version_is_refused_by_name() {
        let (a, _, _) = ids();
        let ring = Keyring::genesis(&a.x25519_public(), &DataKey::generate());
        let f = Envelope::seal_channel(&a, "personal", None, &ring, &hello(), 1).unwrap();
        let mut newer = f.clone();
        newer.v = crate::CONTRACT_VERSION + 1;
        let e = newer.verify().unwrap_err();
        assert!(matches!(e, FrameError::UnsupportedVersion { got, expected }
                if got == crate::CONTRACT_VERSION + 1 && expected == crate::CONTRACT_VERSION));
        assert!(e.to_string().contains("wire version"));
        let mut older = f;
        older.v = 0;
        assert!(matches!(
            older.verify(),
            Err(FrameError::UnsupportedVersion { got: 0, .. })
        ));
    }

    #[test]
    fn channel_names() {
        assert!(valid_channel("@mesh"));
        assert!(valid_channel("client-hdr.2026"));
        assert!(!valid_channel(""));
        assert!(!valid_channel("Work"));
        assert!(!valid_channel("a b"));
        assert!(!valid_channel(&"x".repeat(65)));
    }

    #[test]
    fn payload_wire_names_are_stable() {
        let v = serde_json::to_value(Payload::EventsRequest {
            session_id: "s".into(),
            after_origin_seq: 3,
        })
        .unwrap();
        assert_eq!(v["kind"], "events_request");
        let v = serde_json::to_value(Payload::CredentialRecords {
            credentials: vec![],
        })
        .unwrap();
        assert_eq!(v["kind"], "credential_records");
        let v = serde_json::to_value(Payload::CredentialRevoke {
            revoke_id: "r".into(),
            name: "glab".into(),
            grant_id: None,
            grant_version: 0,
        })
        .unwrap();
        assert_eq!(v["kind"], "credential_revoke");
        let v = serde_json::to_value(Payload::CredentialRequest {
            name: "anthropic".into(),
            grant_id: "g".into(),
            grant_version: 41,
        })
        .unwrap();
        assert_eq!(v["kind"], "credential_request");
        let v = serde_json::to_value(Payload::CredentialRevokeReceipt {
            revoke_id: "r".into(),
            name: "glab".into(),
            outcome: Some(RevokeOutcome::NotHeld),
        })
        .unwrap();
        assert_eq!(v["outcome"], "not_held");
        // A receipt from before outcomes were sent still reads.
        let old: Payload = serde_json::from_value(serde_json::json!({
            "kind": "credential_revoke_receipt", "revoke_id": "r", "name": "glab",
        }))
        .unwrap();
        assert!(matches!(
            old,
            Payload::CredentialRevokeReceipt { outcome: None, .. }
        ));
        // One from a newer peer, with an outcome this build does not know,
        // still reads, and still names its revoke.
        let newer: Payload = serde_json::from_value(serde_json::json!({
            "kind": "credential_revoke_receipt", "revoke_id": "r", "name": "glab",
            "outcome": "quarantined",
        }))
        .unwrap();
        assert!(matches!(
            newer,
            Payload::CredentialRevokeReceipt { outcome: Some(RevokeOutcome::Unknown), ref revoke_id, .. }
                if revoke_id == "r"
        ));
        let v = serde_json::to_value(Payload::Changes {
            channel: "personal".into(),
            changes: vec![Change {
                table: "document".into(),
                op: ChangeOp::Delete,
                id: "d1".into(),
                site: "s".into(),
                site_seq: 4,
                hlc_ms: 1,
                hlc_ctr: 0,
                row: Value::Null,
            }],
        })
        .unwrap();
        assert_eq!(v["kind"], "changes");
        assert_eq!(v["changes"][0]["op"], "delete");
        let v = serde_json::to_value(Payload::ChangesRequest {
            channel: "personal".into(),
            after_site_seq: 0,
        })
        .unwrap();
        assert_eq!(v["kind"], "changes_request");
        let v = serde_json::to_value(Payload::ChangesBatch {
            channel: "personal".into(),
            changes: vec![],
            done: true,
        })
        .unwrap();
        assert_eq!(v["kind"], "changes_batch");
        let v = serde_json::to_value(Payload::Rollup {
            channel: "personal".into(),
            rollup: Rollup {
                node_id: "node".into(),
                seq: 1,
                captured_ms: 1,
                complete: true,
                session_counts: Default::default(),
                queued_permissions: 0,
                queued_reviews: 0,
                work_items: 0,
                documents: 0,
                memories: 0,
            },
        })
        .unwrap();
        assert_eq!(v["kind"], "rollup");
        let v = serde_json::to_value(Payload::CandidateTransfer {
            transfer: serde_json::json!({"payload": {}}),
        })
        .unwrap();
        assert_eq!(v["kind"], "candidate_transfer");
        let v = serde_json::to_value(Command::Prompt {
            session_id: "s".into(),
            text: "t".into(),
        })
        .unwrap();
        assert_eq!(v["op"], "prompt");
    }

    /// A verdict names the revision the deciding operator inspected, and a
    /// peer on an older build names none. The field is additive on both
    /// sides: this node reads an older peer's verdict as naming no revision
    /// — held to the commit alone, as it was — and an older peer ignores the
    /// one this node sends rather than failing to parse it.
    #[test]
    fn a_verdict_carries_the_inspected_revision_and_older_peers_carry_none() {
        let v = serde_json::to_value(Command::Verdict {
            review_id: "rv1".into(),
            verdict: "approve".into(),
            reason: None,
            title: None,
            body: None,
            patch: None,
            head_sha: Some("abc".into()),
            revision_id: Some("rev-2".into()),
            outputs: None,
            opener: None,
        })
        .unwrap();
        assert_eq!(v["op"], "verdict");
        assert_eq!(v["revision_id"], "rev-2");

        let older: Command = serde_json::from_value(serde_json::json!({
            "op": "verdict", "review_id": "rv1", "verdict": "approve", "head_sha": "abc"
        }))
        .unwrap();
        match older {
            Command::Verdict {
                revision_id,
                head_sha,
                ..
            } => {
                assert_eq!(revision_id, None);
                assert_eq!(head_sha.as_deref(), Some("abc"));
            }
            other => panic!("{other:?}"),
        }
    }

    /// The contract-3 command ops, round-tripped: the wire names are pinned,
    /// and `channels` defaults so a bare connect still parses.
    #[test]
    fn provider_command_wire_names_are_stable() {
        let v = serde_json::to_value(Command::ProviderConnect {
            name: "anthropic".into(),
            channels: vec!["personal".into()],
            share: false,
            replace: None,
            statement: None,
        })
        .unwrap();
        assert_eq!(v["op"], "provider_connect");
        let back: Command =
            serde_json::from_value(serde_json::json!({ "op": "provider_connect", "name": "a" }))
                .unwrap();
        assert_eq!(
            back,
            Command::ProviderConnect {
                name: "a".into(),
                channels: vec![],
                share: true,
                replace: None,
                statement: None,
            }
        );
        let v = serde_json::to_value(Command::ProviderCode {
            name: "anthropic".into(),
            code: "c".into(),
            statement: None,
        })
        .unwrap();
        assert_eq!(v["op"], "provider_code");
        assert!(v.get("statement").is_none(), "{v}");
        let v = serde_json::to_value(Command::ProviderDisconnect {
            name: "anthropic".into(),
            sign_in: None,
            confirm: false,
            statement: None,
        })
        .unwrap();
        assert_eq!(v["op"], "provider_disconnect");
    }

    /// The peer config ops name themselves on the wire, so a build without
    /// them refuses them by name; a read carries nothing else.
    #[test]
    fn config_command_wire_names_are_stable() {
        let v = serde_json::to_value(Command::ConfigRead).unwrap();
        assert_eq!(v, serde_json::json!({ "op": "config_read" }));
        assert_eq!(
            serde_json::from_value::<Command>(v).unwrap(),
            Command::ConfigRead
        );
        let (_, b, _) = ids();
        let statement = OperatorAssertion {
            purpose: crate::operator_assertion::Purpose::Admin,
            target: b.node_id(),
            nonce: "0".repeat(32),
            issued_ms: 1,
            not_after_ms: 2,
            op_hash: Some("00".repeat(32)),
            home_session: "local".into(),
            sig_hex: "00".repeat(64),
        };
        let patch = Command::ConfigPatch {
            expected_hash: "h".into(),
            ops: vec![serde_json::json!({ "op": "remove", "key": "x" })],
            statement,
            not_after_ms: 9,
        };
        let v = serde_json::to_value(&patch).unwrap();
        assert_eq!(v["op"], "config_patch");
        assert_eq!(v["statement"]["target"], b.node_id());
        assert_eq!(serde_json::from_value::<Command>(v).unwrap(), patch);
    }

    /// A reviewer start names itself on the wire, so a build without it
    /// refuses it by name; what it leaves out stays off the wire.
    #[test]
    fn start_reviewer_wire_name_is_stable() {
        let start = Command::StartReviewer {
            review_id: "rv1".into(),
            revision_id: None,
            statement: None,
        };
        let v = serde_json::to_value(&start).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "op": "start_reviewer", "review_id": "rv1" })
        );
        assert_eq!(serde_json::from_value::<Command>(v).unwrap(), start);
    }

    /// A template request names itself on the wire; the stock base's leaves
    /// the repository and commit off it.
    #[test]
    fn do_template_prepare_wire_name_is_stable() {
        let base = Command::DoTemplatePrepare {
            repository: String::new(),
            commit: String::new(),
            key: "ab".into(),
            parts: None,
        };
        let v = serde_json::to_value(&base).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "op": "do_template_prepare", "key": "ab" })
        );
        assert_eq!(serde_json::from_value::<Command>(v).unwrap(), base);
    }

    #[derive(serde::Deserialize)]
    struct VectorFile {
        contract_version: u32,
        sender_seed_hex: String,
        recipient_seed_hex: String,
        channel: String,
        sent_ms: i64,
        payload: Value,
        channel_key_hex: String,
        channel_epoch_hex: String,
        channel_canon_hex: String,
        channel_id_hex: String,
        direct_canon_hex: String,
        direct_id_hex: String,
        signing_prefix_hex: String,
    }
    const VECTORS: &str = include_str!("../../spec/vectors/frame.json");

    /// The canonical bytes and id are pinned for a fixed body; sealing itself is
    /// randomized, so the vector fixes the sealed body bytes directly.
    #[test]
    fn matches_spec_vectors() {
        let f: VectorFile = serde_json::from_str(VECTORS).unwrap();
        assert_eq!(f.contract_version, crate::CONTRACT_VERSION);
        let s = Identity::from_seed(&key32(&f.sender_seed_hex).unwrap());
        let r = Identity::from_seed(&key32(&f.recipient_seed_hex).unwrap());
        let payload: Payload = serde_json::from_value(f.payload.clone()).unwrap();
        let body = serde_json::to_vec(&payload).unwrap();
        let epoch: [u8; 16] = hex::decode(&f.channel_epoch_hex)
            .unwrap()
            .try_into()
            .unwrap();
        // Channel header: no recipient, epoch set. Body here is the *plaintext*
        // (vectors pin the canonical encoding, not a random seal).
        let h = Header {
            channel: &f.channel,
            sender: s.verifying_key().to_bytes(),
            recipient: None,
            epoch: Some(epoch),
            sent_ms: f.sent_ms,
        };
        let canon = canonical_bytes(&h, &body);
        assert_eq!(hex::encode(&canon), f.channel_canon_hex);
        assert_eq!(hex::encode(frame_id(&canon)), f.channel_id_hex);
        let h = Header {
            channel: &f.channel,
            sender: s.verifying_key().to_bytes(),
            recipient: Some(r.verifying_key().to_bytes()),
            epoch: None,
            sent_ms: f.sent_ms,
        };
        let canon = canonical_bytes(&h, &body);
        assert_eq!(hex::encode(&canon), f.direct_canon_hex);
        assert_eq!(hex::encode(frame_id(&canon)), f.direct_id_hex);
        assert_eq!(
            hex::encode(&signing_bytes(&[0u8; 32])[..crate::version_label("frame").len()]),
            f.signing_prefix_hex
        );
        // And the channel key from the vector opens a frame sealed under it.
        let key = DataKey::from_bytes(key32(&f.channel_key_hex).unwrap());
        let ring = Keyring::genesis(&s.x25519_public(), &key);
        let env = Envelope::seal_channel(&s, &f.channel, None, &ring, &payload, f.sent_ms).unwrap();
        env.verify().unwrap();
    }
}
