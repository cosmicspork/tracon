//! Drives the hub router in-process over memory stores.

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use hub::store::{Member, MemberStore, MemoryFrames, MemoryMembers};
use hub::{app, HubConfig};
use proto::auth::signed_headers;
use proto::envelope::DataKey;
use proto::frame::{Envelope, Payload, MESH_CHANNEL};
use proto::keyring::Keyring;
use proto::keys::Identity;
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "support/mod.rs"]
mod support;
use support::now;

struct Hub {
    app: Router,
    members: Arc<MemoryMembers>,
}

fn hub_with(admitted: &[(&Identity, &[&str])]) -> Hub {
    let members = Arc::new(MemoryMembers::new());
    for (id, channels) in admitted {
        members
            .put(&Member {
                node_id: id.node_id(),
                x25519_pub: id.x25519_hex(),
                binding_sig: proto::enroll::sign_binding(id),
                name: "n".into(),
                channels: channels.iter().map(|s| s.to_string()).collect(),
                admitted_ms: 0,
                admitted_by: "test".into(),
                role: Default::default(),
            })
            .unwrap();
    }
    let app = app(
        Arc::new(MemoryFrames::new()),
        members.clone(),
        HubConfig::default(),
    );
    Hub { app, members }
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let v = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, v)
}

fn signed(id: &Identity, method: &str, path: &str, body: &str, ts: u64) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(path);
    for (k, v) in signed_headers(id, method, path, body.as_bytes(), ts) {
        b = b.header(k, v);
    }
    b.header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn s(hub: &Hub, id: &Identity, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
    call(&hub.app, signed(id, method, path, body, now())).await
}

fn ids() -> (Identity, Identity, Identity) {
    (
        Identity::from_seed(&[1u8; 32]),
        Identity::from_seed(&[2u8; 32]),
        Identity::from_seed(&[3u8; 32]),
    )
}

fn frame(sender: &Identity, channel: &str) -> String {
    let ring = Keyring::genesis(&sender.x25519_public(), &DataKey::generate());
    let p = Payload::Node(json!({"name": "x"}));
    serde_json::to_string(&Envelope::seal_channel(sender, channel, None, &ring, &p, 1).unwrap())
        .unwrap()
}

#[tokio::test]
async fn public_endpoints() {
    let h = hub_with(&[]);
    let (st, v) = call(&h.app, Request::get("/health").body(Body::empty()).unwrap()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["ok"], true);
    let (st, v) = call(
        &h.app,
        Request::get("/v0/info").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["contract_version"], proto::CONTRACT_VERSION);
}

