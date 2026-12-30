//! Pushing what waits on the operator to where the operator is.
//!
//! The queue is the durable truth; a push is a hint that the queue changed.
//! So this task never blocks a session, never fails one, and drops a push it
//! cannot deliver rather than retrying forever.
//!
//! It reads the same frames the interface does, off the bus — which is what
//! makes a peer's approval reach the phone too: mirrored state is published
//! untapped, and untapped still means subscribers see it.
//!
//! Delivery is Web Push, straight from this node to the push service of each
//! phone that subscribed here. Every node in a mesh delivers for its own
//! devices, so a phone subscribes at whichever node it reaches; a channel that
//! should stay quiet says so in its bindings.

pub mod webpush;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    config::Config,
    store::{now_ms, Store},
    stream::{Bus, Frame},
};

/// How long to gather before sending, so a burst of five approvals is one
/// buzz rather than five.
const DEBOUNCE_MS: u64 = 2_000;
/// Above this many of one kind in a window, send a count instead of each item.
const SUMMARY_ABOVE: usize = 3;
/// At most this many pushes in flight, so a slow push service cannot pile up.
/// Per device now, so a burst to three phones is nine sends, not three.
const MAX_IN_FLIGHT: usize = 32;
/// A device that has failed this many times in a row without ever saying
/// "gone" is treated as gone anyway, once the latest failure is one where
/// nothing answered. Refusals count towards it but never forget a device.
const MAX_FAILURES: i64 = 20;
/// How long a push service holds an undelivered push for a phone that is off.
const TTL_ITEM_SECS: u32 = 60 * 60;
const TTL_REVIEW_SECS: u32 = 24 * 60 * 60;

/// An age in the largest unit that fits: `40 s`, `12 min`, `3 h`.
fn age(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h", secs / 3600),
    }
}

/// Failed take-backs in a row of a running sandbox's work that tell the
/// operator ([`Notification::workspace_sync`]).
pub const SYNC_ALERT_AFTER: u32 = 3;

/// Knobs a test turns down; production takes the defaults.
#[derive(Debug, Clone)]
pub struct Options {
    pub debounce_ms: u64,
    pub retry_after_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            debounce_ms: DEBOUNCE_MS,
            retry_after_ms: 30_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Permission,
    Review,
    Report,
    Promotion,
    Operator,
    /// An `ask_operator` question waiting for an answer.
    Question,
    /// A published request moved on its forge: CI, ready, reviews, comments,
    /// merged or closed.
    Forge,
    /// An operator key a member offered this node, which pins none yet.
    Pin,
    /// A channel record (a repository setup, a channel setting) that other
    /// nodes changed or disagree on, waiting for the operator key's holder.
    Record,
    /// A session package staged here, waiting for the operator to import it.
    Transfer,
    /// A session the node paused for the operator: a sign-in, its token
    /// budget, the watchdog.
    Paused,
}

impl Kind {
    fn tag(&self) -> &'static str {
        match self {
            Kind::Permission => "perm",
            Kind::Review => "review",
            Kind::Report => "report",
            Kind::Promotion => "promo",
            Kind::Operator => "operator",
            Kind::Question => "question",
            Kind::Forge => "forge",
            Kind::Pin => "pin",
            Kind::Record => "record",
            Kind::Transfer => "transfer",
            Kind::Paused => "paused",
        }
    }

    /// What a run of them is called when there are too many to list.
    fn plural(&self, n: usize) -> String {
        let noun = match (self, n) {
            (Kind::Permission, 1) => "approval",
            (Kind::Permission, _) => "approvals",
            (Kind::Review, 1) => "review",
            (Kind::Review, _) => "reviews",
            (Kind::Report, 1) => "narrative report",
            (Kind::Report, _) => "narrative reports",
            (Kind::Promotion, 1) => "memory batch",
            (Kind::Promotion, _) => "memory batches",
            (Kind::Operator, 1) => "operator notification",
            (Kind::Operator, _) => "operator notifications",
            (Kind::Question, 1) => "question",
            (Kind::Question, _) => "questions",
            (Kind::Forge, 1) => "published change moved",
            (Kind::Forge, _) => "published changes moved",
            (Kind::Pin, 1) => "operator key offered",
            (Kind::Pin, _) => "operator keys offered",
            (Kind::Record, 1) => "channel change",
            (Kind::Record, _) => "channel changes",
            (Kind::Transfer, 1) => "session package",
            (Kind::Transfer, _) => "session packages",
            (Kind::Paused, 1) => "paused session",
            (Kind::Paused, _) => "paused sessions",
        };
        format!("{n} {noun} waiting")
    }
}

/// One push, before it is sealed for each device.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub kind: Kind,
    pub title: String,
    pub body: String,
    /// Where tapping it should land. A path, not a URL: the service worker
    /// runs on the node's own origin and resolves it there.
    pub path: String,
    /// The replacement key. Distinct per item, so two waiting approvals do not
    /// collapse into one banner; the same on every node, so a phone reached
    /// by two of them sees one.
    pub tag: String,
    /// How many decisions wait on the operator as this is sent, for the app
    /// icon's badge (`setAppBadge` in the service worker): with the app
    /// closed, a push is the only thing that can change it. None leaves the
    /// badge as it was; a push about something other than the queue has no
    /// count to give.
    pub badge: Option<u32>,
}

impl Notification {
    /// What the service worker is handed once it decrypts the push.
    pub fn payload(&self, now: i64) -> serde_json::Value {
        let mut payload = json!({
            "title": self.title,
            "body": self.body,
            "path": self.path,
            "tag": self.tag,
            "kind": self.kind.tag(),
            "ts": now,
        });
        if let Some(badge) = self.badge {
            payload["badge"] = json!(badge);
        }
        payload
    }

    /// An approval is worth nothing after it expires; reports and reviews keep.
    fn ttl_secs(&self) -> u32 {
        match self.kind {
            Kind::Permission | Kind::Operator => TTL_ITEM_SECS,
            Kind::Review
            | Kind::Report
            | Kind::Promotion
            | Kind::Question
            | Kind::Forge
            | Kind::Pin
            | Kind::Record
            | Kind::Transfer
            | Kind::Paused => TTL_REVIEW_SECS,
        }
    }

    /// What a published request did on its forge, landing on its review.
    /// One per review: a later change replaces an earlier banner.
    pub fn forge(review_id: &str, title: String, body: String) -> Self {
        Self {
            kind: Kind::Forge,
            title,
            body,
            path: format!("/reviews/{review_id}"),
            tag: format!("tracon-forge-{review_id}"),
            badge: None,
        }
    }

    /// What a pipeline an agent started did, landing on the session that
    /// started it (or the sessions list, for a harness the operator runs).
    /// One per pipeline: a later push replaces an earlier banner.
    pub fn pipeline(session_id: Option<&str>, title: String, body: String, tag: &str) -> Self {
        Self {
            kind: Kind::Forge,
            title,
            body,
            path: session_id
                .map_or_else(|| "/sessions".to_string(), |id| format!("/sessions/{id}")),
            tag: format!("tracon-pipeline-{tag}"),
            badge: None,
        }
    }

