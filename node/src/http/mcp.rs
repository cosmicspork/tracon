//! MCP over HTTP, reachable only through the gateway's forward and only with a
//! token minted for one session. The harness cannot address another session's
//! tools, and a token outlives nothing.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use super::api::AppState;
use crate::mcp::protocol::{self, Kind};
use crate::mcp::CallContext;

/// `POST /mcp/{session_id}`, with `Authorization: Bearer <session token>`.
pub async fn handle(
    State(s): State<AppState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let presented = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");

    let Some(channel) = s.manager.authorize_tool_call(&session_id, presented).await else {
        // Deliberately the same answer for a bad token and an unknown session:
        // a caller learns nothing about which sessions exist.
        return (
            StatusCode::UNAUTHORIZED,
            Json(protocol::error(None, protocol::REFUSED, "unauthorized")),
        )
            .into_response();
    };

    let ctx = CallContext::session(session_id, channel, s.node_id.clone());
    serve(&s, &Door::Session(ctx), &headers, &body).await
}

/// Which door a message came through, and so how a request is answered.
enum Door {
    /// A session's harness, inside the boundary.
    Session(CallContext),
    /// A caller with no session: a harness the operator runs themselves, or
    /// an agent through a `[remote]` gateway. Both are logged by the door.
    External(CallContext),
}

/// One POST, by the Streamable HTTP rules both doors share
/// ([`protocol`]): a body that is not JSON is `-32700`; a version header the
/// node does not serve is `400` with the revisions it does; a notification
/// or a response the client sends is `202` with no body; a batch is answered
/// element by element under the revisions that had batches and refused
/// under the rest. A request is then served in its era: a modern one is
/// checked against 2026-07-28's rules first ([`protocol::validate_modern`]).
async fn serve(s: &AppState, door: &Door, headers: &HeaderMap, body: &[u8]) -> Response {
    let msg: Value = match serde_json::from_slice(body) {
        Ok(msg) => msg,
        Err(e) => return refusal(protocol::PARSE_ERROR, &format!("parse error: {e}")),
    };
    let version = match protocol::header_version(headers) {
        Ok(v) => v,
        Err(asked) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(protocol::unsupported_version(msg.get("id"), &asked)),
            )
                .into_response()
        }
    };
    match protocol::classify(&msg) {
        // Claude Code opens with a `server/discover` probe that carries no
        // id, and falls back to `initialize` on the error it gets back. A
        // `202` with nothing in it is not an answer it was observed to take,
        // so the probe is answered as a request with a `null` id.
        Kind::Notification if protocol::is_discover(&msg) => {
            let mut probe = msg.clone();
            probe["id"] = Value::Null;
            match answer(s, door, &probe, false).await {
                Ok((status, response)) => (status, Json(response)).into_response(),
                Err((status, why)) => rpc_error(status, &why).into_response(),
            }
        }
        Kind::Notification | Kind::Response => StatusCode::ACCEPTED.into_response(),
        Kind::Invalid => refusal_for(&msg, "invalid request"),
        Kind::Request if protocol::is_modern(version.as_deref(), &msg) => {
            if let Err(refused) = protocol::validate_modern(headers, &msg) {
                return (StatusCode::BAD_REQUEST, Json(refused)).into_response();
            }
            if msg.get("method").and_then(Value::as_str) == Some("subscriptions/listen") {
                return listen(&msg);
            }
            match answer(s, door, &msg, true).await {
                Ok((status, response)) => (status, Json(response)).into_response(),
                Err((status, why)) => rpc_error(status, &why).into_response(),
            }
        }
        Kind::Request => match answer(s, door, &msg, false).await {
            Ok((status, response)) => (status, Json(response)).into_response(),
            Err((status, why)) => rpc_error(status, &why).into_response(),
        },
        Kind::Batch(items) => {
            if !protocol::batches_allowed(version.as_deref()) {
                return refusal(
                    protocol::INVALID_REQUEST,
                    &format!(
                        "MCP {} takes one message per POST, not a batch",
                        version.as_deref().unwrap_or(protocol::ASSUMED)
                    ),
                );
            }
            if items.is_empty() {
                return refusal(protocol::INVALID_REQUEST, "an empty batch");
            }
            let mut responses = Vec::new();
            for item in &items {
                match protocol::classify(item) {
                    Kind::Request => match answer(s, door, item, false).await {
                        Ok((_, response)) => responses.push(response),
                        Err((status, why)) => return rpc_error(status, &why).into_response(),
                    },
                    Kind::Notification | Kind::Response => {}
                    Kind::Invalid | Kind::Batch(_) => responses.push(protocol::error(
                        item.get("id"),
                        protocol::INVALID_REQUEST,
                        "invalid request",
                    )),
                }
            }
            if responses.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                (StatusCode::OK, Json(Value::Array(responses))).into_response()
            }
        }
    }
}

