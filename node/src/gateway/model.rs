//! The model gateway: the harness sends its ordinary provider request to
//! `http://tracon-gw:<forward>/model/<provider>/…` carrying a placeholder key
//! (its session token), and the node swaps in the real credential and forwards
//! over TLS. No interception — the request is the harness's own, so the shape
//! a subscription token demands is preserved. This is the enforcement point for
//! provider bindings and the counting point for usage: every model call passes
//! through here, so cost is measured where it happens rather than reported by
//! the harness.
//!
//! The credential is lent for inference and nothing else. The harness holds a
//! session token rather than the key, so the only provider-account operations
//! it can reach are the ones this gateway agrees to forward: an explicit
//! per-shape allowlist of (method, path), matched on a normalised path, with
//! everything else refused before the credential is attached.

use std::{
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use futures_core::Stream;
use serde_json::{json, Value};

use crate::session::state::event_kind as ek;

use crate::{
    broker::Injection,
    config::{Config, Provider, SHAPE_ANTHROPIC, SHAPE_OPENAI_CODEX},
    http::api::AppState,
    store::{now_ms, UsageRow},
};

/// How long an upstream model stream may go quiet. A reasoning model can think
/// for minutes before its first token, so this bounds silence, never the
/// whole response: a total timeout cuts every long answer mid-stream.
const UPSTREAM_IDLE: Duration = Duration::from_secs(600);
const UPSTREAM_CONNECT: Duration = Duration::from_secs(30);

fn upstream_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| streaming_client(UPSTREAM_CONNECT, UPSTREAM_IDLE))
}

/// The same client with no pool, for the one retry a failed send gets: a
/// second try on the connection that just failed would fail the same way.
fn fresh_upstream_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(UPSTREAM_CONNECT)
            .read_timeout(UPSTREAM_IDLE)
            .pool_max_idle_per_host(0)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Send `req`, and when it fails before any answer for a reason other than a
/// timeout or its own body, send it once more on a fresh connection. Model
/// calls die a few times a session on a corrupted TLS record
/// (`received fatal alert: BadRecordMac`) and recover on the harness's first
/// retry; doing that here keeps a 502 out of the transcript, and the log says
/// whether the fresh connection helped, which tells a stale pooled connection
/// from the path.
async fn send_upstream(
    req: reqwest::RequestBuilder,
    fresh: &reqwest::Client,
    provider: &str,
) -> Result<reqwest::Response, reqwest::Error> {
    let (client, request) = req.build_split();
    let request = request?;
    let again = request.try_clone();
    let error = match client.execute(request).await {
        Ok(response) => return Ok(response),
        Err(error) => error,
    };
    let Some(again) = again.filter(|_| !error.is_timeout() && !error.is_body()) else {
        return Err(error);
    };
    tracing::info!(
        provider,
        error = %error_chain(&error.without_url()),
        "upstream send failed; retrying once on a fresh connection"
    );
    let retried = fresh.execute(again).await;
    match &retried {
        Ok(_) => tracing::info!(provider, "the retry on a fresh connection was answered"),
        Err(_) => tracing::info!(provider, "the retry on a fresh connection failed too"),
    }
    retried
}

fn streaming_client(connect: Duration, idle: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(connect)
        .read_timeout(idle)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// The beta flag Anthropic's subscription tokens are issued under. Verified
/// against a live token on 2026-09-12: necessary but not sufficient — see
/// `CLAUDE_CODE_SYSTEM`.
const ANTHROPIC_OAUTH_BETA: &str = "oauth-2025-04-20";

/// A subscription token is only honoured for requests whose system prompt
/// opens with this sentence; anything else is answered `429
/// rate_limit_error` with the message `Error`, indistinguishable from a real
/// limit. Observed on 2026-09-12 against a live token through this gateway:
/// the same token, same model, same message, 200 with the sentence, 429
/// without it; the user-agent made no difference. A harness that knows it
/// holds an OAuth token prepends this itself; through the gateway the harness
/// believes it holds an API key, so the gateway does it. Only Claude Code is
/// lent a subscription (`adapter::compat`), so this is Claude Code's own
/// sentence restored, never another client made to pass as it.
const CLAUDE_CODE_SYSTEM: &str = "You are Claude Code, Anthropic's official CLI for Claude.";

/// Rewrite an Anthropic Messages body so its system prompt opens with the
/// sentence a subscription token demands. `None` when the body is not a JSON
/// object, has no `messages`, or already opens with it — the body then goes
/// through untouched.
fn shaped_for_subscription(body: &[u8]) -> Option<Vec<u8>> {
    let mut value: Value = serde_json::from_slice(body).ok()?;
    let object = value.as_object_mut()?;
    if !object.contains_key("messages") {
        return None;
    }
    let prefix = json!({ "type": "text", "text": CLAUDE_CODE_SYSTEM });
    let system = match object.remove("system") {
        None | Some(Value::Null) => vec![prefix],
        Some(Value::String(text)) => {
            if text.starts_with(CLAUDE_CODE_SYSTEM) {
                return None;
            }
            vec![prefix, json!({ "type": "text", "text": text })]
        }
        Some(Value::Array(blocks)) => {
            if blocks
                .first()
                .and_then(|block| block["text"].as_str())
                .is_some_and(|text| text.starts_with(CLAUDE_CODE_SYSTEM))
            {
                return None;
            }
            std::iter::once(prefix).chain(blocks).collect()
        }
        Some(other) => vec![prefix, other],
    };
    object.insert("system".into(), Value::Array(system));
    serde_json::to_vec(&value).ok()
}

/// One provider as this session may reach it: where the gateway serves it and
/// which models this node declares under it.
///
/// A harness that reads no base-URL environment variable (tracon-agent reads
/// a providers file) cannot be wired by `env` at all, and one that declares
/// its catalogue rather than probing it needs the model list before it
/// starts. Both come from here, in structured
/// form, rather than from a rendered document read back by string surgery.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderWiring {
    /// The provider's name in this node's configuration, which is also the
    /// name the gateway routes by and the harness's provider id.
    pub name: String,
    /// `anthropic`, `openai`, `openai-codex`: which request shape it is.
    pub shape: String,
    /// The gateway base URL for it, without a version suffix.
    pub base_url: String,
    /// The models this node declares under it. Empty means none were declared
    /// — a harness that probes its own catalogue is unaffected.
    pub models: Vec<crate::config::ModelDecl>,
}

/// What a harness needs to reach the gateway: environment for the providers
/// that honour one (Claude Code reads `ANTHROPIC_BASE_URL`), and the same
/// wiring in structured form for the ones whose entire provider table is a
/// file this node writes (tracon-agent).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wiring {
    pub env: Vec<(String, String)>,
    pub providers: Vec<ProviderWiring>,
    /// The placeholder key every provider entry carries, which is also this
    /// session's token at the gateway.
    pub token: String,
    /// The operator's half of the launch: skills, standing instructions and
    /// agents for this channel.
    ///
    /// It rides here because an adapter stages it with the rest of the
    /// session's files, and because what a manifest may name is bounded by
    /// what this wiring already settled: the provider set is part of the
    /// manifest's digest. Empty is the default and renders nothing, which is
    /// what a probe gets.
    pub manifest: crate::manifest::LaunchManifest,
    /// The node's MCP server for this session, as `LaunchSpec::mcp_servers`
    /// names it. A harness that reads its servers from a configuration file
    /// (Claude Code's `--mcp-config`) renders them here; one that takes them
    /// at launch ignores it.
    pub mcp_servers: Vec<serde_json::Value>,
    /// The workspace's read-only `origin` at the gateway
    /// (`gateway::git::origin_url`), when the session works on a forge
    /// repository the node cloned. The harness's gitconfig names it, with
    /// this wiring's token as the header the gateway knows the session by.
    pub git_origin: Option<String>,
}

impl Wiring {
    /// Whether this entry of `env` carries the session's token.
    fn carries_token(&self, value: &str) -> bool {
        !self.token.is_empty() && value == self.token
    }

    /// The wiring's environment that is safe to show: the base URLs.
    pub fn plain_env(&self) -> Vec<(String, String)> {
        self.env
            .iter()
            .filter(|(_, value)| !self.carries_token(value))
            .cloned()
            .collect()
    }

    /// The wiring's environment that carries the session's token, which
    /// reaches the gateway and the node's MCP server as that session. It
    /// travels as `secret_env`, so it is never in a pod spec or on an argv.
    pub fn secret_env(&self) -> crate::runner::SecretEnv {
        self.env
            .iter()
            .filter(|(_, value)| self.carries_token(value))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }
}

/// The base URL for one provider as the harness sees it.
pub fn base_url(host: &str, port: u16, provider: &str) -> String {
    format!("http://{host}:{port}/model/{provider}")
}

/// The environment variable that carries a provider's placeholder key into
/// the harness, named so the catalogue entry for that provider can point at
/// it and no other: `TRACON_PROVIDER_KEY_OPENAI_CODEX` for `openai-codex`.
pub fn key_env_name(provider: &str) -> String {
    let mut name = String::from("TRACON_PROVIDER_KEY_");
    name.extend(provider.chars().map(|c| {
        if c.is_ascii_alphanumeric() {
            c.to_ascii_uppercase()
        } else {
            '_'
        }
    }));
    name
}

