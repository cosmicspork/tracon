//! The part of the Sprites REST API (`https://api.sprites.dev/v1/`) this
//! driver calls, as its public OpenAPI document (API version
//! [`API_VERSION`]) describes it.
//!
//! The token is read from its source for each request and goes in the
//! `Authorization` header to the API's host and nowhere else: no error,
//! log line or `Debug` carries it, and any text the API sends back is
//! scrubbed of it before it is shown.
//!
//! A request the API turns away for its rate (429) is sent again after the
//! `Retry-After` it gives; one that failed in transit or with a 5xx only
//! when sending it twice changes nothing.
//!
//! The WebSocket exec ([`Api::exec_socket`]) is not in the OpenAPI document
//! of [`API_VERSION`]; its protocol is taken from Fly's Go SDK
//! (`github.com/superfly/sprites-go`, `exec.go` and `websocket.go` at commit
//! bdaae857, 2026-12-16): `GET /v1/sprites/{name}/exec` upgraded, the
//! command as repeated `cmd` parameters, the token in `Authorization`; the
//! first message is text, `{"type":"session_info","session_id":…}`; after
//! it each binary message starts with its type: `0` stdin, `4` end of stdin
//! (sent by the client), `1` stdout, `2` stderr, `3` and the exit code (sent
//! by the sprite). A text `{"type":"exit","exit_code":…}` or
//! `{"type":"error",…}` may come instead. The SDK's own reattach (`id`,
//! `output_offset`) is not used: the sandbox protocol resumes a run itself.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_tungstenite::WebSocketStream;

/// The API version every request names, as the API requires.
pub const API_VERSION: &str = "2026-12-01";

/// Attempts at one request, the first included.
const ATTEMPTS: u32 = 4;
/// The longest wait between attempts, whatever `Retry-After` asks.
const MAX_WAIT: Duration = Duration::from_secs(20);
/// Most of an error body kept in a message.
const ERROR_BODY: usize = 400;

/// The API token, never shown.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// Where the token comes from: read again for each request, so a credential
/// replaced on the node is used from the next call on.
pub trait TokenSource: Send + Sync {
    fn token(&self) -> Result<Token, String>;
}

/// One token, for a test or a stand-in.
pub struct FixedToken(pub Token);

impl TokenSource for FixedToken {
    fn token(&self) -> Result<Token, String> {
        Ok(self.0.clone())
    }
}

/// Why a call failed. Its text never holds the token.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ApiError {
    /// The token could not be had: no credential, or none usable here.
    #[error("{0}")]
    Token(String),
    /// The API answered with an error status.
    #[error("Sprites API {call}: {status}{}: {message}", code.as_deref().map(|c| format!(" {c}")).unwrap_or_default())]
    Status {
        call: String,
        status: u16,
        code: Option<String>,
        message: String,
    },
    /// The request did not complete.
    #[error("Sprites API {call}: {message}")]
    Transport { call: String, message: String },
    /// A streamed answer said the operation failed after it started.
    #[error("Sprites API {call}: {message}")]
    Failed { call: String, message: String },
}

impl ApiError {
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        self.status() == Some(404)
    }

    /// The token was refused, or may not do this.
    pub fn is_auth(&self) -> bool {
        matches!(self.status(), Some(401 | 403))
    }
}

/// A sprite as the API reports it; only what this driver reads.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Sprite {
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at_ms: Option<i64>,
    #[serde(default)]
    pub stop_reason: Option<StopReason>,
    #[serde(default)]
    pub spend_limit: Option<SpendLimit>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub config: Option<Value>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct StopReason {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct SpendLimit {
    #[serde(default)]
    pub amount_cents: Option<i64>,
    #[serde(default)]
    pub month_spend_cents: Option<i64>,
    #[serde(default)]
    pub reached: bool,
}

/// One rule of a sprite's network policy as the node writes it: an address
/// allowed, for a sprite that dials the node, or every domain denied, for
/// one the node connects in to. Never a domain allowed (a domain rule has
/// Fly's proxy end TLS, which the supervisor's pinned connection to the
/// node refuses and which would show Fly the traffic), and never no rule at
/// all: an empty policy is Fly's open egress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyRule {
    Allow(AddressRule),
    /// `{"domain": "*", "action": "deny"}`: nothing is reached, by name or
    /// by address.
    DenyAll,
}

