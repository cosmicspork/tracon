//! A stand-in for the Sprites API, for tests: the calls the driver makes,
//! answered in the shapes the live API was seen to answer in (API version
//! 2026-12-01), with every request recorded. It runs nothing: an exec is
//! answered from what its script asks for.
//!
//! It also serves a release under `/releases`: the bundle's `.sha256`, for
//! the digest the driver reads before it makes a sprite, and the archives a
//! test publishes there, which a sprite's fetch is answered from.
//!
//! A file write keeps the file's bytes in the sprite, and the exec that
//! installs a bundle written in parts joins them and checks their digest as
//! the real script does. An exec over a WebSocket echoes what it is sent
//! on stdin back on stdout, and exits when stdin ends; or, where the test
//! names a socket, carries it to that socket as `tracon-sandbox relay`
//! would.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::Router;
use serde_json::{json, Value};

/// The token the stand-in accepts unless told otherwise.
pub const STUB_TOKEN: &str = "stub-token-0123456789abcdef";

/// One request as it arrived.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    /// The `Authorization` header was the accepted token.
    pub authorized: bool,
    pub version: Option<String>,
    pub body: Value,
}

#[derive(Debug, Clone, Default)]
pub struct StubSprite {
    pub status: String,
    pub created_at_ms: i64,
    pub config: Value,
    pub policy: Vec<Value>,
    pub services: BTreeMap<String, Value>,
    pub spend_cents: Option<u64>,
    /// What the file writes left, by path.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The digest of the bundle an install exec checked and unpacked.
    pub installed: Option<String>,
    /// Each bundle exec as it ran: `fetch`, `unpack` or `write-in`, then
    /// `open` where the sprite had no policy yet, else `closed`.
    pub bundle_execs: Vec<String>,
}

/// One exec over a WebSocket.
#[derive(Debug, Clone)]
pub struct WsExec {
    pub sprite: String,
    pub id: String,
    pub argv: Vec<String>,
    /// The sprite's status when it was asked for: an exec starts a sprite
    /// that is not running.
    pub found: String,
    /// Still open on the stand-in's side.
    pub open: bool,
}

/// A queued answer: status, `Retry-After` seconds, body.
pub type Failure = (u16, Option<u64>, String);

#[derive(Default)]
pub struct Inner {
    pub seen: Vec<Seen>,
    pub sprites: BTreeMap<String, StubSprite>,
    /// Answers given before any other, for a path that contains the key:
    /// `(status, retry_after, body)`.
    pub queued: Vec<(String, VecDeque<Failure>)>,
    /// Refuse to set a spend limit, as a token scoped to a name prefix is.
    pub refuse_spend_limit: bool,
    /// Refuse an `image_url`, as a token scoped to a name prefix is.
    pub refuse_image: bool,
    /// The uid and gid an exec of `id` reports.
    pub uid: (u32, u32),
    /// An exec whose script contains the key exits with this status and
    /// says this on stderr.
    pub exec_fails: Vec<(String, i32, String)>,
    /// Suspend stops warm, with this reason, rather than keeping memory.
    pub suspend_reason: Option<String>,
    /// The policy readback adds this rule, as a tampered policy would.
    pub extra_rule: Option<Value>,
    /// The `.sha256` a release serves.
    pub bundle_sha256: String,
    /// The release serves no `.sha256`: a version never published.
    pub unpublished: bool,
    /// What the release serves besides, by file name.
    pub release_files: BTreeMap<String, Vec<u8>>,
    /// A sprite's fetch gets other bytes than the release serves.
    pub fetch_corrupt: bool,
    /// What a sprite fetched changes after its fetch checked it.
    pub fetch_tamper: bool,
    pub token: String,
    /// Every exec over a WebSocket, in order.
    pub ws_execs: Vec<WsExec>,
    /// The exec sessions killed, as `sprite/id`.
    pub killed: Vec<String>,
    /// An exec of `tracon-sandbox relay` over a WebSocket connects here, as
    /// the relay connects to its supervisor's socket, rather than echoing.
    pub relay_to: Option<std::path::PathBuf>,
}

/// The stand-in, listening on loopback until dropped.
#[derive(Clone)]
pub struct Stub {
    pub url: String,
    pub inner: Arc<Mutex<Inner>>,
    task: Arc<tokio::task::JoinHandle<()>>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        if Arc::strong_count(&self.task) == 1 {
            self.task.abort();
        }
    }
}