/// One request's status and response, in its era, or the HTTP refusal that
/// stands for the whole POST (the caller is no longer active).
async fn answer(
    s: &AppState,
    door: &Door,
    msg: &Value,
    modern: bool,
) -> Result<(StatusCode, Value), Refused> {
    match door {
        Door::Session(ctx) => {
            if let Err(error) = s.manager.caller_active(ctx) {
                return Err((StatusCode::CONFLICT, error.to_string()));
            }
            let (status, mut response) = dispatch(s, ctx, msg, modern).await;
            if let Some(session_id) = ctx.session_id() {
                with_queued_prompts(s, session_id, msg, &mut response);
            }
            Ok((status, response))
        }
        Door::External(ctx) => answer_external(s, ctx, msg, modern).await,
    }
}

/// The tools' own answer to one request, in its era.
async fn dispatch(
    s: &AppState,
    ctx: &CallContext,
    msg: &Value,
    modern: bool,
) -> (StatusCode, Value) {
    if modern {
        let (status, response) = Box::pin(s.tools.handle_modern(ctx, msg)).await;
        (
            StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
            response,
        )
    } else {
        (
            StatusCode::OK,
            Box::pin(s.tools.handle(ctx, msg))
                .await
                .unwrap_or(Value::Null),
        )
    }
}

/// `subscriptions/listen`, which 2026-07-28 says every server answers with
/// an event stream that acknowledges first. The node announces
/// `listChanged: false` and has no resources, so it agrees to none of the
/// notifications asked for, and closes the subscription at once with the
/// completion result that marks a graceful end rather than holding a
/// stream that will never carry anything.
fn listen(msg: &Value) -> Response {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let ack = json!({
        "jsonrpc": "2.0",
        "method": "notifications/subscriptions/acknowledged",
        "params": {
            "_meta": { protocol::META_SUBSCRIPTION: id },
            "notifications": {},
        },
    });
    let mut result = protocol::complete(json!({}));
    result["_meta"][protocol::META_SUBSCRIPTION] = id.clone();
    let done = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    let body = format!("event: message\ndata: {ack}\n\nevent: message\ndata: {done}\n\n");
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "text/event-stream"),
            (axum::http::header::CACHE_CONTROL, "no-cache"),
            (
                axum::http::HeaderName::from_static("x-accel-buffering"),
                "no",
            ),
        ],
        body,
    )
        .into_response()
}

/// Why a whole POST is refused, whatever else it carried.
type Refused = (StatusCode, String);

/// A `400` carrying a JSON-RPC error with no id.
fn refusal(code: i64, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(protocol::error(None, code, message)),
    )
        .into_response()
}

/// A `400` for an unreadable message, carrying its id when it has one.
fn refusal_for(msg: &Value, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(protocol::error(
            msg.get("id"),
            protocol::INVALID_REQUEST,
            message,
        )),
    )
        .into_response()
}

