//! A waiting session's sandbox, put away rather than released.
//!
//! When a session waits (idle once its work is published, or held on the
//! operator with nobody having started it by hand), its sandbox used to be
//! released: its trees taken back, its harness closed, the sandbox removed,
//! and the session carried on later in a new one. Where the runtime can put
//! a sandbox away with everything in it kept (`driver::PutAway`), it is put
//! away instead, and brought back as it was when the session is needed:
//! the same harness process takes the next prompt. Releasing is the
//! fallback: where the runtime cannot, where `[sandbox] paused_secs` is 0,
//! where putting it away or bringing it back fails, once it has been away
//! for `paused_secs`, and when the node needs its room for work it could
//! not otherwise start.

use std::sync::Arc;
use std::time::Duration;

use crate::driver::Kept;

/// Why a waiting session's sandbox was released rather than kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Released {
    /// It was put away for `[sandbox] paused_secs`, which this is.
    Cap(Duration),
    /// The node needed its room for work it could not otherwise start.
    Room,
    /// Its runtime cannot put a sandbox away.
    CannotPause,
    /// `[sandbox] paused_secs` is 0.
    PausingOff,
    /// Putting it away failed, as the error says.
    PauseFailed(String),
    /// Bringing it back failed, as the error says.
    BringBackFailed(String),
    /// It was put away when the node stopped, and the session it was kept
    /// for no longer waits on it: it ended, or was carried on elsewhere.
    SessionGone,
}

impl Released {
    /// What the `sandbox_released` event's `reason` says.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Cap(_) => "cap",
            Self::Room => "room",
            Self::CannotPause => "cannot_pause",
            Self::PausingOff => "pausing_off",
            Self::PauseFailed(_) => "pause_failed",
            Self::BringBackFailed(_) => "bring_back_failed",
            Self::SessionGone => "session_gone",
        }
    }

    /// The same, in words.
    pub fn words(&self) -> String {
        match self {
            Self::Cap(paused) => format!(
                "it was put away for {} ([sandbox] paused_secs)",
                span(*paused)
            ),
            Self::Room => "the node needed its room to start waiting work".into(),
            Self::CannotPause => "its runtime cannot put a sandbox away".into(),
            Self::PausingOff => "putting sandboxes away is off ([sandbox] paused_secs = 0)".into(),
            Self::PauseFailed(error) => format!("putting it away failed: {error}"),
            Self::BringBackFailed(error) => format!("bringing it back failed: {error}"),
            Self::SessionGone => "its session no longer waits on it".into(),
        }
    }
}

/// `1h`, `15m`, `90s`.
fn span(duration: Duration) -> String {
    let secs = duration.as_secs();
    match secs {
        s if s > 0 && s % 3600 == 0 => format!("{}h", s / 3600),
        s if s > 0 && s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// What becomes of a waiting session's sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    PutAway(Kept),
    Release(Released),
}

/// Put away where the runtime can and `paused` (`[sandbox] paused_secs`)
/// allows it; released, saying why, otherwise.
pub fn choose(paused: Duration, keeps: Option<Kept>) -> Waiting {
    match keeps {
        None => Waiting::Release(Released::CannotPause),
        Some(_) if paused.is_zero() => Waiting::Release(Released::PausingOff),
        Some(kept) => Waiting::PutAway(kept),
    }
}

/// Whether a sandbox put away at `since_ms` has been away for `paused` by
/// `now_ms`. With `paused` 0 every one has.
pub fn due(since_ms: i64, now_ms: i64, paused: Duration) -> bool {
    now_ms.saturating_sub(since_ms) >= paused.as_millis() as i64
}

/// What a supervisor needs from the node to put its sandbox away: where it
/// counts against the runtime's sessions, and the egress grants it holds.
#[derive(Clone)]
pub struct Away {
    pub slots: Arc<crate::session::placing::Slots>,
    pub grants: Option<crate::gateway::proxy::Grants>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Frees;

    const PAUSES: Kept = Kept::Everything { frees: Frees::Cpu };

    /// Put away only where the runtime can and pausing is on; otherwise
    /// released, saying which.
    #[test]
    fn a_waiting_sandbox_is_put_away_only_where_it_can_be() {
        let hour = Duration::from_secs(3600);
        assert_eq!(choose(hour, Some(PAUSES)), Waiting::PutAway(PAUSES));
        assert_eq!(choose(hour, None), Waiting::Release(Released::CannotPause));
        assert_eq!(
            choose(Duration::ZERO, Some(PAUSES)),
            Waiting::Release(Released::PausingOff)
        );
        assert_eq!(
            choose(Duration::ZERO, None),
            Waiting::Release(Released::CannotPause),
            "what the runtime cannot do is said first"
        );
    }

    /// The cap is counted from when it was put away, to the millisecond;
    /// with pausing turned off every one is due.
    #[test]
    fn the_cap_counts_from_the_pause() {
        let hour = Duration::from_secs(3600);
        let since = 1_000_000;
        assert!(!due(since, since + 3_599_999, hour));
        assert!(due(since, since + 3_600_000, hour));
        assert!(due(since, since, Duration::ZERO));
    }

    #[test]
    fn each_release_says_why_in_words() {
        let hour = Duration::from_secs(3600);
        assert_eq!(
            Released::Cap(hour).words(),
            "it was put away for 1h ([sandbox] paused_secs)"
        );
        assert_eq!(
            Released::Cap(Duration::from_secs(90)).words(),
            "it was put away for 90s ([sandbox] paused_secs)"
        );
        assert_eq!(
            Released::PauseFailed("podman said no".into()).words(),
            "putting it away failed: podman said no"
        );
        for (released, code) in [
            (Released::Cap(hour), "cap"),
            (Released::Room, "room"),
            (Released::CannotPause, "cannot_pause"),
            (Released::PausingOff, "pausing_off"),
            (Released::PauseFailed(String::new()), "pause_failed"),
            (
                Released::BringBackFailed(String::new()),
                "bring_back_failed",
            ),
            (Released::SessionGone, "session_gone"),
        ] {
            assert_eq!(released.code(), code);
        }
    }
}