/// Wire the providers `servable` accepts to the gateway with `token` as the
/// placeholder key. The token doubles as the gateway's authentication, so the
/// only secret the harness ever holds is one that names its own session.
///
/// `servable` answers the question the gateway answers again at request time:
/// would this caller's model request for that provider be allowed through?
/// Wiring a provider the gateway would refuse is not merely useless — the
/// harness reads this as its provider list and offers the whole catalogue of
/// everything in it, so an unusable `openai` entry buries the Codex models
/// the node can actually run under fifty-odd OpenAI API ones, several of
/// which are Codex models by name (`openai/gpt-5.3-codex`). A session started
/// on one of those is refused at the gateway, having never been reachable.
pub fn harness_wiring(
    cfg: &Config,
    host: &str,
    token: &str,
    servable: impl Fn(&str, &Provider) -> bool,
    models: impl Fn(&str, &Provider) -> Vec<crate::config::ModelDecl>,
) -> Wiring {
    let mut env = Vec::new();
    let mut wired = Vec::new();
    for (name, provider) in &cfg.providers {
        if !servable(name, provider) {
            continue;
        }
        let base = base_url(host, cfg.gateway.forward_port, name);
        wired.push(ProviderWiring {
            name: name.clone(),
            shape: provider.shape.clone(),
            base_url: base.clone(),
            // What the provider lists, with the declared entries over it
            // (`catalogue::merge`): for a session, its channel's sign-in's.
            models: models(name, provider),
        });
        // Only the Anthropic shape is wired by environment, because only
        // Claude Code reads one. Everything else reaches the gateway through
        // the provider table its adapter writes, from `wired` above.
        if provider.shape == SHAPE_ANTHROPIC {
            env.push(("ANTHROPIC_BASE_URL".to_string(), base));
            env.push(("ANTHROPIC_API_KEY".to_string(), token.to_string()));
        }
        // The same placeholder under a per-provider name: tracon-agent's
        // providers file names the variable each provider's key is in
        // (`key_env`), so an entry names exactly its own.
        env.push((key_env_name(name), token.to_string()));
    }
    Wiring {
        env,
        providers: wired,
        token: token.to_string(),
        manifest: crate::manifest::LaunchManifest::default(),
        mcp_servers: Vec::new(),
        git_origin: None,
    }
}

/// An error and every cause under it, outermost first, as one line. A cause
/// that only repeats the line above it is left out.
fn error_chain(error: &dyn std::error::Error) -> String {
    let mut parts = vec![error.to_string()];
    let mut next = error.source();
    while let Some(cause) = next {
        let text = cause.to_string();
        if parts.last().is_none_or(|last| !last.contains(&text)) {
            parts.push(text);
        }
        next = cause.source();
    }
    parts.join(": ")
}

/// What kind of failure a send was, in words safe to hand the harness: no
/// address, header or message text from the error itself.
fn send_failure_kind(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "could not connect"
    } else if error.is_body() {
        "request body failed"
    } else {
        "connection failed"
    }
}

fn refuse(status: StatusCode, reason: &str) -> Response {
    (
        status,
        axum::Json(json!({ "error": { "type": "tracon_refused", "message": reason } })),
    )
        .into_response()
}

/// Who is calling: a session (with its channel) or the node itself, probing
/// the model catalogue or embedding a channel's corpus.
enum Caller {
    Session {
        id: String,
        channel: String,
    },
    Probe,
    /// The node, embedding for this channel ([`embed_for_channel`]): held to
    /// the channel's provider list, sign-in and daily ceiling as its sessions
    /// are, and counted against it.
    Embed {
        channel: String,
    },
}

/// What only the node itself says about one of its own calls. No request
/// carries any of it, so no harness's token can.
#[derive(Default)]
struct Internal {
    /// The sign-in whose models to list, rather than the probe's own.
    sign_in: Option<String>,
    /// The channel to embed for.
    embed_for: Option<String>,
}

