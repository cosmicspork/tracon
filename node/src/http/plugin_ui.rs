//! Plugin UIs (plan Decision 5): each plugin whose manifest has `[ui]` is
//! served on the node's own origin, under `/plugin-ui/t/<token>/...`, so its
//! pages open wherever the interface does: on the node's machine, from the
//! phone, from another machine through the node's sign-in.
//!
//! A page is not given the interface's origin. Every answer under the prefix
//! carries a CSP `sandbox` without `allow-same-origin`, so the page runs in an
//! opaque origin whatever frames it: it cannot read the node's cookie or
//! storage, and the guard refuses an opaque origin (`Origin: null`) on every
//! other route, so it cannot call the operator API either. The browser sends
//! its own requests back here as cross-origin ones, so these answers carry
//! CORS for the opaque origin (`Access-Control-Allow-Origin: null`), and a
//! change is taken only from such a page.
//!
//! The node serves the files under the build's `ui/` itself, from the
//! installed archive, and forwards whatever the pages ask of `api/...` to
//! the plugin's instance for the channel, as the operator's request with a
//! signed caller context ([`crate::mcp::Tools::ui_for_operator`]).
//!
//! Nothing is served without a capability token in the path, minted by the
//! operator API (`POST /api/plugins/{name}/ui`) for one plugin and channel,
//! held in memory only, and forgotten after an hour unused. Opening the page
//! itself (a navigation) also needs the operator's sign-in, as every route
//! does (`auth::guard`); what the page then loads and asks needs the token
//! only, since an opaque origin carries no cookie.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use base64::Engine;
use parking_lot::Mutex;
use rand::RngCore;

use super::api::{ApiError, AppState};
use crate::{
    config::Config,
    corpus::html::normalize_path,
    mcp::{CallContext, OperatorCallError, UiRequest},
    plugin::install,
    store::now_ms,
};

const IDLE_TTL: Duration = Duration::from_secs(60 * 60);

/// Where plugin pages are served on the node's origin.
pub const PREFIX: &str = "/plugin-ui";

/// What a plugin's pages may do: load what the node serves, and talk to it
/// (the guard keeps everything but this prefix closed to them). No inline
/// script, no plugins, no form posts elsewhere, and no frames but a `blob:`
/// the page made itself (hoja previews a PDF it rendered that way). The
/// `sandbox` gives the page an opaque origin, never the interface's, with
/// the same allowances the interface frames it with; only the interface may
/// frame it.
pub const PLUGIN_UI_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; media-src 'self' data: blob:; worker-src 'self' blob:; frame-src blob:; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'; sandbox allow-scripts allow-forms allow-downloads allow-modals";

/// The directives [`csp_for`] adds the page's own origin to, beside
/// `'self'`. In a sandboxed document WebKit matches `'self'` against the
/// document's opaque origin, so there it matches nothing and every `api/...`
/// fetch is refused (#1386); Chromium matches it against the response's URL.
/// Naming the origin works in both. `style-src` is among them: framed by the
/// interface, WebKitGTK refuses the page's own stylesheet under `'self'`.
const ORIGIN_DIRECTIVES: &[&str] = &[
    "default-src",
    "script-src",
    "style-src",
    "connect-src",
    "img-src",
    "font-src",
    "media-src",
    "worker-src",
];

