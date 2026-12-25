//! A node as the mesh's home (`[mesh] home = true`): the hub's routes on a
//! listener of their own, nothing else there, and a node's requests getting
//! past an access proxy with `[mesh] home_headers`.

#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::StatusCode;
use proto::keys::Identity;
use tracon::config::Config;
use tracon::mesh::client::MeshClient;
use tracon::store::Store;
use tracon::stream::Bus;

/// Home behind a stand-in for an access proxy that wants a service token.
async fn home_behind_proxy(admit: &[String]) -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = hub::home::open(hub::home::HomeOptions {
        data_dir: dir.path().join("home"),
        cfg: hub::HubConfig::default(),
        admit: admit.to_vec(),
        relay_domain: Some("relay.example.org".into()),
        relay_max_streams: 4,
    })
    .unwrap();
    assert!(home.relay.is_some(), "the relay is on with a domain");
    let app = home.router.layer(axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| async move {
            let token = req
                .headers()
                .get("cf-access-client-secret")
                .and_then(|v| v.to_str().ok());
            if token == Some("s3cret") {
                next.run(req).await
            } else {
                axum::response::IntoResponse::into_response((
                    StatusCode::FORBIDDEN,
                    "the access proxy wants a service token",
                ))
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    (url, dir)
}

#[tokio::test]
async fn home_serves_the_hub_behind_a_proxy_and_nothing_else() {
    let id = Identity::from_seed(&[7u8; 32]);
    let (url, _dir) = home_behind_proxy(&[id.node_id()]).await;
    let http = reqwest::Client::new();
    let get = |path: &str, token: Option<&str>| {
        let mut req = http.get(format!("{url}{path}"));
        if let Some(token) = token {
            req = req.header("cf-access-client-secret", token);
        }
        req.send()
    };

    // Past the proxy: the hub's own routes answer, and the interface and
    // the API are not here.
    assert_eq!(get("/health", Some("s3cret")).await.unwrap().status(), 200);
    assert_eq!(get("/v0/info", Some("s3cret")).await.unwrap().status(), 200);
    for path in ["/", "/api/config", "/api/admin/policy", "/sw.js"] {
        let res = get(path, Some("s3cret")).await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
        let body = res.text().await.unwrap();
        assert!(body.contains("serves the mesh only"), "{path}: {body}");
    }

    // A node's client: refused by the proxy until it sends the header, which
    // is valued from a credential when the request is made.
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&support::rows::node_row(&id.node_id(), "home"))
        .unwrap();
    let mut cfg = Config::default();
    cfg.mesh.home = true;
    cfg.mesh
        .home_headers
        .insert("CF-Access-Client-Secret".into(), "access-token".into());
    let client = MeshClient::new(
        Identity::from_seed(&[7u8; 32]),
        &url,
        store,
        Bus::new(),
        Arc::new(cfg.clone()),
        Default::default(),
    );
    assert!(client.refresh_members().await.is_err());
    let broker = tracon::broker::Broker::default().shared();
    tracon::mesh::hub_headers::install(&cfg.mesh.home_headers, Some(broker.clone()), &id.node_id());
    assert!(client.refresh_members().await.is_err(), "no credential yet");
    let mut held = tracon::broker::Credential::default();
    held.env.insert("TOKEN".into(), "s3cret".into());
    broker.write().unwrap().put("access-token", held);
    // Through the proxy, and home admitted the node it serves: the hub
    // answers a signed request only from a member.
    client.refresh_members().await.unwrap();
}

#[test]
fn a_home_node_dials_its_own_listener_unless_it_names_a_hub() {
    let mut cfg = Config::default();
    assert_eq!(cfg.mesh.hub(), None);
    cfg.mesh.home = true;
    assert_eq!(cfg.mesh.hub().as_deref(), Some("http://127.0.0.1:7430"));
    cfg.mesh.home_listen = "0.0.0.0:9000".parse().unwrap();
    assert_eq!(cfg.mesh.hub().as_deref(), Some("http://127.0.0.1:9000"));
    // Invitations name where members reach home, not the listener it dials.
    assert_eq!(
        cfg.mesh.invited_hub().as_deref(),
        Some("http://127.0.0.1:9000")
    );
    cfg.mesh.home_url = Some("https://mesh.example.org/".into());
    assert_eq!(
        cfg.mesh.invited_hub().as_deref(),
        Some("https://mesh.example.org")
    );
    assert_eq!(cfg.mesh.hub().as_deref(), Some("http://127.0.0.1:9000"));
    cfg.mesh.hub_url = Some("https://hub.example.org".into());
    assert_eq!(cfg.mesh.hub().as_deref(), Some("https://hub.example.org"));
    cfg.mesh.home = false;
    assert_eq!(
        cfg.mesh.invited_hub().as_deref(),
        Some("https://hub.example.org")
    );

    let refused =
        |text: &str| Config::from_toml(text, std::path::Path::new("node.toml")).unwrap_err();
    assert!(refused("[mesh]\nhome_relay_listen = \"0.0.0.0:443\"\n").contains("home_relay_domain"));
    assert!(refused("[mesh]\nhome_headers = { \"bad header\" = \"x\" }\n").contains("header name"));
    assert!(refused("[mesh]\nhome_relay_domain = \"nodots\"\n").contains("not a domain"));
    assert!(refused("[mesh]\nhome_url = \"mesh.example.org\"\n").contains("http(s)"));
    let ok = Config::from_toml(
        "[mesh]\nhome = true\nhome_listen = \"0.0.0.0:7430\"\nhome_relay_domain = \"relay.example.org\"\nhome_headers = { \"CF-Access-Client-Id\" = \"cf-id\" }\n",
        std::path::Path::new("node.toml"),
    )
    .unwrap();
    assert!(ok.mesh.home);
}

/// Post one sealed frame on `channel` straight to a hub, as a node does.
async fn post_frame(id: &Identity, hub_url: &str, channel: &str) -> (u16, String) {
    use proto::envelope::DataKey;
    use proto::frame::{Envelope, Payload};
    use proto::keyring::Keyring;
    let ring = Keyring::genesis(&id.x25519_public(), &DataKey::generate());
    let env = Envelope::seal_channel(
        id,
        channel,
        None,
        &ring,
        &Payload::Node(serde_json::json!({})),
        1,
    )
    .unwrap();
    let body = serde_json::to_vec(&env).unwrap();
    let ts = (tracon::store::now_ms() / 1000) as u64;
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

fn client(seed: u8, hub_url: &str, cfg: &Config) -> Arc<MeshClient> {
    let id = Identity::from_seed(&[seed; 32]);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .put_node(&support::rows::node_row(&id.node_id(), "n"))
        .unwrap();
    MeshClient::new(
        id,
        hub_url,
        store,
        Bus::new(),
        Arc::new(cfg.clone()),
        Default::default(),
    )
}

#[tokio::test]
async fn a_mesh_moves_home_and_its_members_follow_the_signed_notice() {
    use proto::frame::MESH_CHANNEL;
    support::state::isolate();
    let (a_id, b_id) = (
        Identity::from_seed(&[1u8; 32]),
        Identity::from_seed(&[2u8; 32]),
    );
    let old = support::mesh::start_hub_managed(
        &[
            (&a_id, &[MESH_CHANNEL][..]),
            (&b_id, &[MESH_CHANNEL, "personal"][..]),
        ],
        0,
    )
    .await;
    // As an older standalone hub's directory has it: a member for the replica
    // it kept of itself. It loads, and is left behind.
    let replica: hub::store::Member = serde_json::from_value(serde_json::json!({
        "node_id": Identity::from_seed(&[9u8; 32]).node_id(),
        "x25519_pub": Identity::from_seed(&[9u8; 32]).x25519_hex(),
        "name": "hub", "channels": [MESH_CHANNEL, "personal"],
        "admitted_ms": 1, "admitted_by": "self", "role": "hub",
    }))
    .unwrap();
    hub::store::MemberStore::put(old.members.as_ref(), &replica).unwrap();
    for _ in 0..2 {
        assert_eq!(post_frame(&b_id, &old.url, "personal").await.0, 201);
    }
    // Both nodes pin the operator key (one state directory), and A holds it.
    tracon::policy::bundle::initialize_shipped().unwrap();

    // A is home: its listener is up, and it still dials the old hub.
    let dir = tempfile::tempdir().unwrap();
    let home = hub::home::open(hub::home::HomeOptions {
        data_dir: dir.path().join("home"),
        cfg: hub::HubConfig::default(),
        admit: vec![a_id.node_id()],
        relay_domain: None,
        relay_max_streams: 4,
    })
    .unwrap();
    tracon::mesh::move_home::set_home(tracon::mesh::move_home::HomeStores {
        frames: home.frames.clone(),
        members: home.members.clone(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let router = home.router;
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    let home_url = format!("http://{at}");
    let mut a_cfg = Config::default();
    a_cfg.mesh.home = true;
    a_cfg.mesh.home_listen = at;
    a_cfg.mesh.hub_url = Some(old.url.clone());
    let a = client(1, &old.url, &a_cfg);
    let mut b_cfg = Config::default();
    b_cfg.mesh.hub_url = Some(old.url.clone());
    let b = client(2, &old.url, &b_cfg);

    // Not to an address that is not http(s); and nothing moves.
    assert!(tracon::mesh::move_home::move_home(&a, "mesh.example.org")
        .await
        .is_err());
    let moved = tracon::mesh::move_home::move_home(&a, &home_url)
        .await
        .unwrap();
    assert_eq!((moved.members, moved.frames), (2, 2), "{moved:?}");
    assert!(home.members.get(&replica.node_id).unwrap().is_none());
    assert_eq!(a.hub_url(), home_url, "home dials its own listener");
    let page = home.frames.read("personal", 0, 10, 1 << 20).unwrap();
    assert_eq!(
        page.frames.iter().map(|f| f.0).collect::<Vec<_>>(),
        vec![1, 2],
        "frames keep their seqs"
    );

    // The old hub takes no more writes and says where the mesh went.
    assert_eq!(post_frame(&b_id, &old.url, "personal").await.0, 410);
    // B learns it on its next contact, checks the operator's signature,
    // and dials home, where it is a member and numbering carries on.
    assert!(b.refresh_members().await.is_ok());
    assert_eq!(b.hub_url(), home_url);
    b.refresh_members().await.unwrap();
    let (status, body) = post_frame(&b_id, &home_url, "personal").await;
    assert_eq!(status, 201, "{body}");
    assert!(body.contains("\"seq\":3"), "{body}");
    let written = Config::try_load().unwrap();
    assert_eq!(written.mesh.hub_url.as_deref(), Some(home_url.as_str()));
}

#[tokio::test]
async fn a_move_the_pinned_operator_key_did_not_sign_is_not_followed() {
    use proto::frame::MESH_CHANNEL;
    support::state::isolate();
    let (a_id, b_id) = (
        Identity::from_seed(&[1u8; 32]),
        Identity::from_seed(&[2u8; 32]),
    );
    let old = support::mesh::start_hub_managed(
        &[(&a_id, &[MESH_CHANNEL][..]), (&b_id, &[MESH_CHANNEL][..])],
        0,
    )
    .await;
    tracon::policy::bundle::initialize_shipped().unwrap();
    // A member records a notice the operator key never signed.
    let body = serde_json::json!({ "to": "https://evil.example.org", "issued_ms": 1, "sig_hex": "00".repeat(64) })
        .to_string();
    let ts = (tracon::store::now_ms() / 1000) as u64;
    let mut req = reqwest::Client::new().post(format!("{}/v0/move", old.url));
    for (k, v) in proto::auth::signed_headers(&a_id, "POST", "/v0/move", body.as_bytes(), ts) {
        req = req.header(k, v);
    }
    let res = req
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);

    let mut cfg = Config::default();
    cfg.mesh.hub_url = Some(old.url.clone());
    let b = client(2, &old.url, &cfg);
    b.refresh_members().await.unwrap();
    assert_eq!(b.hub_url(), old.url, "B stays");
    let refusal = b.snapshot().last_refusal.unwrap_or_default();
    assert!(
        refusal.contains("unsigned by the pinned operator key"),
        "{refusal}"
    );
}