    /// A session's sandbox whose work has not come back to the node for
    /// [`SYNC_ALERT_AFTER`] take-backs in a row, while it still runs: said
    /// once, at that failure, and not again until a take-back succeeds and a
    /// new run of failures reaches it. Landing on the session; one per
    /// session, a later push replacing an earlier banner.
    pub fn workspace_sync(
        session_id: &str,
        branch: &str,
        report: &crate::runner::sandbox_files::SyncReport,
    ) -> Option<Self> {
        if report.failures != SYNC_ALERT_AFTER || report.is_exit() {
            return None;
        }
        let since = match report.last_ok_ms {
            Some(at) => format!("Its copy is {} old.", age(now_ms().saturating_sub(at))),
            None => "The node has no copy taken back from it yet.".into(),
        };
        let error = report.error.as_deref().unwrap_or("no reason given");
        Some(Self {
            kind: Kind::Operator,
            title: format!("Work not syncing — {branch}"),
            body: format!(
                "The node could not take the sandbox's work back {} times in a row ({error}). {since}",
                report.failures
            ),
            path: format!("/sessions/{session_id}"),
            tag: format!("tracon-sync-{session_id}"),
            badge: None,
        })
    }

    /// The push behind "Send a test".
    pub fn test() -> Self {
        Self {
            kind: Kind::Permission,
            title: "tracon".into(),
            body: "Notifications are on for this device.".into(),
            path: "/".into(),
            tag: "tracon-test".into(),
            badge: None,
        }
    }
}
/// Exact evidence available after attempting a push. `service_accepted` means
/// only a 2xx response from the push service; neither value claims that a
/// service worker displayed the notification or that a person saw it.
pub fn delivery_evidence(outcome: webpush::Outcome) -> (String, bool) {
    match outcome {
        webpush::Outcome::Sent => ("accepted_by_push_service".into(), true),
        webpush::Outcome::Gone => ("subscription_gone".into(), false),
        webpush::Outcome::Refused { status, reason } => {
            (format!("push_service_refused:{status} ({reason})"), false)
        }
        webpush::Outcome::Unreachable { reason } => {
            (format!("push_service_unreachable ({reason})"), false)
        }
        webpush::Outcome::NotSent(why) => (format!("not_sent ({why})"), false),
    }
}

/// What was already waiting the last time a frame was read.
///
/// Permissions and promotions are keyed by id alone: one that expires is gone,
/// and the harness asking again produces a new id, which is a new notification.
/// Reviews carry their state, because a review returns to `new` both when the
/// operator closes the tab without deciding and when the agent resubmits — and
/// only the second of those is worth a buzz.
#[derive(Default)]
struct Seen {
    permissions: HashSet<String>,
    reviews: HashMap<String, String>,
    promotions: HashSet<String>,
    questions: HashSet<String>,
    /// Permissions listed here that only their owning node can allow: not a
    /// decision on this node, so not counted on the badge.
    owner_only: HashSet<String>,
    /// Policy pins offered this node, by the node that offered each, with
    /// when its offer was stored: a newer offer from it is pushed again.
    pins: HashMap<String, i64>,
    /// Channel records waiting for the operator, by what they are about
    /// (`repo:<path>`, `setting:<channel>:<key>`), with the tag of what they
    /// last said: a newer edit or proposal is a new tag, and a new push.
    records: HashMap<String, String>,
    /// Staged session packages waiting to be imported here.
    transfers: HashSet<String>,
    /// Sessions paused for the operator, by id, with when that pause began:
    /// a later pause of the same session is a new one, worth its own push.
    paused: HashMap<String, i64>,
}

impl Seen {
    /// What the app icon's badge says: the decisions waiting on the operator,
    /// as near as the node can tell what the interface counts
    /// (`attention()` in the SPA). A review the agent is revising or one
    /// being published is not a decision; nor is a card only its owner can
    /// allow. Opening the app replaces it with the interface's own count.
    fn decisions(&self) -> u32 {
        let permissions = self.permissions.difference(&self.owner_only).count();
        let reviews = self
            .reviews
            .values()
            .filter(|state| !matches!(state.as_str(), "revising" | "publishing"))
            .count();
        let total = permissions
            + reviews
            + self.promotions.len()
            + self.questions.len()
            + self.records.len()
            + self.transfers.len()
            + self.paused.len()
            + self.pins.len();
        u32::try_from(total).unwrap_or(u32::MAX)
    }
}

/// Which channels push at all. Resolved per item from the channel's bindings.
struct Gate {
    store: Arc<Store>,
}

/// Whether a channel with these bindings notifies.
///
/// On by default: a subscribed device is the opt-in now, and a standalone
/// node whose channel rows were never bound must not stay silent. An explicit
/// `notify.enabled` wins. The Phase 6 shape — `notify.sink` naming an external
/// bridge or the desktop tray — still reads: the bridge meant "push", the tray
/// meant "not the phone", and the `node` it named no longer matters because
/// every node delivers for its own devices.
pub fn enabled(bindings: &serde_json::Value) -> bool {
    let notify = &bindings["notify"];
    if let Some(b) = notify["enabled"].as_bool() {
        return b;
    }
    match notify["sink"].as_str() {
        // The tray was the one sink that meant "not the phone"; any other
        // named sink was a bridge that pushed.
        None => true,
        Some(sink) => sink != "tray",
    }
}

/// Bindings still in the Phase 6 shape, worth one line in the log.
pub fn legacy(bindings: &serde_json::Value) -> bool {
    let notify = &bindings["notify"];
    notify["sink"].is_string() || notify["node"].is_string()
}

/// Whether pushes about `channel` go out: a channel says so in its bindings.
pub fn channel_pushes(store: &Arc<Store>, channel: &str) -> bool {
    Gate {
        store: store.clone(),
    }
    .pushes(channel)
}

/// Where whether a channel this node does not hold pushes is kept, as its
/// owners last said (`Payload::Shown`).
const SHOWN_NOTIFY: &str = "shown_notify:";

/// What an owner of `channel`, which this node does not hold, says of
/// whether the channel pushes.
pub fn note_shown(store: &Store, channel: &str, notify: bool) {
    let key = format!("{SHOWN_NOTIFY}{channel}");
    let value = if notify { "true" } else { "false" };
    if store.kv_get(&key).ok().flatten().as_deref() != Some(value) {
        let _ = store.kv_put(&key, value);
    }
}

impl Gate {
    fn pushes(&self, channel: &str) -> bool {
        let Ok(Some(row)) = self.store.channel_get(channel) else {
            // A channel this node only shows: as its owners say. No row and
            // no word from an owner: a standalone node's fabricated channel,
            // or one shown by an older owner. Notify.
            return self
                .store
                .kv_get(&format!("{SHOWN_NOTIFY}{channel}"))
                .ok()
                .flatten()
                .is_none_or(|value| value != "false");
        };
        let Ok(bindings) = serde_json::from_str::<serde_json::Value>(&row.bindings_json) else {
            return true;
        };
        enabled(&bindings)
    }
}

/// Whether allowing this approval card is an admin action on the node that
/// holds it, which that node confirms only with its own passkey: a repository
/// setup proposal or a Dockerfile trial. A peer showing the card can turn it
/// down but not allow it.
fn allowed_only_on_owner(raw_input: Option<&str>) -> bool {
    let Some(input) = raw_input.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
    else {
        return false;
    };
    input["approval_id"].is_string()
        && matches!(
            input["tool"].as_str(),
            Some(crate::mcp::setup::PROPOSE | crate::mcp::setup::TRY)
        )
}

pub struct Notifier {
    store: Arc<Store>,
    cfg: Arc<Config>,
    node_id: String,
    opts: Options,
    gate: Gate,
    seen: Seen,
    pending: Vec<Notification>,
    permits: Arc<tokio::sync::Semaphore>,
    /// A node's sign-in card (#1657), by id: when it was last pushed and
    /// how many windows it listed then.
    sign_ins: HashMap<String, (i64, usize)>,
}

/// The least time between two pushes of one node's sign-in card: a burst of
/// sign-in requests raises its count, not the phone (#1657).
pub const SIGN_IN_PUSH_EVERY_MS: i64 = 5 * 60 * 1000;