/// The page's CSP for a response reached at `origin` (scheme, host and
/// port, as the browser reached the node): [`PLUGIN_UI_CSP`] with `origin`
/// beside `'self'` in each fetch directive. `None`, or an origin that is not
/// a plain `http(s)://host[:port]`, gives the constant as it is.
pub fn csp_for(origin: Option<&str>) -> String {
    let Some(origin) = origin.filter(|o| plain_origin(o)) else {
        return PLUGIN_UI_CSP.to_string();
    };
    PLUGIN_UI_CSP
        .split("; ")
        .map(|directive| match directive.split_once(' ') {
            Some((name, _)) if ORIGIN_DIRECTIVES.contains(&name) => {
                format!("{directive} {origin}")
            }
            _ => directive.to_string(),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether `origin` is `http://` or `https://` and a host (with a port, or
/// a bracketed IPv6 address) and nothing else, so it cannot add a source or
/// a directive to the policy.
fn plain_origin(origin: &str) -> bool {
    let Some(host) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
    else {
        return false;
    };
    !host.is_empty()
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

/// The origin the browser reached the node at: the request's `Host`, over
/// `https` when a TLS proxy in front says so (`X-Forwarded-Proto`, or
/// `Forwarded: proto=https`), else `http`. A forged `Host` only loosens the
/// policy of the answer sent to whoever forged it.
pub fn request_origin(headers: &axum::http::HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let https = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
        || headers
            .get("forwarded")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split([';', ','])
                    .any(|part| part.trim().eq_ignore_ascii_case("proto=https"))
            });
    let scheme = if https { "https" } else { "http" };
    Some(format!("{scheme}://{host}"))
}

/// The origin a plugin's page has: opaque, which a browser names `null`.
const PAGE_ORIGIN: &str = "null";

/// The largest request a plugin's page may send its API: room for a file a
/// page uploads whole, and half the largest answer.
pub const BODY_MAX: usize = 16 * 1024 * 1024;

/// The request headers passed on to the plugin. Never a cookie, an
/// `Origin` or a `Referer`: the caller context says who is asking.
const PASSED_HEADERS: &[&str] = &["content-type", "accept", "if-match", "if-none-match"];

/// Whether a page's request passes `name` on to the plugin.
pub fn passed_header(name: &str) -> bool {
    PASSED_HEADERS.contains(&name.to_ascii_lowercase().as_str())
}

/// What a page is told when its plugin could not be asked.
pub fn refusal_status(error: &OperatorCallError) -> u16 {
    use OperatorCallError as E;
    match error {
        E::NotInstalled { .. } => 404,
        E::Request(_) => 422,
        E::NotOffered(_) | E::Denied(_) | E::Asked(_) => 403,
        E::Unavailable | E::Unreachable(_) => 503,
        E::Tool(_) => 502,
    }
}

/// What a token opens: one plugin's UI, for one channel's instance.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UiBinding {
    pub plugin: String,
    pub channel: String,
    /// The node that owns the plugin's data on the channel, when this node
    /// holds only a read copy and the page's `api/...` requests are made
    /// there (`crate::plugin_pages`, #1394). None: this node's instance.
    pub relay: Option<String>,
}

#[derive(Debug)]
struct TokenEntry {
    binding: UiBinding,
    last_used: Instant,
    /// A relayed request found the owner unreachable since the page opened.
    dropped: bool,
}

/// The node's plugin UI tokens.
#[derive(Default)]
pub struct PluginUis {
    tokens: Mutex<HashMap<String, TokenEntry>>,
}

impl PluginUis {
    /// A fresh 256-bit token for `binding`, and when it lapses if unused.
    pub fn mint(&self, binding: UiBinding) -> (String, i64) {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let now = Instant::now();
        let mut entries = self.tokens.lock();
        entries.retain(|_, entry| now.duration_since(entry.last_used) < IDLE_TTL);
        entries.insert(
            token.clone(),
            TokenEntry {
                binding,
                last_used: now,
                dropped: false,
            },
        );
        (token, now_ms() + IDLE_TTL.as_millis() as i64)
    }

    /// What `token` opens, while it has not lapsed; using it keeps it.
    pub fn lookup(&self, token: &str) -> Option<UiBinding> {
        let now = Instant::now();
        let mut entries = self.tokens.lock();
        let entry = entries.get_mut(token)?;
        if now.duration_since(entry.last_used) >= IDLE_TTL {
            entries.remove(token);
            return None;
        }
        entry.last_used = now;
        Some(entry.binding.clone())
    }

    /// A relayed request under `token` could not reach the owner.
    pub fn mark_dropped(&self, token: &str) {
        if let Some(entry) = self.tokens.lock().get_mut(token) {
            entry.dropped = true;
        }
    }

    /// How the page `token` opened stands: its binding, and whether the
    /// owner it relays to dropped. None once it lapsed. Not a use.
    pub fn standing(&self, token: &str) -> Option<(UiBinding, bool)> {
        let entries = self.tokens.lock();
        let entry = entries.get(token)?;
        (entry.last_used.elapsed() < IDLE_TTL).then(|| (entry.binding.clone(), entry.dropped))
    }

    /// Forget `plugin`'s tokens: it was removed.
    pub fn stop(&self, plugin: &str) {
        self.tokens.lock().retain(|_, e| e.binding.plugin != plugin);
    }
}

/// Whether `path` is a plugin page's, under [`PREFIX`].
pub fn is_page_path(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The routes plugin pages are served on, for the node's own router. They
/// carry their own headers ([`ui_headers`]), not the interface's.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/plugin-ui/t/{token}/", any(serve_entry))
        .route("/plugin-ui/t/{token}/{*path}", any(serve))
        .layer(DefaultBodyLimit::max(BODY_MAX))
        .layer(middleware::from_fn(ui_headers))
}

async fn serve_entry(
    state: State<AppState>,
    Path(token): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    serve(
        state,
        Path((token, String::new())),
        method,
        uri,
        headers,
        body,
    )
    .await
}

async fn serve(
    State(state): State<AppState>,
    Path((token, path)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(binding) = state.manager.plugin_uis().lookup(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // A page's request that is not a plain one is asked about first; the
    // answer is the CORS headers, which `ui_headers` adds to every answer.
    if method == Method::OPTIONS {
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == "api" || path.starts_with("api/") {
        return proxy(&state, &binding, &token, method, &uri, &headers, body).await;
    }
    if !matches!(method, Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    static_file(&state, &binding.plugin, &path, method == Method::HEAD).await
}

/// A file of the active build's `ui/`, or its entry for the bare prefix.
async fn static_file(state: &AppState, plugin: &str, path: &str, head: bool) -> Response {
    let build = state
        .store()
        .plugin_get(plugin)
        .ok()
        .flatten()
        .filter(|r| r.state != crate::store::plugins::REMOVED)
        .and_then(|r| r.active);
    let Some((build, ui)) = build.and_then(|b| {
        let ui = b.manifest.ui.clone()?;
        Some((b, ui))
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let relative = match path {
        "" => ui.entry.trim_start_matches("ui/").to_string(),
        other => match normalize_path(other) {
            Ok(p) => p,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let root =
        install::build_dir(&Config::state_dir(), plugin, &build.version, &build.digest).join("ui");
    let file = root.join(&relative);
    // A plain file of the tree, and nothing a link leads out of it to.
    let inside = match (
        tokio::fs::canonicalize(&root).await,
        tokio::fs::canonicalize(&file).await,
    ) {
        (Ok(root), Ok(file)) => file.starts_with(root),
        _ => false,
    };
    let plain = tokio::fs::symlink_metadata(&file)
        .await
        .is_ok_and(|m| m.is_file());
    if !inside || !plain {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(bytes) = tokio::fs::read(&file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let media = mime_guess::from_path(&relative).first_or_octet_stream();
    let media = match (media.type_(), media.subtype().as_str()) {
        (mime_guess::mime::TEXT, _) | (_, "javascript") => format!("{media}; charset=utf-8"),
        _ => media.to_string(),
    };
    let body = if head { Vec::new() } else { bytes };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, media)
        .body(axum::body::Body::from(body))
        .unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
}

/// Forward a request for `api/...` to the plugin as the operator's.
#[allow(clippy::too_many_arguments)]
async fn proxy(
    state: &AppState,
    binding: &UiBinding,
    token: &str,
    method: Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Bytes,
) -> Response {
    if !matches!(method, Method::GET | Method::HEAD) {
        let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        if origin != Some(PAGE_ORIGIN) {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "a change to a plugin is taken only from its own pages",
            )
            .into_response();
        }
    }
    // The path as sent, still percent-encoded, after `/plugin-ui/t/<token>`.
    let raw = uri.path();
    let Some(path) = raw.strip_prefix(&format!("{PREFIX}/t/{token}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_string(),
    };
    let passed = PASSED_HEADERS
        .iter()
        .filter_map(|name| {
            let value = headers.get(*name)?.to_str().ok()?;
            Some((name.to_string(), value.to_string()))
        })
        .collect();
    let request = UiRequest {
        method,
        path,
        headers: passed,
        body,
    };
    if let Some(owner) = &binding.relay {
        return relayed(state, binding, token, owner, request).await;
    }
    let ctx = CallContext::operator(
        format!("/plugins/{}/ui", binding.plugin),
        &binding.channel,
        &state.node_id,
    );
    match state
        .tools
        .ui_for_operator(&ctx, &binding.plugin, request)
        .await
    {
        Ok(answer) => {
            let mut response = Response::builder()
                .status(StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY));
            for (name, value) in &answer.headers {
                response = response.header(name.as_str(), value.as_str());
            }
            response
                .body(axum::body::Body::from(answer.body))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(error) => {
            let status =
                StatusCode::from_u16(refusal_status(&error)).unwrap_or(StatusCode::BAD_GATEWAY);
            ApiError::new(status, error.to_string()).into_response()
        }
    }
}

/// A page's API request made on the owner of the plugin's data (#1394).
/// An owner that cannot be reached is answered 503 with the kind the
/// interface recognises, and the token remembers it.
async fn relayed(
    state: &AppState,
    binding: &UiBinding,
    token: &str,
    owner: &str,
    request: UiRequest,
) -> Response {
    let unreachable = |why: String| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "error": {
                    "code": 503,
                    "kind": crate::plugin_pages::OWNER_UNREACHABLE,
                    "message": why,
                },
            })),
        )
            .into_response()
    };
    let Some(mesh) = state.manager.mesh() else {
        state.manager.plugin_uis().mark_dropped(token);
        return unreachable("this node is not connected to the mesh".into());
    };
    match crate::plugin_pages::relay(mesh, &binding.plugin, &binding.channel, owner, request).await
    {
        Ok(answer) => {
            let mut response = Response::builder()
                .status(StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY));
            for (name, value) in &answer.headers {
                response = response.header(name.as_str(), value.as_str());
            }
            response
                .body(axum::body::Body::from(answer.body))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Err(crate::plugin_pages::NotRelayed::TooLarge(bytes)) => ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            crate::plugin_pages::NotRelayed::TooLarge(bytes).to_string(),
        )
        .into_response(),
        Err(why) => {
            state.manager.plugin_uis().mark_dropped(token);
            unreachable(why.to_string())
        }
    }
}

async fn ui_headers(request: Request, next: Next) -> Response {
    let csp = csp_for(request_origin(request.headers()).as_deref());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.remove(header::SET_COOKIE);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    // The page's opaque origin is not the node's: its scripts, styles and
    // images are cross-origin loads, and its API calls cross-origin requests.
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("cross-origin"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static(PAGE_ORIGIN),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, HEAD, POST, PUT, PATCH, DELETE"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type, accept, if-match, if-none-match"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("content-disposition, etag"),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("origin"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&csp).unwrap_or(HeaderValue::from_static(PLUGIN_UI_CSP)),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(plugin: &str) -> UiBinding {
        UiBinding {
            plugin: plugin.into(),
            channel: "personal".into(),
            relay: None,
        }
    }

    #[test]
    fn a_relayed_pages_token_remembers_its_owner_dropping() {
        let uis = PluginUis::default();
        let (token, _) = uis.mint(UiBinding {
            relay: Some("b".repeat(64)),
            ..binding("hora")
        });
        let (held, dropped) = uis.standing(&token).unwrap();
        assert_eq!(held.relay, Some("b".repeat(64)));
        assert!(!dropped);
        uis.mark_dropped(&token);
        assert!(uis.standing(&token).unwrap().1);
        assert!(uis.standing("nope").is_none());
    }

    #[test]
    fn tokens_are_256_bit_url_safe_capabilities_bound_to_a_plugin_and_channel() {
        let uis = PluginUis::default();
        let (token, expires_ms) = uis.mint(binding("hoja"));
        assert_eq!(
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(&token)
                .unwrap()
                .len(),
            32
        );
        assert!(expires_ms > now_ms());
        assert_eq!(uis.lookup(&token), Some(binding("hoja")));
        assert_eq!(uis.lookup("not-a-token"), None);
        let (other, _) = uis.mint(binding("workboard"));
        assert_ne!(token, other);
        // Stopping a plugin's UI forgets its tokens, and only its own.
        uis.stop("hoja");
        assert_eq!(uis.lookup(&token), None);
        assert_eq!(uis.lookup(&other), Some(binding("workboard")));
    }

    #[test]
    fn the_csp_lets_a_page_talk_to_its_own_origin_and_nothing_else() {
        let directives: HashMap<&str, &str> = PLUGIN_UI_CSP
            .split(';')
            .filter_map(|d| d.trim().split_once(' '))
            .collect();
        assert_eq!(directives["connect-src"], "'self'");
        assert_eq!(directives["script-src"], "'self'");
        assert_eq!(directives["default-src"], "'self'");
        assert_eq!(directives["frame-src"], "blob:");
        assert_eq!(directives["object-src"], "'none'");
        assert_eq!(directives["form-action"], "'self'");
        assert!(!PLUGIN_UI_CSP.contains("unsafe-eval"));
        assert!(!directives["script-src"].contains("unsafe-inline"));
        // Served on the interface's origin, a page must never have it: the
        // sandbox makes its origin opaque, and only the interface frames it.
        assert_eq!(
            directives["sandbox"],
            "allow-scripts allow-forms allow-downloads allow-modals"
        );
        assert!(!directives["sandbox"].contains("allow-same-origin"));
        assert!(!directives["sandbox"].contains("allow-top-navigation"));
        assert!(!directives["sandbox"].contains("allow-popups"));
        assert_eq!(directives["frame-ancestors"], "'self'");
    }

    fn directives(csp: &str) -> HashMap<String, String> {
        csp.split(';')
            .filter_map(|d| d.trim().split_once(' '))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Each fetch directive names the page's origin beside `'self'`, for
    /// loopback http and for an https host a proxy forwarded (#1386); the
    /// sandbox and who may frame the page stay as they were.
    #[test]
    fn the_csp_names_the_origin_the_page_was_reached_at() {
        let mut loopback = axum::http::HeaderMap::new();
        loopback.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7420"));
        let origin = request_origin(&loopback).unwrap();
        assert_eq!(origin, "http://127.0.0.1:7420");
        let csp = directives(&csp_for(Some(&origin)));
        assert_eq!(csp["connect-src"], "'self' http://127.0.0.1:7420");
        assert_eq!(csp["script-src"], "'self' http://127.0.0.1:7420");
        assert_eq!(csp["img-src"], "'self' data: blob: http://127.0.0.1:7420");
        assert_eq!(csp["worker-src"], "'self' blob: http://127.0.0.1:7420");
        assert_eq!(csp["frame-ancestors"], "'self'");
        assert_eq!(
            csp["style-src"],
            "'self' 'unsafe-inline' http://127.0.0.1:7420"
        );
        assert!(csp["sandbox"].starts_with("allow-scripts"));
        assert!(!csp["sandbox"].contains("allow-same-origin"));

        let mut forwarded = axum::http::HeaderMap::new();
        forwarded.insert(header::HOST, HeaderValue::from_static("tracon.example"));
        forwarded.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        let origin = request_origin(&forwarded).unwrap();
        assert_eq!(origin, "https://tracon.example");
        let csp = directives(&csp_for(Some(&origin)));
        assert_eq!(csp["connect-src"], "'self' https://tracon.example");
        assert_eq!(csp["default-src"], "'self' https://tracon.example");

        let mut rfc = axum::http::HeaderMap::new();
        rfc.insert(header::HOST, HeaderValue::from_static("[::1]:7420"));
        rfc.insert(
            "forwarded",
            HeaderValue::from_static("for=1.2.3.4;proto=https"),
        );
        assert_eq!(request_origin(&rfc).unwrap(), "https://[::1]:7420");
    }

    /// A `Host` that would add a source or a directive is not named.
    #[test]
    fn an_odd_host_leaves_the_constant_policy() {
        for host in ["a b", "a;script-src *", "*", "a/b", "'unsafe-eval'"] {
            let origin = format!("http://{host}");
            assert_eq!(csp_for(Some(&origin)), PLUGIN_UI_CSP, "{host}");
        }
        assert_eq!(csp_for(None), PLUGIN_UI_CSP);
        assert_eq!(csp_for(Some("ftp://a")), PLUGIN_UI_CSP);
    }

    #[test]
    fn only_the_prefix_is_a_pages_path() {
        assert!(is_page_path("/plugin-ui"));
        assert!(is_page_path("/plugin-ui/t/abc/index.html"));
        assert!(!is_page_path("/plugin-uis"));
        assert!(!is_page_path("/plugins/hoja"));
        assert!(!is_page_path("/api/plugin-ui/t/abc/"));
    }
}