impl Stub {
    pub async fn start() -> Stub {
        let inner = Arc::new(Mutex::new(Inner {
            uid: (1001, 1001),
            bundle_sha256: "ab".repeat(32),
            token: STUB_TOKEN.into(),
            ..Default::default()
        }));
        let app = Router::new()
            .route("/releases/{*rest}", get(release))
            .route("/v1/sprites/{name}/exec", get(ws_exec).post(api))
            .route("/v1/{*rest}", any(api))
            .with_state(inner.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Stub {
            url,
            inner,
            task: Arc::new(task),
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.inner.lock().unwrap().seen.clone()
    }

    /// The requests whose `METHOD path` contains `what`.
    pub fn calls(&self, what: &str) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|s| format!("{} {}", s.method, s.path).contains(what))
            .collect()
    }

    pub fn sprite(&self, name: &str) -> Option<StubSprite> {
        self.inner.lock().unwrap().sprites.get(name).cloned()
    }

    pub fn names(&self) -> Vec<String> {
        self.inner.lock().unwrap().sprites.keys().cloned().collect()
    }

    /// Answer the next request whose path contains `path` with `status`.
    pub fn queue(&self, path: &str, status: u16, retry_after: Option<u64>, body: &str) {
        let mut inner = self.inner.lock().unwrap();
        match inner.queued.iter_mut().find(|(p, _)| p == path) {
            Some((_, q)) => q.push_back((status, retry_after, body.into())),
            None => inner.queued.push((
                path.into(),
                VecDeque::from([(status, retry_after, body.into())]),
            )),
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        f(&mut self.inner.lock().unwrap())
    }

    /// A sprite made outside the driver, as another node's or one left by
    /// a node that stopped.
    pub fn add(&self, name: &str, status: &str, created_at_ms: i64) {
        self.with(|inner| {
            inner.sprites.insert(
                name.into(),
                StubSprite {
                    status: status.into(),
                    created_at_ms,
                    config: json!({}),
                    ..Default::default()
                },
            )
        });
    }
}

async fn release(State(inner): State<Arc<Mutex<Inner>>>, Path(rest): Path<String>) -> Response {
    let inner = inner.lock().unwrap();
    match rest.rsplit_once('/') {
        Some((_, file)) if file.ends_with(".sha256") && !inner.unpublished => {
            let name = file.trim_end_matches(".sha256");
            (StatusCode::OK, format!("{}  {name}\n", inner.bundle_sha256)).into_response()
        }
        Some((_, file)) => match inner.release_files.get(file) {
            Some(bytes) => (StatusCode::OK, bytes.clone()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn error(status: StatusCode, message: &str, code: &str) -> Response {
    (
        status,
        axum::Json(json!({ "error": message, "code": code })),
    )
        .into_response()
}

fn ndjson(lines: &[Value]) -> Response {
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    (
        StatusCode::OK,
        [("content-type", "application/x-ndjson")],
        body,
    )
        .into_response()
}

fn sprite_json(name: &str, s: &StubSprite) -> Value {
    json!({
        "id": format!("sprite-{name}"),
        "name": name,
        "status": s.status,
        "created_at_ms": s.created_at_ms,
        "config": s.config,
        "spend_limit": { "amount_cents": s.spend_cents, "month_spend_cents": 0, "reached": false },
        "backend": "sprites_2",
    })
}

async fn api(
    State(inner): State<Arc<Mutex<Inner>>>,
    method: Method,
    uri: Uri,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut guard = inner.lock().unwrap();
    let inner = &mut *guard;
    let path = uri.path().to_string();
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let authorized = auth == format!("Bearer {}", inner.token);
    let raw = body;
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    inner.seen.push(Seen {
        method: method.to_string(),
        path: path.clone(),
        query: uri.query().unwrap_or_default().to_string(),
        authorized,
        version: headers
            .get("sprites-api-version")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        body: body.clone(),
    });
    if !authorized {
        return error(
            StatusCode::UNAUTHORIZED,
            "authentication failed",
            "unauthorized",
        );
    }
    for (key, queue) in inner.queued.iter_mut() {
        if path.contains(key.as_str()) {
            if let Some((status, retry_after, text)) = queue.pop_front() {
                let mut response = (StatusCode::from_u16(status).unwrap(), text).into_response();
                if let Some(secs) = retry_after {
                    response
                        .headers_mut()
                        .insert("retry-after", secs.to_string().parse().unwrap());
                }
                return response;
            }
        }
    }
    let parts: Vec<&str> = path.trim_start_matches("/v1/").split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["sprites"]) => {
            let prefix = query.get("prefix").cloned().unwrap_or_default();
            let sprites: Vec<Value> = inner
                .sprites
                .iter()
                .filter(|(name, _)| name.starts_with(&prefix))
                .map(|(name, s)| sprite_json(name, s))
                .collect();
            axum::Json(json!({
                "sprites": sprites,
                "has_more": false,
                "next_continuation_token": null,
                "running_limit": 100,
            }))
            .into_response()
        }
        ("POST", ["sprites"]) => {
            let name = body["name"].as_str().unwrap_or_default().to_string();
            if body.get("labels").is_some() {
                return error(
                    StatusCode::FORBIDDEN,
                    "this token cannot choose sprite labels",
                    "forbidden",
                );
            }
            if inner.refuse_image && body["config"].get("image_url").is_some() {
                return error(
                    StatusCode::FORBIDDEN,
                    "this token cannot choose a sprite's cluster or provider parameters",
                    "forbidden",
                );
            }
            if inner.sprites.contains_key(&name) {
                return error(
                    StatusCode::CONFLICT,
                    "a sprite with that name exists",
                    "already_exists",
                );
            }
            let status = match body["start"].as_bool() {
                Some(true) => "running",
                _ => "cold",
            };
            let sprite = StubSprite {
                status: status.into(),
                created_at_ms: crate::store::now_ms(),
                config: body["config"].clone(),
                ..Default::default()
            };
            let out = sprite_json(&name, &sprite);
            inner.sprites.insert(name, sprite);
            (StatusCode::CREATED, axum::Json(out)).into_response()
        }
        (m, ["sprites", name, rest @ ..]) => {
            let name = name.to_string();
            if m == "DELETE" && rest.is_empty() {
                inner.sprites.remove(&name);
                return StatusCode::NO_CONTENT.into_response();
            }
            if let ("POST", ["exec", id, "kill"]) = (m, rest) {
                let open = inner
                    .ws_execs
                    .iter_mut()
                    .find(|e| e.sprite == name && e.id == *id);
                return match open {
                    Some(exec) if exec.open => {
                        exec.open = false;
                        inner.killed.push(format!("{name}/{id}"));
                        ndjson(&[json!({"type": "signal", "signal": "KILL"})])
                    }
                    Some(_) => error(
                        StatusCode::GONE,
                        "the session has exited",
                        "exec_session_exited",
                    ),
                    None => error(StatusCode::NOT_FOUND, "no such session", "not_found"),
                };
            }
            let refuse_spend = inner.refuse_spend_limit;
            let uid = inner.uid;
            let fails = inner.exec_fails.clone();
            let suspend_reason = inner.suspend_reason.clone();
            let extra = inner.extra_rule.clone();
            let release = inner.release_files.clone();
            let (corrupt, tamper) = (inner.fetch_corrupt, inner.fetch_tamper);
            let Some(sprite) = inner.sprites.get_mut(&name) else {
                return error(StatusCode::NOT_FOUND, "sprite not found", "not_found");
            };
            match (m, rest) {
                ("GET", []) => axum::Json(sprite_json(&name, sprite)).into_response(),
                ("PUT", []) => {
                    if body.get("spend_limit").is_some() {
                        if refuse_spend {
                            return error(
                                StatusCode::FORBIDDEN,
                                "token does not allow this request: resource_unspecified",
                                "forbidden",
                            );
                        }
                        sprite.spend_cents = body["spend_limit"]["amount_cents"].as_u64();
                    }
                    ndjson(&[json!({"type": "sprite_updated", "name": name})])
                }
                ("POST", ["start"]) => {
                    let from = sprite.status.clone();
                    sprite.status = "running".into();
                    match from.as_str() {
                        "suspended" | "warm" => ndjson(&[
                            json!({"type": "sprite_status", "status": "starting"}),
                            json!({"type": "sprite_resumed", "from": from, "status": "running"}),
                        ]),
                        _ => ndjson(&[
                            json!({"type": "sprite_status", "status": "starting"}),
                            json!({"type": "vm", "status": "running"}),
                        ]),
                    }
                }
                ("POST", ["suspend"]) => match suspend_reason {
                    Some(reason) => {
                        sprite.status = "warm".into();
                        ndjson(&[
                            json!({"type": "sprite_stopped", "mode": "warm", "reason": reason, "status": "warm_stopped"}),
                        ])
                    }
                    None => {
                        sprite.status = "suspended".into();
                        ndjson(&[
                            json!({"type": "sprite_stopped", "mode": "suspend", "status": "suspended"}),
                        ])
                    }
                },
                ("POST", ["exec"]) => {
                    let script = body["argv"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    let state = match sprite.policy.is_empty() {
                        true => "open",
                        false => "closed",
                    };
                    let run = body["argv"][2].as_str().unwrap_or_default();
                    let kind = match run {
                        super::bootstrap::FETCH => Some("fetch"),
                        super::bootstrap::UNPACK => Some("unpack"),
                        super::deliver::INSTALL => Some("write-in"),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        sprite.bundle_execs.push(format!("{kind} {state}"));
                    }
                    if let Some((_, code, stderr)) = fails
                        .iter()
                        .find(|(key, _, _)| script.contains(key.as_str()))
                    {
                        return ndjson(&[
                            json!({"type": "exec", "exit_status": code, "stdout": "", "stderr": stderr}),
                        ]);
                    }
                    if script.contains("TRACON_BUNDLE_PARTS") {
                        return install_parts(sprite, &body["env"]);
                    }
                    if run == super::bootstrap::FETCH {
                        return fetch(sprite, &body["env"], &release, corrupt, tamper);
                    }
                    if run == super::bootstrap::UNPACK {
                        return unpack(sprite, &body["env"]);
                    }
                    let stdout = if script.contains("id -u") {
                        format!("{}\n{}\n", uid.0, uid.1)
                    } else if script.contains("TRACON_BUNDLE_URL") {
                        "installed\n".into()
                    } else if script.contains("TRACON_TOKEN") {
                        "prepared\n".into()
                    } else {
                        String::new()
                    };
                    ndjson(&[
                        json!({"type": "exec_status", "status": "started"}),
                        json!({"type": "exec", "exit_status": 0, "stdout": stdout, "stderr": ""}),
                    ])
                }
                ("PUT", ["fs", "write"]) => {
                    let Some(at) = query.get("path") else {
                        return error(StatusCode::BAD_REQUEST, "path is required", "bad_request");
                    };
                    sprite.files.insert(at.clone(), raw.to_vec());
                    axum::Json(json!({"path": at, "size": raw.len()})).into_response()
                }
                ("POST", ["policy", "network"]) => {
                    sprite.policy = body["rules"].as_array().cloned().unwrap_or_default();
                    axum::Json(json!({"rules": sprite.policy})).into_response()
                }
                ("GET", ["policy", "network"]) => {
                    let mut rules = sprite.policy.clone();
                    rules.extend(extra);
                    axum::Json(json!({ "rules": rules })).into_response()
                }
                ("PUT", ["services", service]) => {
                    sprite.services.insert(service.to_string(), body.clone());
                    axum::Json(json!({"name": service, "state": {"status": "running"}}))
                        .into_response()
                }
                _ => error(StatusCode::NOT_FOUND, "no such route", "not_found"),
            }
        }
        _ => error(StatusCode::NOT_FOUND, "no such route", "not_found"),
    }
}

/// Join the parts a bundle was written in, check them against the digest
/// the exec was given, and say so as the install script does.
fn install_parts(sprite: &mut StubSprite, env: &Value) -> Response {
    use sha2::Digest as _;
    let want = env["TRACON_BUNDLE_SHA256"].as_str().unwrap_or_default();
    let parts: usize = env["TRACON_BUNDLE_PARTS"]
        .as_str()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let written: Vec<&String> = sprite
        .files
        .keys()
        .filter(|k| k.starts_with("/var/tmp/tracon-bundle/part-"))
        .collect();
    let fail = |code: i32, stderr: String| {
        ndjson(&[json!({"type": "exec", "exit_status": code, "stdout": "", "stderr": stderr})])
    };
    if written.len() != parts {
        return fail(4, format!("{} of {parts} parts arrived", written.len()));
    }
    let mut hash = sha2::Sha256::new();
    for key in &written {
        hash.update(&sprite.files[*key]);
    }
    let got = hex::encode(hash.finalize());
    sprite.files.retain(|k, _| {
        !k.starts_with("/var/tmp/tracon-bundle/") && !k.starts_with(super::bootstrap::FETCHED)
    });
    if got != want {
        return fail(1, "/var/tmp/tracon-bundle/bundle.tar.gz: FAILED\n".into());
    }
    sprite.installed = Some(got);
    ndjson(&[
        json!({"type": "exec_status", "status": "started"}),
        json!({"type": "exec", "exit_status": 0, "stdout": "installed\n", "stderr": ""}),
    ])
}

fn exited(code: i32, stdout: &str, stderr: &str) -> Response {
    ndjson(&[
        json!({"type": "exec_status", "status": "started"}),
        json!({"type": "exec", "exit_status": code, "stdout": stdout, "stderr": stderr}),
    ])
}

fn fetched_path() -> String {
    format!("{}/bundle.tar.gz", super::bootstrap::FETCHED)
}

/// `bootstrap::FETCH` as the sprite runs it: the release's file its URL
/// names, checked against the digest it was given, kept only if it matches.
fn fetch(
    sprite: &mut StubSprite,
    env: &Value,
    release: &BTreeMap<String, Vec<u8>>,
    corrupt: bool,
    tamper: bool,
) -> Response {
    use sha2::Digest as _;
    let url = env["TRACON_BUNDLE_URL"].as_str().unwrap_or_default();
    let want = env["TRACON_BUNDLE_SHA256"].as_str().unwrap_or_default();
    sprite
        .files
        .retain(|k, _| !k.starts_with(super::bootstrap::FETCHED));
    let file = url.rsplit('/').next().unwrap_or_default();
    let Some(mut bytes) = release.get(file).cloned() else {
        return exited(22, "", "curl: (22) The requested URL returned error: 404");
    };
    if corrupt {
        bytes.push(0);
    }
    if hex::encode(sha2::Sha256::digest(&bytes)) != want {
        return exited(
            5,
            "",
            &format!("the bundle fetched from {url} does not match its digest"),
        );
    }
    if tamper {
        bytes.push(0);
    }
    sprite.files.insert(fetched_path(), bytes);
    exited(0, "fetched\n", "")
}

/// `bootstrap::UNPACK` as the sprite runs it: what the fetch left, checked
/// again, and installed only if it matches.
fn unpack(sprite: &mut StubSprite, env: &Value) -> Response {
    use sha2::Digest as _;
    let want = env["TRACON_BUNDLE_SHA256"].as_str().unwrap_or_default();
    let fetched = sprite.files.remove(&fetched_path());
    sprite
        .files
        .retain(|k, _| !k.starts_with(super::bootstrap::FETCHED));
    let Some(bytes) = fetched else {
        return exited(
            1,
            "",
            "mv: cannot stat '/var/tmp/tracon-fetch/bundle.tar.gz'",
        );
    };
    let got = hex::encode(sha2::Sha256::digest(&bytes));
    if got != want {
        return exited(1, "", "/var/tmp/tracon-bundle.x/bundle.tar.gz: FAILED");
    }
    sprite.installed = Some(got);
    exited(0, "installed\n", "")
}

/// An exec over a WebSocket: recorded, then echoed.
async fn ws_exec(
    State(inner): State<Arc<Mutex<Inner>>>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let argv: Vec<String> = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .filter(|(k, _)| k == "cmd")
        .map(|(_, v)| v.into_owned())
        .collect();
    let id = {
        let mut guard = inner.lock().unwrap();
        let inner = &mut *guard;
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let authorized = auth == format!("Bearer {}", inner.token);
        inner.seen.push(Seen {
            method: "GET".into(),
            path: uri.path().to_string(),
            query: uri.query().unwrap_or_default().to_string(),
            authorized,
            version: headers
                .get("sprites-api-version")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            body: Value::Null,
        });
        if !authorized {
            return error(
                StatusCode::UNAUTHORIZED,
                "authentication failed",
                "unauthorized",
            );
        }
        let Some(sprite) = inner.sprites.get_mut(&name) else {
            return error(StatusCode::NOT_FOUND, "sprite not found", "not_found");
        };
        let found = std::mem::replace(&mut sprite.status, "running".into());
        let id = format!("{}", 100 + inner.ws_execs.len());
        let relay = match argv.get(1).map(String::as_str) {
            Some("relay") => inner.relay_to.clone(),
            _ => None,
        };
        inner.ws_execs.push(WsExec {
            sprite: name.clone(),
            id: id.clone(),
            argv,
            found,
            open: true,
        });
        (id, relay)
    };
    let (id, relay) = id;
    upgrade.on_upgrade(move |socket| async move {
        match relay {
            Some(path) => carry(socket, inner, name, id, path).await,
            None => echo(socket, inner, name, id).await,
        }
    })
}

/// `tracon-sandbox relay`, as the stand-in runs it: stdin to the socket,
/// the socket to stdout, until either ends or the session is killed.
async fn carry(
    mut socket: WebSocket,
    inner: Arc<Mutex<Inner>>,
    sprite: String,
    id: String,
    path: std::path::PathBuf,
) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let info = json!({"type": "session_info", "session_id": id, "tty": false});
    if socket
        .send(Message::Text(info.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    let Ok(unix) = tokio::net::UnixStream::connect(&path).await else {
        let _ = socket.send(Message::Binary(vec![3u8, 1].into())).await;
        close(&inner, &sprite, &id);
        return;
    };
    let (mut from, mut to) = unix.into_split();
    let mut buf = vec![0u8; 1 << 16];
    let is_open = || {
        inner
            .lock()
            .unwrap()
            .ws_execs
            .iter()
            .any(|e| e.sprite == sprite && e.id == id && e.open)
    };
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    let code = loop {
        tokio::select! {
            _ = tick.tick() => {
                if !is_open() {
                    break 137u8;
                }
            }
            read = from.read(&mut buf) => match read {
                Ok(0) | Err(_) => break 0,
                Ok(n) => {
                    let mut frame = Vec::with_capacity(n + 1);
                    frame.push(1u8);
                    frame.extend_from_slice(&buf[..n]);
                    if socket.send(Message::Binary(frame.into())).await.is_err() {
                        // The client went: the process lives on until it
                        // is killed.
                        while is_open() {
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                        return;
                    }
                }
            },
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(data))) => match data.first() {
                    Some(0) => {
                        if to.write_all(&data[1..]).await.is_err() {
                            break 1;
                        }
                    }
                    Some(4) => {
                        let _ = to.shutdown().await;
                    }
                    _ => {}
                },
                Some(Ok(_)) => {}
                Some(Err(_)) | None => {
                    // As above: the relay keeps its connection to the
                    // supervisor until it is killed.
                    while is_open() {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                    return;
                }
            },
        }
    };
    let _ = socket.send(Message::Binary(vec![3u8, code].into())).await;
    let _ = socket.send(Message::Close(None)).await;
    close(&inner, &sprite, &id);
}

async fn echo(mut socket: WebSocket, inner: Arc<Mutex<Inner>>, sprite: String, id: String) {
    let info = json!({"type": "session_info", "session_id": id, "tty": false});
    if socket
        .send(Message::Text(info.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    let is_open = || {
        inner
            .lock()
            .unwrap()
            .ws_execs
            .iter()
            .any(|e| e.sprite == sprite && e.id == id && e.open)
    };
    loop {
        let next = tokio::time::timeout(std::time::Duration::from_millis(50), socket.recv()).await;
        if !is_open() {
            // Killed: the session ends with the process's exit.
            let _ = socket.send(Message::Binary(vec![3u8, 137].into())).await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
        match next {
            Err(_) => continue,
            Ok(Some(Ok(Message::Binary(data)))) => match data.first() {
                Some(0) => {
                    let mut out = data.to_vec();
                    out[0] = 1;
                    if socket.send(Message::Binary(out.into())).await.is_err() {
                        return;
                    }
                }
                Some(4) => {
                    let _ = socket.send(Message::Binary(vec![3u8, 0].into())).await;
                    let _ = socket.send(Message::Close(None)).await;
                    close(&inner, &sprite, &id);
                    return;
                }
                _ => {}
            },
            Ok(Some(Ok(_))) => {}
            // The client went: the process lives on, as on the live API,
            // until it is killed.
            Ok(Some(Err(_)) | None) => return,
        }
    }
}

fn close(inner: &Arc<Mutex<Inner>>, sprite: &str, id: &str) {
    if let Some(exec) = inner
        .lock()
        .unwrap()
        .ws_execs
        .iter_mut()
        .find(|e| e.sprite == sprite && e.id == id)
    {
        exec.open = false;
    }
}