/// How many windows a node's sign-in card lists, from the card as the queue
/// lists it; `None` for any other card.
fn sign_in_count(raw_input: Option<&str>) -> Option<usize> {
    let input: serde_json::Value = serde_json::from_str(raw_input?).ok()?;
    (input["approval_id"].is_string()
        && input["tool"].as_str() == Some(crate::mesh_cards::DEVICE_SIGN_IN_TOOL))
    .then(|| crate::device_cards::sign_in_count(&input["arguments"]))
}

/// Whether a sign-in card listing `count` windows is pushed again, given
/// when it was last pushed and with how many: only when more windows wait
/// than it last said, and not sooner than [`SIGN_IN_PUSH_EVERY_MS`].
fn sign_in_push_due(last: Option<(i64, usize)>, count: usize, now: i64) -> bool {
    match last {
        None => true,
        Some((at, said)) => count > said && now - at >= SIGN_IN_PUSH_EVERY_MS,
    }
}

impl Notifier {
    /// Whether `approval` is a plugin tool's call whose `[[plugin]]` entry
    /// requires a shown preview before it may be allowed (the default), or a
    /// call to a tool of an `[[mcp_server]]` whose entry turns previews on.
    fn needs_preview(&self, approval: &crate::store::approvals::ApprovalRow) -> bool {
        let live = self.cfg.live();
        let Ok(Some(_)) = self.store.approval_plugin_digest(&approval.id) else {
            return crate::mcp::upstream::server_of(&live.mcp_server, &approval.tool)
                .is_some_and(|(server, _)| server.preview);
        };
        let Some((plugin, _)) = approval.tool.split_once(crate::mcp::upstream::SEPARATOR) else {
            return false;
        };
        live.plugin
            .iter()
            .find(|e| e.name == plugin)
            .is_none_or(|e| e.require_preview)
    }

