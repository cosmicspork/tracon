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