/// A sandbox holds no member key, so the relay's WebSocket is the one relay
/// route outside the signature check; its neighbours stay inside it.
#[tokio::test]
async fn only_the_sandbox_relay_websocket_is_unsigned() {
    let h = hub_with(&[]);
    let get = |path: &str| Request::get(path).body(Body::empty()).unwrap();
    let (st, _) = call(&h.app, get(proto::relay::CONNECT_PATH)).await;
    assert_ne!(st, StatusCode::UNAUTHORIZED);
    for path in [
        proto::relay::LISTEN_PATH.to_string(),
        proto::relay::stream_path("ab"),
        format!("{}/x", proto::relay::CONNECT_PATH),
    ] {
        let (st, _) = call(&h.app, get(&path)).await;
        assert!(
            st == StatusCode::UNAUTHORIZED || st == StatusCode::NOT_FOUND,
            "{path}: {st}"
        );
    }
    let (st, _) = call(&h.app, get(proto::relay::LISTEN_PATH)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_rejections() {
    let (a, _, stranger) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL])]);
    // No headers.
    let (st, _) = call(
        &h.app,
        Request::get("/v0/members").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // Skewed timestamp.
    let (st, _) = call(&h.app, signed(&a, "GET", "/v0/members", "", now() - 1000)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // Signature over a different path.
    let mut r = signed(&a, "GET", "/v0/members", "", now());
    *r.uri_mut() = "/v0/frames?channel=@mesh".parse().unwrap();
    let (st, _) = call(&h.app, r).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // Valid signature, not a member.
    let (st, _) = s(&h, &stranger, "GET", "/v0/members", "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Member.
    let (st, v) = s(&h, &a, "GET", "/v0/members", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn post_replay_is_refused_but_get_replay_is_fine() {
    let (a, _, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL])]);
    let body = frame(&a, MESH_CHANNEL);
    let ts = now();
    let (st, _) = call(&h.app, signed(&a, "POST", "/v0/frames", &body, ts)).await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _) = call(&h.app, signed(&a, "POST", "/v0/frames", &body, ts)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = call(
        &h.app,
        signed(&a, "GET", "/v0/frames?channel=@mesh", "", ts),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = call(
        &h.app,
        signed(&a, "GET", "/v0/frames?channel=@mesh", "", ts),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn frames_append_page_and_route_by_membership() {
    let (a, b, c) = ids();
    let h = hub_with(&[
        (&a, &[MESH_CHANNEL, "personal"]),
        (&b, &["@mesh"]),
        (&c, &["@mesh", "personal"]),
    ]);
    for i in 0..3 {
        let (st, v) = s(&h, &a, "POST", "/v0/frames", &frame(&a, "personal")).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(v["seq"], i + 1);
    }
    // Sender must be in the channel.
    let (st, _) = s(&h, &b, "POST", "/v0/frames", &frame(&b, "personal")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Sender must match the auth key.
    let (st, _) = s(&h, &c, "POST", "/v0/frames", &frame(&a, "personal")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A tampered frame fails verification.
    let mut tampered: Value = serde_json::from_str(&frame(&a, "personal")).unwrap();
    tampered["sent_ms"] = json!(99);
    let (st, _) = s(&h, &a, "POST", "/v0/frames", &tampered.to_string()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Reader must be in the channel.
    let (st, _) = s(&h, &b, "GET", "/v0/frames?channel=personal", "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = s(
        &h,
        &c,
        "GET",
        "/v0/frames?channel=personal&after=0&limit=2",
        "",
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["frames"].as_array().unwrap().len(), 2);
    assert_eq!(v["next"], 2);
    assert_eq!(v["oldest"], 1);
    assert_eq!(v["latest"], 3);
    assert_eq!(v["frames"][0]["envelope"]["channel"], "personal");
    let (st, v) = s(&h, &c, "GET", "/v0/frames?channel=personal&after=2", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["frames"].as_array().unwrap().len(), 1);
    assert!(v["next"].is_null());
    // Empty channel is fine.
    let (st, v) = s(&h, &c, "GET", "/v0/frames?channel=@mesh", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["oldest"], 0);
}

#[tokio::test]
async fn cursor_behind_retention_is_gone() {
    let (a, _, _) = ids();
    let frames = Arc::new(MemoryFrames::new());
    let members = Arc::new(MemoryMembers::new());
    members
        .put(&Member {
            node_id: a.node_id(),
            x25519_pub: a.x25519_hex(),
            binding_sig: proto::enroll::sign_binding(&a),
            name: "a".into(),
            channels: vec!["personal".into()],
            admitted_ms: 0,
            admitted_by: "t".into(),
            role: Default::default(),
        })
        .unwrap();
    let app = app(frames.clone(), members, HubConfig::default());
    let h = Hub {
        app,
        members: Arc::new(MemoryMembers::new()),
    };
    for _ in 0..4 {
        s(&h, &a, "POST", "/v0/frames", &frame(&a, "personal")).await;
    }
    use hub::store::FrameStore;
    frames.prune("personal", 0, 1).unwrap(); // drops every frame
    let (st, v) = s(&h, &a, "GET", "/v0/frames?channel=personal&after=4", "").await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["oldest"], 5);
    let (st, v) = s(&h, &a, "GET", "/v0/frames?channel=personal&after=0", "").await;
    assert_eq!(st, StatusCode::GONE, "{v}");
    assert!(v["oldest"].as_u64().unwrap() > 1);
    let oldest = v["oldest"].as_u64().unwrap();
    let (st, _) = s(
        &h,
        &a,
        "GET",
        &format!("/v0/frames?channel=personal&after={}", oldest - 1),
        "",
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

/// Pages are bounded by bytes as well as count, say there is more whenever
/// they stop short of the latest frame, and pass envelopes through as stored.
#[tokio::test]
async fn frame_pages_are_bounded_by_bytes() {
    use hub::store::{FrameStore, PAGE_MAX_BYTES};
    let (a, _, _) = ids();
    let frames = Arc::new(MemoryFrames::new());
    let members = Arc::new(MemoryMembers::new());
    members
        .put(&Member {
            node_id: a.node_id(),
            x25519_pub: a.x25519_hex(),
            binding_sig: proto::enroll::sign_binding(&a),
            name: "a".into(),
            channels: vec!["work".into()],
            admitted_ms: 0,
            admitted_by: "t".into(),
            role: Default::default(),
        })
        .unwrap();
    let app = app(frames.clone(), members, HubConfig::default());
    // Stored directly: the read path neither knows nor checks what an
    // envelope holds, and these are past what one page may carry together.
    let big = json!({"pad": "x".repeat(PAGE_MAX_BYTES * 2 / 3)}).to_string();
    for _ in 0..3 {
        frames.append("work", &big, 0).unwrap();
    }
    frames.append("work", "{\"small\":1}", 0).unwrap();
    frames.append("work", "not json", 0).unwrap();

    let get = |after: u64| {
        let path = format!("/v0/frames?channel=work&after={after}&limit=200");
        let app = app.clone();
        let req = signed(&a, "GET", &path, "", now());
        async move {
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let bytes = to_bytes(res.into_body(), 4 * PAGE_MAX_BYTES).await.unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let mut after = 0;
    let mut pages = Vec::new();
    loop {
        let v = get(after).await;
        let seqs: Vec<u64> = v["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(v["latest"], 5);
        pages.push(seqs.clone());
        if v["next"].is_null() {
            assert_eq!(*seqs.last().unwrap(), 5);
            break;
        }
        assert_eq!(v["next"], *seqs.last().unwrap());
        after = v["next"].as_u64().unwrap();
    }
    // One big envelope a page, then the rest together.
    assert_eq!(pages, vec![vec![1], vec![2], vec![3, 4, 5]]);
    let v = get(0).await;
    assert_eq!(
        v["frames"][0]["envelope"]["pad"].as_str().unwrap().len(),
        PAGE_MAX_BYTES * 2 / 3
    );
    let v = get(3).await;
    assert_eq!(v["frames"][0]["envelope"]["small"], 1);
    assert!(v["frames"][1]["envelope"].is_null());
}

/// A member is connected while it holds an events stream, the member list says
/// so, and every member is poked to read the list again when that changes.
#[tokio::test]
async fn presence_comes_from_open_event_streams() {
    use tokio_stream::StreamExt;
    let (a, b, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL]), (&b, &[MESH_CHANNEL])]);
    let listed = |v: &Value, id: &Identity| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|m| m["node_id"] == id.node_id())
            .cloned()
            .unwrap()
    };
    let (st, v) = s(&h, &b, "GET", "/v0/members", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(listed(&v, &a)["connected"], false);
    assert!(listed(&v, &a)["last_seen_ms"].is_null());
    assert_eq!(listed(&v, &b)["connected"], false);
    assert!(listed(&v, &b)["last_seen_ms"].is_i64());

    // B listens; its own first stream pokes it too.
    let res = h
        .app
        .clone()
        .oneshot(signed(&b, "GET", "/v0/events", "", now()))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let mut b_events = res.into_body().into_data_stream();
    let mut next_event = async || {
        let chunk = tokio::time::timeout(std::time::Duration::from_secs(5), b_events.next())
            .await
            .expect("an event in time")
            .unwrap()
            .unwrap();
        String::from_utf8(chunk.to_vec()).unwrap()
    };
    assert!(next_event().await.contains("event: members"));

    // A connects: B hears of it and the list shows it.
    let a_stream = h
        .app
        .clone()
        .oneshot(signed(&a, "GET", "/v0/events", "", now()))
        .await
        .unwrap();
    assert!(next_event().await.contains("event: members"));
    let (_, v) = s(&h, &b, "GET", "/v0/members", "").await;
    assert_eq!(listed(&v, &a)["connected"], true);
    assert!(listed(&v, &a)["last_seen_ms"].is_i64());
    assert_eq!(listed(&v, &b)["connected"], true);
    // Presence is the hub's view, never written into the member record.
    let stored = h.members.get(&a.node_id()).unwrap().unwrap();
    assert!(!serde_json::to_value(&stored)
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("connected"));

    // A's stream goes: B hears of it and the list shows it.
    drop(a_stream);
    assert!(next_event().await.contains("event: members"));
    let (_, v) = s(&h, &b, "GET", "/v0/members", "").await;
    assert_eq!(listed(&v, &a)["connected"], false);
    assert!(listed(&v, &a)["last_seen_ms"].is_i64());

    // A frame still pokes `frames`.
    let (st, _) = s(&h, &a, "POST", "/v0/frames", &frame(&a, MESH_CHANNEL)).await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(next_event().await.contains("event: frames"));
}

/// One member wins a version; the others are told who holds it, and a
/// stranger cannot claim at all.
#[tokio::test]
async fn a_claim_is_won_by_one_member() {
    let (a, b, stranger) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL]), (&b, &[MESH_CHANNEL])]);
    let key = "ab".repeat(32);
    let body = |version: u64| json!({"key": key, "version": version, "ttl_secs": 60}).to_string();

    let (st, v) = s(&h, &a, "POST", "/v0/claims", &body(1)).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(v["granted"], true);
    let (st, v) = s(&h, &b, "POST", "/v0/claims", &body(1)).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["holder"], a.node_id());
    let (st, v) = s(&h, &b, "POST", "/v0/claims", &body(0)).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["version"], 1);
    let (st, _) = s(&h, &b, "POST", "/v0/claims", &body(2)).await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _) = s(&h, &stranger, "POST", "/v0/claims", &body(3)).await;
    assert!(
        st == StatusCode::FORBIDDEN || st == StatusCode::UNAUTHORIZED,
        "{st}"
    );
    let bad = json!({"key": "not-hex", "version": 1}).to_string();
    let (st, _) = s(&h, &a, "POST", "/v0/claims", &bad).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// The winner says it renewed its version; from then on a claim for that
/// version is stale and names it, and only the winner can say so.
#[tokio::test]
async fn a_renewed_claim_is_stale_and_names_the_renewer() {
    let (a, b, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL]), (&b, &[MESH_CHANNEL])]);
    let key = "cd".repeat(32);
    let claim = json!({"key": key, "version": 41, "ttl_secs": 60}).to_string();
    let renewed = format!("/v0/claims/{key}/renewed");
    let (st, v) = s(&h, &a, "POST", "/v0/claims", &claim).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");

    let (st, _) = s(
        &h,
        &b,
        "POST",
        &renewed,
        &json!({"version": 41}).to_string(),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "only the holder renewed it");
    let (st, _) = s(
        &h,
        &a,
        "POST",
        &renewed,
        &json!({"version": 41}).to_string(),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, v) = s(&h, &b, "POST", "/v0/claims", &claim).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["reason"], "stale");
    assert_eq!(v["renewed_by"], a.node_id());
    assert_eq!(v["version"], 42);
}