    pub fn new(store: Arc<Store>, cfg: Arc<Config>, node_id: String, opts: Options) -> Self {
        Self {
            gate: Gate {
                store: store.clone(),
            },
            store,
            cfg,
            node_id,
            opts,
            seen: Seen::default(),
            pending: Vec::new(),
            sign_ins: HashMap::new(),
            permits: Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT)),
        }
    }

    /// Say once, at startup, which channels still carry the Phase 6 binding
    /// shape and how to clear it. Silence would leave dead keys replicating
    /// forever; refusing to run would be out of proportion for a hint.
    fn warn_legacy(&self) {
        let Ok(rows) = self.store.channel_list() else {
            return;
        };
        for row in rows {
            let Ok(b) = serde_json::from_str::<serde_json::Value>(&row.bindings_json) else {
                continue;
            };
            if legacy(&b) {
                tracing::warn!(
                    channel = %row.name,
                    enabled = enabled(&b),
                    "legacy notify.sink/notify.node binding; clear it with: \
                     tracon channel bind {} notify.enabled={} notify.sink= notify.node=",
                    row.name,
                    enabled(&b)
                );
            }
        }
    }

    /// Announce what is already waiting, once.
    ///
    /// A node restarts for reasons that have nothing to do with the operator:
    /// a redeploy, a pod rescheduled, a laptop waking. What a push service
    /// already took a push about stays quiet, since buzzing for the standing
    /// queue on every restart teaches the operator to swipe pushes away. What
    /// never got through (the node died inside the debounce, or every push
    /// was refused until the contact was fixed) is announced now, collapsed
    /// like any burst. Anything a peer raised while this node was down
    /// arrives as new when the mirror lands it.
    fn prime(&mut self) {
        self.resync();
        let waiting: Vec<String> = self.pending.iter().map(|n| n.tag.clone()).collect();
        match self.store.push_announced_keep(&waiting) {
            Ok(announced) => self.pending.retain(|n| !announced.contains(&n.tag)),
            // Without the record, quiet is the safer mistake.
            Err(e) => {
                tracing::warn!(error = %e, "could not read what was announced; not re-announcing");
                self.pending.clear();
            }
        }
    }

    /// Re-read the queue from the store and diff, for when the bus has run
    /// ahead of us and frames were dropped.
    fn resync(&mut self) {
        if let Ok(rows) = self.store.open_permission_views() {
            self.diff_permissions(&rows);
        }
        if let Ok(rows) = self.store.open_reviews() {
            self.diff_reviews(&rows);
        }
        if let Ok(rows) = self.store.open_promotions() {
            self.diff_promotions(&rows);
        }
        if let Ok(rows) = self.store.open_operator_questions() {
            self.diff_questions(&rows);
        }
        self.diff_pins();
        self.diff_records();
        self.diff_transfers();
        if let Ok(rows) = self.store.sessions_paused_for_operator() {
            let present: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            let gone: Vec<String> = self
                .seen
                .paused
                .keys()
                .filter(|id| !present.contains(id.as_str()))
                .cloned()
                .collect();
            for id in gone {
                self.seen.paused.remove(&id);
            }
            for row in &rows {
                self.note_session(row);
            }
        }
    }

    /// A session's row moved: a pause for the operator that begins is
    /// pushed once, and one that ends leaves the count.
    fn note_session(&mut self, row: &crate::store::SessionRow) {
        let Some(n) = paused_notification(row) else {
            self.seen.paused.remove(&row.id);
            return;
        };
        let at = row.paused_for.as_ref().and_then(|w| w["at_ms"].as_i64());
        let at = at.unwrap_or_default();
        match self.seen.paused.insert(row.id.clone(), at) {
            // The same pause again: only a push still gathering takes what
            // the row now says (a sign-in's deadline lands just after).
            Some(was) if was == at => {
                if let Some(pending) = self.pending.iter_mut().find(|p| p.tag == n.tag) {
                    *pending = n;
                }
            }
            _ => {
                if self.gate.pushes(&row.channel) {
                    self.pending.retain(|p| p.tag != n.tag);
                    self.pending.push(n);
                }
            }
        }
    }

    /// The policy pins offered this node while it pins no key: each offer
    /// is pushed once, and a newer one from the same node again.
    fn diff_pins(&mut self) {
        let mut present = HashMap::new();
        for (from, offer, offered_ms) in pin_offers(&self.store) {
            if self.seen.pins.get(&from) != Some(&offered_ms) {
                self.pending
                    .retain(|n| n.tag != format!("tracon-pin-{from}"));
                self.pending
                    .push(pin_notification(&self.store, &from, &offer));
            }
            present.insert(from, offered_ms);
        }
        self.seen.pins = present;
    }

    /// The channel records waiting for the operator on this node, which holds
    /// the operator key (none otherwise): each is pushed once when it first
    /// waits, and again when what waits changes.
    fn diff_records(&mut self) {
        let waiting = records_waiting(&self.store);
        let mut present = HashMap::new();
        let items = waiting["repos"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| (true, item))
            .chain(
                waiting["settings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| (false, item)),
            );
        for (repo, item) in items {
            let Some(n) = record_notification(repo, item) else {
                continue;
            };
            let about = record_about(repo, item);
            let fresh = self.seen.records.get(&about) != Some(&n.tag);
            present.insert(about, n.tag.clone());
            let channel = item["channel"]
                .as_str()
                .or_else(|| item["record"]["channel"].as_str())
                .or_else(|| {
                    item["proposals"]
                        .as_array()
                        .and_then(|p| p.iter().find_map(|p| p["channel"].as_str()))
                });
            if fresh && channel.is_none_or(|channel| self.gate.pushes(channel)) {
                self.pending.push(n);
            }
        }
        self.seen.records = present;
    }

    /// The staged packages waiting to be imported here: one that first
    /// appears is pushed once, landing on the Import panel opened on it.
    fn diff_transfers(&mut self) {
        let Ok(waiting) = crate::http::api::waiting_transfers(&self.store, &self.node_id) else {
            return;
        };
        let mut present = HashSet::with_capacity(waiting.len());
        for t in &waiting {
            let Some(id) = t["id"].as_str() else {
                continue;
            };
            present.insert(id.to_string());
            if self.seen.transfers.contains(id) {
                continue;
            }
            let channel = t["channel"].as_str().unwrap_or_default();
            if !self.gate.pushes(channel) {
                continue;
            }
            if let Some(n) = transfer_notification(&self.store, t) {
                self.pending.push(n);
            }
        }
        self.seen.transfers = present;
    }

    fn diff_permissions(&mut self, waiting: &[crate::store::PermissionView]) {
        let mut present = HashSet::with_capacity(waiting.len());
        let mut owner_only = HashSet::new();
        let now = crate::store::now_ms();
        self.sign_ins
            .retain(|id, _| waiting.iter().any(|p| &p.id == id));
        for p in waiting {
            present.insert(p.id.clone());
            // A node's sign-in card is one card for many windows: pushed
            // when it appears, and again only as its count rises, at most
            // once in five minutes, carrying the count (its title).
            if let Some(count) = sign_in_count(p.raw_input.as_deref()) {
                let last = self.sign_ins.get(&p.id).copied();
                let due = sign_in_push_due(last, count, now);
                if due {
                    self.sign_ins.insert(p.id.clone(), (now, count));
                } else if let Some((at, said)) = last {
                    // Fewer wait than it said: a rise from here is news.
                    if count < said {
                        self.sign_ins.insert(p.id.clone(), (at, count));
                    }
                }
                if due && self.seen.permissions.contains(&p.id) {
                    if self.gate.pushes(proto::frame::MESH_CHANNEL) {
                        self.pending.push(Notification {
                            kind: Kind::Permission,
                            title: "Waiting for you — the mesh".into(),
                            body: p.title.clone(),
                            path: "/".into(),
                            tag: format!("tracon-perm-{}", p.id),
                            badge: None,
                        });
                    }
                    continue;
                }
            }
            if self.seen.permissions.contains(&p.id) {
                if self.seen.owner_only.contains(&p.id) {
                    owner_only.insert(p.id.clone());
                }
                continue;
            }
            // The channel lives on the session, and a peer's session is
            // mirrored here. Until it lands there is nothing to route by, so
            // leave the id unseen and let the next frame carry it.
            // A session-less caller's approval carries its channel itself.
            let (channel, title, path) = match p.session_id.as_deref() {
                Some(session_id) => {
                    let Ok(Some(session)) = self.store.get_session(session_id) else {
                        present.remove(&p.id);
                        continue;
                    };
                    (
                        session.channel,
                        format!("Approval — {}", session.branch),
                        format!("/sessions/{session_id}"),
                    )
                }
                None => {
                    let Some(channel) = p.intent.channel.clone() else {
                        present.remove(&p.id);
                        continue;
                    };
                    // The node's own cards carried on `@mesh` are the
                    // mesh's, not an external harness's (#1658).
                    let title = match channel == proto::frame::MESH_CHANNEL {
                        true => "Waiting for you — the mesh".to_string(),
                        false => format!("Approval — external on {channel}"),
                    };
                    (channel, title, "/".to_string())
                }
            };
            let held_here = self.store.get_approval(&p.id);
            // A peer's card that only its owner can allow is left off the
            // count here, so it is not worth a buzz here either.
            if matches!(held_here, Ok(None)) && allowed_only_on_owner(p.raw_input.as_deref()) {
                owner_only.insert(p.id.clone());
                continue;
            }
            // A plugin call that needs a preview before it is allowed is
            // allowed on its card, where the preview is shown: the push
            // opens it and says so.
            let needs_preview = match &held_here {
                Ok(Some(a)) => self.needs_preview(a),
                _ => false,
            };
            let path = match held_here {
                Ok(Some(a))
                    if needs_preview
                        || !crate::mcp::schema::presentation(&a.tool)
                            .prose_fields
                            .is_empty() =>
                {
                    format!("/approvals/{}", p.id)
                }
                _ => path,
            };
            let body = match needs_preview {
                true => format!("{} · open the card to allow", p.title),
                false => p.title.clone(),
            };
            if self.gate.pushes(&channel) {
                self.pending.push(Notification {
                    kind: Kind::Permission,
                    title,
                    body,
                    path,
                    tag: format!("tracon-perm-{}", p.id),
                    badge: None,
                });
            }
        }
        self.seen.permissions = present;
        self.seen.owner_only = owner_only;
    }

    fn diff_reviews(&mut self, waiting: &[crate::store::ReviewRow]) {
        let mut present = HashMap::with_capacity(waiting.len());
        for r in waiting {
            let was = self.seen.reviews.get(&r.id).map(String::as_str);
            present.insert(r.id.clone(), r.state.clone());
            // Worth a buzz when it first arrives, and when the agent hands it
            // back after changes were asked for. Not when the operator opened
            // it and walked away: that returns it to `new` too.
            let fresh = r.state == "new" && matches!(was, None | Some("revising"));
            if fresh && self.gate.pushes(&r.channel) {
                let (kind, title, body, tag) = if r.kind == crate::store::reports::KIND {
                    (
                        Kind::Report,
                        format!("Report — {}", r.title),
                        format!("Narrative report on {} · no code publication", r.channel),
                        format!("tracon-report-{}", r.id),
                    )
                } else {
                    (
                        Kind::Review,
                        format!("Review — {}", r.title),
                        match direct_warning(r) {
                            Some(warning) => format!("{warning} · +{} −{}", r.added, r.removed),
                            None => format!("+{} −{}", r.added, r.removed),
                        },
                        format!("tracon-review-{}", r.id),
                    )
                };
                self.pending.push(Notification {
                    kind,
                    title,
                    body,
                    path: format!("/reviews/{}", r.id),
                    tag,
                    badge: None,
                });
            }
        }
        self.seen.reviews = present;
    }

    fn diff_promotions(&mut self, waiting: &[crate::store::PromotionRow]) {
        let mut present = HashSet::with_capacity(waiting.len());
        for p in waiting {
            present.insert(p.id.clone());
            if self.seen.promotions.contains(&p.id) {
                continue;
            }
            if self.gate.pushes(&p.channel) {
                self.pending.push(Notification {
                    kind: Kind::Promotion,
                    title: "Memory promotions".into(),
                    body: format!("on {}", p.channel),
                    path: format!("/promotions/{}", p.id),
                    tag: format!("tracon-promo-{}", p.id),
                    badge: None,
                });
            }
        }
        self.seen.promotions = present;
    }

    /// A question an agent asked with `ask_operator`. It lands where it can be
    /// answered: its session, or the home queue for a harness the operator
    /// runs.
    fn diff_questions(&mut self, waiting: &[crate::store::OperatorQuestionRow]) {
        let mut present = HashSet::with_capacity(waiting.len());
        for q in waiting.iter().filter(|q| q.state == "unanswered") {
            present.insert(q.id.clone());
            if self.seen.questions.contains(&q.id) || !self.gate.pushes(&q.channel) {
                continue;
            }
            let (title, path) = match q.session_id.as_deref() {
                Some(session_id) => {
                    let branch = self
                        .store
                        .get_session(session_id)
                        .ok()
                        .flatten()
                        .map(|s| s.branch);
                    (
                        match branch {
                            Some(branch) => format!("Question: {branch}"),
                            None => format!("Question on {}", q.channel),
                        },
                        format!("/sessions/{session_id}"),
                    )
                }
                None => (format!("Question: external on {}", q.channel), "/".into()),
            };
            self.pending.push(Notification {
                kind: Kind::Question,
                title,
                body: q.prompt.chars().take(200).collect(),
                path,
                tag: format!("tracon-question-{}", q.id),
                badge: None,
            });
        }
        self.seen.questions = present;
    }

    /// Collapse a burst: past a handful of one kind, a count says more than
    /// the items would, and one banner beats five.
    #[cfg(test)]
    fn collapse(pending: Vec<Notification>) -> Vec<Notification> {
        Self::collapse_covering(pending)
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }

    /// [`Self::collapse`], with the items each push stands for, so a push the
    /// service takes can mark every one of them announced.
    fn collapse_covering(pending: Vec<Notification>) -> Vec<(Notification, Vec<String>)> {
        let mut by_kind: HashMap<Kind, Vec<Notification>> = HashMap::new();
        for n in pending {
            by_kind.entry(n.kind).or_default().push(n);
        }
        let mut out = Vec::new();
        let mut kinds: Vec<_> = by_kind.into_iter().collect();
        // Stable order so a burst reads the same way twice.
        kinds.sort_by_key(|(k, _)| k.tag());
        for (kind, group) in kinds {
            if group.len() > SUMMARY_ABOVE {
                let covers = group.iter().map(|n| n.tag.clone()).collect();
                out.push((
                    Notification {
                        kind,
                        title: "tracon".into(),
                        body: kind.plural(group.len()),
                        path: "/".into(),
                        // One summary replaces the last, unlike the items.
                        tag: format!("tracon-queue-{}", kind.tag()),
                        badge: None,
                    },
                    covers,
                ));
            } else {
                out.extend(group.into_iter().map(|n| {
                    let covers = vec![n.tag.clone()];
                    (n, covers)
                }));
            }
        }
        out
    }

    /// Whether what `n` announces is still waiting, as the latest frames
    /// said. A card that came and went inside the debounce (a mesh catch-up
    /// replaying old listings, say) is not worth a buzz once it is gone.
    /// Notifications not about a queue item always stand.
    fn still_waiting(&self, n: &Notification) -> bool {
        let id = |prefix: &str| n.tag.strip_prefix(prefix).unwrap_or_default().to_string();
        match n.kind {
            Kind::Permission => self.seen.permissions.contains(&id("tracon-perm-")),
            Kind::Review => self.seen.reviews.contains_key(&id("tracon-review-")),
            Kind::Report => self.seen.reviews.contains_key(&id("tracon-report-")),
            Kind::Promotion => self.seen.promotions.contains(&id("tracon-promo-")),
            Kind::Question => self.seen.questions.contains(&id("tracon-question-")),
            Kind::Pin => self.seen.pins.contains_key(&id("tracon-pin-")),
            Kind::Record => self.seen.records.values().any(|tag| *tag == n.tag),
            Kind::Transfer => self.seen.transfers.contains(&id("tracon-transfer-")),
            Kind::Paused => self.seen.paused.contains_key(&id("tracon-paused-")),
            Kind::Operator | Kind::Forge => true,
        }
    }

    /// What gathered over the window is still worth sending: each item once,
    /// and only while it is still waiting.
    fn settle(&mut self) {
        let mut tags = HashSet::new();
        let pending = std::mem::take(&mut self.pending);
        self.pending = pending
            .into_iter()
            .filter(|n| self.still_waiting(n) && tags.insert(n.tag.clone()))
            .collect();
    }

    /// Seal everything gathered for every live device and send, without
    /// waiting on any of it.
    fn flush(&mut self) {
        self.settle();
        let pending = std::mem::take(&mut self.pending);
        if pending.is_empty() {
            return;
        }
        let badge = self.seen.decisions();
        let now = now_ms();
        let devices = match self.store.push_subscriptions_live(now) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(error = %e, "could not list push subscriptions");
                return;
            }
        };
        if devices.is_empty() {
            return;
        }
        for (mut n, covers) in Self::collapse_covering(pending) {
            // Whatever it is about, the queue it was sent beside is known.
            n.badge = Some(badge);
            let covers = Arc::new(covers);
            for device in &devices {
                let store = self.store.clone();
                let cfg = self.cfg.clone();
                let device = device.clone();
                let n = n.clone();
                let covers = covers.clone();
                let permits = self.permits.clone();
                let retry_after = self.opts.retry_after_ms;
                tokio::spawn(async move {
                    // Dropped rather than queued when the service is slow: the
                    // queue screen is the truth, and a stale buzz helps nobody.
                    let Ok(_permit) = permits.try_acquire_owned() else {
                        tracing::warn!(tag = %n.tag, "notification dropped; push is backed up");
                        return;
                    };
                    let mut outcome = deliver(&store, &cfg, &device, &n, now).await;
                    if matches!(outcome, webpush::Outcome::Unreachable { .. }) {
                        tokio::time::sleep(std::time::Duration::from_millis(retry_after)).await;
                        outcome = deliver(&store, &cfg, &device, &n, now).await;
                        if matches!(outcome, webpush::Outcome::Unreachable { .. }) {
                            tracing::warn!(tag = %n.tag, device = %device.id, "notification not delivered");
                        }
                    }
                    if outcome == webpush::Outcome::Sent {
                        let _ = store.push_announced_mark(&covers, now_ms());
                    }
                });
            }
        }
    }
}

