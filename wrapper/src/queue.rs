//! Watching the node's queue.
//!
//! The node already publishes everything the tray needs over SSE, so this is a
//! reader of the same stream the browser uses. No state is kept that the node
//! does not have: a dropped connection is a reconnect and a refetch.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

use crate::{node_url, tray, State};

/// One thing waiting on the operator, flattened across the queue's kinds so
/// the tray can render them in one list.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub label: String,
    /// Where the window should open.
    pub path: String,
    /// The session to kill, when killing makes sense for this kind.
    pub session_id: Option<String>,
}

#[derive(Default, Clone, Debug)]
pub struct Queue {
    pub waiting: Vec<Item>,
    /// Running sessions, for the tray's kill switch.
    pub running: Vec<Item>,
}

#[derive(Deserialize)]
struct Permission {
    id: String,
    /// None for an approval an external harness asked for: no session holds it.
    #[serde(default)]
    session_id: Option<String>,
    title: String,
    /// The call as JSON; an approval card names itself here.
    #[serde(default)]
    raw_input: Option<String>,
}

impl Permission {
    /// The approval this card stands for, when it is one. The same test the
    /// window makes (`isApproval` in the SPA): a string `approval_id`.
    fn approval_id(&self) -> Option<String> {
        let raw: serde_json::Value = serde_json::from_str(self.raw_input.as_deref()?).ok()?;
        Some(raw.get("approval_id")?.as_str()?.to_string())
    }

    /// An approval is edited and answered on its own page, whoever asked;
    /// anything else is answered in its session. Home lists every card, so it
    /// is where one with neither goes.
    fn path(&self) -> String {
        match (self.approval_id(), &self.session_id) {
            (Some(id), _) => format!("/approvals/{id}"),
            (None, Some(sid)) => format!("/sessions/{sid}"),
            (None, None) => "/".to_string(),
        }
    }
}

#[derive(Deserialize)]
struct Review {
    id: String,
    title: String,
    #[serde(default)]
    added: i64,
    #[serde(default)]
    removed: i64,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    branch: String,
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct Promotion {
    id: String,
    channel: String,
}

/// One kind of row, read a row at a time: a row this wrapper cannot read is
/// dropped and remembered, rather than failing the whole body and leaving the
/// tray on whatever it last read.
struct Rows<T> {
    rows: Vec<T>,
    skipped: Vec<String>,
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            skipped: Vec::new(),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Rows<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut out = Self::default();
        for value in Vec::<serde_json::Value>::deserialize(d)? {
            match serde_json::from_value(value) {
                Ok(row) => out.rows.push(row),
                Err(e) => out.skipped.push(e.to_string()),
            }
        }
        Ok(out)
    }
}

#[derive(Deserialize, Default)]
struct QueueBody {
    #[serde(default)]
    waiting: Rows<Permission>,
    #[serde(default)]
    reviews: Rows<Review>,
    #[serde(default)]
    promotions: Rows<Promotion>,
    #[serde(default)]
    running: Rows<Session>,
}

impl QueueBody {
    /// Why each dropped row was dropped, named by its kind.
    fn skipped(&self) -> Vec<String> {
        let kinds = [
            ("waiting", &self.waiting.skipped),
            ("reviews", &self.reviews.skipped),
            ("promotions", &self.promotions.skipped),
            ("running", &self.running.skipped),
        ];
        kinds
            .into_iter()
            .flat_map(|(kind, why)| why.iter().map(move |w| format!("a {kind} row: {w}")))
            .collect()
    }

