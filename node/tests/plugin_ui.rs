//! Plugin UIs (`tracon::http::plugin_ui`): the operator API mints a token
//! for one plugin and channel and starts the plugin; the node's own router
//! serves the build's `ui/` under `/plugin-ui/t/<token>/` with a CSP that
//! sandboxes the page into an opaque origin, and forwards `api/...` to the
//! plugin (here the fake, `support/fake_plugin.rs`) as the operator's
//! request with a signed caller context, under policy and audit. A plugin
//! without `[ui]` gets no page.

#[path = "support/mod.rs"]
mod support;
use support::http::{call, call_local};
use support::plugin::Verifier;

use std::{net::SocketAddr, path::PathBuf};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use tracon::{
    config::{Config, PluginEntry},
    http::{
        auth,
        plugin_ui::{self, UiBinding},
    },
    plugin::install,
};

const INDEX: &str = "<!doctype html><title>pageant</title><script src=\"./app.js\"></script>";
const APP_JS: &str = "fetch('api/things')";

fn manifest(name: &str, ui: bool, credentials: &str) -> String {
    let mut text =
        format!("name = \"{name}\"\nversion = \"1.0.0\"\ncontract = 1\nexec = [\"bin/{name}\"]\n");
    text.push_str(credentials);
    if ui {
        text.push_str("\n[ui]\nentry = \"ui/index.html\"\ntitle = \"Pageant\"\n");
    }
    text
}

struct Node {
    h: support::harness::Harness,
    state: PathBuf,
}

/// A node with the fake installed as `name` (with a UI when `ui`), the
/// channel `channel`, and `entries`. Each test its own plugin name: the
/// binary's tests share a state directory.
async fn node(name: &str, ui: bool, channel: &str, entries: Vec<PluginEntry>) -> Node {
    node_declaring(name, ui, channel, entries, "").await
}

/// [`node`], with the build's manifest declaring `credentials`.
async fn node_declaring(
    name: &str,
    ui: bool,
    channel: &str,
    entries: Vec<PluginEntry>,
    credentials: &str,
) -> Node {
    let h = support::harness::harness_with(Config {
        plugin: entries,
        ..Default::default()
    })
    .await;
    h.manager
        .plugins()
        .set_signer(proto::keys::Identity::from_seed(&[7; 32]));
    h.store.channel_put(channel, &[], "{}").unwrap();
    let state = Config::state_dir();
    if ui {
        let dir = install::build_dir(&state, name, "1.0.0", support::plugin::DIGEST).join("ui");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), INDEX).unwrap();
        std::fs::write(dir.join("app.js"), APP_JS).unwrap();
    }
    support::plugin::install(&h.store, &state, &manifest(name, ui, credentials));
    let data = install::data_dir(&state, name).join(channel);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("tools"), "").unwrap();
    Node { h, state }
}

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

impl Node {
    /// `POST /api/plugins/{name}/ui` from the node's own machine.
    async fn open(&self, name: &str, channel: &str) -> (u16, Value) {
        let (status, body) = call_local(
            &self.h.operator,
            "POST",
            &format!("/api/plugins/{name}/ui"),
            Some(json!({ "channel": channel })),
        )
        .await;
        (status.as_u16(), body)
    }

    /// A request to the node's router, guard and all, from another machine,
    /// as a page framed from there sends one: from its opaque origin, with
    /// no cookie.
    async fn page(
        &self,
        _name: &str,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Answer {
        let app = tracon::http::router(self.h.state.clone()).layer(
            axum::middleware::from_fn_with_state(self.h.state.clone(), auth::guard),
        );
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "node.example:7420");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let mut req = b
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([203, 0, 113, 9], 5000))));
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec();
        Answer {
            status,
            headers,
            body,
        }
    }

    /// What the fake's API was sent on `channel`, in order.
    fn calls(&self, name: &str, channel: &str) -> Vec<Value> {
        std::fs::read_to_string(
            install::data_dir(&self.state, name)
                .join(channel)
                .join("ui.jsonl"),
        )
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
    }

    /// The channel's external log, as `(lane, kind, payload)`.
    fn log(&self, channel: &str) -> Vec<(Option<String>, String, Value)> {
        self.h
            .store
            .external_events_after(channel, 0, 100)
            .unwrap()
            .into_iter()
            .map(|r| (r.lane, r.kind, r.payload))
            .collect()
    }

    async fn shutdown(self) {
        self.h.manager.plugins().shutdown().await;
    }
}

