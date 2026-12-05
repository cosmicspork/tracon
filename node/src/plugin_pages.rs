//! A replicated plugin's page opened on a node that holds only a read copy
//! (#1394): its `api/...` requests are made on the owner, so the page shows
//! the owner's data and its edits apply there.
//!
//! The page's static files are the same on every node (a plugin's version
//! is mesh-wide), so they are still served here. Each `api/...` request
//! under a token minted in relayed mode goes to the owner, direct and sealed
//! to it (`Payload::PluginPageRequest`), the way a write tool's call does
//! (`crate::plugin_writes`). The owner hands it to its own instance's page
//! API under its policy and the plugin's own gates, as a request from
//! `peer:<node>` carrying the relaying node and the time in the caller
//! context, and answers (`Payload::PluginPageResponse`).
//!
//! A relayed request whose owner does not answer within [`WAIT`], or is
//! away, is answered 503 with the kind [`OWNER_UNREACHABLE`]; the token is
//! marked, and the interface offers to reopen the page from the read copy.
//! A request or answer too large for one frame is refused rather than cut.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use proto::frame::Payload;
use tokio::sync::{mpsc, oneshot};

use crate::mcp::{UiAnswer, UiRequest};

/// How long a relayed page request waits for the owner.
pub const WAIT: Duration = Duration::from_secs(20);

/// The error kind a relayed request answers with when the owner cannot be
/// reached, which the interface recognises.
pub const OWNER_UNREACHABLE: &str = "owner_unreachable";

/// The largest body, either way, one frame carries once base64 has grown it
/// (by a third) and the rest of the payload and the sealing are added.
pub const MAX_RELAYED_BODY: usize = (proto::frame::MAX_FRAME_BYTES - 64 * 1024) / 4 * 3;

/// Why a relayed request was not answered by the owner.
#[derive(Debug, PartialEq, Eq)]
pub enum NotRelayed {
    /// The owner is away, did not answer in time, or could not be sent to.
    Unreachable(String),
    /// The request is too large to send.
    TooLarge(usize),
}

impl std::fmt::Display for NotRelayed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) => f.write_str(why),
            Self::TooLarge(bytes) => write!(
                f,
                "the request's body ({bytes} bytes) is too large to send to the node that owns the data; at most {MAX_RELAYED_BODY}"
            ),
        }
    }
}

type Waiter = (String, oneshot::Sender<UiAnswer>);

static WAITERS: Mutex<Option<HashMap<String, Waiter>>> = Mutex::new(None);

fn waiters() -> std::sync::MutexGuard<'static, Option<HashMap<String, Waiter>>> {
    WAITERS.lock().unwrap_or_else(|p| p.into_inner())
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Make `request` of `plugin` on `channel` on `owner`, and answer with what
/// the owner's page API said.
pub async fn relay(
    mesh: &crate::mesh::client::MeshClient,
    plugin: &str,
    channel: &str,
    owner: &str,
    request: UiRequest,
) -> Result<UiAnswer, NotRelayed> {
    if request.body.len() > MAX_RELAYED_BODY {
        return Err(NotRelayed::TooLarge(request.body.len()));
    }
    if !mesh.peer_reachable(owner) {
        return Err(NotRelayed::Unreachable(format!(
            "node {owner}, which owns plugin {plugin}'s data on {channel}, is away"
        )));
    }
    let req_id = uuid::Uuid::now_v7().to_string();
    let (tx, rx) = oneshot::channel();
    waiters()
        .get_or_insert_with(HashMap::new)
        .insert(req_id.clone(), (owner.to_string(), tx));
    let forget = |req_id: &str| {
        if let Some(map) = waiters().as_mut() {
            map.remove(req_id);
        }
    };
    let payload = Payload::PluginPageRequest {
        req_id: req_id.clone(),
        plugin: plugin.to_string(),
        method: request.method.as_str().to_string(),
        path: request.path,
        headers: request.headers,
        body_b64: b64().encode(&request.body),
        called_ms: crate::store::now_ms(),
    };
    if let Err(error) = mesh.enqueue_direct(channel, owner, &payload) {
        forget(&req_id);
        return Err(NotRelayed::Unreachable(format!(
            "the request could not be sent to node {owner}: {error}"
        )));
    }
    match tokio::time::timeout(WAIT, rx).await {
        Ok(Ok(answer)) => Ok(answer),
        _ => {
            forget(&req_id);
            Err(NotRelayed::Unreachable(format!(
                "node {owner}, which owns plugin {plugin}'s data on {channel}, did not answer within {}s",
                WAIT.as_secs()
            )))
        }
    }
}