#[tokio::test]
async fn enrollment_lifecycle_and_admit() {
    let (a, b, c) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL, "personal"])]);
    // Open a slot.
    let (st, v) = s(&h, &a, "PUT", "/v0/enroll/7kq4-m2xa", "{}").await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(v["code"], "7KQ4M2XA");
    let (st, _) = s(&h, &a, "PUT", "/v0/enroll/7KQ4M2XA", "{}").await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Nothing yet.
    let (st, _) = s(&h, &a, "GET", "/v0/enroll/7KQ4M2XA", "").await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    // Public fill: unknown code, bad body, then good.
    let req = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "name": "laptop", "contract": proto::CONTRACT_VERSION, "facts": "x86_64", "binding_sig": proto::enroll::sign_binding(&b)});
    let fill = |code: &str, body: String| {
        Request::post(format!("/v0/enroll/{code}"))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let (st, _) = call(&h.app, fill("ZZZZZZZZ", req.to_string())).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = call(
        &h.app,
        fill(
            "7KQ4M2XA",
            json!({"node_id": "zz", "x25519_pub": "zz", "name": "l", "contract": 1}).to_string(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // The filler learns who opened the slot: the node it takes keys from.
    let (st, v) = call(&h.app, fill("7KQ4M2XA", req.to_string())).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["inviter"], a.node_id());
    let (st, _) = call(&h.app, fill("7KQ4M2XA", req.to_string())).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Only the inviter can take it; taking deletes.
    let (st, _) = s(&h, &a, "GET", "/v0/enroll/7KQ4M2XA", "").await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = s(&h, &a, "GET", "/v0/enroll/7KQ4M2XA", "").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // B is still not a member.
    let (st, _) = s(&h, &b, "GET", "/v0/members", "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A may admit B into personal (A is in it) but not into work (A is not).
    let sig_b = proto::enroll::sign_binding(&b);
    let body = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "binding_sig": sig_b, "name": "laptop", "channels": ["work"]});
    let (st, _) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A new member with no proof that it holds the sealing key is refused: the
    // directory is where every other peer reads the key it wraps keyrings to.
    let body = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "name": "laptop", "channels": ["personal"]});
    let (st, v) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    // Nor one whose proof covers a different sealing key.
    let body = json!({"node_id": b.node_id(), "x25519_pub": c.x25519_hex(), "binding_sig": sig_b, "name": "laptop", "channels": ["personal"]});
    let (st, _) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(h.members.get(&b.node_id()).unwrap().is_none());
    let body = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "binding_sig": sig_b, "name": "laptop", "channels": ["personal"]});
    let (st, v) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let ch = v["channels"].as_array().unwrap();
    assert!(ch.contains(&json!("@mesh")) && ch.contains(&json!("personal")));
    assert_eq!(v["admitted_by"], a.node_id());
    // A may extend B's routing channels, but cannot substitute B's sealing
    // key or rename it as part of that third-party grant.
    let body = json!({"node_id": b.node_id(), "x25519_pub": c.x25519_hex(), "binding_sig": proto::enroll::sign_binding(&c), "name": "forged", "channels": ["personal"]});
    let (st, v) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["x25519_pub"], b.x25519_hex());
    assert_eq!(v["name"], "laptop");
    // B is a member now and can self-extend into a channel A never had.
    let body = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "binding_sig": sig_b, "name": "laptop", "channels": ["work"]});
    let (st, v) = s(&h, &b, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::OK);
    assert!(v["channels"].as_array().unwrap().contains(&json!("work")));
    assert_eq!(
        h.members.get(&b.node_id()).unwrap().unwrap().channels.len(),
        3
    );
    // Removal: self, or the sponsor recorded at admission. A stranger is
    // simply absent; B did not admit A and cannot evict it.
    let (st, _) = s(&h, &a, "DELETE", &format!("/v0/admit/{}", c.node_id()), "").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = s(&h, &b, "DELETE", &format!("/v0/admit/{}", a.node_id()), "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A admitted B, so A may revoke it (a lost laptop); B is out afterwards.
    let (st, _) = s(&h, &a, "DELETE", &format!("/v0/admit/{}", b.node_id()), "").await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = s(&h, &b, "GET", "/v0/members", "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Self-removal needs no sponsor.
    let (st, _) = s(&h, &a, "DELETE", &format!("/v0/admit/{}", a.node_id()), "").await;
    assert_eq!(st, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_member_leaves_one_channel() {
    let (a, b, _) = ids();
    let h = hub_with(&[
        (&a, &[MESH_CHANNEL, "personal", "old"]),
        (&b, &[MESH_CHANNEL, "personal"]),
    ]);
    let channels = |id: &Identity| h.members.get(&id.node_id()).unwrap().unwrap().channels;
    let leave =
        |id: &Identity, channel: &str| format!("/v0/admit/{}/channels/{channel}", id.node_id());
    // B neither is A nor admitted it.
    let (st, _) = s(&h, &b, "DELETE", &leave(&a, "old"), "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = s(&h, &a, "DELETE", &leave(&a, "old"), "").await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(channels(&a), vec![MESH_CHANNEL, "personal"]);
    // Leaving again changes nothing and is not an error. Signed a second
    // later, or the hub takes it for a replay of the first.
    let again = signed(&a, "DELETE", &leave(&a, "old"), "", now() + 1);
    let (st, _) = call(&h.app, again).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(channels(&a), vec![MESH_CHANNEL, "personal"]);
    // `@mesh` is membership itself.
    let (st, _) = s(&h, &a, "DELETE", &leave(&a, MESH_CHANNEL), "").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(channels(&a), vec![MESH_CHANNEL, "personal"]);
}

/// The slot is a public write and the fingerprint the operator compares covers
/// the node id alone, so the filler must sign its sealing key with its signing
/// key. Anything else is the hub handing the inviter a pair to wrap channel
/// keys to that nobody proved possession of.
#[tokio::test]
async fn a_forged_key_binding_is_refused_at_fill() {
    let (a, b, c) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL, "personal"])]);
    let (st, _) = s(&h, &a, "PUT", "/v0/enroll/7KQ4M2XA", "{}").await;
    assert_eq!(st, StatusCode::CREATED);
    let fill = |body: String| {
        Request::post("/v0/enroll/7KQ4M2XA")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let filled = |x25519: String, sig: String| {
        json!({"node_id": b.node_id(), "x25519_pub": x25519, "name": "laptop",
               "contract": proto::CONTRACT_VERSION, "binding_sig": sig})
        .to_string()
    };
    // B's id with C's sealing key, signed by either of them; B's own pair
    // under C's signature; and a pair with no proof at all.
    for body in [
        filled(c.x25519_hex(), proto::enroll::sign_binding(&b)),
        filled(c.x25519_hex(), proto::enroll::sign_binding(&c)),
        filled(b.x25519_hex(), proto::enroll::sign_binding(&c)),
        filled(b.x25519_hex(), String::new()),
        filled(b.x25519_hex(), "00".repeat(64)),
    ] {
        let (st, v) = call(&h.app, fill(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(v["error"].as_str().unwrap().contains("binding_sig"), "{v}");
    }
    // The slot is untouched, and B's own pair fills it.
    let (st, _) = s(&h, &a, "GET", "/v0/enroll/7KQ4M2XA", "").await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = call(
        &h.app,
        fill(filled(b.x25519_hex(), proto::enroll::sign_binding(&b))),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    // The inviter reads the proof back with the keys.
    let (st, v) = s(&h, &a, "GET", "/v0/enroll/7KQ4M2XA", "").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["binding_sig"], proto::enroll::sign_binding(&b));
}

/// A node may rotate its own sealing key, but only under its own signature.
#[tokio::test]
async fn self_admit_cannot_install_an_unproven_sealing_key() {
    let (a, _, c) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL])]);
    let body = json!({"node_id": a.node_id(), "x25519_pub": c.x25519_hex(),
                      "binding_sig": proto::enroll::sign_binding(&c), "name": "a", "channels": []});
    let (st, _) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        h.members.get(&a.node_id()).unwrap().unwrap().x25519_pub,
        a.x25519_hex()
    );
    let body = json!({"node_id": a.node_id(), "x25519_pub": a.x25519_hex(),
                      "binding_sig": proto::enroll::sign_binding(&a), "name": "a", "channels": []});
    let (st, _) = s(&h, &a, "POST", "/v0/admit", &body.to_string()).await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn public_fill_is_rate_limited() {
    let (a, b, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL])]);
    let req = json!({"node_id": b.node_id(), "x25519_pub": b.x25519_hex(), "name": "l", "contract": proto::CONTRACT_VERSION, "binding_sig": proto::enroll::sign_binding(&b)});
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        let r = Request::post("/v0/enroll/AAAAAAAA")
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.9")
            .body(Body::from(req.to_string()))
            .unwrap();
        last = call(&h.app, r).await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn events_stream_is_members_only() {
    let (a, _, _) = ids();
    let h = hub_with(&[(&a, &["personal"])]);
    // The stream never ends, so only the response head is inspected.
    let res = h
        .app
        .clone()
        .oneshot(signed(&a, "GET", "/v0/events", "", now()))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get("content-type").unwrap(),
        "text/event-stream"
    );
    let (st, _) = s(
        &h,
        &Identity::from_seed(&[9u8; 32]),
        "GET",
        "/v0/events",
        "",
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn oversize_frame_is_refused() {
    let (a, _, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL])]);
    let big = "x".repeat(proto::frame::MAX_FRAME_BYTES + 1);
    let (st, _) = s(&h, &a, "POST", "/v0/frames", &big).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
}