impl PolicyRule {
    pub fn json(&self) -> Value {
        match self {
            PolicyRule::Allow(rule) => json!(rule),
            PolicyRule::DenyAll => json!({ "domain": "*", "action": "deny" }),
        }
    }

    /// A rule as the API reads it back: one of the two kinds the node
    /// writes, exactly, or its JSON.
    pub fn read(rule: Value) -> Result<PolicyRule, Value> {
        let Some(fields) = rule.as_object() else {
            return Err(rule);
        };
        if fields.len() == 2 && rule["domain"] == "*" && rule["action"] == "deny" {
            return Ok(PolicyRule::DenyAll);
        }
        let allow = fields.get("action").is_none_or(|a| a == "allow");
        match (fields.get("domain"), allow) {
            (None, true) => serde_json::from_value(rule.clone())
                .map(PolicyRule::Allow)
                .map_err(|_| rule),
            _ => Err(rule),
        }
    }
}

impl std::fmt::Display for PolicyRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyRule::Allow(rule) => rule.fmt(f),
            PolicyRule::DenyAll => f.write_str("deny every domain"),
        }
    }
}

/// An address a sprite's network policy allows.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AddressRule {
    pub address: String,
    pub protocol: String,
    pub port: u16,
}

impl AddressRule {
    pub fn tcp(address: impl Into<String>, port: u16) -> Self {
        Self {
            address: address.into(),
            protocol: "tcp".into(),
            port,
        }
    }
}

impl std::fmt::Display for AddressRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}:{}", self.protocol, self.address, self.port)
    }
}

/// A sprite to make: auto-idle off (the node decides when it sleeps), no
/// labels (a token restricted to a name prefix may not choose them).
#[derive(Debug, Clone, PartialEq)]
pub struct Create {
    pub name: String,
    /// `None`: the API's own image.
    pub image: Option<String>,
    pub cpus: Option<u32>,
    pub ram_gb: Option<u32>,
}

impl Create {
    fn body(&self) -> Value {
        let mut config = json!({ "auto_idle": false });
        if let Some(image) = &self.image {
            config["image_url"] = json!(image);
        }
        if let Some(cpus) = self.cpus {
            config["max_cpus"] = json!(cpus);
        }
        if let Some(ram) = self.ram_gb {
            config["max_ram_gb"] = json!(ram);
        }
        json!({ "name": self.name, "start": true, "config": config })
    }
}

/// A command run in a sprite (`POST /exec`), to its end.
#[derive(Debug, Clone, Default)]
pub struct Exec {
    pub argv: Vec<String>,
    /// Empty: the image's default user.
    pub user: String,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

/// How an exec ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub exit_status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// How a suspend ended: whether the sprite's memory was kept, and if not,
/// why (`network_policy`, `ephemeral_disk`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    pub mode: Option<String>,
    pub reason: Option<String>,
    pub status: Option<String>,
}

/// What `GET /v1/sprites` gives back for one page.
#[derive(Debug, Deserialize)]
struct ListPage {
    #[serde(default)]
    sprites: Vec<Sprite>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    next_continuation_token: Option<String>,
}

/// The API's client.
#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: String,
    token: Arc<dyn TokenSource>,
    /// The first wait between attempts, doubled each time.
    backoff: Duration,
}

impl Api {
    pub fn new(base: &str, token: Arc<dyn TokenSource>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(660))
            .user_agent(concat!("tracon/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Self {
            http,
            base: base.trim_end_matches('/').to_string(),
            token,
            backoff: Duration::from_secs(1),
        }
    }