/// An answer arrived from `sender` for a request this node relayed.
pub fn response_arrived(sender: &str, payload: &Payload) -> Result<(), String> {
    let Payload::PluginPageResponse {
        req_id,
        status,
        headers,
        body_b64,
        error,
    } = payload
    else {
        return Err("not a page response".into());
    };
    let mut map = waiters();
    let Some(map) = map.as_mut() else {
        return Err(format!("no page request {req_id} waits"));
    };
    match map.get(req_id) {
        Some((owner, _)) if owner == sender => {}
        Some(_) => return Err(format!("page request {req_id} was not sent to {sender}")),
        None => return Err(format!("no page request {req_id} waits")),
    }
    let (_, tx) = map.remove(req_id).expect("just found");
    let (headers, body) = match error {
        Some(error) => (
            vec![("content-type".to_string(), "application/json".to_string())],
            serde_json::to_vec(&serde_json::json!({
                "error": { "code": status, "message": error },
            }))
            .unwrap_or_default(),
        ),
        None => (
            headers.clone(),
            b64()
                .decode(body_b64)
                .map_err(|e| format!("page response {req_id}: {e}"))?,
        ),
    };
    let _ = tx.send(UiAnswer {
        status: *status,
        headers,
        body: body.into(),
    });
    Ok(())
}

/// A request arrived from `sender` for this node, the owner, to answer.
pub fn request_arrived(sender: &str, channel: &str, payload: Payload) -> Result<(), String> {
    let inbox = INBOX
        .get()
        .ok_or("this node does not answer relayed plugin pages yet")?;
    inbox
        .send((sender.to_string(), channel.to_string(), payload))
        .map_err(|_| "this node stopped answering relayed plugin pages".to_string())
}

static INBOX: OnceLock<mpsc::UnboundedSender<(String, String, Payload)>> = OnceLock::new();

/// Answer the page requests other nodes relay to this one, for as long as
/// the node runs: each at once, beside the others.
pub async fn run(tools: Arc<crate::mcp::Tools>, manager: crate::session::Manager) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    if INBOX.set(tx).is_err() {
        return;
    }
    while let Some((sender, channel, payload)) = rx.recv().await {
        let tools = tools.clone();
        let manager = manager.clone();
        tokio::spawn(async move {
            let Payload::PluginPageRequest { req_id, .. } = &payload else {
                return;
            };
            let req_id = req_id.clone();
            let Some(mesh) = manager.mesh() else { return };
            let self_id = mesh.node_id().to_string();
            let answer = answer(
                &tools,
                manager.store(),
                &self_id,
                &sender,
                &channel,
                &payload,
            )
            .await;
            let response = response_payload(&req_id, answer);
            if let Err(error) = mesh.enqueue_direct(&channel, &sender, &response) {
                tracing::warn!(%sender, %channel, %error, "a relayed plugin page's answer was not sent");
            }
        });
    }
}

/// What the owner answers one relayed request with: the page API's answer,
/// or why it was not asked, as a status and a reason.
pub async fn answer(
    tools: &crate::mcp::Tools,
    store: &crate::store::Store,
    self_id: &str,
    sender: &str,
    channel: &str,
    payload: &Payload,
) -> Result<UiAnswer, (u16, String)> {
    let Payload::PluginPageRequest {
        plugin,
        method,
        path,
        headers,
        body_b64,
        called_ms,
        ..
    } = payload
    else {
        return Err((400, "not a page request".into()));
    };
    if self_id.is_empty()
        || crate::plugin_owner::owner_of(store, channel, plugin).as_deref() != Some(self_id)
    {
        return Err((
            409,
            format!("this node does not own plugin {plugin}'s data on {channel}"),
        ));
    }
    if !store
        .nodes_in_channel(channel)
        .unwrap_or_default()
        .iter()
        .any(|n| n == sender)
    {
        return Err((
            403,
            format!("node {sender} does not hold channel {channel}"),
        ));
    }
    if !(path == "/api" || path.starts_with("/api/") || path.starts_with("/api?")) {
        return Err((404, format!("{path} is not a page's API")));
    }
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| (400, format!("{method} is not a method")))?;
    let body = b64()
        .decode(body_b64)
        .map_err(|e| (400, format!("the request's body: {e}")))?;
    let passed: Vec<(String, String)> = headers
        .iter()
        .filter(|(name, _)| crate::http::plugin_ui::passed_header(name))
        .cloned()
        .collect();
    let ctx = crate::mcp::CallContext::forwarded(
        format!("peer:{}", node_name(store, sender)),
        channel,
        self_id,
        crate::mcp::Forwarded {
            node: sender.to_string(),
            session: None,
            harness: None,
            called_ms: *called_ms,
        },
    );
    let changes = !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD);
    let request = UiRequest {
        method,
        path: path.clone(),
        headers: passed,
        body: body.into(),
    };
    let answer = tools
        .ui_for_operator(&ctx, plugin, request)
        .await
        .map_err(|error| {
            (
                crate::http::plugin_ui::refusal_status(&error),
                error.to_string(),
            )
        })?;
    if changes && (200..300).contains(&answer.status) {
        crate::plugin_snapshot::changed(plugin, channel);
    }
    Ok(answer)
}