    fn into_queue(self) -> Queue {
        let mut waiting = Vec::new();
        for p in self.waiting.rows {
            waiting.push(Item {
                id: format!("perm:{}", p.id),
                path: p.path(),
                label: p.title,
                session_id: p.session_id,
            });
        }
        for r in self.reviews.rows {
            waiting.push(Item {
                id: format!("review:{}", r.id),
                label: format!("{} (+{} −{})", r.title, r.added, r.removed),
                path: format!("/reviews/{}", r.id),
                session_id: None,
            });
        }
        for p in self.promotions.rows {
            waiting.push(Item {
                id: format!("promo:{}", p.id),
                label: format!("Memory promotions on {}", p.channel),
                path: format!("/promotions/{}", p.id),
                session_id: None,
            });
        }
        let running = self
            .running
            .rows
            .into_iter()
            .filter(|s| s.state != "closed")
            .map(|s| Item {
                id: format!("session:{}", s.id),
                label: s.branch,
                path: format!("/sessions/{}", s.id),
                session_id: Some(s.id),
            })
            .collect();
        Queue { waiting, running }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Say why the queue could not be read in full, once for each reason: the
/// queue is refetched on every event, and a row that cannot be read stays
/// unreadable until it is answered.
fn complain(why: String) {
    static SAID: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut said = SAID.get_or_init(Default::default).lock().unwrap();
    if said.insert(why.clone()) {
        eprintln!("tracon: the tray cannot read {why}");
    }
}

/// Ask the node what is waiting right now.
async fn fetch(http: &reqwest::Client) -> Option<Queue> {
    let res = http
        .get(format!("{}/api/queue", node_url()))
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let body = match res.json::<QueueBody>().await {
        Ok(body) => body,
        Err(e) => {
            complain(format!("the queue: {e}"));
            return None;
        }
    };
    body.skipped().into_iter().for_each(complain);
    Some(body.into_queue())
}

/// How long a newly waiting item is gathered before it is announced, matching
/// the node's push debounce: an item gone again by then is not news.
const DEBOUNCE: Duration = Duration::from_secs(2);
/// After a (re)connect, the longest the standing queue is waited for to
/// settle before what appears counts as news.
const SETTLE_MAX: Duration = Duration::from_secs(30);
/// How long an announced item is remembered once it leaves the queue, so one
/// that flickers out and back is not announced twice. A re-ask under a new
/// id is still news.
const REMEMBER: Duration = Duration::from_secs(10 * 60);

/// What the tray has announced, and what it is waiting to.
///
/// The queue can churn without anything new waiting: after the app starts or
/// the machine wakes, the node catches up on mesh activity and the queue
/// passes through every intermediate state. So the first settled queue after
/// each (re)connect is the standing queue, not news, and an item is announced
/// only once it has stayed waiting for [`DEBOUNCE`].
#[derive(Default)]
pub struct Announcer {
    /// Items announced or taken as standing, with when each was last seen
    /// waiting.
    known: HashMap<String, Instant>,
    /// Items new since the last look, with when each first appeared.
    candidates: HashMap<String, Instant>,
    /// What the latest look found waiting.
    latest: Vec<Item>,
    /// While the queue settles after a (re)connect: when that began and when
    /// what is waiting last changed.
    settling: Option<(Instant, Instant)>,
}

impl Announcer {
    /// A (re)connect: what is waiting until the queue settles is the
    /// standing queue.
    pub fn connected(&mut self, now: Instant) {
        self.settling = Some((now, now));
        self.candidates.clear();
    }

    /// One look at the queue.
    pub fn observe(&mut self, queue: &Queue, now: Instant) {
        let present: HashSet<&str> = queue.waiting.iter().map(|i| i.id.as_str()).collect();
        let before: HashSet<&str> = self.latest.iter().map(|i| i.id.as_str()).collect();
        if let Some((_, changed)) = &mut self.settling {
            if present != before {
                *changed = now;
            }
        }
        // Forget what left the queue long enough ago; what was waiting at
        // the last look is still waiting until this one says otherwise.
        self.known
            .retain(|id, seen| before.contains(id.as_str()) || now - *seen < REMEMBER);
        for id in &present {
            if self.settling.is_some() {
                self.known.insert(id.to_string(), now);
            } else if let Some(seen) = self.known.get_mut(*id) {
                *seen = now;
            } else {
                self.candidates.entry(id.to_string()).or_insert(now);
            }
        }
        // A candidate gone again before it was announced was never news.
        self.candidates
            .retain(|id, _| present.contains(id.as_str()));
        self.latest = queue.waiting.clone();
    }

    /// What is due to be announced now: what has stayed waiting for the
    /// whole debounce. Nothing while the queue settles.
    pub fn due(&mut self, now: Instant) -> Vec<Item> {
        if let Some((began, changed)) = self.settling {
            if now - changed >= DEBOUNCE || now - began >= SETTLE_MAX {
                self.settling = None;
            }
            return Vec::new();
        }
        let due: Vec<Item> = self
            .latest
            .iter()
            .filter(|i| {
                self.candidates
                    .get(&i.id)
                    .is_some_and(|first| now - *first >= DEBOUNCE)
            })
            .cloned()
            .collect();
        for i in &due {
            self.candidates.remove(&i.id);
            self.known.insert(i.id.clone(), now);
        }
        due
    }

    /// When [`Self::due`] should next be asked, if anything is pending.
    pub fn next_check(&self) -> Option<Instant> {
        match self.settling {
            Some((began, changed)) => Some((changed + DEBOUNCE).min(began + SETTLE_MAX)),
            None => self
                .candidates
                .values()
                .min()
                .map(|first| *first + DEBOUNCE),
        }
    }
}

/// Take a look at the queue into the tray and the announcer.
fn look(app: &AppHandle, state: &Arc<State>, queue: Queue) {
    state
        .announcer
        .lock()
        .unwrap()
        .observe(&queue, Instant::now());
    *state.queue.lock().unwrap() = queue;
    tray::refresh(app, state);
}

/// Announce whatever has stayed waiting through the debounce.
fn announce_due(app: &AppHandle, state: &State) {
    let due = state.announcer.lock().unwrap().due(Instant::now());
    if due.is_empty() {
        return;
    }
    let body = if due.len() == 1 {
        due[0].label.clone()
    } else {
        format!("{} things are waiting on you", due.len())
    };
    let _ = app
        .notification()
        .builder()
        .title("tracon")
        .body(body)
        .show();
}

/// Until the announcer next has something to check, or forever.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

/// Follow the node's event stream, refetching the queue when it changes.
/// Returns only when the app is going away.
pub async fn watch(app: AppHandle, state: Arc<State>) {
    let http = client();
    loop {
        state.announcer.lock().unwrap().connected(Instant::now());
        // The stream says *that* something changed; the queue endpoint says
        // what. Fetching keeps one shape of the queue rather than two.
        if let Some(q) = fetch(&http).await {
            *state.connected.lock().unwrap() = true;
            look(&app, &state, q);
        }

        match http
            .get(format!("{}/api/stream", node_url()))
            .header("accept", "text/event-stream")
            .send()
            .await
        {
            Ok(res) if res.status().is_success() => {
                let mut stream = res.bytes_stream();
                let mut buf = String::new();
                loop {
                    let check = state.announcer.lock().unwrap().next_check();
                    let chunk = tokio::select! {
                        chunk = stream.next() => chunk,
                        _ = until(check) => {
                            announce_due(&app, &state);
                            continue;
                        }
                    };
                    let Some(Ok(bytes)) = chunk else { break };
                    buf.push_str(&String::from_utf8_lossy(&bytes));
                    // Only the event names matter here; the payload is fetched.
                    let interesting = buf.contains("event: queue")
                        || buf.contains("event: reviews")
                        || buf.contains("event: promotions")
                        || buf.contains("event: session");
                    // Keep the buffer bounded: this is a long-lived stream.
                    if buf.len() > 64 * 1024 {
                        buf.clear();
                    }
                    if interesting {
                        buf.clear();
                        if let Some(q) = fetch(&http).await {
                            look(&app, &state, q);
                        }
                    }
                }
            }
            _ => {}
        }

        // The stream ended: the node restarted, the machine slept, or it is
        // not running yet. None of those are errors worth surfacing.
        *state.connected.lock().unwrap() = false;
        tray::refresh(&app, &state);
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}

/// Kill a session from the tray.
pub async fn kill(session_id: String) {
    let http = client();
    let _ = http
        .post(format!("{}/api/sessions/{session_id}/kill", node_url()))
        .send()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(json: serde_json::Value) -> Queue {
        serde_json::from_value::<QueueBody>(json)
            .unwrap()
            .into_queue()
    }

    #[test]
    fn every_kind_of_waiting_lands_in_one_list_with_somewhere_to_go() {
        let q = body(serde_json::json!({
            "waiting": [{"id": "p1", "session_id": "s1", "title": "run just check"}],
            "reviews": [{"id": "r1", "title": "feat: the thing", "added": 12, "removed": 3}],
            "promotions": [{"id": "m1", "channel": "personal"}],
            "running": [{"id": "s1", "branch": "feat/thing", "state": "running"}],
        }));
        assert_eq!(q.waiting.len(), 3);
        assert_eq!(q.waiting[0].label, "run just check");
        assert_eq!(q.waiting[0].path, "/sessions/s1");
        assert_eq!(q.waiting[1].label, "feat: the thing (+12 −3)");
        assert_eq!(q.waiting[1].path, "/reviews/r1");
        assert_eq!(q.waiting[2].path, "/promotions/m1");
        // Ids are namespaced, so a permission and a review that share an id
        // are not mistaken for the same thing.
        assert_eq!(q.waiting[0].id, "perm:p1");
        assert_eq!(q.waiting[1].id, "review:r1");
    }

    /// A closed session cannot be killed, so the tray must not offer to.
    #[test]
    fn only_live_sessions_are_offered_for_killing() {
        let q = body(serde_json::json!({
            "running": [
                {"id": "s1", "branch": "feat/a", "state": "running"},
                {"id": "s2", "branch": "feat/b", "state": "closed"},
            ],
        }));
        assert_eq!(q.running.len(), 1);
        assert_eq!(q.running[0].session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn an_empty_queue_is_read_without_complaint() {
        let q = body(serde_json::json!({}));
        assert!(q.waiting.is_empty());
        assert!(q.running.is_empty());
    }

    /// A field the node adds later must not stop an older wrapper reading the
    /// rest of the queue.
    #[test]
    fn unknown_fields_are_ignored() {
        let q = body(serde_json::json!({
            "waiting": [{"id": "p1", "session_id": "s1", "title": "x", "invented_later": 7}],
            "something_new": [1, 2, 3],
        }));
        assert_eq!(q.waiting.len(), 1);
    }

    /// An external harness's approval has no session; reading it as one used
    /// to fail the whole body, and the tray stopped updating while it waited.
    #[test]
    fn an_approval_without_a_session_opens_its_own_page() {
        let q = body(serde_json::json!({
            "waiting": [{
                "id": "a1",
                "session_id": null,
                "title": "doc_write plan-foo",
                "raw_input": r#"{"tool":"doc_write","approval_id":"a1","lane":"external"}"#,
            }],
        }));
        assert_eq!(q.waiting.len(), 1);
        assert_eq!(q.waiting[0].path, "/approvals/a1");
        assert_eq!(q.waiting[0].session_id, None);
    }

    /// The approval page is where the call is edited, so a session's
    /// approval goes there too, not to the session.
    #[test]
    fn an_approval_a_session_holds_opens_its_own_page() {
        let q = body(serde_json::json!({
            "waiting": [{
                "id": "a2",
                "session_id": "s1",
                "title": "pr_comment",
                "raw_input": r#"{"tool":"pr_comment","approval_id":"a2"}"#,
            }],
        }));
        assert_eq!(q.waiting[0].path, "/approvals/a2");
        assert_eq!(q.waiting[0].session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn a_permission_that_is_not_an_approval_still_opens_its_session() {
        let q = body(serde_json::json!({
            "waiting": [{
                "id": "p1",
                "session_id": "s1",
                "title": "run just check",
                "raw_input": r#"{"command":"just check"}"#,
            }],
        }));
        assert_eq!(q.waiting[0].path, "/sessions/s1");
    }

    #[test]
    fn a_row_that_cannot_be_read_is_dropped_and_the_rest_still_land() {
        let parsed = serde_json::from_value::<QueueBody>(serde_json::json!({
            "waiting": [
                {"id": "p1", "session_id": "s1", "title": 7},
                {"id": "p2", "session_id": "s1", "title": "run just check"},
            ],
            "reviews": [{"id": "r1", "title": "feat: the thing"}],
            "promotions": [{"id": "m1", "channel": "personal"}],
        }))
        .unwrap();
        assert_eq!(parsed.skipped().len(), 1);
        assert!(parsed.skipped()[0].starts_with("a waiting row: "));
        let q = parsed.into_queue();
        let ids: Vec<&str> = q.waiting.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["perm:p2", "review:r1", "promo:m1"]);
    }

    fn waiting(ids: &[&str]) -> Queue {
        Queue {
            waiting: ids
                .iter()
                .map(|id| Item {
                    id: id.to_string(),
                    label: format!("card {id}"),
                    path: "/".into(),
                    session_id: None,
                })
                .collect(),
            running: Vec::new(),
        }
    }

    fn ids(items: Vec<Item>) -> Vec<String> {
        items.into_iter().map(|i| i.id).collect()
    }

    /// #1231: a card that comes and goes and comes back while the queue
    /// settles after a (re)connect is the standing queue, not news; one that
    /// arrives once it has settled and stays is announced once.
    #[test]
    fn a_catch_up_after_connecting_is_not_announced() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut a = Announcer::default();
        a.connected(t0);
        a.observe(&waiting(&[]), ms(0));
        a.observe(&waiting(&["x"]), ms(300));
        a.observe(&waiting(&[]), ms(600));
        a.observe(&waiting(&["x"]), ms(900));
        assert!(a.due(ms(1_500)).is_empty());
        // Settled once nothing changed for the debounce.
        assert_eq!(a.next_check(), Some(ms(2_900)));
        assert!(a.due(ms(2_900)).is_empty());
        assert_eq!(a.next_check(), None);

        a.observe(&waiting(&["x", "y"]), ms(3_000));
        assert!(a.due(ms(4_000)).is_empty(), "announced inside the debounce");
        assert_eq!(ids(a.due(ms(5_000))), ["y"]);
        assert!(a.due(ms(9_000)).is_empty(), "announced twice");
    }

    /// A card gone before the debounce ends is never announced.
    #[test]
    fn a_card_gone_inside_the_debounce_is_not_announced() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut a = Announcer::default();
        a.connected(t0);
        a.observe(&waiting(&[]), ms(0));
        a.due(ms(2_000));
        a.observe(&waiting(&["x"]), ms(2_100));
        a.observe(&waiting(&[]), ms(2_500));
        assert!(a.due(ms(5_000)).is_empty());
        assert_eq!(a.next_check(), None);
    }

    /// An announced card that flickers out and back is remembered for a
    /// while; long gone, its id would be news again.
    #[test]
    fn an_announced_card_that_flickers_is_not_announced_again() {
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_secs(n);
        let mut a = Announcer::default();
        a.connected(t0);
        a.observe(&waiting(&[]), at(0));
        a.due(at(2));
        a.observe(&waiting(&["x"]), at(3));
        assert_eq!(ids(a.due(at(5))), ["x"]);
        a.observe(&waiting(&[]), at(6));
        a.observe(&waiting(&["x"]), at(7));
        assert!(a.due(at(10)).is_empty(), "a flicker re-announced");
        a.observe(&waiting(&[]), at(8));
        a.observe(&waiting(&["x"]), at(8 + 11 * 60));
        assert_eq!(ids(a.due(at(10 + 11 * 60))), ["x"]);
    }

    /// The queue settles even when it never stops changing.
    #[test]
    fn a_queue_that_never_settles_stops_being_the_baseline() {
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_secs(n);
        let mut a = Announcer::default();
        a.connected(t0);
        for s in 0..31 {
            let id = format!("c{}", s % 2);
            a.observe(&waiting(&[&id]), at(s));
        }
        assert!(a.due(at(30)).is_empty());
        assert_eq!(a.next_check(), None, "still settling after the cap");
    }
}
