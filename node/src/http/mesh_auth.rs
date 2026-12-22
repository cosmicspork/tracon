//! One sign-in for the mesh (#1298): the operator signs in at home, and
//! home vouches for them to every other node.
//!
//! A browser with no session on a node is offered home's sign-in
//! ([`home_sign_in_url`], in `GET /api/admin/access`). At home, a signed-in
//! operator opening `/auth/mesh/sign-in?target=<node>` is shown a button
//! that posts a [`OperatorAssertion`] for that node, signed by the operator
//! key, to the node's own public origin as its hello named it
//! (`/auth/mesh/accept`). The node checks it against the operator key it
//! pins, spends its nonce, and gives the browser its own cookie. Nothing
//! here holds a passkey, and the node never takes home's word without the
//! operator key's signature.
//!
//! An admin action on a node is confirmed the same way (`Purpose::Admin`):
//! where the node knows its home, the step-up refusal also names
//! [`home_confirm_url`]. The browser opens it in a window of its own, the
//! operator confirms there with a passkey enrolled at home
//! (`POST /api/auth/mesh/confirm`), and home's window hands the assertion
//! back to the node's (`postMessage`, to the node's origin only). The node's
//! window sends the request once more with it as its step-up proof
//! ([`HOME_PROOF`]), and the node takes it only for exactly the request it
//! names (`op_hash`).
//!
//! Home is the node whose hello says so and whose public origin it names;
//! where the operator key signs a node list, only a listed node's hello is
//! read at all.

