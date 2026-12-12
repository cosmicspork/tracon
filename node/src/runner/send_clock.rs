//! The time a sandbox spends being sent its trees, kept apart from the time
//! its harness takes to come up.
//!
//! Starting a session's harness means making its sandbox, sending the
//! prepared workspace in, and the handshake. Sending a large prepared tree
//! (`vendor/`, `node_modules`) can take minutes under disk contention, and
//! has its own bound ([`send_within`]); [`within_sends`] bounds the rest
//! (container start and handshake) by the startup timeout, with the time
//! spent sending left out of it.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use tokio::time::Instant;

/// What one sandbox's sends came to so far.
#[derive(Debug, Default, Clone, Copy)]
struct Clock {
    /// Finished sends, summed.
    spent: Duration,
    /// When the send under way began; None between sends.
    since: Option<Instant>,
}

static CLOCKS: LazyLock<Mutex<HashMap<String, Clock>>> = LazyLock::new(Default::default);

/// A send into sandbox `name` under way: its time is added to the sandbox's
/// clock when it is dropped, however the send ended.
pub struct Sending {
    name: String,
}

/// Start timing a send into sandbox `name`.
pub fn sending(name: &str) -> Sending {
    CLOCKS
        .lock()
        .unwrap()
        .entry(name.to_string())
        .or_default()
        .since = Some(Instant::now());
    Sending {
        name: name.to_string(),
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        let mut clocks = CLOCKS.lock().unwrap();
        if let Some(clock) = clocks.get_mut(&self.name) {
            if let Some(since) = clock.since.take() {
                clock.spent += since.elapsed();
            }
        }
    }
}

/// The time spent sending into `name` so far, and whether a send is under
/// way.
fn read(name: &str) -> (Duration, bool) {
    let clocks = CLOCKS.lock().unwrap();
    clocks
        .get(name)
        .map(|clock| (clock.spent, clock.since.is_some()))
        .unwrap_or_default()
}

fn forget(name: &str) {
    CLOCKS.lock().unwrap().remove(name);
}

/// How often a startup waiting out a send looks again.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Run `launch`, which starts the harness in sandbox `name`, for at most
/// `within` plus whatever sending trees into that sandbox took: None when
/// that ran out. A send under way never times the startup out; the send's
/// own bound ([`send_within`]) ends it, as a failed launch.
pub async fn within_sends<F: Future>(name: &str, within: Duration, launch: F) -> Option<F::Output> {
    forget(name);
    let started = Instant::now();
    tokio::pin!(launch);
    let out = loop {
        let (spent, active) = read(name);
        let deadline = started + within + spent;
        let wake = match active {
            true => Instant::now() + LOOK_EVERY,
            false => deadline,
        };
        tokio::select! {
            out = &mut launch => break Some(out),
            () = tokio::time::sleep_until(wake) => {
                let (now_spent, now_active) = read(name);
                if !now_active && now_spent == spent && Instant::now() >= deadline {
                    break None;
                }
            }
        }
    };
    forget(name);
    out
}

/// The least a send may take before it is given up.
pub const SEND_BASE: Duration = Duration::from_secs(120);

/// How long sending a tree of `files` files and `bytes` bytes into a
/// sandbox may take: [`SEND_BASE`], plus 2 ms a file and a second for every
/// 4 MiB. A 55,000-file, 314 MB prepared workspace gets about five minutes.
pub fn send_within(files: u64, bytes: u64) -> Duration {
    SEND_BASE
        + Duration::from_millis(files.saturating_mul(2))
        + Duration::from_secs(bytes / (4 * 1024 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_tree_is_given_longer() {
        assert_eq!(send_within(0, 0), SEND_BASE);
        let big = send_within(55_374, 314 * 1000 * 1000);
        assert!(
            big > Duration::from_secs(280) && big < Duration::from_secs(320),
            "{big:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn time_spent_sending_is_not_startup_time() {
        // A send of 120 s then a handshake of 5 s starts within 90 s.
        let launch = async {
            {
                let _sending = sending("t-send-slow");
                tokio::time::sleep(Duration::from_secs(120)).await;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
            "started"
        };
        assert_eq!(
            within_sends("t-send-slow", Duration::from_secs(90), launch).await,
            Some("started")
        );
        // A handshake that never answers still times out at 90 s past the
        // send.
        let begun = Instant::now();
        let stuck = async {
            {
                let _sending = sending("t-send-stuck");
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            std::future::pending::<()>().await
        };
        assert_eq!(
            within_sends("t-send-stuck", Duration::from_secs(90), stuck).await,
            None
        );
        let took = begun.elapsed();
        assert!(
            took >= Duration::from_secs(120) && took < Duration::from_secs(122),
            "{took:?}"
        );
    }
}
