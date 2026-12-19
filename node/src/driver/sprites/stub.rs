//! A stand-in for the Sprites API, for tests: the calls the driver makes,
//! answered in the shapes the live API was seen to answer in (API version
//! 2026-12-01), with every request recorded. It runs nothing: an exec is
//! answered from what its script asks for.
//!
//! It also serves a release's `.sha256` under `/releases`, for the bundle
//! digest the driver reads before it makes a sprite.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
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
    pub token: String,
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
    let sha = inner.lock().unwrap().bundle_sha256.clone();
    match rest.rsplit_once('/') {
        Some((_, file)) if file.ends_with(".sha256") => {
            let name = file.trim_end_matches(".sha256");
            (StatusCode::OK, format!("{sha}  {name}\n")).into_response()
        }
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
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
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
            let refuse_spend = inner.refuse_spend_limit;
            let uid = inner.uid;
            let fails = inner.exec_fails.clone();
            let suspend_reason = inner.suspend_reason.clone();
            let extra = inner.extra_rule.clone();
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
                    if let Some((_, code, stderr)) = fails
                        .iter()
                        .find(|(key, _, _)| script.contains(key.as_str()))
                    {
                        return ndjson(&[
                            json!({"type": "exec", "exit_status": code, "stdout": "", "stderr": stderr}),
                        ]);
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