/// The response payload for `answer`, refusing one too large for a frame.
pub fn response_payload(req_id: &str, answer: Result<UiAnswer, (u16, String)>) -> Payload {
    let refused = |status: u16, error: String| Payload::PluginPageResponse {
        req_id: req_id.to_string(),
        status,
        headers: Vec::new(),
        body_b64: String::new(),
        error: Some(error),
    };
    match answer {
        Ok(answer) if answer.body.len() > MAX_RELAYED_BODY => refused(
            502,
            format!(
                "the answer ({} bytes) is too large to send from the node that owns the data; at most {MAX_RELAYED_BODY}",
                answer.body.len()
            ),
        ),
        Ok(answer) => Payload::PluginPageResponse {
            req_id: req_id.to_string(),
            status: answer.status,
            headers: answer.headers,
            body_b64: b64().encode(&answer.body),
            error: None,
        },
        Err((status, error)) => refused(status, error),
    }
}

fn node_name(store: &crate::store::Store, id: &str) -> String {
    store
        .get_node(id)
        .ok()
        .flatten()
        .map(|n| n.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| id.chars().take(12).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(req_id: &str, owner: &str) -> oneshot::Receiver<UiAnswer> {
        let (tx, rx) = oneshot::channel();
        waiters()
            .get_or_insert_with(HashMap::new)
            .insert(req_id.to_string(), (owner.to_string(), tx));
        rx
    }

    #[tokio::test]
    async fn an_answer_reaches_the_request_it_names_only_from_its_owner() {
        let owner = "b".repeat(64);
        let mut rx = wait_for("r-1", &owner);
        let ok = response_payload(
            "r-1",
            Ok(UiAnswer {
                status: 201,
                headers: vec![("content-type".into(), "application/json".into())],
                body: br#"{"started":true}"#.to_vec().into(),
            }),
        );
        assert!(
            response_arrived(&"c".repeat(64), &ok).is_err(),
            "not its owner"
        );
        assert!(rx.try_recv().is_err());
        assert!(response_arrived(&owner, &response_payload("r-9", Err((1, "x".into())))).is_err());
        response_arrived(&owner, &ok).unwrap();
        let answer = rx.await.unwrap();
        assert_eq!(answer.status, 201);
        assert_eq!(&answer.body[..], br#"{"started":true}"#);
        assert!(response_arrived(&owner, &ok).is_err(), "answered once");
    }

    #[tokio::test]
    async fn a_refusal_on_the_owner_reaches_the_page_as_its_status_and_reason() {
        let owner = "b".repeat(64);
        let rx = wait_for("r-2", &owner);
        response_arrived(
            &owner,
            &response_payload("r-2", Err((403, "denied by rule".into()))),
        )
        .unwrap();
        let answer = rx.await.unwrap();
        assert_eq!(answer.status, 403);
        let body: serde_json::Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(body["error"]["message"], "denied by rule");
    }

    #[test]
    fn an_answer_too_large_for_a_frame_is_refused_not_cut() {
        let big = UiAnswer {
            status: 200,
            headers: Vec::new(),
            body: vec![0u8; MAX_RELAYED_BODY + 1].into(),
        };
        let Payload::PluginPageResponse {
            status,
            error,
            body_b64,
            ..
        } = response_payload("r-3", Ok(big))
        else {
            panic!("a response");
        };
        assert_eq!(status, 502);
        assert!(body_b64.is_empty());
        assert!(error.unwrap().contains("too large"));
        // What fits does fit in a frame, sealed or not.
        let fits = response_payload(
            "r-4",
            Ok(UiAnswer {
                status: 200,
                headers: Vec::new(),
                body: vec![0u8; MAX_RELAYED_BODY].into(),
            }),
        );
        assert!(
            serde_json::to_vec(&fits).unwrap().len() < proto::frame::MAX_FRAME_BYTES - 32 * 1024
        );
    }
}