use axum::{
    extract::{Form, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use proto::operator_assertion::{OperatorAssertion, Purpose, MAX_TTL_MS};
use rand::RngCore;
use serde::Deserialize;

use super::{
    api::AppState,
    auth::{self, COOKIE},
};
use crate::store::{now_ms, AuthSessionRow, Store};

/// Where a peer's public origin is kept, by node id, as its hello said.
const ORIGIN_PREFIX: &str = "node_origin:";
/// Which node said in its hello that it is the mesh's home.
pub(crate) const HOME_KEY: &str = "mesh_home";
/// How long an assertion home makes lives: long enough to press a button.
const ASSERTION_TTL_MS: i64 = MAX_TTL_MS;
/// What `delegated_from` starts with for a session home vouched for.
pub const FROM_HOME: &str = "home:";

/// What a step-up proof made at home starts with; base64url JSON of the
/// [`OperatorAssertion`] follows.
pub const HOME_PROOF: &str = "home.";

/// The live sessions at home, by the short id a session it vouched for
/// elsewhere records (`home:<id>`): what home's hello names, so a session
/// that ended at home ends on every node.
pub fn live_home_sessions(store: &Store, now: i64) -> Vec<String> {
    let mut live: Vec<String> = store
        .auth_sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.expires_ms > now)
        .map(|r| r.token_hash.chars().take(16).collect())
        .collect();
    live.sort();
    live.dedup();
    live
}

/// End the sessions home vouched for whose home session has ended: those
/// made before home said, at `said_ms`, which of its sessions are live.
/// A session home vouched for from its own machine (`home:local`) ends
/// only on its own clock.
pub fn end_ended_home_sessions(store: &Store, live: &[String], said_ms: i64) -> usize {
    let mut ended = 0;
    for row in store.auth_sessions().unwrap_or_default() {
        let Some(from) = row
            .delegated_from
            .as_deref()
            .and_then(|d| d.strip_prefix(FROM_HOME))
        else {
            continue;
        };
        if from == "local" || row.created_ms >= said_ms || live.iter().any(|l| l == from) {
            continue;
        }
        if store.auth_session_delete(&row.token_hash).is_ok() {
            ended += 1;
        }
    }
    if ended > 0 {
        tracing::info!(
            ended,
            "sessions home vouched for ended with their home session"
        );
    }
    ended
}

/// What a peer's hello says of where its interface is and whether it is the
/// mesh's home: kept to send a browser there. Home's hello also names its
/// live sessions; a session here it vouched for whose home session is not
/// among them ends ([`end_ended_home_sessions`]). `sent_ms` is when the
/// hello was sent.
pub fn note_hello(store: &Store, node_id: &str, node: &serde_json::Value, sent_ms: i64) {
    let key = format!("{ORIGIN_PREFIX}{node_id}");
    match node["public_origin"].as_str().filter(|o| origin_ok(o)) {
        Some(origin) => {
            if store.kv_get(&key).ok().flatten().as_deref() != Some(origin) {
                let _ = store.kv_put(&key, origin);
            }
        }
        None => {
            let _ = store.kv_delete(&key);
        }
    }
    let held = store.kv_get(HOME_KEY).ok().flatten();
    if node["home"].as_bool() == Some(true) {
        if held.as_deref() != Some(node_id) {
            let _ = store.kv_put(HOME_KEY, node_id);
        }
        if let Some(live) = node["home_sessions"].as_array() {
            let live: Vec<String> = live
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            end_ended_home_sessions(store, &live, sent_ms);
        }
    } else if held.as_deref() == Some(node_id) {
        let _ = store.kv_delete(HOME_KEY);
    }
}

/// An `https:` origin (or `http:` on localhost) with nothing after it.
fn origin_ok(origin: &str) -> bool {
    let Ok(url) = url::Url::parse(origin) else {
        return false;
    };
    let local = url.host_str() == Some("localhost");
    (url.scheme() == "https" || (local && url.scheme() == "http"))
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && !origin.ends_with('/')
}

/// The public origin `node_id`'s hello named.
pub fn origin_of(store: &Store, node_id: &str) -> Option<String> {
    store
        .kv_get(&format!("{ORIGIN_PREFIX}{node_id}"))
        .ok()
        .flatten()
}

/// Where a browser with no session here signs in instead: home's sign-in
/// for this node. `None` on home itself, outside a mesh whose operator key
/// is pinned, or while no home has said where it is.
pub fn home_sign_in_url(s: &AppState) -> Option<String> {
    let origin = home_origin(s)?;
    Some(format!("{origin}/auth/mesh/sign-in?target={}", s.node_id))
}

/// Home's origin, where this node knows its home and pins the operator key.
fn home_origin(s: &AppState) -> Option<String> {
    if s.cfg.mesh.home || crate::repo_records::pinned().is_none() {
        return None;
    }
    let home = s.store().kv_get(HOME_KEY).ok().flatten()?;
    if home == s.node_id || !crate::node_list::admits(s.store(), &home) {
        return None;
    }
    origin_of(s.store(), &home)
}

/// Whether this node can reach its home now: the hub is up and home is
/// there. Without a mesh client nothing says otherwise.
pub fn home_reachable(s: &AppState) -> bool {
    let Some(home) = s.store().kv_get(HOME_KEY).ok().flatten() else {
        return false;
    };
    s.mesh.as_ref().is_none_or(|m| m.peer_reachable(&home))
}

/// Where the operator confirms the admin request `op_hash` on this node
/// with a passkey enrolled at home: home's interface, told what to show.
/// `None` where [`home_sign_in_url`] would be.
pub fn home_confirm_url(
    s: &AppState,
    op_hash: &str,
    action: Option<&str>,
    summary: Option<&str>,
) -> Option<String> {
    home_confirm_url_for(s, &s.node_id, op_hash, action, summary)
}

/// [`home_confirm_url`] for the admin request `op_hash` on `target`, asked
/// from this node's window: on a peer, home hands its word back here, to be
/// carried there (`via`).
pub fn home_confirm_url_for(
    s: &AppState,
    target: &str,
    op_hash: &str,
    action: Option<&str>,
    summary: Option<&str>,
) -> Option<String> {
    let origin = home_origin(s)?;
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("home-confirm", "1")
        .append_pair("target", target)
        .append_pair("op", op_hash);
    if target != s.node_id {
        q.append_pair("via", &s.node_id);
    }
    if let Some(action) = action {
        q.append_pair("action", action);
    }
    if let Some(summary) = summary {
        q.append_pair("summary", summary);
    }
    Some(format!("{origin}/#{}", q.finish()))
}

/// A step-up proof as home's window hands it back: [`HOME_PROOF`] and the
/// assertion.
pub fn home_proof(assertion: &OperatorAssertion) -> String {
    use base64::Engine;
    let json = serde_json::to_vec(assertion).unwrap_or_default();
    format!(
        "{HOME_PROOF}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    )
}

/// The assertion in a step-up proof made at home ([`home_proof`], without
/// its prefix).
pub fn read_home_proof(encoded: &str) -> Result<OperatorAssertion, String> {
    use base64::Engine;
    if encoded.len() > 4096 {
        return Err("home's confirmation is too large".into());
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded.trim())
        .ok()
        .and_then(|b| serde_json::from_slice::<OperatorAssertion>(&b).ok())
        .ok_or_else(|| "home's confirmation is not readable".into())
}

/// Take a step-up proof made at home for the admin request `op_hash` here.
pub fn take_home_proof(s: &AppState, encoded: &str, op_hash: &str) -> Result<(), String> {
    take(s, &read_home_proof(encoded)?, Purpose::Admin, Some(op_hash))
}

/// A proof made at home for the admin request `op_hash` on peer `target`,
/// checked here against the operator key this node pins but not spent:
/// the peer spends it.
pub fn home_proof_for_peer(
    encoded: &str,
    target: &str,
    op_hash: &str,
) -> Result<OperatorAssertion, String> {
    let assertion = read_home_proof(encoded)?;
    let key = crate::repo_records::pinned()
        .ok_or("this node pins no operator key, so it takes no word from home")?;
    assertion
        .check(&key, target, Purpose::Admin, Some(op_hash), now_ms())
        .map_err(|why| format!("home's assertion is refused: {why}"))?;
    Ok(assertion)
}

/// The refusal that sends the operator home to confirm the admin request
/// `op_hash` on peer `target`, for a node that cannot sign the operator's
/// word itself: it does not hold the operator key.
pub fn home_step_up_for_peer(
    s: &AppState,
    target: &str,
    op_hash: &str,
    action: &str,
    summary: Option<&str>,
    message: Option<String>,
) -> super::passkey::Refusal {
    home_step_up_for_peer_with(s, target, op_hash, action, summary, message, true)
}

/// [`home_step_up_for_peer`]; without `delegable`, home is asked to confirm
/// it with its own passkey only, never through a device approval
/// (`own=1` in home's address, #1657).
pub fn home_step_up_for_peer_with(
    s: &AppState,
    target: &str,
    op_hash: &str,
    action: &str,
    summary: Option<&str>,
    message: Option<String>,
    delegable: bool,
) -> super::passkey::Refusal {
    use super::passkey::{clean_text, fit_text, Refusal, MAX_SUMMARY};
    let home =
        home_confirm_url_for(s, target, op_hash, Some(action), summary).map(
            |url| match delegable {
                true => url,
                false => format!("{url}&own=1"),
            },
        );
    let Some(home) = home.filter(|_| home_reachable(s)) else {
        return Refusal::unavailable(
            "no_operator_key",
            if home_sign_in_url(s).is_some() {
                "this node does not hold the operator key, and the mesh's home is unreachable, \
                 so nothing here can vouch for the operator on another node now: do it from a \
                 node that holds the key, or once home is back"
            } else {
                "this node does not hold the operator key, so it cannot vouch for the operator \
                 on another node: do it from a node that holds the key (tracon operator key \
                 share), or from the mesh's home"
            },
        );
    };
    let mut step_up = serde_json::json!({
        "op_hash": op_hash,
        "expires_ms": now_ms() + MAX_TTL_MS,
        "action": clean_text(action, 160),
        "home": home,
    });
    if let Some(summary) = summary {
        step_up["summary"] = serde_json::json!(fit_text(summary, MAX_SUMMARY));
    }
    Refusal::Required {
        message: message.unwrap_or_else(|| "confirm this at home with your passkey".into()),
        step_up,
    }
}

/// The live home session a request carries, as its short id; `local` at
/// home's own machine.
fn home_session(s: &AppState, headers: &HeaderMap, local: bool) -> Option<String> {
    if let Some(secret) = auth::cookie_value(headers, COOKIE) {
        let h = auth::hash(secret);
        if let Ok(Some(_)) = s.store().auth_session_live(&h, now_ms()) {
            return Some(h.chars().take(16).collect());
        }
    }
    local.then(|| "local".to_string())
}

/// Sign `purpose` for `target` as the operator. Home only, and only where
/// the operator key is held.
pub fn mint(
    s: &AppState,
    purpose: Purpose,
    target: &str,
    op_hash: Option<&str>,
    home_session: &str,
) -> Result<OperatorAssertion, String> {
    if !s.cfg.mesh.home {
        return Err("only the mesh's home signs the operator in on other nodes".into());
    }
    let mut raw = [0u8; 16];
    rand::rng().fill_bytes(&mut raw);
    let issued_ms = now_ms();
    let mut assertion = OperatorAssertion {
        purpose,
        target: target.to_ascii_lowercase(),
        nonce: hex::encode(raw),
        issued_ms,
        not_after_ms: issued_ms + ASSERTION_TTL_MS,
        op_hash: op_hash.map(str::to_string),
        home_session: home_session.to_string(),
        sig_hex: String::new(),
    };
    assertion.sig_hex = crate::policy::bundle::sign_as_operator(&assertion.message())
        .map_err(|e| format!("home cannot sign for the operator: {e}"))?;
    Ok(assertion)
}

/// Check an assertion for this node and spend its nonce.
pub fn take(
    s: &AppState,
    assertion: &OperatorAssertion,
    purpose: Purpose,
    op_hash: Option<&str>,
) -> Result<(), String> {
    let key = crate::repo_records::pinned()
        .ok_or("this node pins no operator key, so it takes no word from home")?;
    let now = now_ms();
    assertion
        .check(&key, &s.node_id, purpose, op_hash, now)
        .map_err(|why| format!("home's assertion is refused: {why}"))?;
    let fresh = s
        .store()
        .operator_assertion_spend(
            &assertion.nonce,
            assertion.not_after_ms + proto::operator_assertion::SKEW_MS,
            now,
        )
        .map_err(|e| e.to_string())?;
    if !fresh {
        return Err("home's assertion is refused: it was already used".into());
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct SignInQuery {
    target: String,
}

fn node_id_ok(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{t}</title>\
         <style>body{{font:15px/1.5 system-ui,sans-serif;max-width:32rem;margin:15vh auto;padding:0 16px;color:#222;background:#fafafa}}\
         @media (prefers-color-scheme: dark){{body{{color:#ddd;background:#161616}}}}\
         button{{font:inherit;padding:.5rem 1rem;border-radius:6px;border:1px solid #888;cursor:pointer}}\
         code{{font-size:13px}}</style></head><body><h1 style=\"font-size:1.2rem\">{t}</h1>{body}</body></html>",
        t = escape(title)
    );
    let mut response = Html(html).into_response();
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action https: http://localhost:*; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// `GET /auth/mesh/sign-in?target=<node>`, at home: sign the operator in on
/// another node of the mesh. Without a session here, the operator signs in
/// here first and comes back.
pub async fn sign_in(
    State(s): State<AppState>,
    auth::Local(local): auth::Local,
    headers: HeaderMap,
    Query(q): Query<SignInQuery>,
) -> Response {
    let target = q.target.trim().to_ascii_lowercase();
    if !node_id_ok(&target) {
        return (StatusCode::BAD_REQUEST, "target must be a node id").into_response();
    }
    if !s.cfg.mesh.home {
        return page(
            "This node is not the mesh's home",
            "<p>Sign in to other nodes from the mesh's home node.</p>",
        )
        .with_status(StatusCode::CONFLICT);
    }
    let Some(session) = home_session(&s, &headers, local) else {
        let next = format!("/auth/mesh/sign-in?target={target}");
        let encoded: String = url::form_urlencoded::byte_serialize(next.as_bytes()).collect();
        return Redirect::to(&format!("/?next={encoded}")).into_response();
    };
    let known = s.store().get_node(&target).ok().flatten();
    let Some(node) = known.filter(|_| crate::node_list::admits(s.store(), &target)) else {
        return page(
            "No such node in this mesh",
            "<p>Home knows no member of the mesh by that id.</p>",
        )
        .with_status(StatusCode::NOT_FOUND);
    };
    let Some(origin) = origin_of(s.store(), &target) else {
        return page(
            "Home does not know where that node is",
            "<p>The node has not said where its interface is. Set <code>[auth] public_origin</code> in its <code>node.toml</code>, restart it, and try again once it has said hello.</p>",
        )
        .with_status(StatusCode::CONFLICT);
    };
    let assertion = match mint(&s, Purpose::SignIn, &target, None, &session) {
        Ok(a) => a,
        Err(error) => {
            return page(
                "Home cannot sign you in there",
                &format!("<p>{}</p>", escape(&error)),
            )
            .with_status(StatusCode::CONFLICT)
        }
    };
    let json = serde_json::to_string(&assertion).unwrap_or_default();
    let name = if node.name.is_empty() {
        &target[..16]
    } else {
        &node.name
    };
    page(
        &format!("Sign in on {name}"),
        &format!(
            "<p>You are signed in at home. Continue to sign in on <b>{n}</b> at <code>{o}</code> as the operator.</p>\
             <form method=\"post\" action=\"{o}/auth/mesh/accept\"><input type=\"hidden\" name=\"assertion\" value=\"{a}\"><button type=\"submit\">Continue to {n}</button></form>\
             <p style=\"opacity:.7;font-size:13px\">This sign-in is good for two minutes, once.</p>",
            n = escape(name),
            o = escape(&origin),
            a = escape(&json),
        ),
    )
}

trait WithStatus {
    fn with_status(self, status: StatusCode) -> Response;
}

impl WithStatus for Response {
    fn with_status(mut self, status: StatusCode) -> Response {
        *self.status_mut() = status;
        self
    }
}

#[derive(Deserialize)]
pub struct AcceptForm {
    assertion: String,
}

/// `POST /auth/mesh/accept`: home's word that the operator signed in there
/// and asked for a session here. Public: the assertion is the credential.
pub async fn accept(
    State(s): State<AppState>,
    auth::Local(local): auth::Local,
    headers: HeaderMap,
    Form(form): Form<AcceptForm>,
) -> Response {
    if form.assertion.len() > 4096 {
        return (StatusCode::PAYLOAD_TOO_LARGE, "assertion too large").into_response();
    }
    let assertion = match serde_json::from_str::<OperatorAssertion>(&form.assertion) {
        Ok(a) => a,
        Err(_) => {
            return page(
                "Sign-in refused",
                "<p>Home's assertion is not readable.</p>",
            )
            .with_status(StatusCode::BAD_REQUEST)
        }
    };
    if let Err(why) = take(&s, &assertion, Purpose::SignIn, None) {
        return page(
            "Sign-in refused",
            &format!("<p>{}</p><p><a href=\"/\">Back</a></p>", escape(&why)),
        )
        .with_status(StatusCode::FORBIDDEN);
    }
    let now = now_ms();
    let store = s.store();
    let _ = store.auth_sessions_purge(now);
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    use base64::Engine;
    let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    let row = AuthSessionRow {
        token_hash: auth::hash(&secret),
        created_ms: now,
        last_seen_ms: now,
        expires_ms: now + auth::DELEGATED_SESSION_TTL_MS,
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.chars().take(200).collect()),
        paired_ms: None,
        delegated_from: Some(format!("{FROM_HOME}{}", assertion.home_session)),
    };
    if let Err(e) = store.auth_session_insert(&row) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let mut response = Redirect::to("/").into_response();
    auth::set_cookie(
        &mut response,
        &secret,
        !local,
        auth::DELEGATED_SESSION_TTL_MS / 1000,
    );
    response
}

#[derive(Deserialize)]
pub struct ConfirmBody {
    target: String,
    op_hash: String,
    /// The node whose window asked, when that is not `target`: home's word
    /// goes back there, to be carried to `target`.
    #[serde(default)]
    via: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    /// What is confirmed is itself a device approval: confirmed with a
    /// passkey here, never through another (`NOT_DELEGABLE`, #1657).
    #[serde(default)]
    own: bool,
}

/// What home's passkey confirms when it confirms `op_hash` on `target`.
fn confirm_op_hash(target: &str, op_hash: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(
        format!("tracon-home-confirm/v1\n{target}\n{op_hash}\n").as_bytes(),
    ))
}

/// `POST /api/auth/mesh/confirm`, at home: confirm the admin request
/// `op_hash` on `target` with a passkey enrolled here, and get home's word
/// for it, signed by the operator key, as the step-up proof the node takes
/// ([`home_proof`]) and the origin to hand it to. What the request is (the
/// action and summary) is the node's account of it, shown as the node's;
/// what is confirmed is only ever that one `op_hash` on that one node.
pub async fn confirm(
    State(s): State<AppState>,
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
) -> Result<axum::Json<serde_json::Value>, super::passkey::Refusal> {
    use super::api::ApiError;
    use super::passkey::{self, clean_text, fit_text, Caller, Refusal, MAX_SUMMARY};
    passkey::json_or_empty(&parts.headers, &body)?;
    let unreadable = |what: &str| {
        Refusal::Api(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            what.to_string(),
        ))
    };
    let b: ConfirmBody = serde_json::from_slice(&body)
        .map_err(|e| unreadable(&format!("the request body does not read: {e}")))?;
    let target = b.target.trim().to_ascii_lowercase();
    if !node_id_ok(&target) {
        return Err(unreadable("target must be a node id"));
    }
    let op = b.op_hash.trim().to_ascii_lowercase();
    if op.len() != 64 || !op.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(unreadable("op_hash must be a hex SHA-256"));
    }
    if !s.cfg.mesh.home {
        return Err(Refusal::Api(ApiError::new(
            StatusCode::CONFLICT,
            "this node is not the mesh's home; confirm at home",
        )));
    }
    let known = s.store().get_node(&target)?;
    let Some(node) = known.filter(|_| crate::node_list::admits(s.store(), &target)) else {
        return Err(Refusal::Api(ApiError::new(
            StatusCode::NOT_FOUND,
            "home knows no member of the mesh by that id",
        )));
    };
    // Where home's word goes back to: the window that asked, on `via` when
    // that is another member, else on `target`.
    let via = match b.via.as_deref().map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if v != target => {
            if !node_id_ok(&v)
                || s.store().get_node(&v)?.is_none()
                || !crate::node_list::admits(s.store(), &v)
            {
                return Err(Refusal::Api(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "home knows no member of the mesh by the id that asked",
                )));
            }
            Some(v)
        }
        _ => None,
    };
    let back_to = via.as_deref().unwrap_or(&target);
    let origin = if back_to == s.node_id {
        s.cfg.public_origin()
    } else {
        origin_of(s.store(), back_to)
    };
    let Some(origin) = origin else {
        return Err(Refusal::Api(ApiError::new(
            StatusCode::CONFLICT,
            "home does not know where that node is: it has not said its public origin",
        )));
    };
    let name = if node.name.is_empty() {
        target[..16].to_string()
    } else {
        clean_text(&node.name, 60)
    };
    let action = format!(
        "On {name}: {}",
        b.action
            .as_deref()
            .map(|a| clean_text(a, 120))
            .unwrap_or_else(|| "an admin action".into())
    );
    let summary = b.summary.as_deref().map(|t| fit_text(t, MAX_SUMMARY - 80));
    let summary = format!(
        "{name} asks home to confirm: {}",
        summary.as_deref().unwrap_or(&action)
    );
    passkey::authorize_op(
        &s,
        &parts,
        || confirm_op_hash(&target, &op),
        &action,
        Some(&summary),
        !b.own,
    )?;
    let session = match passkey::caller(&s, &parts) {
        Caller::Local => "local".to_string(),
        Caller::Session(h) => h.chars().take(16).collect(),
        Caller::Other | Caller::Peer(_) => {
            return Err(Refusal::unavailable(
                "no_session",
                "confirming for another node needs a signed-in browser at home",
            ))
        }
    };
    let assertion = mint(&s, Purpose::Admin, &target, Some(&op), &session)
        .map_err(|e| Refusal::Api(ApiError::new(StatusCode::CONFLICT, e)))?;
    tracing::info!(
        target = %&target[..16],
        op_hash = %op,
        session = %session,
        "home confirmed an admin action on another node"
    );
    Ok(axum::Json(serde_json::json!({
        "proof": home_proof(&assertion),
        "origin": origin,
        "op_hash": op,
        "target": target,
    })))
}