fn token_of(url: &str) -> String {
    url.split("/t/")
        .nth(1)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string()
}

/// The page's CSP as the node answers a request sent to `page`'s host.
fn page_csp() -> String {
    plugin_ui::csp_for(Some("http://node.example:7420"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The interface opens a page with its theme in the query
/// (`?tracon_theme=dark`, from `@tracon/ui`'s theme bridge); the file server
/// ignores the query, so the entry is still served.
#[tokio::test]
async fn a_query_on_the_entry_still_serves_it() {
    let n = node("pennant", true, "pages", vec![]).await;
    let (status, opened) = n.open("pennant", "pages").await;
    assert_eq!(status, 200, "{opened}");
    let token = token_of(opened["url"].as_str().unwrap());
    for path in [
        "?tracon_theme=dark",
        "index.html?tracon_theme=light",
        "index.html?tracon_theme=dark&x=1",
        "app.js?tracon_theme=dark",
    ] {
        let a = n
            .page(
                "pennant",
                "GET",
                &format!("/plugin-ui/t/{token}/{path}"),
                &[],
                None,
            )
            .await;
        assert_eq!(a.status, 200, "{path}");
        let want = if path.starts_with("app.js") {
            APP_JS
        } else {
            INDEX
        };
        assert_eq!(String::from_utf8_lossy(&a.body), want, "{path}");
        assert_eq!(a.headers["content-security-policy"], page_csp().as_str());
    }
}

#[tokio::test]
async fn a_token_opens_its_plugins_page_on_the_nodes_origin_sandboxed() {
    let n = node("pageant", true, "pages", vec![]).await;

    // From another machine as from this one: a path on the node's origin,
    // and the plugin started for the channel by the time it is answered.
    let (status, opened) = call(
        &n.h.operator,
        "POST",
        "/api/plugins/pageant/ui",
        Some(json!({ "channel": "pages" })),
    )
    .await;
    assert_eq!(status.as_u16(), 200, "{opened}");
    assert_eq!(opened["title"], "Pageant");
    assert_eq!(opened["channel"], "pages");
    assert!(opened.get("origin").is_none(), "{opened}");
    let url = opened["url"].as_str().unwrap();
    assert!(url.starts_with("/plugin-ui/t/"), "{url}");
    assert!(url.ends_with("/index.html"), "{url}");
    let token = token_of(url);
    assert!(
        n.h.manager
            .plugins()
            .status()
            .iter()
            .any(|i| i.plugin == "pageant" && i.channel == "pages"),
        "{:?}",
        n.h.manager.plugins().status()
    );

    // Its files, under the token, sandboxed, readable by the page's opaque
    // origin, and not cached.
    for (path, want, media) in [
        ("", INDEX, "text/html"),
        ("index.html", INDEX, "text/html"),
        ("app.js", APP_JS, "javascript"),
    ] {
        let a = n
            .page(
                "pageant",
                "GET",
                &format!("/plugin-ui/t/{token}/{path}"),
                &[("origin", "null"), ("sec-fetch-mode", "cors")],
                None,
            )
            .await;
        assert_eq!(a.status, 200, "{path}");
        assert_eq!(String::from_utf8_lossy(&a.body), want);
        let content_type = a.headers["content-type"].to_str().unwrap();
        assert!(content_type.contains(media), "{path}: {content_type}");
        // The page's own policy, and not the interface's beside it.
        let csp: Vec<_> = a
            .headers
            .get_all("content-security-policy")
            .iter()
            .collect();
        assert_eq!(csp, [page_csp().as_str()], "{path}");
        assert!(page_csp().contains("sandbox allow-scripts"));
        assert!(!page_csp().contains("allow-same-origin"));
        assert_eq!(a.headers["access-control-allow-origin"], "null");
        assert_eq!(a.headers["cross-origin-resource-policy"], "cross-origin");
        assert_eq!(a.headers["cache-control"], "private, no-store");
        assert_eq!(a.headers["referrer-policy"], "no-referrer");
        assert_eq!(a.headers["x-content-type-options"], "nosniff");
    }

    // A change the page sends is asked about first, and the answer lets it.
    let a = n
        .page(
            "pageant",
            "OPTIONS",
            &format!("/plugin-ui/t/{token}/api/things"),
            &[
                ("origin", "null"),
                ("access-control-request-method", "POST"),
                ("access-control-request-headers", "content-type"),
            ],
            None,
        )
        .await;
    assert_eq!(a.status, StatusCode::NO_CONTENT);
    assert_eq!(a.headers["access-control-allow-origin"], "null");
    assert!(a.headers["access-control-allow-methods"]
        .to_str()
        .unwrap()
        .contains("POST"));
    assert!(a.headers["access-control-allow-headers"]
        .to_str()
        .unwrap()
        .contains("content-type"));

    // Opening the page itself is the operator's: a browser elsewhere with
    // no sign-in gets nothing, though it holds the token.
    let a = n
        .page(
            "pageant",
            "GET",
            &format!("/plugin-ui/t/{token}/index.html"),
            &[("sec-fetch-mode", "navigate")],
            None,
        )
        .await;
    assert!(a.status.is_client_error(), "{}", a.status);
    assert_ne!(String::from_utf8_lossy(&a.body), INDEX);

    // The token opens nothing else on the node: the operator API refuses
    // the page's opaque origin.
    let a = n
        .page(
            "pageant",
            "GET",
            "/api/plugins",
            &[("origin", "null"), ("sec-fetch-mode", "cors")],
            None,
        )
        .await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);

    // Nothing outside ui/, nothing without the token, and nothing under an
    // unknown one.
    for path in [
        "missing.js",
        "../tracon-plugin.toml",
        "%2e%2e/tracon-plugin.toml",
        "..%2fbin/pageant",
    ] {
        let a = n
            .page(
                "pageant",
                "GET",
                &format!("/plugin-ui/t/{token}/{path}"),
                &[],
                None,
            )
            .await;
        assert_eq!(a.status, 404, "{path}");
    }
    for path in [
        "/plugin-ui/index.html",
        "/plugin-ui/t/not-a-token/index.html",
    ] {
        let a = n.page("pageant", "GET", path, &[], None).await;
        assert_eq!(a.status, 404, "{path}");
    }
    // A token for another plugin opens that plugin's files, not this one's.
    let (other, _) = n.h.manager.plugin_uis().mint(UiBinding {
        plugin: "someone-else".into(),
        channel: "pages".into(),
        relay: None,
    });
    let a = n
        .page(
            "pageant",
            "GET",
            &format!("/plugin-ui/t/{other}/index.html"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 404);

    // Opened again, a new token.
    let (status, again) = n.open("pageant", "pages").await;
    assert_eq!(status, 200, "{again}");
    assert_ne!(token_of(again["url"].as_str().unwrap()), token);

    // Removed, its tokens are forgotten.
    let (status, body) = call_local(&n.h.operator, "DELETE", "/api/plugins/pageant", None).await;
    assert_eq!(status.as_u16(), 200, "{body}");
    assert_eq!(n.h.manager.plugin_uis().lookup(&token), None);
    n.shutdown().await;
}

#[tokio::test]
async fn a_page_request_may_carry_a_body_up_to_the_limit_and_no_more() {
    let n = node("largo", true, "largo-ch", vec![]).await;
    let (status, opened) = n.open("largo", "largo-ch").await;
    assert_eq!(status, 200, "{opened}");
    let token = token_of(opened["url"].as_str().unwrap());
    let origin = "null".to_string();
    let send = |len: usize| {
        let body = "a".repeat(len);
        let (n, token, origin) = (&n, &token, &origin);
        async move {
            n.page(
                "largo",
                "PUT",
                &format!("/plugin-ui/t/{token}/api/files/big.bin"),
                &[
                    ("origin", origin.as_str()),
                    ("content-type", "application/octet-stream"),
                ],
                Some(&body),
            )
            .await
        }
    };

    // A file of a few MiB, sent whole, reaches the plugin as it was sent.
    let len = 3 * 1024 * 1024 + 1;
    let a = send(len).await;
    assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
    assert_eq!(a.json()["body"].as_str().map(str::len), Some(len));
    assert_eq!(n.calls("largo", "largo-ch").len(), 1);

    // One byte past the limit is refused before the plugin hears of it.
    let a = send(plugin_ui::BODY_MAX + 1).await;
    assert_eq!(a.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(n.calls("largo", "largo-ch").len(), 1);
    n.shutdown().await;
}

#[tokio::test]
async fn api_requests_reach_the_plugin_as_the_operators_signed_and_logged() {
    let n = node("parlour", true, "parlour-ch", vec![]).await;
    let (status, opened) = n.open("parlour", "parlour-ch").await;
    assert_eq!(status, 200, "{opened}");
    let token = token_of(opened["url"].as_str().unwrap());
    let origin = "null".to_string();

    // A change from the page, with its own origin.
    let body = r#"{"title":"Ship it"}"#;
    let a = n
        .page(
            "parlour",
            "POST",
            &format!("/plugin-ui/t/{token}/api/things?limit=5&q=a%20b"),
            &[
                ("origin", origin.as_str()),
                ("content-type", "application/json"),
                ("cookie", "tracon_session=secret"),
                ("referer", "http://127.0.0.1:7420/plugins/parlour"),
                ("x-custom", "kept-out"),
            ],
            Some(body),
        )
        .await;
    assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
    let echo = a.json();
    assert_eq!(echo["method"], "POST");
    assert_eq!(echo["uri"], "/api/things?limit=5&q=a%20b");
    assert_eq!(echo["body"], body);
    // Only the headers the proxy passes on reach the plugin.
    let sent = echo["headers"].as_object().unwrap();
    assert_eq!(sent["content-type"], "application/json");
    for absent in ["origin", "cookie", "referer", "x-custom"] {
        assert!(
            !sent.contains_key(absent),
            "{absent} reached the plugin: {sent:?}"
        );
    }
    // Only the answer's headers the page may see reach it, under the CSP.
    assert!(a.headers.get("set-cookie").is_none());
    assert!(a.headers.get("x-extra").is_none());
    assert_eq!(
        a.headers["content-disposition"],
        "inline; filename=\"echo.json\""
    );
    assert_eq!(a.headers["content-security-policy"], page_csp().as_str());

    // The caller context: the operator, on the token's channel, bound to
    // the method, the path as sent and the body, and signed by the node.
    let ctx = &echo["context"];
    assert_eq!(ctx["tool"], "tracon/ui");
    assert_eq!(
        ctx["caller"],
        json!({ "kind": "operator", "session": null, "harness": null })
    );
    assert_eq!(ctx["channel"], "parlour-ch");
    assert_eq!(ctx["approval_id"], Value::Null);
    assert_eq!(ctx["credentials"], json!({}));
    let request = json!({
        "body_sha256": sha256_hex(body.as_bytes()),
        "method": "POST",
        "path": "/api/things?limit=5&q=a%20b",
    });
    let mut plugin = Verifier::new(
        "parlour",
        echo["own_instance"].as_str().unwrap(),
        echo["node_key"].as_str().unwrap(),
    );
    plugin
        .verify(
            ctx,
            "tracon/ui",
            &request,
            ctx["issued_ms"].as_i64().unwrap(),
        )
        .unwrap();
    // A context does not stand for another request.
    let other = json!({ "body_sha256": sha256_hex(b""), "method": "POST", "path": "/api/things?limit=5&q=a%20b" });
    assert_eq!(
        Verifier::new(
            "parlour",
            echo["own_instance"].as_str().unwrap(),
            echo["node_key"].as_str().unwrap(),
        )
        .verify(ctx, "tracon/ui", &other, ctx["issued_ms"].as_i64().unwrap())
        .unwrap_err()
        .0,
        3
    );

    // A read needs no Origin, and is not logged.
    let a = n
        .page(
            "parlour",
            "GET",
            &format!("/plugin-ui/t/{token}/api/things"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 200);
    assert_eq!(a.json()["context"]["tool"], "tracon/ui");
    // The plugin's own failure is its answer.
    let a = n
        .page(
            "parlour",
            "GET",
            &format!("/plugin-ui/t/{token}/api/fail"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 500);

    // A change without the page's origin, or from another, never reaches
    // the plugin.
    let before = n.calls("parlour", "parlour-ch").len();
    for headers in [
        vec![],
        vec![("origin", "http://127.0.0.1:7420")],
        vec![("origin", "http://127.0.0.1:7440")],
    ] {
        let a = n
            .page(
                "parlour",
                "DELETE",
                &format!("/plugin-ui/t/{token}/api/things/1"),
                &headers,
                None,
            )
            .await;
        assert_eq!(a.status, 403, "{headers:?}");
    }
    assert_eq!(n.calls("parlour", "parlour-ch").len(), before);

    // Only the change is in the channel's external log, under the UI's lane.
    let log = n.log("parlour-ch");
    let decided: Vec<&Value> = log
        .iter()
        .filter(|(lane, kind, _)| {
            assert_eq!(lane.as_deref(), Some("/plugins/parlour/ui"));
            kind == "tool_decided"
        })
        .map(|(_, _, p)| p)
        .collect();
    assert_eq!(decided.len(), 1, "{log:?}");
    assert_eq!(decided[0]["tool"], "parlour__ui");
    assert_eq!(decided[0]["decision"], "policy_allowed");
    assert_eq!(decided[0]["outcome"], "ok");
    assert!(n.h.store.list_sessions(None).unwrap().is_empty());
    n.shutdown().await;
}

#[tokio::test]
async fn a_pages_request_is_lent_only_the_binding_its_query_selects() {
    let n = node_declaring(
        "pantry",
        true,
        "pantry-ch",
        vec![],
        r#"
[[credential]]
name = "pantry-read"
pattern = "pantry-read-*"
select = "profile"

[[credential]]
name = "pantry-write"
pattern = "pantry-write-*"
lend = "approved"
select = "profile"
"#,
    )
    .await;
    let mut bindings = String::new();
    for name in [
        "pantry-read",
        "pantry-read-tst",
        "pantry-read-prd",
        "pantry-write-tst",
        "pantry-write-prd",
    ] {
        bindings.push_str(&format!(
            "[credentials.{name}]\nchannels = [\"pantry-ch\"]\n[credentials.{name}.env]\nDB_USER = \"{name}\"\n\n"
        ));
    }
    *n.h.tools.broker.write().unwrap() = toml::from_str(&bindings).unwrap();
    let (status, opened) = n.open("pantry", "pantry-ch").await;
    assert_eq!(status, 200, "{opened}");
    let token = token_of(opened["url"].as_str().unwrap());
    let origin = "null".to_string();
    let lent = |a: &Answer| -> Vec<String> {
        assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
        a.json()["context"]["credentials"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };

    // Selected: only that profile's read account, never another's.
    let a = n
        .page(
            "pantry",
            "GET",
            &format!("/plugin-ui/t/{token}/api/rows?profile=tst&limit=5"),
            &[],
            None,
        )
        .await;
    assert_eq!(lent(&a), ["pantry-read-tst"]);
    assert_eq!(
        a.json()["context"]["credentials"]["pantry-read-tst"]["DB_USER"],
        "pantry-read-tst"
    );
    // A change is never approved, so the approved-only write account is
    // never lent to it, though its profile is bound.
    let a = n
        .page(
            "pantry",
            "POST",
            &format!("/plugin-ui/t/{token}/api/rows?profile=prd"),
            &[
                ("origin", origin.as_str()),
                ("content-type", "application/json"),
            ],
            Some("{}"),
        )
        .await;
    assert_eq!(lent(&a), ["pantry-read-prd"]);

    // Absent: the bare binding only.
    for uri in ["api/rows", "api/rows?limit=5", "api/rows?profile="] {
        let a = n
            .page(
                "pantry",
                "GET",
                &format!("/plugin-ui/t/{token}/{uri}"),
                &[],
                None,
            )
            .await;
        assert_eq!(lent(&a), ["pantry-read"], "{uri}");
    }

    // Unknown: refused before the plugin is asked, naming the binding, and
    // logged though it is a read.
    let before = n.calls("pantry", "pantry-ch").len();
    let a = n
        .page(
            "pantry",
            "GET",
            &format!("/plugin-ui/t/{token}/api/rows?profile=nope"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 422, "{}", String::from_utf8_lossy(&a.body));
    let message = a.json()["error"]["message"].as_str().unwrap().to_string();
    assert_eq!(
        message,
        "nothing ran: plugin pantry cannot be lent what this call names on channel pantry-ch: \
         the call's profile names binding pantry-read-nope, which this channel does not bind"
    );
    let a = n
        .page(
            "pantry",
            "GET",
            &format!("/plugin-ui/t/{token}/api/rows?profile=tst&profile=prd"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 422, "{}", String::from_utf8_lossy(&a.body));
    assert_eq!(n.calls("pantry", "pantry-ch").len(), before);
    let refused: Vec<Value> = n
        .log("pantry-ch")
        .into_iter()
        .filter(|(_, kind, p)| kind == "tool_decided" && p["decision"] == "refused")
        .map(|(_, _, p)| p)
        .collect();
    assert_eq!(refused.len(), 2, "{refused:?}");
    assert!(refused[0]["reason"]
        .as_str()
        .unwrap()
        .contains("pantry-read-nope"));
    n.shutdown().await;
}

#[tokio::test]
async fn an_entry_denying_the_ui_refuses_its_requests_before_the_plugin() {
    let n = node(
        "pavilion",
        true,
        "pavilion-ch",
        vec![PluginEntry {
            name: "pavilion".into(),
            deny: vec!["ui".into()],
            ..Default::default()
        }],
    )
    .await;
    let (status, opened) = n.open("pavilion", "pavilion-ch").await;
    assert_eq!(status, 200, "{opened}");
    let token = token_of(opened["url"].as_str().unwrap());
    // Its page is the node's to serve; its API is the plugin's, and denied.
    let a = n
        .page(
            "pavilion",
            "GET",
            &format!("/plugin-ui/t/{token}/index.html"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 200);
    let a = n
        .page(
            "pavilion",
            "GET",
            &format!("/plugin-ui/t/{token}/api/things"),
            &[],
            None,
        )
        .await;
    assert_eq!(a.status, 403);
    let message = a.json()["error"]["message"].as_str().unwrap().to_string();
    assert!(message.contains("[[plugin]] deny"), "{message}");
    assert!(n.calls("pavilion", "pavilion-ch").is_empty());
    // The refusal is logged, read or not.
    let decided: Vec<Value> = n
        .log("pavilion-ch")
        .into_iter()
        .filter(|(_, kind, _)| kind == "tool_decided")
        .map(|(_, _, p)| p)
        .collect();
    assert_eq!(decided.len(), 1, "{decided:?}");
    assert_eq!(decided[0]["decision"], "denied");
    n.shutdown().await;
}

#[tokio::test]
async fn a_plugin_without_a_ui_gets_no_page() {
    let n = node("plainsong", false, "plain-ch", vec![]).await;
    let (status, body) = n.open("plainsong", "plain-ch").await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("has no UI"),
        "{body}"
    );
    // Nor does one that is not installed.
    let (status, body) = n.open("nobody", "plain-ch").await;
    assert_eq!(status, 404, "{body}");
    n.shutdown().await;
}

#[tokio::test]
async fn a_page_on_a_channel_the_entry_does_not_list_is_refused_and_starts_nothing() {
    let n = node(
        "portico",
        true,
        "portico-ch",
        vec![PluginEntry {
            name: "portico".into(),
            channels: Some(vec!["elsewhere".into()]),
            ..Default::default()
        }],
    )
    .await;
    let (status, body) = n.open("portico", "portico-ch").await;
    assert_eq!(status, 403, "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("[[plugin]] channels"), "{message}");
    assert!(n.h.manager.plugins().status().is_empty());
    n.shutdown().await;
}

/// `GET /api/plugins/{name}/icon` on the operator router: status, headers, body.
async fn icon_of(n: &Node, name: &str, headers: &[(&str, &str)]) -> Answer {
    let mut b = Request::builder()
        .uri(format!("/api/plugins/{name}/icon"))
        .header("host", "127.0.0.1:7420");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let res =
        n.h.operator
            .clone()
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

const FAVICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";

#[tokio::test]
async fn a_pages_favicon_is_served_sandboxed_from_the_interfaces_origin() {
    let n = node("pinwheel", true, "pages", vec![]).await;
    let ui = install::build_dir(&n.state, "pinwheel", "1.0.0", support::plugin::DIGEST).join("ui");

    // No <link rel="icon">: no icon, and the list says so.
    let (_, list) = call(&n.h.operator, "GET", "/api/plugins", None).await;
    let row = |list: &Value| {
        list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "pinwheel")
            .cloned()
            .unwrap()
    };
    assert_eq!(row(&list)["active"]["icon"], false);
    assert_eq!(icon_of(&n, "pinwheel", &[]).await.status, 404);

    std::fs::write(
        ui.join("index.html"),
        format!("<!doctype html><link rel=\"icon\" href=\"./fav.svg\">{INDEX}"),
    )
    .unwrap();
    std::fs::write(ui.join("fav.svg"), FAVICON).unwrap();
    let (_, list) = call(&n.h.operator, "GET", "/api/plugins", None).await;
    assert_eq!(row(&list)["active"]["icon"], true);

    let a = icon_of(&n, "pinwheel", &[]).await;
    assert_eq!(a.status, 200);
    assert_eq!(String::from_utf8_lossy(&a.body), FAVICON);
    assert_eq!(a.headers["content-type"], "image/svg+xml");
    assert_eq!(a.headers["x-content-type-options"], "nosniff");
    let csp: Vec<_> = a
        .headers
        .get_all("content-security-policy")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert!(csp.iter().any(|v| v == "sandbox"), "{csp:?}");
    let etag = a.headers["etag"].to_str().unwrap().to_string();
    assert_eq!(etag, format!("\"{}\"", support::plugin::DIGEST));

    // The same build again: not modified.
    let again = icon_of(&n, "pinwheel", &[("if-none-match", &etag)]).await;
    assert_eq!(again.status, 304);
    assert!(again.body.is_empty());

    // Too big, or a link out of ui/: no icon.
    std::fs::write(ui.join("fav.svg"), " ".repeat(256 * 1024 + 1)).unwrap();
    assert_eq!(icon_of(&n, "pinwheel", &[]).await.status, 404);
    std::fs::write(
        ui.join("index.html"),
        "<link rel=\"icon\" href=\"../tracon-plugin.toml\">",
    )
    .unwrap();
    assert_eq!(icon_of(&n, "pinwheel", &[]).await.status, 404);

    // A plugin that is not installed has none.
    assert_eq!(icon_of(&n, "nobody", &[]).await.status, 404);
}