/// Moving the mesh to home: a member records the operator-signed notice,
/// after which the hub takes no writes, says where the mesh went on every
/// response, and lets the mover read every channel to copy it.
#[tokio::test]
async fn a_moved_hub_takes_no_writes_and_tells_every_caller_where() {
    let (a, b, _) = ids();
    let h = hub_with(&[(&a, &[MESH_CHANNEL, "personal"]), (&b, &[MESH_CHANNEL])]);
    for _ in 0..3 {
        let (st, v) = s(&h, &a, "POST", "/v0/frames", &frame(&a, "personal")).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
    }
    // B is not in `personal` and cannot read it before the move.
    let read = "/v0/frames?channel=personal&after=0";
    let (st, _) = s(&h, &b, "GET", read, "").await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let notice = json!({ "to": "https://mesh.example.org/", "issued_ms": 10, "sig_hex": "ab" });
    let (st, v) = s(&h, &b, "POST", "/v0/move", &notice.to_string()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["members"].as_array().unwrap().len(), 2);
    let personal = v["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["channel"] == "personal")
        .unwrap();
    assert_eq!(personal["latest"], 3);

    // The mover reads every channel; a member still reads its own.
    let (st, v) = s(&h, &b, "GET", read, "").await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["frames"].as_array().unwrap().len(), 3);
    // Writes are refused, with the notice, and every response carries it.
    let res = h
        .app
        .clone()
        .oneshot(signed(
            &a,
            "POST",
            "/v0/frames",
            &frame(&a, "personal"),
            now(),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::GONE);
    let header: Value =
        serde_json::from_str(res.headers()[hub::moved::HEADER].to_str().unwrap()).unwrap();
    assert_eq!(header["to"], "https://mesh.example.org");
    assert_eq!(header["by"], b.node_id());
    let res = h
        .app
        .clone()
        .oneshot(signed(&a, "GET", read, "", now()))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().contains_key(hub::moved::HEADER));
    let (_, v) = call(
        &h.app,
        Request::get("/v0/info").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(v["moved"]["to"], "https://mesh.example.org");

    // An older notice does not undo it; a later one moves it again.
    let older = json!({ "to": "https://old.example.org", "issued_ms": 5, "sig_hex": "ab" });
    let (st, _) = s(&h, &a, "POST", "/v0/move", &older.to_string()).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let later = json!({ "to": "https://later.example.org", "issued_ms": 20, "sig_hex": "ab" });
    let (st, _) = s(&h, &a, "POST", "/v0/move", &later.to_string()).await;
    assert_eq!(st, StatusCode::OK);
}

#[test]
fn imported_frames_keep_their_seq_and_numbering_continues_past_them() {
    use hub::store::{FrameStore, FsFrames};
    let dir = tempfile::tempdir().unwrap();
    let stores: Vec<Box<dyn FrameStore>> = vec![
        Box::new(MemoryFrames::new()),
        Box::new(FsFrames::new(dir.path()).unwrap()),
    ];
    for store in stores {
        store.import("c", 7, "seven", 0).unwrap();
        store.import("c", 9, "nine", 0).unwrap();
        store.import("c", 7, "again", 0).unwrap();
        let page = store.read("c", 0, 10, 1 << 20).unwrap();
        assert_eq!(
            page.frames,
            vec![(7, "seven".to_string()), (9, "nine".to_string())]
        );
        assert_eq!(store.append("c", "ten", 0).unwrap(), 10);
        store.raise_next("empty", 41).unwrap();
        assert_eq!(store.append("empty", "x", 0).unwrap(), 41);
        store.raise_next("c", 3).unwrap();
        assert_eq!(store.append("c", "eleven", 0).unwrap(), 11);
    }
}