/// Append what the operator sent while this session's turn was running to
/// the result of the node tool it just called. A session waiting on a
/// verdict sits in one long turn of `review_status` or `run_wait` calls, and
/// this is how the operator's word reaches it there, whatever the harness.
/// Whatever is still undelivered when the turn ends is sent as the next
/// prompt instead; a message is claimed once, so it is never both.
fn with_queued_prompts(s: &AppState, session_id: &str, msg: &Value, response: &mut Value) {
    if msg.get("method").and_then(Value::as_str) != Some("tools/call") {
        return;
    }
    let Some(content) = response
        .get_mut("result")
        .and_then(|r| r.get_mut("content"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let tool = msg
        .pointer("/params/name")
        .and_then(Value::as_str)
        .unwrap_or("tool");
    if let Some(text) = s.manager.deliver_queued_in_tool_result(session_id, tool) {
        content.push(json!({ "type": "text", "text": text }));
    }
}

/// `POST /mcp/external/{channel}`: the same tools, for a harness the operator
/// runs themselves outside the boundary.
///
/// On the operator router rather than the harness one, deliberately. The
/// harness listener carries no guard because everything that can reach it is
/// already inside the boundary; a door there addressed by channel name would
/// be open to every session in it. Here `auth::guard` answers first — loopback
/// is the operator, anything else presents the operator token — which is
/// exactly the trust an external harness runs under, being a process of the
/// operator's on the operator's own machine.
///
/// Every request stands alone. No `Mcp-Session-Id` is handed out and none is
/// read: clients we use treat it as disposable, so it named nothing durable.
/// What a call did goes to the channel's external log under the lane the
/// harness labels itself with, and only a tool call is logged, so connecting
/// leaves no trace.
pub async fn handle_external(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !s.cfg.external.enabled {
        return rpc_error(
            StatusCode::FORBIDDEN,
            "this node does not answer harnesses outside the boundary: set [external] enabled = true in node.toml and restart",
        )
        .into_response();
    }
    let (lane, pid) = caller_labels(&headers);
    let ctx = CallContext::external(lane, channel, s.node_id.clone())
        .with_wait_budget(wait_budget(&headers));
    if let Some(pid) = pid {
        s.manager
            .liveness()
            .note(&ctx.channel, ctx.lane(), pid)
            .await;
    }
    serve(&s, &Door::External(ctx), &headers, &body).await
}

/// `POST /mcp/remote/{channel}`, on the `[remote]` listener only
/// (`super::remote`): an agent through agentgateway. `remote::guard` has
/// already verified the gateway's token and put who it names in the
/// request's extensions; nothing here is read from a header the agent could
/// set (no lane label, no pid, no `Liveness`).
pub async fn handle_remote(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    identity: Option<axum::Extension<crate::remote::Identity>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(axum::Extension(identity)) = identity else {
        return rpc_error(StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    };
    let ctx = CallContext::remote(identity, channel, s.node_id.clone())
        .with_wait_budget(wait_budget(&headers).map(|secs| secs.min(REMOTE_WAIT_BUDGET_MAX)));
    serve(&s, &Door::External(ctx), &headers, &body).await
}

/// The longest a remote agent's declared budget lets a status tool hold.
const REMOTE_WAIT_BUDGET_MAX: u64 = 300;

/// The header a harness labels its calls with, so the operator can tell its
/// agents apart. A label only: nothing is authorized, owned or routed by it.
const LANE_HEADER: &str = "x-tracon-agent";

/// The harness process behind the call, for saying whether a lane runs.
const PID_HEADER: &str = "x-tracon-agent-pid";

/// The seconds a harness says its MCP client gives one call, so a status
/// tool may hold longer (`mcp::wait::cap`). A hint, never authority.
const WAIT_BUDGET_HEADER: &str = "x-tracon-wait-budget";

/// The budget a harness declared: a whole number of seconds, at most a day.
/// Anything else is no budget, and the default cap holds.
fn wait_budget(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(WAIT_BUDGET_HEADER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|secs| *secs <= 24 * 60 * 60)
}

/// The label a harness sent, trimmed and bounded so a stored column is not
/// whatever a caller sends, and its process. Absent, empty or not text is no
/// label. A helper from before the pid had a header of its own appended it as
/// `#<pid>`; that is split off, so its lane stays the same across restarts.
fn caller_labels(headers: &HeaderMap) -> (Option<String>, Option<u32>) {
    let header = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
    };
    let mut pid = header(PID_HEADER).and_then(|p| p.parse().ok());
    let mut label = header(LANE_HEADER).unwrap_or("");
    if let Some((lane, suffix)) = label.rsplit_once('#') {
        if let Ok(old) = suffix.parse::<u32>() {
            pid = pid.or(Some(old));
            label = lane.trim_end();
        }
    }
    // A remote agent's lane is derived from its gateway's signed token, and
    // things are owned by it; a harness here may not label itself as one.
    let lane = (!label.is_empty()).then(|| {
        let label: String = label.chars().take(200).collect();
        if label.starts_with(crate::remote::LANE_PREFIX) {
            format!("external:{label}")
        } else {
            label
        }
    });
    (lane, pid)
}

async fn answer_external(
    s: &AppState,
    ctx: &CallContext,
    msg: &Value,
    modern: bool,
) -> Result<(StatusCode, Value), Refused> {
    if let Err(e) = s.manager.caller_active(ctx) {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, e.to_string()));
    }
    // A boundaried session's calls arrive as harness events and land in its
    // log on the way past. Nothing reports these, so the door records them:
    // what the node was asked to do on the operator's behalf is the half of
    // the guarantee that survives outside the boundary.
    let call = (msg.get("method").and_then(Value::as_str) == Some("tools/call")).then(|| {
        let p = msg.get("params").cloned().unwrap_or(Value::Null);
        let name = p
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let args = p.get("arguments").cloned().unwrap_or(json!({}));
        crate::mcp::summarize(&name, &args)
    });
    if let Some(title) = &call {
        s.manager.record_for(
            ctx,
            crate::session::state::event_kind::TOOL_CALL,
            None,
            json!({ "title": title, "kind": crate::mcp::TOOL_KIND }),
        );
    }

    let mut unfinished = call.as_ref().map(|title| Abandoned {
        manager: s.manager.clone(),
        ctx: ctx.clone(),
        title: title.clone(),
        finished: false,
    });
    let (status, response) = dispatch(s, ctx, msg, modern).await;
    if let Some(guard) = unfinished.as_mut() {
        guard.finished = true;
    }
    if let Some(title) = &call {
        let failed = response["result"]["isError"] == true || response.get("error").is_some();
        s.manager.record_for(
            ctx,
            crate::session::state::event_kind::TOOL_RESULT,
            None,
            json!({ "title": title, "status": if failed { "error" } else { "ok" } }),
        );
    }
    Ok((status, response))
}

/// A call the harness hung up on. The server drops the handler when the
/// client goes away, so without this the log shows a call and never its end,
/// and nothing says whether it ran.
struct Abandoned {
    manager: crate::session::Manager,
    ctx: CallContext,
    title: String,
    finished: bool,
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.manager.record_for(
            &self.ctx,
            crate::session::state::event_kind::TOOL_RESULT,
            None,
            json!({ "title": self.title, "status": "abandoned" }),
        );
    }
}

/// The transport is one POST per message. A client probing for a server-sent
/// stream is told so rather than being handed the interface's index page by
/// the SPA fallback.
pub async fn external_get() -> (StatusCode, Json<Value>) {
    rpc_error(
        StatusCode::METHOD_NOT_ALLOWED,
        "this endpoint answers one POST per message; it opens no stream",
    )
}

/// A client may close its session on exit. There is none to close.
pub async fn external_delete() -> StatusCode {
    StatusCode::NO_CONTENT
}

fn rpc_error(code: StatusCode, message: &str) -> (StatusCode, Json<Value>) {
    (
        code,
        Json(protocol::error(None, protocol::REFUSED, message)),
    )
}