/// One push to one device, with the bookkeeping the outcome earns: a "gone"
/// forgets the device, a refusal or an unanswered push is recorded on it with
/// what the service said, a long run of unanswered ones forgets it too, and a
/// success clears the record.
///
/// A node with no contact to sign with sends nothing: a push Apple will
/// refuse is not worth sending, and the refusal is the node's, not the
/// device's, so nothing is recorded against the device.
pub async fn deliver(
    store: &Arc<Store>,
    cfg: &Config,
    device: &crate::store::PushSubscriptionRow,
    n: &Notification,
    now: i64,
) -> webpush::Outcome {
    let subject = match cfg.live().notify.subject(cfg.public_origin().as_deref()) {
        Ok(subject) => subject,
        Err(why) => {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("pushes are not sent: {why}");
            }
            return webpush::Outcome::NotSent(why);
        }
    };
    let (p256dh, auth) = match webpush::decode_keys(&device.p256dh, &device.auth) {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(device = %device.id, error = %e, "push subscription unusable; forgetting it");
            let _ = store.push_subscription_delete(&device.id);
            return webpush::Outcome::Refused {
                status: 0,
                reason: e.to_string(),
            };
        }
    };
    let sub = webpush::Subscriber {
        endpoint: &device.endpoint,
        p256dh: &p256dh,
        auth: &auth,
    };
    let body = match webpush::encrypt(&sub, n.payload(now).to_string().as_bytes()) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(device = %device.id, error = %e, "push could not be sealed");
            return webpush::Outcome::Refused {
                status: 0,
                reason: e.to_string(),
            };
        }
    };
    let vapid = webpush::Vapid::load_or_generate(store);
    let http = http_client();
    let outcome = webpush::send(&http, &vapid, &subject, &sub, body, n.ttl_secs(), &n.tag).await;
    match &outcome {
        webpush::Outcome::Sent => {
            let _ = store.push_subscription_ok(&device.id, now_ms());
        }
        webpush::Outcome::Gone => {
            tracing::info!(device = %device.id, "push service says the device is gone; forgetting it");
            let _ = store.push_subscription_delete(&device.id);
        }
        // Kept, however many times: a 403 is usually this node's signature
        // (its contact, its key), and forgetting a working phone over it
        // would hide the cause behind a missing device.
        webpush::Outcome::Refused { status, reason } => {
            tracing::warn!(device = %device.id, status, %reason, "push service refused the push");
            let _ = store.push_subscription_failed(&device.id, reason, now_ms());
        }
        webpush::Outcome::Unreachable { reason } => {
            if let Ok(n) = store.push_subscription_failed(&device.id, reason, now_ms()) {
                if n >= MAX_FAILURES {
                    tracing::warn!(device = %device.id, failures = n, %reason, "device never answers; forgetting it");
                    let _ = store.push_subscription_delete(&device.id);
                }
            }
        }
        webpush::Outcome::NotSent(_) => {}
    }
    outcome
}

