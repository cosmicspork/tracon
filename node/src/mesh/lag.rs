//! How far behind each peer's outbox is, in its own word (#1471).
//!
//! Listings, commands and answers leave a node through one first-in,
//! first-out outbox (`MeshClient::drain_once`), while its hello is posted
//! directly. So a peer whose outbox has stalled still looks present, and the
//! cards mirrored from it look live, though a decision it made minutes ago
//! may be queued behind other frames. Its hello now says how deep its outbox
//! is and how old the oldest frame in it is. A receiver keeps that here, in
//! memory: it is a fact about now, and the next hello replaces it.
//!
//! When a peer's oldest queued frame is older than [`BEHIND_MS`], what is
//! mirrored from it is shown as possibly stale. When it crosses that line, in
//! either direction, the receiver asks it for its listings again, so the
//! copies settle without waiting for another decision there.

use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
};

use serde::Serialize;
use serde_json::{json, Value};

/// How old a peer's oldest queued frame may be before what is mirrored from
/// it is shown as possibly stale.
pub const BEHIND_MS: i64 = 2 * 60_000;

/// How far an applied frame's `sent_ms` may be behind its arrival before
/// the receiver says so in its log, once per episode per sender.
pub const LATE_FRAME_MS: i64 = 60_000;

/// What a peer's hello said of its outbox, and when it said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Lag {
    /// Frames queued and not yet posted to the hub.
    pub depth: u64,
    /// How long the oldest of them had waited when the hello was sent; 0
    /// with none queued.
    pub oldest_age_ms: i64,
    /// The hello's `sent_ms`, on the peer's clock.
    pub at_ms: i64,
    /// Whether that is past [`BEHIND_MS`].
    pub behind: bool,
}

impl Lag {
    pub fn new(depth: u64, oldest_age_ms: i64, at_ms: i64) -> Self {
        let oldest_age_ms = oldest_age_ms.max(0);
        Self {
            depth,
            oldest_age_ms,
            at_ms,
            behind: depth > 0 && oldest_age_ms > BEHIND_MS,
        }
    }

    /// Read from the `outbox` a hello carries; `None` from a peer too old to
    /// send one.
    pub fn from_hello(node: &Value, sent_ms: i64) -> Option<Self> {
        let outbox = node.get("outbox")?;
        Some(Self::new(
            outbox["depth"].as_u64()?,
            outbox["oldest_age_ms"].as_i64().unwrap_or(0),
            sent_ms,
        ))
    }
}

/// What this node's hello says of its own outbox: `depth` frames queued, the
/// oldest created at `oldest_ms`.
pub fn own(depth: usize, oldest_ms: Option<i64>, now: i64) -> Value {
    let age = match (depth, oldest_ms) {
        (0, _) | (_, None) => 0,
        (_, Some(oldest)) => (now - oldest).max(0),
    };
    json!({ "depth": depth, "oldest_age_ms": age })
}

/// What of the hello's `outbox` makes it due again: whether it is behind,
/// and while it is, how many minutes, so peers see the delay grow without a
/// hello on every heartbeat. A count that moves while it keeps up is no news.
pub fn hashed(outbox: &Value) -> Value {
    let lag = Lag::new(
        outbox["depth"].as_u64().unwrap_or(0),
        outbox["oldest_age_ms"].as_i64().unwrap_or(0),
        0,
    );
    match lag.behind {
        true => json!({ "behind": true, "minutes": lag.oldest_age_ms / 60_000 }),
        false => json!({ "behind": false }),
    }
}

static LAGS: LazyLock<Mutex<HashMap<String, Lag>>> = LazyLock::new(Mutex::default);

/// Keep what `node`'s hello said. Whether its copies here should be read
/// again from it: it crossed [`BEHIND_MS`], either way, or drained after
/// being behind.
pub fn record(node: &str, lag: Lag) -> bool {
    let before = LAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(node.to_string(), lag);
    should_relist(before, lag)
}

/// Whether going from `before` to `now` is reason to read a peer's
/// listings again.
pub fn should_relist(before: Option<Lag>, now: Lag) -> bool {
    match before {
        Some(before) => {
            before.behind != now.behind || (before.depth > 0 && now.depth == 0 && before.behind)
        }
        None => now.behind,
    }
}