/// One call the gateway forwards: a method, and the path as segments, where
/// `*` stands for one opaque segment (a model id, a response id).
type Route = (&'static str, &'static [&'static str]);

/// The inference surface of an Anthropic-shaped provider: what the Claude
/// adapter sends at `ANTHROPIC_BASE_URL`. Everything else on
/// `api.anthropic.com` — the organization, workspace, invite, API-key and
/// usage-report endpoints a Console key can drive — is refused here, because
/// a session was granted a model, not the account behind it.
const ANTHROPIC_ROUTES: &[Route] = &[
    ("POST", &["v1", "messages"]),
    ("POST", &["v1", "messages", "count_tokens"]),
    ("GET", &["v1", "models"]),
    ("GET", &["v1", "models", "*"]),
];

/// The inference surface of an OpenAI-shaped provider. The harness is wired to
/// `…/model/<name>/v1`, so every path it sends opens with `v1`. Files,
/// fine-tuning, batches, assistants, containers and everything under
/// `/v1/organization` are off it deliberately: each one either spends money
/// outside the metered path or reads the account.
const OPENAI_ROUTES: &[Route] = &[
    ("POST", &["v1", "chat", "completions"]),
    ("POST", &["v1", "responses"]),
    ("GET", &["v1", "responses", "*"]),
    ("POST", &["v1", "embeddings"]),
    ("GET", &["v1", "models"]),
    ("GET", &["v1", "models", "*"]),
];

/// The inference surface of a Codex-shaped provider, whose upstream is the
/// ChatGPT backend rather than the API: the Responses call the Codex client
/// makes, under the prefixes its builds have used, and the catalogue. The rest
/// of `chatgpt.com/backend-api` is the subscriber's account — conversations,
/// settings, billing — and is refused.
const OPENAI_CODEX_ROUTES: &[Route] = &[
    ("POST", &["responses"]),
    ("POST", &["codex", "responses"]),
    ("POST", &["v1", "responses"]),
    ("GET", &["responses", "*"]),
    ("GET", &["codex", "responses", "*"]),
    ("GET", &["models"]),
    ("GET", &["codex", "models"]),
    ("GET", &["v1", "models"]),
];

/// The path the upstream is asked for, given the path the harness sent. The
/// same for every shape but Codex, whose harness speaks the OpenAI surface
/// (`v1/responses`, the only path an `@ai-sdk/openai` client emits) while the
/// ChatGPT backend serves it at `codex/responses` and answers `404 Not Found`
/// for anything under `v1/`. The rewrite lives here, on the gateway, because
/// it is the gateway that knows which upstream it is lending the credential
/// to; the Codex plugin that would have done it in the harness is never armed
/// (finding 9).
fn upstream_tail(shape: &str, allowed: &str) -> String {
    if shape != SHAPE_OPENAI_CODEX {
        return allowed.to_string();
    }
    match allowed.strip_prefix("v1/") {
        Some(rest) => format!("codex/{rest}"),
        None if allowed == "responses" || allowed.starts_with("responses/") => {
            format!("codex/{allowed}")
        }
        None if allowed == "models" => "codex/models".to_string(),
        None => allowed.to_string(),
    }
}

/// The allowlist for a shape. A shape this build does not know is held to the
/// OpenAI surface rather than waved through: an unknown shape is wired as an
/// OpenAI-compatible one (see `harness_wiring`), and fail-closed is the point.
fn routes(shape: &str) -> &'static [Route] {
    match shape {
        SHAPE_ANTHROPIC => ANTHROPIC_ROUTES,
        SHAPE_OPENAI_CODEX => OPENAI_CODEX_ROUTES,
        _ => OPENAI_ROUTES,
    }
}

/// A segment standing in for a model or response id: printable ASCII from a
/// narrow set, so a matched path never needs re-encoding to be forwarded.
pub(crate) fn is_opaque(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        && segment != "."
        && segment != ".."
}

/// Percent-decode one path segment, once. `None` for a truncated or non-hex
/// escape, or bytes that are not UTF-8.
fn decode_segment(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (hi, lo) = (*bytes.get(i + 1)?, *bytes.get(i + 2)?);
            if !hi.is_ascii_hexdigit() || !lo.is_ascii_hexdigit() {
                return None;
            }
            out.push(u8::from_str_radix(&segment[i + 1..i + 3], 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The path to match and forward, from the raw tail of the request path: each
/// segment decoded once, empty and `.` segments dropped, and anything still
/// ambiguous after decoding — `..`, an encoded separator, a second layer of
/// encoding — refused rather than resolved. Matching the decoded form and
/// forwarding that same form is what keeps the two from disagreeing.
pub(crate) fn normalised(raw: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for segment in raw.split('/') {
        let decoded = decode_segment(segment)?;
        match decoded.as_str() {
            "" | "." => continue,
            ".." => return None,
            _ => {}
        }
        if decoded
            .bytes()
            .any(|b| matches!(b, b'/' | b'\\' | b'?' | b'#' | b'%' | 0..=0x20 | 0x7f))
        {
            return None;
        }
        out.push(decoded);
    }
    (!out.is_empty()).then_some(out)
}

/// The narrower surface the node's own calls get. The probe token is not
/// scoped to a channel, so anything it reaches is outside the per-channel
/// provider bindings every session call is held to: it reads the catalogue
/// and nothing else. An embedding call names its channel, and is only that.
fn node_may(caller: &Caller, method: &Method, path: &[String]) -> bool {
    let last = path.last().map(String::as_str);
    match caller {
        Caller::Session { .. } => true,
        Caller::Probe => method == Method::GET && last == Some("models"),
        Caller::Embed { .. } => method == Method::POST && last == Some("embeddings"),
    }
}

/// The part of `/model/<provider>/<tail>` the provider is being asked for,
/// still percent-encoded as it arrived.
fn raw_tail(path: &str) -> Option<&str> {
    path.strip_prefix("/model/")?
        .split_once('/')
        .map(|(_, t)| t)
}

/// The normalised path to forward, or why this call is not one the gateway
/// lends the credential to.
fn allowed_call(
    shape: &str,
    caller: &Caller,
    method: &Method,
    raw_tail: &str,
) -> Result<String, String> {
    let refused = |path: &str| {
        format!("{method} /{path} is not a model call this gateway forwards; the credential is lent for inference only")
    };
    let Some(path) = normalised(raw_tail) else {
        let shown: String = raw_tail.chars().take(120).collect();
        return Err(refused(&shown));
    };
    let allowed = routes(shape).iter().any(|(verb, want)| {
        method.as_str() == *verb
            && want.len() == path.len()
            && want.iter().zip(&path).all(|(want, got)| {
                if *want == "*" {
                    is_opaque(got)
                } else {
                    want == got
                }
            })
    });
    let joined = path.join("/");
    if !allowed {
        return Err(refused(&joined));
    }
    if !node_may(caller, method, &path) {
        return Err(format!(
            "{method} /{joined} is not a call the node's own token may make; it may list models"
        ));
    }
    Ok(joined)
}

/// `ANY /model/{provider}/{*rest}`.
pub async fn handle(
    State(s): State<AppState>,
    Path((provider, rest)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let internal = Internal::default();
    serve(s, provider, rest, method, uri, headers, body, internal).await
}

/// The node's own embedding call for `channel`: `body` to `provider`'s
/// `/v1/embeddings`, answered as its status and body. The channel's provider
/// list, sign-in and daily ceiling decide it as they do a session's call,
/// and its usage is the channel's.
pub async fn embed_for_channel(
    s: AppState,
    provider: String,
    channel: String,
    body: Vec<u8>,
) -> Result<(u16, Vec<u8>), String> {
    let rest = "v1/embeddings".to_string();
    let uri: Uri = format!("/model/{provider}/{rest}")
        .parse()
        .map_err(|e| format!("bad embeddings path: {e}"))?;
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    let internal = Internal {
        embed_for: Some(channel),
        ..Default::default()
    };
    let body = Bytes::from(body);
    let response = serve(
        s,
        provider,
        rest,
        Method::POST,
        uri,
        headers,
        body,
        internal,
    )
    .await;
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 256 << 20)
        .await
        .map_err(|e| format!("could not read the embeddings: {e}"))?;
    Ok((status, body.to_vec()))
}

/// [`handle`], for the node's own listing of one sign-in's models: the probe
/// token's call, with the credential `sign_in` names injected rather than
/// the provider's probe sign-in. Only the node calls this; nothing a
/// harness's token can say reaches `sign_in`.
pub async fn handle_for_sign_in(
    s: AppState,
    provider: String,
    rest: String,
    uri: Uri,
    headers: HeaderMap,
    sign_in: String,
) -> Response {
    serve(
        s,
        provider,
        rest,
        Method::GET,
        uri,
        headers,
        Bytes::new(),
        Internal {
            sign_in: Some(sign_in),
            ..Default::default()
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn serve(
    s: AppState,
    provider: String,
    _rest: String,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    internal: Internal,
) -> Response {
    let presented = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .map(str::to_string)
        })
        .unwrap_or_default();
    let caller = if let Some(channel) = internal.embed_for {
        Caller::Embed { channel }
    } else if s.manager.is_probe_token(&presented) {
        Caller::Probe
    } else if let Some((id, channel)) = s.manager.session_for_token(&presented).await {
        Caller::Session { id, channel }
    } else {
        // What arrived, never what it said: enough to tell a harness that sent
        // no credential from one whose session the node no longer holds.
        let live_sessions = s.manager.live_token_count().await;
        tracing::warn!(
            provider,
            method = %method,
            x_api_key = headers.contains_key("x-api-key"),
            bearer = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("Bearer ")),
            presented_len = presented.len(),
            live_sessions,
            "model call refused: no live session holds the presented credential"
        );
        return refuse(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let Some(p) = s.cfg.providers.get(&provider).cloned() else {
        return refuse(
            StatusCode::NOT_FOUND,
            &format!("no provider named {provider} on this node"),
        );
    };

    let (session_id, channel) = match &caller {
        Caller::Session { id, channel } => (Some(id.clone()), Some(channel.clone())),
        Caller::Probe => (None, None),
        Caller::Embed { channel } => (None, Some(channel.clone())),
    };
    // What the credential is lent for. Matched on the raw path rather than
    // axum's decoded capture, which has already lost the difference between a
    // separator the caller sent and one it encoded.
    let Some(raw_tail) = raw_tail(uri.path()) else {
        return refuse(StatusCode::NOT_FOUND, "not a model path");
    };
    let rest = match allowed_call(&p.shape, &caller, &method, raw_tail) {
        Ok(path) => path,
        Err(reason) => {
            tracing::warn!(provider, channel = ?channel, method = %method, %reason, "model call refused: off the gateway's allowlist");
            if let Some(session_id) = &session_id {
                note_refusal(&s, session_id, &provider, &method, &reason);
            }
            return refuse(StatusCode::FORBIDDEN, &reason);
        }
    };
    // The upstream must also pass the egress allowlist: the gateway cannot be
    // a wider hole than CONNECT was.
    let upstream_host = reqwest::Url::parse(&p.upstream)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    let allowed = super::proxy::Allowlist::new(&s.cfg.gateway.allow_hosts)
        .map(|a| a.allows(&upstream_host))
        .unwrap_or(false);
    if !allowed {
        return refuse(
            StatusCode::FORBIDDEN,
            &format!("upstream {upstream_host} is not on the egress allowlist"),
        );
    }

    // The ceiling, enforced where the spending happens. The harness sees the
    // error and the turn fails; the session stays for the operator to decide.
    if let Some(ch) = &channel {
        let bindings = s.manager.bindings(ch);
        let ceiling = crate::metrics::ceiling(s.manager.store(), &bindings, ch);
        if ceiling.at() {
            let told = |sid| {
                s.manager
                    .store()
                    .has_event(sid, ek::CEILING)
                    .unwrap_or(true)
            };
            if let Some(sid) = session_id.as_deref().filter(|sid| !told(sid)) {
                s.manager.record_event(
                    sid,
                    ek::CEILING,
                    json!({ "channel": ch, "usage_today": ceiling.usage_today, "ceiling": ceiling.ceiling }),
                );
            }
            return refuse(
                StatusCode::TOO_MANY_REQUESTS,
                &format!("channel {ch} is at its daily ceiling: {}", ceiling.reason()),
            );
        }
    }
    // The session's budget, here as well as at turn end: the supervisor
    // charges a turn only when it settles, so a turn that never ends on its
    // own would otherwise spend past its budget for as long as it runs.
    if let Some(sid) = &session_id {
        if let Some(reason) = over_budget(&s, sid) {
            note_refusal(&s, sid, &provider, &method, &reason);
            return refuse(StatusCode::TOO_MANY_REQUESTS, &reason);
        }
    }
    // A named sign-in is the probe's alone.
    let sign_in = internal.sign_in.filter(|_| matches!(caller, Caller::Probe));
    let injection = match decide(&s, &provider, &p, channel.as_deref(), sign_in.as_deref()) {
        Ok(i) => i,
        Err(reason) => {
            tracing::warn!(provider, channel = ?channel, %reason, "model request refused");
            return refuse(StatusCode::FORBIDDEN, &reason);
        }
    };
    // An Anthropic subscription is lent to Claude Code only. Through any other
    // harness Anthropic bills it as extra usage, and the gateway does not dress
    // one client up as another.
    if injection.oauth_beta {
        if let Some(session_id) = &session_id {
            let harness = s
                .manager
                .store()
                .get_session(session_id)
                .ok()
                .flatten()
                .map(|row| row.harness_id)
                .unwrap_or_default();
            if let Err(reason) =
                crate::adapter::compat::CredentialClass::AnthropicSubscription.fits(&harness)
            {
                tracing::warn!(
                    provider,
                    harness,
                    "model call refused: subscription off Claude Code"
                );
                note_refusal(&s, session_id, &provider, &method, reason);
                return refuse(StatusCode::FORBIDDEN, reason);
            }
        }
    }

    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    let target = format!(
        "{}/{}{}",
        p.upstream.trim_end_matches('/'),
        upstream_tail(&p.shape, &rest),
        query
    );
    let model = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v["model"].as_str().map(str::to_string));
    let body = if injection.oauth_beta && p.shape == SHAPE_ANTHROPIC {
        shaped_for_subscription(&body)
            .map(Bytes::from)
            .unwrap_or(body)
    } else {
        body
    };
    let request = |injection: &Injection| {
        let mut req = upstream_client().request(method.clone(), &target);
        for (k, v) in headers.iter() {
            if matches!(
                k.as_str(),
                "host"
                    | "authorization"
                    | "x-api-key"
                    | "content-length"
                    | "connection"
                    | "accept-encoding"
            ) || (p.shape == SHAPE_OPENAI_CODEX && k == "chatgpt-account-id")
                || (injection.oauth_beta && k == "anthropic-beta")
            {
                continue;
            }
            req = req.header(k, v);
        }
        // Uncompressed, whatever the harness offered: the node reads error
        // bodies into the transcript and counts usage off the stream, and
        // this client decodes no content encoding, so a gzip or brotli body
        // recorded compressed bytes as the reason a call was refused.
        req = req.header(reqwest::header::ACCEPT_ENCODING, "identity");
        injection.apply(req, &headers).body(body.clone())
    };

    if let Some(session_id) = &session_id {
        if let Err(error) = s.manager.ensure_active(session_id) {
            return refuse(StatusCode::CONFLICT, &error.to_string());
        }
    }
    let send = |req| async {
        send_upstream(req, fresh_upstream_client(), &provider)
            .await
            .map_err(|e| {
                let kind = send_failure_kind(&e);
                // reqwest's own line ends at "error sending request"; the
                // reason (refused, reset, DNS, TLS) is further down its
                // source chain. The URL is left out: its query came from the
                // harness.
                tracing::warn!(provider, kind, error = %error_chain(&e.without_url()), "upstream unreachable");
                refuse(
                    StatusCode::BAD_GATEWAY,
                    &format!("upstream unreachable ({kind})"),
                )
            })
    };
    let mut upstream = match send(request(&injection)).await {
        Ok(r) => r,
        Err(refused) => return refused,
    };
    // A subscription token the provider refuses before its expiry is renewed
    // here and the call sent once more with the renewed one, as the
    // provider's own client does; the harness would otherwise meet the same
    // refusal on every retry until the clock said the token was due.
    if upstream.status() == reqwest::StatusCode::UNAUTHORIZED {
        if let (Some(lent), Some(providers)) = (&injection.lent, s.manager.providers()) {
            if providers.renew_refused(&provider, lent).await {
                match decide(&s, &provider, &p, channel.as_deref(), sign_in.as_deref()) {
                    Ok(renewed) => {
                        tracing::info!(provider, credential = %lent.credential, "sending the refused call again with the renewed token");
                        upstream = match send(request(&renewed)).await {
                            Ok(r) => r,
                            Err(refused) => return refused,
                        };
                    }
                    Err(reason) => {
                        tracing::warn!(provider, channel = ?channel, %reason, "the renewed token could not be lent; answering the refusal")
                    }
                }
            }
        }
    }
    let status = upstream.status();
    let called_model = model.clone();
    let event_stream = status.is_success()
        && upstream
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
    let mut out = Response::builder().status(status.as_u16());
    for (k, v) in upstream.headers() {
        if matches!(
            k.as_str(),
            "transfer-encoding" | "content-length" | "connection"
        ) {
            continue;
        }
        out = out.header(k, v);
    }
    // A subscription says where its plan stands on every answer, refusals
    // included; read it before the body is consumed.
    let limits = if p.shape == SHAPE_OPENAI_CODEX {
        super::codex_limits::parse(upstream.headers())
    } else {
        Vec::new()
    };
    let usage = Arc::new(Mutex::new(UsageRow {
        channel: channel.clone().unwrap_or_default(),
        node_id: s.node_id.clone(),
        session_id: session_id.clone(),
        provider: provider.clone(),
        model,
        at_ms: now_ms(),
        input_tokens: 0,
        output_tokens: 0,
        requests: 1,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        request_id: None,
    }));
    // A refused call is the harness's business — it retries inside the turn,
    // with backoff, and says nothing until it gives up, so the
    // session reads as a hang. The gateway is the one place that sees the
    // upstream answer, so it tells the session instead. The body is buffered
    // rather than streamed only on this path: an error body is small, and it
    // still reaches the harness byte for byte.
    let inner: Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>> =
        if status.is_client_error() || status.is_server_error() {
            let headers = upstream.headers().clone();
            let body = upstream.bytes().await.unwrap_or_else(|e| {
                tracing::warn!(provider, error = %e, "error body from upstream was cut short");
                Bytes::new()
            });
            if let Some(session_id) = &session_id {
                note_provider_error(
                    &s,
                    session_id,
                    &provider,
                    called_model.as_deref(),
                    status,
                    &headers,
                    &body,
                )
                .await;
            }
            Box::pin(tokio_stream::once(Ok(body)))
        } else {
            Box::pin(upstream.bytes_stream())
        };
    let counted = Counted {
        inner,
        scanner: UsageScanner::new(),
        usage: usage.clone(),
        store: s.manager.store().clone(),
        done: false,
        event_stream,
        ended: false,
        limits,
        bus: Some(s.manager.bus().clone()),
    };
    out.body(Body::from_stream(counted))
        .unwrap_or_else(|_| refuse(StatusCode::BAD_GATEWAY, "bad upstream response"))
}

/// Why the session may not spend more, if it may not: what its settled turns
/// were charged plus what the gateway has counted for the open one has
/// reached its budget. A session with no budget is never refused here.
fn over_budget(s: &AppState, session_id: &str) -> Option<String> {
    let store = s.manager.store();
    let row = store.get_session(session_id).ok().flatten()?;
    if row.budget_tokens <= 0 {
        return None;
    }
    let spent = row.tokens_used + store.open_turn_spend(session_id).unwrap_or(0);
    (spent >= row.budget_tokens).then(|| {
        format!(
            "session is over its token budget: {spent} of {} tokens spent",
            row.budget_tokens
        )
    })
}

/// Tell the session — and so the operator reading its log — that a call was
/// refused before it reached the provider. Rate-limited like `provider_error`,
/// since a harness that keeps trying would otherwise fill the transcript.
fn note_refusal(s: &AppState, session_id: &str, provider: &str, method: &Method, reason: &str) {
    let attempt = s
        .manager
        .store()
        .count_events_this_turn(session_id, ek::GATEWAY_REFUSED)
        .unwrap_or(0)
        + 1;
    if attempt > MAX_PROVIDER_ERRORS_PER_TURN {
        return;
    }
    s.manager.record_event(
        session_id,
        ek::GATEWAY_REFUSED,
        json!({
            "provider": provider,
            "method": method.as_str(),
            "reason": reason,
            "attempt": attempt,
        }),
    );
}

/// At most this many `provider_error` events per turn. A harness that retries
/// without ever giving up would otherwise write the log full; the operator
/// learns nothing from attempt 40 that attempt 20 did not already say.
const MAX_PROVIDER_ERRORS_PER_TURN: i64 = 20;

/// Record one failed upstream attempt on the session that made the call, and
/// what kind of refusal it was. Throttling, an outage and an auth failure
/// leave the session as it is: the harness is retrying, and this is
/// informational. Exhaustion does not clear by retrying, so it goes to the
/// session's exhaustion policy, ahead of the per-turn cap on the log.
async fn note_provider_error(
    s: &AppState,
    session_id: &str,
    provider: &str,
    model: Option<&str>,
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
) {
    use crate::session::exhaustion;
    let attempt = s
        .manager
        .store()
        .count_events_this_turn(session_id, ek::PROVIDER_ERROR)
        .unwrap_or(0)
        + 1;
    let message = short_error(status, body);
    let cause = exhaustion::classify(status.as_u16(), headers, body);
    let reset_ms = exhaustion::reset_ms(headers, now_ms());
    tracing::warn!(provider, status = status.as_u16(), attempt, cause = cause.as_str(), %message, "provider refused a session's model call");
    if attempt <= MAX_PROVIDER_ERRORS_PER_TURN {
        s.manager.record_event(
            session_id,
            ek::PROVIDER_ERROR,
            json!({
                "provider": provider,
                "status": status.as_u16(),
                "message": message,
                "attempt": attempt,
                "cause": cause.as_str(),
                "reset_ms": reset_ms,
            }),
        );
    }
    // A sign-in that can no longer be renewed is refused however often the
    // harness asks: the session waits for a new one instead.
    if cause == exhaustion::Cause::Auth {
        let manager = s.manager.clone();
        let (session_id, provider) = (session_id.to_string(), provider.to_string());
        tokio::spawn(async move {
            manager.provider_auth_refused(&session_id, &provider).await;
        });
    }
    if cause == exhaustion::Cause::Exhausted {
        s.manager
            .provider_exhausted(
                session_id,
                crate::store::exhaustion::Exhausted {
                    provider: provider.to_string(),
                    // The model as the call named it, under the provider
                    // it went to: what was refused, whatever the session's
                    // alias for it.
                    model: model
                        .map(|m| format!("{provider}/{m}"))
                        .unwrap_or_else(|| provider.to_string()),
                    status: status.as_u16(),
                    reason: message,
                    reset_ms,
                },
            )
            .await;
    }
}

/// One short line for the transcript out of a provider's error body. Both
/// shapes nest the human-readable part differently, and a body that is not
/// JSON at all (an edge proxy's HTML) still has to become something readable.
fn short_error(status: StatusCode, body: &[u8]) -> String {
    let value: Option<Value> = serde_json::from_slice(body).ok();
    let text = value
        .as_ref()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .or_else(|| v["error"].as_str())
        })
        .map(str::to_string)
        .unwrap_or_else(|| String::from_utf8_lossy(body).to_string());
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line: String = line.chars().take(200).collect();
    if line.is_empty() {
        return status
            .canonical_reason()
            .unwrap_or("upstream error")
            .to_string();
    }
    line
}

/// Provider bindings, then the credential's own bindings. Fail closed: a
/// channel bound to a provider list is refused anything off it, and a probe
/// gets only a credential some channel on this node could use.
fn decide(
    s: &AppState,
    provider: &str,
    p: &Provider,
    channel: Option<&str>,
    sign_in: Option<&str>,
) -> Result<Injection, String> {
    if let Some(ch) = channel {
        if let Ok(Some(row)) = s.manager.store().channel_get(ch) {
            let bindings: Value = serde_json::from_str(&row.bindings_json).unwrap_or(Value::Null);
            if let Some(list) = bindings["providers"].as_array() {
                if !list.iter().any(|v| v.as_str() == Some(provider)) {
                    return Err(format!("channel {ch} is not bound to provider {provider}"));
                }
            }
        }
    }
    let broker = s.tools.broker.read().unwrap();
    match (channel, sign_in) {
        (Some(ch), _) => broker
            .inject_for_provider(provider, &p.credential, ch, &s.node_id, &p.shape)
            .map_err(|e| e.to_string()),
        (None, Some(named)) => broker
            .inject_for_sign_in(provider, &p.credential, named, &s.node_id, &p.shape)
            .map_err(|e| e.to_string()),
        (None, None) => broker
            .inject_for_probe_provider(provider, &p.credential, &s.node_id, &p.shape)
            .map_err(|e| e.to_string()),
    }
}

impl Injection {
    fn apply(
        &self,
        mut req: reqwest::RequestBuilder,
        incoming: &HeaderMap,
    ) -> reqwest::RequestBuilder {
        if let Some(a) = &self.authorization {
            req = req.header("authorization", a);
        }
        if let Some(k) = &self.x_api_key {
            req = req.header("x-api-key", k);
        }
        if let Some(account_id) = &self.chatgpt_account_id {
            req = req.header("chatgpt-account-id", account_id);
        }
        if self.oauth_beta {
            // Merge rather than replace: the harness's own beta flags are part
            // of the request shape the token was issued for.
            let mut flags: Vec<String> = incoming
                .get("anthropic-beta")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(',').map(|f| f.trim().to_string()).collect())
                .unwrap_or_default();
            if !flags.iter().any(|f| f == ANTHROPIC_OAUTH_BETA) {
                flags.insert(0, ANTHROPIC_OAUTH_BETA.into());
            }
            if let Ok(v) = HeaderValue::from_str(&flags.join(",")) {
                req = req.header("anthropic-beta", v);
            }
        }
        req
    }
}

/// Pulls token counts out of the response as it streams by, from the `usage`
/// objects every shape emits; the body itself passes through untouched.
///
/// Both spellings are read for every shape rather than one per shape. The
/// shape names the *request* surface, not the dialect of the answer: an
/// OpenAI-compatible server reached through a provider whose shape this build
/// does not recognise still answers `prompt_tokens`/`completion_tokens`, and a
/// scanner that only looked for `input_tokens` would count it as zero — which
/// is a harness reporting zero for a turn the provider charged.
///
/// The two dialects disagree about caches, and a budget must not care which
/// one a provider speaks. Anthropic's `input_tokens` already leaves out what
/// was read from and written to the cache, and names both beside it; OpenAI's
/// counts the cached tokens inside `input_tokens` and says how many in
/// `*_tokens_details.cached_tokens`. Both are brought to one meaning: `input`
/// is the prompt not read from a cache (fresh input plus cache writes),
/// `cache_read` is what was. A cache read is not new work — a long session
/// rereads its whole context every step, which charged at the full rate is
/// most of what a budget saw — so it is recorded and never charged.
struct UsageScanner {
    line: Vec<u8>,
    /// The provider's own `input_tokens`/`prompt_tokens`, whatever it includes.
    input: i64,
    output: i64,
    /// Anthropic's, outside `input`.
    cache_read_beside: i64,
    cache_write: i64,
    /// OpenAI's, inside `input`.
    cache_read_within: i64,
    /// The provider's id for the response, which a harness that reports usage
    /// per request names too: what the two are matched by.
    request_id: Option<String>,
}

/// The longest line the scanner keeps whole. A Responses stream's
/// `response.completed` repeats the response's whole output, encrypted
/// reasoning and any long tool-call arguments included, on one line; a line
/// cut short does not parse, and its usage would go uncounted.
const MAX_SCANNED_LINE: usize = 16 << 20;

impl UsageScanner {
    fn new() -> Self {
        Self {
            line: Vec::new(),
            input: 0,
            output: 0,
            cache_read_beside: 0,
            cache_write: 0,
            cache_read_within: 0,
            request_id: None,
        }
    }

    /// The prompt tokens not read from a cache.
    fn uncached_input(&self) -> i64 {
        (self.input - self.cache_read_within).max(0) + self.cache_write
    }

    fn cache_read(&self) -> i64 {
        self.cache_read_beside + self.cache_read_within.min(self.input)
    }

    fn feed(&mut self, chunk: &[u8]) {
        for &b in chunk {
            if b == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.scan_line(&line);
            } else if self.line.len() < MAX_SCANNED_LINE {
                self.line.push(b);
            }
        }
    }

    fn finish(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.scan_line(&line);
    }

    fn scan_line(&mut self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        let text = text.trim();
        let json = text.strip_prefix("data:").map(str::trim).unwrap_or(text);
        if !json.contains("usage") {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(json) else {
            return;
        };
        let usage = if v["usage"].is_object() {
            &v["usage"]
        } else if v["message"]["usage"].is_object() {
            &v["message"]["usage"]
        } else if v["response"]["usage"].is_object() {
            &v["response"]["usage"]
        } else {
            return;
        };
        if self.request_id.is_none() {
            self.request_id = [&v["id"], &v["message"]["id"], &v["response"]["id"]]
                .into_iter()
                .filter_map(Value::as_str)
                .find(|id| !id.is_empty())
                .map(str::to_owned);
        }
        let i = usage["input_tokens"]
            .as_i64()
            .or_else(|| usage["prompt_tokens"].as_i64());
        let o = usage["output_tokens"]
            .as_i64()
            .or_else(|| usage["completion_tokens"].as_i64());
        // Cumulative in a stream (Anthropic's message_delta repeats the running
        // output count), so keep the largest seen.
        if let Some(i) = i {
            self.input = self.input.max(i);
        }
        if let Some(o) = o {
            self.output = self.output.max(o);
        }
        let number = |v: &Value| v.as_i64().filter(|n| *n > 0);
        if let Some(n) = number(&usage["cache_read_input_tokens"]) {
            self.cache_read_beside = self.cache_read_beside.max(n);
        }
        if let Some(n) = number(&usage["cache_creation_input_tokens"]) {
            self.cache_write = self.cache_write.max(n);
        }
        if let Some(n) = number(&usage["input_tokens_details"]["cached_tokens"])
            .or_else(|| number(&usage["prompt_tokens_details"]["cached_tokens"]))
        {
            self.cache_read_within = self.cache_read_within.max(n);
        }
    }
}

struct Counted {
    inner: Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
    scanner: UsageScanner,
    usage: Arc<Mutex<UsageRow>>,
    store: Arc<crate::store::Store>,
    done: bool,
    /// A streamed answer, which a broken upstream is reported inside of.
    event_stream: bool,
    ended: bool,
    /// The provider's limit snapshots from this answer's headers, recorded
    /// beside its usage row.
    limits: Vec<crate::store::LimitSnapshot>,
    /// Where the session's row goes once this call's usage lands, so the
    /// open turn's spend shows live. None where nothing listens (tests).
    bus: Option<crate::stream::Bus>,
}

/// Said in place of a streamed answer the upstream broke off. Without it the
/// harness sees a stream that simply stops, and cannot tell a cut answer from
/// one a provider ended without its last frame.
fn stream_incomplete(error: &reqwest::Error) -> Bytes {
    let frame = json!({"error": {
        "type": "stream_incomplete",
        "message": format!("the upstream broke off the answer: {error}"),
    }});
    Bytes::from(format!("data: {frame}\n\n"))
}

impl Counted {
    fn record(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.scanner.finish();
        let mut row = self.usage.lock().unwrap().clone();
        row.input_tokens = self.scanner.uncached_input();
        row.output_tokens = self.scanner.output;
        row.cache_read_tokens = self.scanner.cache_read();
        row.cache_write_tokens = self.scanner.cache_write;
        row.request_id = self.scanner.request_id.take();
        crate::telemetry::telemetry().model_call(&row);
        let usage_id = match self.store.record_usage(&row) {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!(error = %e, "usage not recorded");
                None
            }
        };
        if usage_id.is_some() {
            if let (Some(bus), Some(session_id)) = (&self.bus, &row.session_id) {
                publish_open_turn_spend(&self.store, bus, session_id);
            }
        }
        for mut snap in std::mem::take(&mut self.limits) {
            snap.usage_id = usage_id;
            snap.channel = row.channel.clone();
            snap.provider = row.provider.clone();
            snap.at_ms = row.at_ms;
            if let Err(e) = self.store.record_limit_snapshot(&snap) {
                tracing::warn!(error = %e, "provider limit snapshot not recorded");
            }
        }
    }
}

/// Publish the session's row after a call's usage landed, carrying the open
/// turn's spend so far. One frame per finished upstream call: calls of one
/// session are seconds apart, so this needs no coalescing.
///
/// A row whose turn is not open (between turns, or settled while this call
/// was finishing) is not published: it has no live figure to show, and read
/// between the settle's ledger write and its `tokens_used` bump it would show
/// the turn's spend missing. The settle publishes the row itself.
fn publish_open_turn_spend(
    store: &crate::store::Store,
    bus: &crate::stream::Bus,
    session_id: &str,
) {
    match store.get_session(session_id) {
        Ok(Some(row)) if row.open_turn_tokens > 0 => {
            bus.publish(crate::stream::Frame::Session(Box::new(row)));
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, session_id, "session not read after usage"),
    }
}

impl Stream for Counted {
    type Item = Result<Bytes, std::io::Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.ended {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(b))) => {
                self.scanner.feed(&b);
                Poll::Ready(Some(Ok(b)))
            }
            Poll::Ready(Some(Err(e))) => {
                self.record();
                if self.event_stream && !self.ended {
                    self.ended = true;
                    return Poll::Ready(Some(Ok(stream_incomplete(&e))));
                }
                Poll::Ready(Some(Err(std::io::Error::other(e))))
            }
            Poll::Ready(None) => {
                self.record();
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        // A client that hangs up mid-stream still made the request.
        self.record();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upstream that drops the first `drops` connections after reading the
    /// request, then answers 200 on every later one. Returns its address and a
    /// count of the connections it accepted.
    async fn flaky_upstream(
        drops: usize,
    ) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut conn, _)) = listener.accept().await else {
                    return;
                };
                let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = conn.read(&mut buf).await;
                    if n >= drops {
                        let _ = conn
                            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                            .await;
                    }
                });
            }
        });
        (addr, seen)
    }

    #[tokio::test]
    async fn a_stream_the_upstream_breaks_off_ends_with_a_frame_saying_so() {
        use futures_util::StreamExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = conn.read(&mut buf).await;
            // A first chunk of a chunked SSE answer, then the connection drops.
            let frame = "data: {\"choices\":[{\"delta\":{\"content\":\"Hal\"}}]}\n\n";
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                 transfer-encoding: chunked\r\n\r\n{:x}\r\n{frame}\r\n",
                frame.len()
            );
            conn.write_all(head.as_bytes()).await.unwrap();
        });
        let upstream = reqwest::get(format!("http://{addr}/v1/chat/completions"))
            .await
            .unwrap();
        let counted = Counted {
            inner: Box::pin(upstream.bytes_stream()),
            scanner: UsageScanner::new(),
            usage: Arc::new(Mutex::new(UsageRow {
                channel: "c".into(),
                node_id: "n".into(),
                session_id: None,
                provider: "p".into(),
                model: None,
                at_ms: 0,
                input_tokens: 0,
                output_tokens: 0,
                requests: 1,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                request_id: None,
            })),
            store: Arc::new(crate::store::Store::open_in_memory().unwrap()),
            done: false,
            event_stream: true,
            ended: false,
            limits: Vec::new(),
            bus: None,
        };
        let chunks: Vec<_> = counted.collect().await;
        let body: String = chunks
            .iter()
            .map(|c| String::from_utf8_lossy(c.as_ref().unwrap()).into_owned())
            .collect();
        assert!(body.starts_with("data: {\"choices\""), "{body}");
        assert!(
            body.trim_end().ends_with("}}") && body.contains("\"type\":\"stream_incomplete\""),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_send_that_dies_is_retried_once_on_a_fresh_connection() {
        let (addr, seen) = flaky_upstream(1).await;
        let client = reqwest::Client::new();
        let fresh = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let req = client.post(format!("http://{addr}/v1/messages")).body("{}");
        let response = send_upstream(req, &fresh, "anthropic").await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), "ok");
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_send_that_dies_twice_fails_after_one_retry() {
        let (addr, seen) = flaky_upstream(usize::MAX).await;
        let client = reqwest::Client::new();
        let fresh = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let req = client.post(format!("http://{addr}/v1/messages")).body("{}");
        assert!(send_upstream(req, &fresh, "anthropic").await.is_err());
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
    use crate::config::SHAPE_OPENAI;

    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);
    impl std::fmt::Display for Layer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }
    impl std::error::Error for Layer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1.as_deref().map(|e| e as _)
        }
    }

    #[test]
    fn an_error_chain_names_every_cause_once() {
        let error = Layer(
            "error sending request",
            Some(Box::new(Layer(
                "client error (Connect)",
                Some(Box::new(Layer(
                    "Connection reset by peer (os error 104)",
                    Some(Box::new(Layer(
                        "Connection reset by peer (os error 104)",
                        None,
                    ))),
                ))),
            ))),
        );
        assert_eq!(
            error_chain(&error),
            "error sending request: client error (Connect): Connection reset by peer (os error 104)"
        );
        assert_eq!(error_chain(&Layer("alone", None)), "alone");
    }

    /// A send that cannot connect says why in the log, and only its kind to
    /// the harness.
    #[tokio::test]
    async fn a_failed_send_keeps_its_cause() {
        // A port bound and then freed is refused, unless a test running
        // alongside takes it in between: it may answer, close the connection
        // or hold it open. Holding the port without listening does not help:
        // macOS drops the SYN and the connect times out. So a send that was
        // not refused tries again on a fresh port. A timeout counts as not
        // refused, because send_failure_kind reads it before a connect error.
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let mut attempts = 0;
        let e = loop {
            attempts += 1;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            let sent = client
                .get(format!("http://{addr}/v1/messages?key=secret"))
                .send()
                .await;
            match sent {
                Err(e) if e.is_connect() && !e.is_timeout() => break e,
                _ if attempts < 5 => continue,
                Err(e) => break e,
                Ok(r) => panic!("{addr} answered {} on every attempt", r.status()),
            }
        };
        assert_eq!(send_failure_kind(&e), "could not connect");
        let chain = error_chain(&e.without_url());
        assert!(chain.contains("error sending request"), "{chain}");
        assert!(chain.len() > "error sending request".len(), "{chain}");
        assert!(!chain.contains("secret"), "{chain}");
    }

    /// A raw chunked HTTP server that writes `chunks` pieces `gap` apart.
    async fn trickle(chunks: usize, gap: Duration) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n")
                .await;
            for _ in 0..chunks {
                tokio::time::sleep(gap).await;
                let _ = sock.write_all(b"2\r\nok\r\n").await;
            }
            let _ = sock.write_all(b"0\r\n\r\n").await;
        });
        format!("http://{addr}/")
    }

    #[tokio::test]
    async fn a_model_stream_may_outlast_the_idle_bound_while_it_keeps_talking() {
        let url = trickle(5, Duration::from_millis(300)).await;
        let client = streaming_client(Duration::from_secs(5), Duration::from_secs(1));
        let body = client.get(url).send().await.unwrap().bytes().await.unwrap();
        assert_eq!(&body[..], b"okokokokok");
    }

    #[tokio::test]
    async fn a_silent_model_stream_is_still_cut() {
        let url = trickle(2, Duration::from_millis(1500)).await;
        let client = streaming_client(Duration::from_secs(5), Duration::from_millis(500));
        let result = match client.get(url).send().await {
            Ok(response) => response.bytes().await.map(|_| ()),
            Err(e) => Err(e),
        };
        assert!(result.unwrap_err().is_timeout());
    }

    fn system_of(body: &[u8]) -> Value {
        serde_json::from_slice::<Value>(body).unwrap()["system"].clone()
    }

    #[test]
    fn a_subscription_request_opens_with_the_sentence_the_token_demands() {
        let plain = br#"{"model":"m","messages":[],"system":"Be terse."}"#;
        let shaped = shaped_for_subscription(plain).expect("rewritten");
        let system = system_of(&shaped);
        assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM);
        assert_eq!(system[1]["text"], "Be terse.");

        let blocks =
            br#"{"model":"m","messages":[],"system":[{"type":"text","text":"Be terse."}]}"#;
        let system = system_of(&shaped_for_subscription(blocks).expect("rewritten"));
        assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM);
        assert_eq!(system[1]["text"], "Be terse.");

        let none = br#"{"model":"m","messages":[]}"#;
        let system = system_of(&shaped_for_subscription(none).expect("rewritten"));
        assert_eq!(system.as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn a_request_that_already_opens_with_it_or_is_not_a_messages_call_passes_untouched() {
        let already =
            format!(r#"{{"model":"m","messages":[],"system":"{CLAUDE_CODE_SYSTEM} More."}}"#);
        assert!(shaped_for_subscription(already.as_bytes()).is_none());
        let already_blocks = format!(
            r#"{{"model":"m","messages":[],"system":[{{"type":"text","text":"{CLAUDE_CODE_SYSTEM}"}}]}}"#
        );
        assert!(shaped_for_subscription(already_blocks.as_bytes()).is_none());
        assert!(shaped_for_subscription(br#"{"model":"m"}"#).is_none());
        assert!(shaped_for_subscription(b"not json").is_none());
    }

    #[test]
    fn an_error_body_becomes_one_readable_line() {
        let anthropic =
            br#"{"type":"error","error":{"type":"rate_limit_error","message":"Error"}}"#;
        assert_eq!(
            short_error(StatusCode::TOO_MANY_REQUESTS, anthropic),
            "Error"
        );
        let openai = br#"{"message":"You exceeded your\n   current quota"}"#;
        assert_eq!(
            short_error(StatusCode::TOO_MANY_REQUESTS, openai),
            "You exceeded your current quota"
        );
        // An edge that answers HTML, and one that answers nothing at all.
        assert_eq!(
            short_error(
                StatusCode::BAD_GATEWAY,
                b"<html>\n<body>502 Bad Gateway</body>"
            ),
            "<html> <body>502 Bad Gateway</body>"
        );
        assert_eq!(short_error(StatusCode::BAD_GATEWAY, b""), "Bad Gateway");
        // Long enough to fill the transcript, cut to a line.
        assert_eq!(
            short_error(StatusCode::BAD_REQUEST, &vec![b'x'; 4096]).len(),
            200
        );
    }

    fn allowed(shape: &str, method: &str, tail: &str) -> Result<String, String> {
        allowed_call(
            shape,
            &Caller::Session {
                id: "s1".into(),
                channel: "work".into(),
            },
            &Method::from_bytes(method.as_bytes()).unwrap(),
            tail,
        )
    }

    #[test]
    fn only_the_inference_surface_of_each_shape_is_forwarded() {
        assert_eq!(
            allowed(SHAPE_ANTHROPIC, "POST", "v1/messages"),
            Ok("v1/messages".into())
        );
        assert_eq!(
            allowed(SHAPE_ANTHROPIC, "POST", "v1/messages/count_tokens"),
            Ok("v1/messages/count_tokens".into())
        );
        assert_eq!(
            allowed(SHAPE_ANTHROPIC, "GET", "v1/models/claude-opus-5"),
            Ok("v1/models/claude-opus-5".into())
        );
        assert_eq!(
            allowed(SHAPE_OPENAI, "POST", "v1/chat/completions"),
            Ok("v1/chat/completions".into())
        );
        assert_eq!(
            allowed(SHAPE_OPENAI, "POST", "v1/embeddings"),
            Ok("v1/embeddings".into())
        );
        assert_eq!(
            allowed(SHAPE_OPENAI_CODEX, "POST", "codex/responses"),
            Ok("codex/responses".into())
        );

        // The account behind the credential, by every route to it.
        for (shape, method, tail) in [
            (SHAPE_ANTHROPIC, "GET", "v1/organizations/me/api_keys"),
            (SHAPE_ANTHROPIC, "POST", "v1/organizations/invites"),
            (
                SHAPE_ANTHROPIC,
                "GET",
                "v1/organizations/usage_report/messages",
            ),
            (SHAPE_ANTHROPIC, "DELETE", "v1/messages"),
            (SHAPE_ANTHROPIC, "POST", "v1/files"),
            (SHAPE_OPENAI, "GET", "v1/organization/costs"),
            (SHAPE_OPENAI, "POST", "v1/organization/admin_api_keys"),
            (SHAPE_OPENAI, "POST", "v1/files"),
            (SHAPE_OPENAI, "POST", "v1/fine_tuning/jobs"),
            (SHAPE_OPENAI, "POST", "v1/messages"),
            (SHAPE_OPENAI_CODEX, "GET", "accounts/check"),
            (SHAPE_OPENAI_CODEX, "POST", "payments/checkout"),
        ] {
            assert!(
                allowed(shape, method, tail).is_err(),
                "{shape} {method} /{tail} was forwarded"
            );
        }
        // A shape this build does not know is wired as OpenAI-compatible, and
        // held to that surface rather than waved through.
        assert!(allowed("mystery", "POST", "v1/chat/completions").is_ok());
        assert!(allowed("mystery", "GET", "v1/organization/costs").is_err());
    }

    #[test]
    fn a_path_is_matched_and_forwarded_in_the_same_normalised_form() {
        // Empty and `.` segments collapse, and the collapsed path is what is
        // forwarded, so matching and forwarding cannot disagree.
        assert_eq!(
            allowed(SHAPE_ANTHROPIC, "POST", "v1//./messages/"),
            Ok("v1/messages".into())
        );
        // Traversal, encoded separators and a second layer of encoding are
        // refused rather than resolved.
        for tail in [
            "v1/messages/../../v1/organizations/me/api_keys",
            "v1/..%2forganizations",
            "v1/%2e%2e/organizations/me",
            "v1/messages%2f..%2forganizations",
            "v1/mess%",
            "v1/%zzmessages",
            "v1/organizations%00",
            "v1/%252e%252e/organizations",
        ] {
            assert!(allowed(SHAPE_ANTHROPIC, "GET", tail).is_err(), "{tail}");
            assert!(allowed(SHAPE_ANTHROPIC, "POST", tail).is_err(), "{tail}");
        }
        // An encoded path that decodes to something allowed still is.
        assert_eq!(
            allowed(SHAPE_ANTHROPIC, "POST", "v1/%6d%65ssages"),
            Ok("v1/messages".into())
        );
        // The refusal names what was refused.
        let reason = allowed(SHAPE_OPENAI, "DELETE", "v1/organization/projects/p1").unwrap_err();
        assert!(
            reason.contains("DELETE /v1/organization/projects/p1"),
            "{reason}"
        );
        assert_eq!(raw_tail("/model/openai/v1/messages"), Some("v1/messages"));
        assert_eq!(raw_tail("/model/openai"), None);
    }

    #[test]
    fn the_nodes_own_calls_list_models_or_embed_for_a_channel_and_nothing_else() {
        let embed = Caller::Embed {
            channel: "work".into(),
        };
        for (method, tail, probe, embedding) in [
            ("GET", "v1/models", true, false),
            ("POST", "v1/embeddings", false, true),
            ("POST", "v1/chat/completions", false, false),
            ("POST", "v1/responses", false, false),
            ("GET", "v1/responses/resp_1", false, false),
        ] {
            let may = |caller: &Caller| {
                let method = Method::from_bytes(method.as_bytes()).unwrap();
                allowed_call(SHAPE_OPENAI, caller, &method, tail).is_ok()
            };
            assert_eq!(may(&Caller::Probe), probe, "{method} {tail}");
            assert_eq!(may(&embed), embedding, "{method} {tail}");
        }
    }

    /// Only Claude Code reads a base URL out of the environment. Every
    /// provider also gets its placeholder under the one name its catalogue
    /// entry points at, and the environment carries nothing else — a stray
    /// key here is a credential-shaped string in a harness's process for no
    /// reason.
    #[test]
    fn only_the_anthropic_shape_is_wired_by_environment() {
        let cfg = Config::default();
        let w = harness_wiring(
            &cfg,
            "tracon-gw",
            "tok",
            |_, _| true,
            crate::catalogue::merged_union,
        );
        assert_eq!(
            w.env,
            vec![
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://tracon-gw:7421/model/anthropic".to_string()
                ),
                ("ANTHROPIC_API_KEY".to_string(), "tok".to_string()),
                (
                    "TRACON_PROVIDER_KEY_ANTHROPIC".to_string(),
                    "tok".to_string()
                ),
                ("TRACON_PROVIDER_KEY_OPENAI".to_string(), "tok".to_string()),
                (
                    "TRACON_PROVIDER_KEY_OPENAI_CODEX".to_string(),
                    "tok".to_string()
                ),
            ]
        );
        let codex = w
            .providers
            .iter()
            .find(|p| p.name == "openai-codex")
            .expect("openai-codex is wired");
        assert_eq!(codex.base_url, "http://tracon-gw:7421/model/openai-codex");
        assert_eq!(w.token, "tok");

        // The token is the session's credential: it travels hidden, and only
        // the base URL may be shown.
        assert_eq!(
            w.plain_env(),
            [(
                "ANTHROPIC_BASE_URL".to_string(),
                "http://tracon-gw:7421/model/anthropic".to_string()
            )]
        );
        let secret = w.secret_env();
        assert!(secret.contains("ANTHROPIC_API_KEY", "tok"));
        assert!(secret.contains("TRACON_PROVIDER_KEY_OPENAI_CODEX", "tok"));
        assert!(!secret.contains_name("ANTHROPIC_BASE_URL"));
    }

    #[test]
    fn a_provider_the_gateway_would_refuse_is_never_wired() {
        // The harness offers the whole catalogue of every provider it is
        // given, so one with no credential behind it would fill the picker
        // with models that cannot run — including Codex models under the
        // wrong provider.
        let cfg = Config::default();
        let w = harness_wiring(
            &cfg,
            "tracon-gw",
            "tok",
            |name, _| name == "openai-codex",
            crate::catalogue::merged_union,
        );
        assert_eq!(
            w.providers
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["openai-codex"]
        );
        assert_eq!(
            w.env,
            vec![(
                "TRACON_PROVIDER_KEY_OPENAI_CODEX".to_string(),
                "tok".to_string()
            )]
        );
    }

    #[test]
    fn the_codex_upstream_is_asked_under_its_own_prefix() {
        assert_eq!(
            upstream_tail(SHAPE_OPENAI_CODEX, "v1/responses"),
            "codex/responses"
        );
        assert_eq!(
            upstream_tail(SHAPE_OPENAI_CODEX, "responses"),
            "codex/responses"
        );
        assert_eq!(
            upstream_tail(SHAPE_OPENAI_CODEX, "codex/responses"),
            "codex/responses"
        );
        assert_eq!(
            upstream_tail(SHAPE_OPENAI_CODEX, "v1/models"),
            "codex/models"
        );
        assert_eq!(upstream_tail(SHAPE_ANTHROPIC, "v1/messages"), "v1/messages");
        assert_eq!(upstream_tail("openai", "v1/responses"), "v1/responses");
    }

    #[test]
    fn the_key_variable_is_one_name_per_provider() {
        assert_eq!(key_env_name("anthropic"), "TRACON_PROVIDER_KEY_ANTHROPIC");
        assert_eq!(
            key_env_name("openai-codex"),
            "TRACON_PROVIDER_KEY_OPENAI_CODEX"
        );
        assert_eq!(key_env_name("my.local"), "TRACON_PROVIDER_KEY_MY_LOCAL");
    }

    #[test]
    fn a_cache_read_is_recorded_and_left_out_of_the_input_whichever_dialect() {
        // Anthropic: the cache is beside `input_tokens`; a write is new work.
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":90000,\"cache_creation_input_tokens\":1200,\"output_tokens\":1}}}\n");
        s.feed(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":300}}\n");
        s.finish();
        assert_eq!(
            (s.uncached_input(), s.cache_read(), s.output),
            (1205, 90000, 300)
        );

        // OpenAI: the cached tokens are inside `input_tokens`.
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":50000,\"input_tokens_details\":{\"cached_tokens\":48000},\"output_tokens\":700}}}\n");
        s.finish();
        assert_eq!(
            (s.uncached_input(), s.cache_read(), s.output),
            (2000, 48000, 700)
        );
        let mut s = UsageScanner::new();
        s.feed(b"{\"usage\":{\"prompt_tokens\":10,\"prompt_tokens_details\":{\"cached_tokens\":4},\"completion_tokens\":3}}");
        s.finish();
        assert_eq!((s.uncached_input(), s.cache_read()), (6, 4));

        // No cache at all is the old count.
        let mut s = UsageScanner::new();
        s.feed(b"{\"usage\":{\"input_tokens\":10,\"output_tokens\":3}}");
        s.finish();
        assert_eq!((s.uncached_input(), s.cache_read()), (10, 0));
    }

    #[test]
    fn the_scanner_reads_both_shapes_and_keeps_the_running_maximum() {
        let mut s = UsageScanner::new();
        s.feed(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}\n\n");
        s.feed(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":4}}\n");
        s.finish();
        assert_eq!((s.input, s.output), (7, 4));

        let mut s = UsageScanner::new();
        s.feed(b"{\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":3}}");
        s.finish();
        assert_eq!((s.input, s.output), (10, 3));
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":5}}}\n");
        s.finish();
        assert_eq!((s.input, s.output), (12, 5));
    }

    /// A self-hosted OpenAI-compatible server is reached through a provider
    /// whose shape this build has no name for — it is wired as
    /// OpenAI-compatible and held to that surface — and it answers the
    /// chat-completions spelling. Reading the spelling per shape counted that
    /// as zero, which is how a real turn against a local model became a free
    /// one; reading both spellings for every shape counts it.
    #[test]
    fn a_shape_this_build_does_not_know_is_still_counted() {
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}],\"usage\":null}\n");
        s.feed(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":16,\"total_tokens\":58}}\n");
        s.feed(b"data: [DONE]\n");
        s.finish();
        assert_eq!((s.input, s.output), (42, 16));
    }

    /// The response id is read from the line that carries the usage, in each
    /// dialect's place for it: what a harness reporting per request is matched
    /// against.
    #[test]
    fn the_scanner_keeps_the_response_id_beside_the_usage() {
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":null}\n");
        s.feed(b"data: {\"id\":\"chatcmpl-1\",\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":16}}\n");
        s.feed(b"data: [DONE]\n");
        s.finish();
        assert_eq!(s.request_id.as_deref(), Some("chatcmpl-1"));

        // Anthropic names it once, in message_start; the deltas after carry none.
        let mut s = UsageScanner::new();
        s.feed(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_01\",\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}\n\n");
        s.feed(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":4}}\n");
        s.finish();
        assert_eq!(s.request_id.as_deref(), Some("msg_01"));

        let mut s = UsageScanner::new();
        s.feed(b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_9\",\"usage\":{\"input_tokens\":12,\"output_tokens\":5}}}\n");
        s.finish();
        assert_eq!(s.request_id.as_deref(), Some("resp_9"));

        let mut s = UsageScanner::new();
        s.feed(b"{\"id\":\"\",\"usage\":{\"input_tokens\":10,\"output_tokens\":3}}");
        s.finish();
        assert_eq!(s.request_id, None, "an empty id is no id");
    }

    /// A `response.completed` carrying megabytes of output is still read.
    #[test]
    fn a_long_completed_line_is_still_counted() {
        let mut s = UsageScanner::new();
        let output = "x".repeat(3 << 20);
        let line = format!(
            "data: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_big\",\"output\":[{{\"type\":\"message\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{output}\"}}]}}],\"usage\":{{\"input_tokens\":12,\"output_tokens\":900000}}}}}}\n"
        );
        for chunk in line.as_bytes().chunks(64 << 10) {
            s.feed(chunk);
        }
        s.finish();
        assert_eq!(s.request_id.as_deref(), Some("resp_big"));
        assert_eq!(s.output, 900000);
    }

    /// A provider that reports nothing leaves the count at zero — and the
    /// requests recorded beside it, which is what lets the reconciler call
    /// that turn unmetered rather than free (`crate::metrics`).
    #[test]
    fn a_provider_that_reports_nothing_counts_nothing() {
        let mut s = UsageScanner::new();
        s.feed(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n",
        );
        s.feed(b"data: [DONE]\n");
        s.finish();
        assert_eq!((s.input, s.output), (0, 0));
        // A usage object with nothing the scanner understands in it says no
        // more than none at all.
        let mut s = UsageScanner::new();
        s.feed(b"data: {\"usage\":{\"tokens\":7}}\n");
        s.finish();
        assert_eq!((s.input, s.output), (0, 0));
    }

    #[tokio::test]
    async fn a_codex_answer_s_limits_are_recorded_beside_its_usage_row() {
        use futures_util::StreamExt;
        let store = Arc::new(crate::store::Store::open_in_memory().unwrap());
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "61".parse().unwrap());
        headers.insert("x-codex-credits-balance", "4.20".parse().unwrap());
        let sse = "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":30,\"output_tokens\":4}}}\n\n";
        let counted = Counted {
            inner: Box::pin(tokio_stream::once(Ok(Bytes::from(sse)))),
            scanner: UsageScanner::new(),
            usage: Arc::new(Mutex::new(UsageRow {
                channel: "work".into(),
                node_id: "n".into(),
                session_id: None,
                provider: "codex".into(),
                model: Some("gpt-5".into()),
                at_ms: 1_000,
                input_tokens: 0,
                output_tokens: 0,
                requests: 1,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                request_id: None,
            })),
            store: store.clone(),
            done: false,
            event_stream: true,
            ended: false,
            limits: super::super::codex_limits::parse(&headers),
            bus: None,
        };
        let _: Vec<_> = counted.collect().await;
        let usage = store.usage_since(Some("work"), 0).unwrap();
        assert_eq!(usage[0].input_tokens, 30);
        let snap = store
            .latest_limit_snapshot("work", "codex", 0, None)
            .unwrap()
            .unwrap();
        assert!(snap.usage_id.is_some(), "linked to the call's usage row");
        assert_eq!((snap.at_ms, snap.limit_id.as_str()), (1_000, "codex"));
        assert_eq!(snap.primary.unwrap().used_percent, 61.0);
        assert_eq!(snap.credits.unwrap().balance.as_deref(), Some("4.20"));
    }

    /// Each finished call of a session's open turn publishes its row with the
    /// spend so far, so the header moves before the turn settles. Between
    /// turns there is nothing live to show and nothing is published.
    #[tokio::test]
    async fn a_finished_call_publishes_the_sessions_open_turn_spend() {
        use futures_util::StreamExt;
        let store = Arc::new(crate::store::Store::open_in_memory().unwrap());
        store.ensure_peer_node("n").unwrap();
        let session: crate::store::SessionRow = serde_json::from_value(json!({
            "id": "s1", "node_id": "n", "channel": "work", "repo_path": "/r",
            "branch": "b", "harness_id": "fake", "harness_version": "1", "model": "m",
            "budget_tokens": 1000, "tokens_used": 500, "state": "running",
            "turn_active": 1, "created_ms": 0, "updated_ms": 0,
        }))
        .unwrap();
        store.insert_session(&session).unwrap();
        let bus = crate::stream::Bus::new();
        let mut frames = bus.subscribe();
        let call = |cache_read: i64| {
            let sse = format!(
                "data: {{\"type\":\"response.completed\",\"response\":{{\"usage\":{{\"input_tokens\":30,\"output_tokens\":4,\"input_tokens_details\":{{\"cached_tokens\":{cache_read}}}}}}}}}\n\n"
            );
            Counted {
                inner: Box::pin(tokio_stream::once(Ok(Bytes::from(sse)))),
                scanner: UsageScanner::new(),
                usage: Arc::new(Mutex::new(UsageRow {
                    channel: "work".into(),
                    node_id: "n".into(),
                    session_id: Some("s1".into()),
                    provider: "codex".into(),
                    model: None,
                    at_ms: 1_000,
                    input_tokens: 0,
                    output_tokens: 0,
                    requests: 1,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    request_id: None,
                })),
                store: store.clone(),
                done: false,
                event_stream: true,
                ended: false,
                limits: Vec::new(),
                bus: Some(bus.clone()),
            }
        };

        let _: Vec<_> = call(0).collect().await;
        assert!(frames.try_recv().is_err(), "no turn open, nothing live");

        store.begin_turn("s1").unwrap();
        // The second call read 20 of its 30 input tokens from a cache: shown
        // elsewhere, never charged, so never live here either.
        for (cache_read, expected) in [(0, 34), (20, 48)] {
            let _: Vec<_> = call(cache_read).collect().await;
            match frames.try_recv().unwrap() {
                crate::stream::Frame::Session(row) => {
                    assert_eq!((row.tokens_used, row.open_turn_tokens), (500, expected));
                }
                other => panic!("expected a session frame, got {}", other.name()),
            }
        }
        assert_eq!(store.open_turn_spend("s1").unwrap(), 48);
    }
}