/// Why this node sends no pushes at all, when it sends none.
pub fn not_sending(cfg: &Config) -> Option<&'static str> {
    cfg.live()
        .notify
        .subject(cfg.public_origin().as_deref())
        .err()
}

/// Send an intentional operator notification. A successful push-service
/// response is recorded as an attempt, never represented as human receipt.
pub async fn send_operator(
    store: &Arc<Store>,
    cfg: &Config,
    notification_id: &str,
    title: String,
    body: String,
    path: String,
    device_ids: &[String],
) -> Vec<crate::store::NotificationAttemptRow> {
    let notification = Notification {
        kind: Kind::Operator,
        title,
        body,
        path,
        tag: format!("tracon-operator-{notification_id}"),
        badge: None,
    };
    fan_out(store, cfg, notification_id, &notification, device_ids).await
}

/// One notification to the devices named, recording exactly what the push
/// service said and nothing about whether a person saw it.
async fn fan_out(
    store: &Arc<Store>,
    cfg: &Config,
    notification_id: &str,
    notification: &Notification,
    device_ids: &[String],
) -> Vec<crate::store::NotificationAttemptRow> {
    let devices = store.push_subscriptions_live(now_ms()).unwrap_or_default();
    for device in devices
        .into_iter()
        .filter(|d| device_ids.is_empty() || device_ids.contains(&d.id))
    {
        let delivered = deliver(store, cfg, &device, notification, now_ms()).await;
        let (outcome, _) = delivery_evidence(delivered);
        let _ = store.record_notification_attempt(notification_id, &device.id, &outcome);
    }
    store
        .notification_attempts(notification_id)
        .unwrap_or_default()
}

fn http_client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap_or_default()
        })
        .clone()
}

/// Watch the queue and push what starts waiting. Runs until shutdown.
pub async fn run(store: Arc<Store>, bus: Bus, cfg: Arc<Config>, node_id: String) {
    run_with(store, bus, cfg, node_id, Options::default()).await
}

pub async fn run_with(
    store: Arc<Store>,
    bus: Bus,
    cfg: Arc<Config>,
    node_id: String,
    opts: Options,
) {
    let debounce_ms = opts.debounce_ms;
    let mut n = Notifier::new(store, cfg, node_id, opts);
    let mut rx = bus.subscribe();
    let shutdown = bus.shutdown_token();
    // Channel records wait in the store, settled and received on the mesh's
    // own clock: looked at on a tick of about a heartbeat.
    let mut records = tokio::time::interval(std::time::Duration::from_secs(RECORDS_EVERY_SECS));
    records.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    n.prime();
    n.warn_legacy();

    let debounce = tokio::time::sleep(std::time::Duration::from_millis(debounce_ms));
    tokio::pin!(debounce);
    // What `prime` found unannounced goes out on the first window.
    let mut armed = !n.pending.is_empty();

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = &mut debounce, if armed => {
                armed = false;
                n.flush();
            }
            _ = records.tick() => n.diff_records(),
            frame = rx.recv() => match frame {
                Ok(Frame::Queue { waiting }) => n.diff_permissions(&waiting),
                Ok(Frame::Reviews { waiting }) => n.diff_reviews(&waiting),
                Ok(Frame::Promotions { waiting }) => n.diff_promotions(&waiting),
                Ok(Frame::Questions { waiting }) => n.diff_questions(&waiting),
                Ok(Frame::PinOffers) => n.diff_pins(),
                Ok(Frame::Transfers) => n.diff_transfers(),
                Ok(Frame::Session(row)) => n.note_session(&row),
                Ok(_) => {}
                // The queue moved faster than this task read it. The store has
                // the answer; ask it rather than guessing what was missed.
                Err(RecvError::Lagged(n_frames)) => {
                    tracing::warn!(frames = n_frames, "notifier fell behind; resyncing from the store");
                    n.resync();
                }
                Err(RecvError::Closed) => break,
            },
        }
        if !n.pending.is_empty() && !armed {
            armed = true;
            debounce
                .as_mut()
                .reset(tokio::time::Instant::now() + std::time::Duration::from_millis(debounce_ms));
        }
    }
}

/// The policy pins offered this node, `(from, offer, stored_ms)`: none once
/// it pins a key.
fn pin_offers(store: &Store) -> Vec<(String, serde_json::Value, i64)> {
    if crate::policy::bundle::public_identity().is_ok() {
        return Vec::new();
    }
    let prefix = crate::mesh::client::PIN_OFFER_PREFIX;
    store
        .kv_with_prefix(prefix)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(key, value, at)| {
            let offer = serde_json::from_str(&value).ok()?;
            Some((key[prefix.len()..].to_string(), offer, at))
        })
        .collect()
}

/// The push for a pin a member offered this node: one per offering node, a
/// newer offer replacing the banner. It lands on Home, where its card is.
fn pin_notification(store: &Store, from: &str, offer: &serde_json::Value) -> Notification {
    let by = store
        .get_node(from)
        .ok()
        .flatten()
        .map(|node| node.name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| from.chars().take(8).collect());
    let key = offer["pubkey_hex"].as_str().unwrap_or_default();
    let fingerprint = proto::enroll::fingerprint_hex(key).unwrap_or_default();
    Notification {
        kind: Kind::Pin,
        title: format!("Operator key offered by {by}"),
        body: format!(
            "Compare {fingerprint} with the operator key's fingerprint on a node that holds it, \
             then accept it here with this node's passkey."
        ),
        path: "/".into(),
        tag: format!("tracon-pin-{from}"),
        badge: None,
    }
}

/// How often the notifier looks at the channel records waiting for the
/// operator.
const RECORDS_EVERY_SECS: u64 = 15;

/// The channel records waiting for the operator (`GET /api/records/waiting`):
/// repository setups and channel settings other nodes changed or disagree
/// on. Only a node that holds the operator key can settle them, so only it
/// lists them.
pub fn records_waiting(store: &Store) -> serde_json::Value {
    let holds = crate::policy::bundle::holds_key();
    let (repos, settings) = match holds {
        true => (
            crate::repo_migration::waiting(store),
            crate::channel_settings::waiting(store),
        ),
        false => (Vec::new(), Vec::new()),
    };
    json!({ "holds_operator_key": holds, "repos": repos, "settings": settings })
}

/// What a waiting record is about, the same however its proposals change.
fn record_about(repo: bool, item: &serde_json::Value) -> String {
    match repo {
        true => format!("repo:{}", item["repo"].as_str().unwrap_or_default()),
        false => format!(
            "setting:{}:{}",
            item["channel"].as_str().unwrap_or_default(),
            item["key"].as_str().unwrap_or_default()
        ),
    }
}