    /// Wait `first` before a second attempt rather than a second.
    pub fn with_backoff(mut self, first: Duration) -> Self {
        self.backoff = first;
        self
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Every sprite whose name starts with `prefix`, across pages.
    pub async fn list(&self, prefix: &str) -> Result<Vec<Sprite>, ApiError> {
        let mut out = Vec::new();
        let mut next: Option<String> = None;
        loop {
            let mut query = vec![
                ("prefix", prefix.to_string()),
                ("max_results", "100".into()),
            ];
            if let Some(token) = &next {
                query.push(("continuation_token", token.clone()));
            }
            let page: ListPage = self
                .json(reqwest::Method::GET, "/v1/sprites", &query, None, true)
                .await?;
            // The prefix is the API's filter; this keeps a stand-in that
            // ignores it from handing back another node's.
            out.extend(
                page.sprites
                    .into_iter()
                    .filter(|s| s.name.starts_with(prefix)),
            );
            match (page.has_more, page.next_continuation_token) {
                (true, Some(token)) if !token.is_empty() && next.as_ref() != Some(&token) => {
                    next = Some(token)
                }
                _ => return Ok(out),
            }
        }
    }

    /// The sprite `name`, or `None` where there is none.
    pub async fn get(&self, name: &str) -> Result<Option<Sprite>, ApiError> {
        match self
            .json(reqwest::Method::GET, &path(name, ""), &[], None, true)
            .await
        {
            Ok(sprite) => Ok(Some(sprite)),
            Err(error) if error.is_not_found() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Make a sprite and start it. Sent once more only when the API said
    /// it was rate limited, which made nothing.
    pub async fn create(&self, create: &Create) -> Result<Sprite, ApiError> {
        self.json(
            reqwest::Method::POST,
            "/v1/sprites",
            &[],
            Some(create.body()),
            false,
        )
        .await
    }

    /// Remove the sprite `name`; one already gone is not an error.
    pub async fn delete(&self, name: &str) -> Result<(), ApiError> {
        match self
            .send(reqwest::Method::DELETE, &path(name, ""), &[], None, true)
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Start (or resume) the sprite, to its end of the stream.
    pub async fn start(&self, name: &str) -> Result<(), ApiError> {
        let call = format!("POST {}", path(name, "/start"));
        let text = self
            .send(
                reqwest::Method::POST,
                &path(name, "/start"),
                &[],
                None,
                true,
            )
            .await?;
        events(&call, &text).map(|_| ())
    }

    /// Suspend the sprite: memory and disk kept, unless the stream says
    /// why not.
    pub async fn suspend(&self, name: &str) -> Result<Stopped, ApiError> {
        let call = format!("POST {}", path(name, "/suspend"));
        let text = self
            .send(
                reqwest::Method::POST,
                &path(name, "/suspend"),
                &[],
                None,
                true,
            )
            .await?;
        let events = events(&call, &text)?;
        let stopped = events
            .iter()
            .rev()
            .find(|e| e["type"] == "sprite_stopped")
            .ok_or_else(|| ApiError::Failed {
                call: call.clone(),
                message: "the stream ended without the sprite stopping".into(),
            })?;
        let field = |name: &str| stopped[name].as_str().map(str::to_string);
        Ok(Stopped {
            mode: field("mode"),
            reason: field("reason"),
            status: field("status"),
        })
    }

    /// Run a command to its end. Not sent twice: a command may not be safe
    /// to run again.
    pub async fn exec(&self, name: &str, exec: &Exec) -> Result<Ran, ApiError> {
        let call = format!("POST {}", path(name, "/exec"));
        let mut body = json!({
            "argv": exec.argv,
            "stream": false,
            "timeout_ms": exec.timeout.as_millis().clamp(1000, 600_000) as u64,
        });
        if !exec.user.is_empty() {
            body["user"] = json!(exec.user);
        }
        if !exec.env.is_empty() {
            body["env"] = Value::Object(
                exec.env
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect(),
            );
        }
        let text = self
            .send(
                reqwest::Method::POST,
                &path(name, "/exec"),
                &[],
                Some(body),
                false,
            )
            .await?;
        let events = events(&call, &text)?;
        let done = events
            .iter()
            .rev()
            .find(|e| e["type"] == "exec")
            .ok_or_else(|| ApiError::Failed {
                call: call.clone(),
                message: "the stream ended without the command's exit".into(),
            })?;
        Ok(Ran {
            exit_status: done["exit_status"].as_i64().unwrap_or(-1) as i32,
            stdout: done["stdout"].as_str().unwrap_or_default().to_string(),
            stderr: done["stderr"].as_str().unwrap_or_default().to_string(),
        })
    }

    /// Replace the sprite's network policy with `rules`. No rules at all is
    /// refused here, never sent: the API reads an empty list as open
    /// egress.
    pub async fn set_policy(&self, name: &str, rules: &[PolicyRule]) -> Result<(), ApiError> {
        let call = format!("POST {}", path(name, "/policy/network"));
        if rules.is_empty() {
            return Err(ApiError::Failed {
                call,
                message: "no rules is an open network, never set".into(),
            });
        }
        let rules: Vec<Value> = rules.iter().map(PolicyRule::json).collect();
        self.send(
            reqwest::Method::POST,
            &path(name, "/policy/network"),
            &[],
            Some(json!({ "rules": rules })),
            true,
        )
        .await
        .map(|_| ())
    }

    /// The sprite's network policy as the API holds it. A rule that is not
    /// one the node writes is kept as its JSON, so a reader can see it is
    /// there.
    pub async fn policy(&self, name: &str) -> Result<Vec<Result<PolicyRule, Value>>, ApiError> {
        let body: Value = self
            .json(
                reqwest::Method::GET,
                &path(name, "/policy/network"),
                &[],
                None,
                true,
            )
            .await?;
        Ok(body["rules"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(PolicyRule::read)
            .collect())
    }

    /// Write `bytes` to `at` in the sprite, as root, with `mode` (octal),
    /// its directories made. Sent again where that is safe: the same bytes
    /// to the same path.
    pub async fn fs_write(
        &self,
        name: &str,
        at: &str,
        mode: &str,
        bytes: Bytes,
    ) -> Result<(), ApiError> {
        self.send_body(
            reqwest::Method::PUT,
            &path(name, "/fs/write"),
            &[
                ("path", at.to_string()),
                ("mode", mode.to_string()),
                ("mkdirParents", "true".into()),
            ],
            Some(Body::Bytes(bytes)),
            true,
        )
        .await
        .map(|_| ())
    }

    /// End the exec session `session` with SIGKILL. One already over (410)
    /// or gone (404) is not an error.
    pub async fn kill_exec(&self, name: &str, session: &str) -> Result<(), ApiError> {
        let escaped: String = url::form_urlencoded::byte_serialize(session.as_bytes()).collect();
        match self
            .send(
                reqwest::Method::POST,
                &path(name, &format!("/exec/{escaped}/kill")),
                &[],
                Some(json!({ "signal": "KILL" })),
                true,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if matches!(error.status(), Some(404 | 410)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Start `argv` in the sprite over a WebSocket (see the module), as the
    /// image's user, and wait up to `within` for its session: the socket
    /// and the session's id. The token goes in the upgrade's
    /// `Authorization` header and nowhere else.
    pub async fn exec_socket(
        &self,
        name: &str,
        argv: &[String],
        within: Duration,
    ) -> Result<ExecSocket, ApiError> {
        let at = path(name, "/exec");
        let call = format!("GET {at} (WebSocket)");
        let token = self.token.token().map_err(ApiError::Token)?;
        let failed = |message: String| ApiError::Transport {
            call: call.clone(),
            message: scrub(&message, &token),
        };
        let mut url = url::Url::parse(&format!("{}{at}", self.base))
            .map_err(|e| failed(format!("the API's URL: {e}")))?;
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            other => return Err(failed(format!("the API's URL is {other}://"))),
        };
        url.set_scheme(if tls { "wss" } else { "ws" })
            .map_err(|_| failed("the API's URL cannot be a WebSocket's".into()))?;
        {
            let mut query = url.query_pairs_mut();
            for arg in argv {
                query.append_pair("cmd", arg);
            }
        }
        let host = url
            .host_str()
            .ok_or_else(|| failed("the API's URL names no host".into()))?
            .to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let opened = tokio::time::timeout(within, async {
            use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
            use tokio_tungstenite::tungstenite::http::HeaderValue;
            let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
                .await
                .map_err(|e| failed(e.to_string()))?;
            tcp.set_nodelay(true).map_err(|e| failed(e.to_string()))?;
            let stream: tracon_sandbox::carrier::BoxedIo = match tls {
                false => Box::new(tcp),
                true => {
                    let server =
                        tokio_rustls::rustls::pki_types::ServerName::try_from(host.clone())
                            .map_err(|e| failed(e.to_string()))?;
                    Box::new(
                        tokio_rustls::TlsConnector::from(web_roots())
                            .connect(server, tcp)
                            .await
                            .map_err(|e| failed(e.to_string()))?,
                    )
                }
            };
            let mut request = url
                .as_str()
                .into_client_request()
                .map_err(|e| failed(e.to_string()))?;
            let headers = request.headers_mut();
            let bearer = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| failed("the token cannot be sent in a header".into()))?;
            headers.insert("Authorization", bearer);
            headers.insert("Sprites-Api-Version", HeaderValue::from_static(API_VERSION));
            headers.insert(
                "User-Agent",
                HeaderValue::from_static(concat!("tracon/", env!("CARGO_PKG_VERSION"))),
            );
            let config = WebSocketConfig::default().write_buffer_size(0);
            let (mut socket, _) =
                tokio_tungstenite::client_async_with_config(request, stream, Some(config))
                    .await
                    .map_err(|e| match e {
                        tokio_tungstenite::tungstenite::Error::Http(response) => {
                            let status = response.status().as_u16();
                            let body = response
                                .body()
                                .as_deref()
                                .map(String::from_utf8_lossy)
                                .unwrap_or_default()
                                .into_owned();
                            let (code, message) = error_of(&body);
                            ApiError::Status {
                                call: call.clone(),
                                status,
                                code: code.map(|c| scrub(&c, &token)),
                                message: scrub(&message, &token),
                            }
                        }
                        other => failed(other.to_string()),
                    })?;
            loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        let info: Value = serde_json::from_str(text.as_str()).unwrap_or_default();
                        match info["type"].as_str() {
                            Some("session_info") => {
                                let session = info["session_id"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .ok_or_else(|| failed("session_info names no session".into()))?
                                    .to_string();
                                return Ok(ExecSocket { session, socket });
                            }
                            Some("error") => {
                                return Err(ApiError::Failed {
                                    call: call.clone(),
                                    message: scrub(&text, &token),
                                })
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        return Err(failed(format!(
                            "closed before the session started: {}",
                            frame.map(|f| f.reason.to_string()).unwrap_or_default()
                        )))
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(failed(e.to_string())),
                    None => return Err(failed("closed before the session started".into())),
                }
            }
        })
        .await;
        opened.unwrap_or_else(|_| {
            Err(failed(format!(
                "no session within {} s",
                within.as_secs_f32()
            )))
        })
    }

    /// Define the service `service` and start it.
    pub async fn put_service(
        &self,
        name: &str,
        service: &str,
        body: Value,
    ) -> Result<(), ApiError> {
        let at = path(name, &format!("/services/{service}"));
        let call = format!("PUT {at}");
        let text = self
            .send(reqwest::Method::PUT, &at, &[], Some(body), true)
            .await?;
        events(&call, &text).map(|_| ())
    }

    /// Hold the sprite to `cents` a month.
    pub async fn set_spend_limit(&self, name: &str, cents: u64) -> Result<(), ApiError> {
        let at = path(name, "");
        let call = format!("PUT {at}");
        let text = self
            .send(
                reqwest::Method::PUT,
                &at,
                &[],
                Some(json!({ "spend_limit": { "amount_cents": cents } })),
                true,
            )
            .await?;
        events(&call, &text).map(|_| ())
    }

    /// [`Self::send_body`] with a JSON body.
    async fn send(
        &self,
        method: reqwest::Method,
        at: &str,
        query: &[(&str, String)],
        body: Option<Value>,
        idempotent: bool,
    ) -> Result<String, ApiError> {
        self.send_body(method, at, query, body.map(Body::Json), idempotent)
            .await
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        at: &str,
        query: &[(&str, String)],
        body: Option<Value>,
        idempotent: bool,
    ) -> Result<T, ApiError> {
        let call = format!("{method} {at}");
        let text = self.send(method, at, query, body, idempotent).await?;
        serde_json::from_str(&text).map_err(|e| ApiError::Failed {
            call,
            message: format!("unexpected answer: {e}"),
        })
    }

    /// One request, sent again as the module says; the body of a 2xx.
    async fn send_body(
        &self,
        method: reqwest::Method,
        at: &str,
        query: &[(&str, String)],
        body: Option<Body>,
        idempotent: bool,
    ) -> Result<String, ApiError> {
        let call = format!("{method} {at}");
        let token = self.token.token().map_err(ApiError::Token)?;
        let scrub = |text: &str| scrub(text, &token);
        let mut wait = self.backoff;
        for attempt in 1..=ATTEMPTS {
            let mut request = self
                .http
                .request(method.clone(), format!("{}{at}", self.base))
                .bearer_auth(token.expose())
                .header("Sprites-Api-Version", API_VERSION)
                .query(query);
            match &body {
                Some(Body::Json(body)) => request = request.json(body),
                Some(Body::Bytes(bytes)) => {
                    request = request
                        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                        .body(bytes.clone())
                }
                None => {}
            }
            let last = attempt == ATTEMPTS;
            let response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    // reqwest's text names the URL, which holds no secret;
                    // scrubbed all the same.
                    let message = scrub(&error.without_url().to_string());
                    if idempotent && !last {
                        tracing::debug!(%call, attempt, error = %message, "Sprites API request failed; trying again");
                        tokio::time::sleep(wait).await;
                        wait = (wait * 2).min(MAX_WAIT);
                        continue;
                    }
                    return Err(ApiError::Transport { call, message });
                }
            };
            let status = response.status();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let text = response.text().await.map_err(|e| ApiError::Transport {
                call: call.clone(),
                message: scrub(&e.without_url().to_string()),
            })?;
            if status.is_success() {
                return Ok(text);
            }
            let again = status.as_u16() == 429 || (idempotent && status.is_server_error());
            if again && !last {
                let pause = retry_after.unwrap_or(wait).min(MAX_WAIT);
                tracing::debug!(%call, attempt, status = status.as_u16(), "Sprites API asked to wait; trying again");
                tokio::time::sleep(pause).await;
                wait = (wait * 2).min(MAX_WAIT);
                continue;
            }
            let (code, message) = error_of(&text);
            return Err(ApiError::Status {
                call,
                status: status.as_u16(),
                code: code.map(|c| scrub(&c)),
                message: scrub(&message),
            });
        }
        unreachable!("the last attempt returns")
    }
}

/// What a request carries.
enum Body {
    Json(Value),
    /// A file's bytes, as `application/octet-stream`.
    Bytes(Bytes),
}

/// A command running in a sprite over a WebSocket ([`Api::exec_socket`]).
pub struct ExecSocket {
    /// The exec session's id, which [`Api::kill_exec`] ends.
    pub session: String,
    pub socket: WebSocketStream<tracon_sandbox::carrier::BoxedIo>,
}

/// TLS to the API, checked against the public web's roots.
fn web_roots() -> Arc<tokio_rustls::rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<tokio_rustls::rustls::ClientConfig>> =
        std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = tokio_rustls::rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            Arc::new(
                tokio_rustls::rustls::ClientConfig::builder_with_provider(Arc::new(
                    tokio_rustls::rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .expect("ring supports the default versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
            )
        })
        .clone()
}

/// `/v1/sprites/<name><rest>`, the name escaped as a path segment.
fn path(name: &str, rest: &str) -> String {
    let escaped: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    format!("/v1/sprites/{escaped}{rest}")
}

/// `text` with every copy of the token taken out.
fn scrub(text: &str, token: &Token) -> String {
    match token.expose().trim() {
        "" => text.to_string(),
        secret => text.replace(secret, "<token>"),
    }
}

/// The code and message of an error body, in either of the API's shapes
/// (`{"error": "...", "code": "..."}` or `{"error": {"code", "message"}}`),
/// else the start of the body.
fn error_of(text: &str) -> (Option<String>, String) {
    let Ok(body) = serde_json::from_str::<Value>(text) else {
        let cut: String = text.chars().take(ERROR_BODY).collect();
        return (None, cut.trim().to_string());
    };
    match &body["error"] {
        Value::String(message) => (body["code"].as_str().map(str::to_string), message.clone()),
        Value::Object(inner) => (
            inner
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string),
            inner
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        _ => (
            body["code"].as_str().map(str::to_string),
            body["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| text.chars().take(ERROR_BODY).collect()),
        ),
    }
}

/// The events of an NDJSON answer (one JSON object a line); an `error`
/// event fails the call. A plain JSON body is one event.
fn events(call: &str, text: &str) -> Result<Vec<Value>, ApiError> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event["type"] == "error" {
            let message = match &event["error"] {
                Value::String(message) => message.clone(),
                Value::Object(inner) => inner
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("failed")
                    .to_string(),
                _ => "failed".into(),
            };
            return Err(ApiError::Failed {
                call: call.to_string(),
                message,
            });
        }
        out.push(event);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_create_turns_auto_idle_off_and_names_no_labels() {
        let body = Create {
            name: "tracon-1234abcd-h-x".into(),
            image: None,
            cpus: Some(2),
            ram_gb: Some(4),
        }
        .body();
        assert_eq!(body["config"]["auto_idle"], false);
        assert_eq!(body["config"]["max_cpus"], 2);
        assert_eq!(body["start"], true);
        assert!(body.get("labels").is_none());
        assert!(body["config"].get("image_url").is_none());
    }

    #[test]
    fn errors_are_read_in_both_shapes() {
        assert_eq!(
            error_of(r#"{"error":"sprite not found","code":"not_found"}"#),
            (Some("not_found".into()), "sprite not found".into())
        );
        assert_eq!(
            error_of(r#"{"error":{"code":"rate_limited","message":"slow down"}}"#),
            (Some("rate_limited".into()), "slow down".into())
        );
        assert_eq!(error_of("bad gateway"), (None, "bad gateway".into()));
    }

    #[test]
    fn an_error_event_fails_the_stream() {
        let text = "{\"type\":\"sprite_status\"}\n{\"type\":\"error\",\"error\":{\"code\":\"x\",\"message\":\"no room\"}}\n";
        let error = events("POST /x", text).unwrap_err();
        assert_eq!(error.to_string(), "Sprites API POST /x: no room");
    }

    #[test]
    fn the_token_is_scrubbed_and_never_debugged() {
        let token = Token::new("sekrit-token-value");
        assert_eq!(scrub("echo sekrit-token-value!", &token), "echo <token>!");
        assert!(!format!("{token:?}").contains("sekrit"));
    }
}