/// What `node`'s last hello said of its outbox, if it said anything.
pub fn of(node: &str) -> Option<Lag> {
    LAGS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(node)
        .copied()
}

/// Senders whose frames are arriving late now, each said once until they
/// catch up.
static LATE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// A frame from `sender` on `channel`, sent at `sent_ms`, was opened at `now`: say so,
/// once per episode, when it is more than [`LATE_FRAME_MS`] behind. Whether
/// that began an episode.
pub fn note_arrival(sender: &str, channel: &str, sent_ms: i64, now: i64) -> bool {
    let late_ms = now - sent_ms;
    let mut late = LATE.lock().unwrap_or_else(|e| e.into_inner());
    if late_ms > LATE_FRAME_MS {
        if late.insert(sender.to_string()) {
            tracing::warn!(
                from = %sender,
                channel,
                late_ms,
                "a peer's frames are arriving late; what is mirrored from it may be stale"
            );
            return true;
        }
        return false;
    }
    if late.remove(sender) {
        tracing::info!(from = %sender, late_ms, "a peer's frames are arriving on time again");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_is_behind_once_its_oldest_frame_is_past_two_minutes() {
        assert!(!Lag::new(0, 0, 0).behind);
        assert!(!Lag::new(4, BEHIND_MS, 0).behind);
        assert!(Lag::new(4, BEHIND_MS + 1, 0).behind);
        // An empty outbox is never behind, whatever age it names.
        assert!(!Lag::new(0, 10 * BEHIND_MS, 0).behind);
        let hello = json!({ "outbox": { "depth": 12, "oldest_age_ms": 881_000 } });
        let lag = Lag::from_hello(&hello, 5).unwrap();
        assert_eq!(
            (lag.depth, lag.oldest_age_ms, lag.at_ms, lag.behind),
            (12, 881_000, 5, true)
        );
        // An older peer says nothing.
        assert_eq!(Lag::from_hello(&json!({}), 5), None);
    }

    #[test]
    fn crossing_the_line_either_way_or_draining_relists() {
        let keeping_up = Lag::new(3, 1_000, 0);
        let behind = Lag::new(30, 5 * 60_000, 0);
        let drained = Lag::new(0, 0, 0);
        assert!(!should_relist(None, keeping_up));
        assert!(should_relist(None, behind));
        assert!(should_relist(Some(keeping_up), behind));
        assert!(!should_relist(Some(behind), Lag::new(40, 6 * 60_000, 0)));
        assert!(should_relist(Some(behind), drained));
        assert!(should_relist(Some(behind), keeping_up));
        assert!(!should_relist(Some(keeping_up), drained));
    }

    #[test]
    fn a_hello_is_due_again_only_when_its_delay_says_something_new() {
        let hashed_at =
            |depth: u64, age: i64| hashed(&json!({ "depth": depth, "oldest_age_ms": age }));
        // Keeping up: the count moving is no news.
        assert_eq!(hashed_at(0, 0), hashed_at(7, 30_000));
        // Behind: news, and again each minute it grows.
        assert_ne!(hashed_at(7, 30_000), hashed_at(7, 3 * 60_000));
        assert_eq!(hashed_at(7, 3 * 60_000), hashed_at(9, 3 * 60_000 + 10_000));
        assert_ne!(hashed_at(7, 3 * 60_000), hashed_at(7, 4 * 60_000));
        assert_eq!(
            own(2, Some(1_000), 61_000),
            json!({ "depth": 2, "oldest_age_ms": 60_000 })
        );
        assert_eq!(own(0, Some(1_000), 61_000)["oldest_age_ms"], 0);
    }

    #[test]
    fn a_late_sender_is_said_once_per_episode() {
        let sender = "lag-test-sender";
        assert!(!note_arrival(sender, "listing", 0, LATE_FRAME_MS));
        assert!(note_arrival(sender, "listing", 0, LATE_FRAME_MS + 1));
        assert!(!note_arrival(sender, "listing", 0, 10 * LATE_FRAME_MS));
        // Caught up, then late again: a new episode.
        assert!(!note_arrival(sender, "listing", 0, 1));
        assert!(note_arrival(sender, "listing", 0, 2 * LATE_FRAME_MS));
    }
}