/// The push for a waiting channel record, landing on its Settings section.
/// Its tag is keyed by what it is about and what the nodes now say, so a
/// newer edit replaces the banner and is pushed again.
fn record_notification(repo: bool, item: &serde_json::Value) -> Option<Notification> {
    use sha2::{Digest, Sha256};
    let proposals = item["proposals"].as_array()?;
    if proposals.is_empty() {
        return None;
    }
    // What the nodes say, without when this node heard it.
    let said: Vec<serde_json::Value> = proposals
        .iter()
        .map(|p| {
            let mut p = p.clone();
            if let Some(p) = p.as_object_mut() {
                p.remove("received_ms");
            }
            p
        })
        .collect();
    let about = record_about(repo, item);
    let digest = Sha256::digest(format!("{about}\n{}", serde_json::Value::from(said)));
    let tag: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let why = item["why"].as_str().unwrap_or("waiting for you");
    let n = proposals.len();
    let (title, body, path) = match repo {
        true => (
            format!("Repository setup — {}", item["repo"].as_str()?),
            format!(
                "{why}: {n} version{} to choose from. The node that made a change keeps the channel's current setup until you do.",
                if n == 1 { "" } else { "s" }
            ),
            "/settings#repositories".to_string(),
        ),
        false => (
            format!(
                "Channel setting — {} on {}",
                item["key"].as_str()?,
                item["channel"].as_str()?
            ),
            format!(
                "{why}: {n} version{} to choose from.",
                if n == 1 { "" } else { "s" }
            ),
            "/settings#channels".to_string(),
        ),
    };
    Some(Notification {
        kind: Kind::Record,
        title,
        body,
        path,
        tag: format!("tracon-record-{tag}"),
        badge: None,
    })
}

/// The push for a staged package waiting to be imported, as
/// `waiting_transfers` lists it, landing on the Import panel opened on it.
fn transfer_notification(store: &Store, t: &serde_json::Value) -> Option<Notification> {
    let id = t["id"].as_str()?;
    let origin = t["origin_node"].as_str().unwrap_or_default();
    let from = store
        .get_node(origin)
        .ok()
        .flatten()
        .map(|node| node.name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "another node".to_string());
    let what = t["branch"].as_str().unwrap_or("a session");
    let (title, body) = match t["kind"].as_str() {
        Some("move") => (
            format!("Session moved here — {what}"),
            format!("From {from}. Import it to carry on; the source session closes once you do."),
        ),
        Some("fork") => (
            format!("Fork not started — {what}"),
            format!(
                "From {from}. It could not start by itself: {}",
                t["start_error"].as_str().unwrap_or("no reason given")
            ),
        ),
        _ => (
            format!("Session handed off — {what}"),
            format!("From {from}. Import it to start a session here."),
        ),
    };
    Some(Notification {
        kind: Kind::Transfer,
        title,
        body: body.chars().take(240).collect(),
        path: format!("/sessions#import={id}"),
        tag: format!("tracon-transfer-{id}"),
        badge: None,
    })
}

/// The push for a session the node paused for the operator, landing on the
/// session; None for any other session. One per session: a later pause
/// replaces an earlier banner.
fn paused_notification(row: &crate::store::SessionRow) -> Option<Notification> {
    if row.state != "paused" {
        return None;
    }
    let waits = row.paused_for.as_ref()?;
    let reason = waits["reason"].as_str().unwrap_or("paused");
    let body = match waits["source"].as_str()? {
        "sign_in" => {
            let ends = match waits["deadline_ms"].as_i64() {
                Some(at) => format!(
                    "; it ends in {} if none arrives",
                    age(at.saturating_sub(now_ms()))
                ),
                None => String::new(),
            };
            format!("Paused, {reason}{ends}. Sign in again to carry on.")
        }
        "budget" => format!("Paused: {reason}. Raise the budget to carry on."),
        "watchdog" => format!("Paused by the watchdog: {reason}. Resume or stop it."),
        _ => return None,
    };
    Some(Notification {
        kind: Kind::Paused,
        title: format!("Paused — {}", row.branch),
        body: body.chars().take(240).collect(),
        path: format!("/sessions/{}", row.id),
        tag: format!("tracon-paused-{}", row.id),
        badge: None,
    })
}

/// What a review's notification says first when it pushes straight to its
/// base and the operator is warned of that (`[publish] warn_direct`).
fn direct_warning(r: &crate::store::ReviewRow) -> Option<String> {
    let target = serde_json::from_str::<crate::review::publish::Target>(&r.target).ok()?;
    (target.direct && target.warn_direct).then(|| format!("Pushes straight to {}", target.base))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(kind: Kind, tag: &str) -> Notification {
        Notification {
            kind,
            title: "t".into(),
            body: "b".into(),
            path: "/".into(),
            tag: tag.into(),
            badge: None,
        }
    }

    #[test]
    fn a_run_of_failed_take_backs_is_pushed_once_at_the_third() {
        use crate::runner::sandbox_files::{SyncOutcome, SyncReport};
        let report = |failures: u32, why: &str| SyncReport {
            sandbox: "tracon-h-s1".into(),
            outcome: if failures == 0 {
                SyncOutcome::Ok
            } else {
                SyncOutcome::TimedOut
            },
            why: why.into(),
            files: 0,
            bytes: 0,
            ms: 120_000,
            error: (failures > 0).then(|| "taking the trees back took longer than 120s".into()),
            failures,
            recovered: 0,
            last_ok_ms: Some(now_ms() - 12 * 60_000),
            record: failures == 1,
        };
        let pushed = |failures: u32, why: &str| {
            Notification::workspace_sync("s1", "fix/x", &report(failures, why))
        };
        assert_eq!(pushed(1, "during a turn"), None);
        assert_eq!(pushed(2, "during a turn"), None);
        let third = pushed(3, "during a turn").expect("the third failure in a row is pushed");
        assert_eq!(third.kind, Kind::Operator);
        assert_eq!(third.path, "/sessions/s1");
        assert_eq!(third.tag, "tracon-sync-s1");
        assert!(third.title.contains("fix/x"), "{}", third.title);
        assert!(third.body.contains("3 times in a row"), "{}", third.body);
        assert!(
            third.body.contains("took longer than 120s"),
            "{}",
            third.body
        );
        assert!(third.body.contains("12 min old"), "{}", third.body);
        assert_eq!(pushed(4, "turn end"), None, "not again in the same run");
        assert_eq!(pushed(5, "during a turn"), None);
        // A success ends the run; the next one is said again at its third.
        assert_eq!(pushed(0, "during a turn"), None);
        assert!(pushed(3, "during a turn").is_some());
        // The sandbox is going: its exit is in the log, not on the phone.
        assert_eq!(pushed(3, "exit"), None);
    }

    #[test]
    fn a_handful_is_listed_and_a_flood_is_counted() {
        let few = vec![
            note(Kind::Permission, "a"),
            note(Kind::Permission, "b"),
            note(Kind::Permission, "c"),
        ];
        assert_eq!(
            Notifier::collapse(few).len(),
            3,
            "three still read as three"
        );

        let many: Vec<_> = (0..7)
            .map(|i| note(Kind::Permission, &format!("p{i}")))
            .collect();
        let out = Notifier::collapse(many);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].body, "7 approvals waiting");
        assert_eq!(out[0].tag, "tracon-queue-perm");
    }

    #[test]
    fn kinds_are_collapsed_separately() {
        let mut mixed: Vec<_> = (0..5)
            .map(|i| note(Kind::Permission, &format!("p{i}")))
            .collect();
        mixed.push(note(Kind::Review, "r1"));
        let out = Notifier::collapse(mixed);
        assert_eq!(
            out.len(),
            2,
            "the flood collapses, the single review does not"
        );
        assert!(out.iter().any(|n| n.body == "5 approvals waiting"));
        assert!(out.iter().any(|n| n.tag == "r1"));
    }

    #[test]
    fn a_sign_in_card_is_pushed_again_only_as_its_count_rises_and_not_within_five_minutes() {
        let card = |n: usize| {
            json!({"tool": "device_sign_in", "approval_id": "a1",
                   "arguments": {"requests": vec![json!({}); n]}})
            .to_string()
        };
        assert_eq!(sign_in_count(Some(&card(3))), Some(3));
        assert_eq!(
            sign_in_count(Some(r#"{"tool":"pr_comment","approval_id":"a1"}"#)),
            None
        );
        let t = 1_000_000;
        assert!(sign_in_push_due(None, 1, t));
        // More windows within five minutes: the count rises, the phone does not.
        assert!(!sign_in_push_due(Some((t, 1)), 4, t + 60_000));
        assert!(sign_in_push_due(Some((t, 1)), 4, t + SIGN_IN_PUSH_EVERY_MS));
        // No more than it said: nothing new to say.
        assert!(!sign_in_push_due(
            Some((t, 4)),
            4,
            t + 10 * SIGN_IN_PUSH_EVERY_MS
        ));
    }

    #[test]
    fn only_a_setup_card_is_left_for_its_owner_to_allow() {
        let card =
            |tool: &str| json!({"tool": tool, "arguments": {}, "approval_id": "a1"}).to_string();
        assert!(allowed_only_on_owner(Some(&card("repo_setup_propose"))));
        assert!(allowed_only_on_owner(Some(&card("repo_setup_try"))));
        assert!(!allowed_only_on_owner(Some(&card("pr_comment"))));
        // Saving a host to the repository is a step-up, but allowing it once is not.
        assert!(!allowed_only_on_owner(Some(&card("request_egress"))));
        assert!(!allowed_only_on_owner(Some(r#"{"tool":"repo_setup_try"}"#)));
        assert!(!allowed_only_on_owner(Some("not json")));
        assert!(!allowed_only_on_owner(None));
    }

    #[test]
    fn a_waiting_record_is_pushed_again_only_when_what_waits_changes() {
        let item = |made_ms: i64, received_ms: i64| {
            json!({"repo": "github.com/acme/app", "why": "changed on a node without the operator key",
                   "record": {"channel": "work"},
                   "proposals": [{"node": "n2", "channel": "work", "edit": true,
                                  "made_ms": made_ms, "received_ms": received_ms}]})
        };
        let first = record_notification(true, &item(1, 10)).unwrap();
        assert_eq!(first.kind, Kind::Record);
        assert_eq!(first.path, "/settings#repositories");
        assert!(
            first.title.contains("github.com/acme/app"),
            "{}",
            first.title
        );
        assert!(
            first.body.starts_with("changed on a node"),
            "{}",
            first.body
        );
        // Heard again later, the same edit is the same banner.
        assert_eq!(
            record_notification(true, &item(1, 99)).unwrap().tag,
            first.tag
        );
        // A newer edit from the same node is a new one.
        assert_ne!(
            record_notification(true, &item(2, 10)).unwrap().tag,
            first.tag
        );
        let setting = json!({"channel": "work", "key": "manifest/skill/lint", "why": "nodes disagree",
                             "proposals": [{"node": "n2", "value": 1}, {"node": "n3", "value": 2}]});
        let n = record_notification(false, &setting).unwrap();
        assert_eq!(n.path, "/settings#channels");
        assert_eq!(n.title, "Channel setting — manifest/skill/lint on work");
        assert!(n.body.contains("2 versions"), "{}", n.body);
        assert!(record_notification(false, &json!({"proposals": []})).is_none());
    }

    #[test]
    fn a_staged_package_lands_on_the_import_panel_opened_on_it() {
        let store = Store::open_in_memory().unwrap();
        let waiting = |kind: &str| {
            json!({"id": "t1", "kind": kind, "origin_node": "n2", "branch": "feat/x",
                   "channel": "personal", "start_error": "no model"})
        };
        let moved = transfer_notification(&store, &waiting("move")).unwrap();
        assert_eq!(moved.kind, Kind::Transfer);
        assert_eq!(moved.tag, "tracon-transfer-t1");
        assert_eq!(moved.path, "/sessions#import=t1");
        assert_eq!(moved.title, "Session moved here — feat/x");
        assert!(
            moved.body.contains("source session closes"),
            "{}",
            moved.body
        );
        let fork = transfer_notification(&store, &waiting("fork")).unwrap();
        assert!(fork.title.starts_with("Fork not started"), "{}", fork.title);
        assert!(fork.body.contains("no model"), "{}", fork.body);
        let handoff = transfer_notification(&store, &waiting("handoff")).unwrap();
        assert!(handoff.title.starts_with("Session handed off"));
    }

    #[test]
    fn one_of_a_kind_is_named_in_the_singular() {
        assert_eq!(Kind::Review.plural(1), "1 review waiting");
        assert_eq!(Kind::Promotion.plural(2), "2 memory batches waiting");
    }

    #[test]
    fn the_payload_carries_a_path_for_the_worker_to_resolve() {
        let n = Notification {
            kind: Kind::Review,
            title: "t".into(),
            body: "b".into(),
            path: "/reviews/abc".into(),
            tag: "tracon-review-abc".into(),
            badge: None,
        };
        let v = n.payload(5);
        assert_eq!(v["path"], "/reviews/abc");
        assert_eq!(v["tag"], "tracon-review-abc");
        assert_eq!(v["kind"], "review");
        assert_eq!(v["ts"], 5);
        assert!(v.get("url").is_none(), "no origin is baked in: {v}");
        assert!(v.get("badge").is_none(), "no count, no badge field: {v}");
        let counted = Notification {
            badge: Some(3),
            ..n
        };
        assert_eq!(counted.payload(5)["badge"], 3);
    }

    #[test]
    fn the_badge_counts_only_what_the_operator_can_decide() {
        let ids = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<HashSet<_>>();
        let seen = Seen {
            permissions: ids(&["p1", "p2", "p3"]),
            owner_only: ids(&["p3"]),
            reviews: [
                ("r1", "new"),
                ("r2", "revising"),
                ("r3", "publishing"),
                ("r4", "claimed"),
            ]
            .into_iter()
            .map(|(id, state)| (id.to_string(), state.to_string()))
            .collect(),
            promotions: ids(&["m1"]),
            questions: ids(&["q1"]),
            pins: [("n2".to_string(), 1)].into_iter().collect(),
            records: [("repo:x".to_string(), "t".to_string())]
                .into_iter()
                .collect(),
            transfers: ids(&["t1"]),
            paused: [("s1".to_string(), 1)].into_iter().collect(),
        };
        // p1, p2; r1, r4; m1; q1; n2's pin; repo:x; t1; s1.
        assert_eq!(seen.decisions(), 10);
        assert_eq!(Seen::default().decisions(), 0);
    }

    #[test]
    fn a_channel_notifies_unless_told_otherwise() {
        assert!(enabled(&json!({})));
        assert!(enabled(&json!({"notify": {"enabled": true}})));
        assert!(!enabled(&json!({"notify": {"enabled": false}})));
        // The Phase 6 shapes: a bridge sink meant push, a tray sink meant not
        // the phone, and an explicit flag beats either.
        assert!(enabled(
            &json!({"notify": {"sink": "bridge", "node": "other"}})
        ));
        assert!(!enabled(&json!({"notify": {"sink": "tray", "node": "n1"}})));
        assert!(enabled(
            &json!({"notify": {"sink": "tray", "enabled": true}})
        ));
        assert!(legacy(&json!({"notify": {"sink": "tray"}})));
        assert!(!legacy(&json!({"notify": {"enabled": true}})));
    }
}
