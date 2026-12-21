//! Confirming an admin action on a peer, here.
//!
//! The operator administers a peer from this node's interface: signs its
//! providers in and out, reads and edits its `node.toml`. The peer takes such
//! a command only with the operator's word for exactly that command on
//! exactly that peer, signed by the operator key (`mesh::admin`). This is
//! where it is made: the node works out the operation and the line the
//! prompt shows from the request it is about to send, and has the operator
//! confirm it ([`confirm`]): here, when this node holds the operator key, or
//! at the mesh's home, which does.

use axum::{
    http::{request::Parts, StatusCode},
    response::IntoResponse,
};
use proto::operator_assertion::{OperatorAssertion, Purpose, MAX_TTL_MS};
use rand::RngCore;

use super::api::{ApiError, AppState};
use super::mesh_auth;
use super::passkey::{self, clean_text, Caller, Refusal, MAX_SUMMARY};
use crate::store::now_ms;

pub(crate) use super::config_api::Refused;

/// Any refusal, as the response it is.
pub(crate) fn refused(refusal: impl IntoResponse) -> Refused {
    refusal.into_response().into()
}

/// The longest a peer's name is shown.
const MAX_NAME: usize = 40;

/// How a peer is named to the operator: its name as it announced it, made
/// fit to show, or its id's start.
pub(crate) fn peer_label(s: &AppState, node_id: &str) -> String {
    let name = s
        .store()
        .get_node(node_id)
        .ok()
        .flatten()
        .map(|row| clean_text(&row.name, MAX_NAME))
        .unwrap_or_default();
    if name.is_empty() {
        crate::mesh::admin::short(node_id).to_string()
    } else {
        name
    }
}

/// What a prompt for an action on `node_id` starts with: `On <peer> (<id>…): `.
/// The name is whatever the peer announced, so the start of its node id,
/// which no peer can choose, comes with it: a peer calling itself another's
/// name is still told apart.
pub(crate) fn prefix(s: &AppState, node_id: &str) -> String {
    let id: String = node_id.chars().take(8).collect();
    format!("On {} ({id}\u{2026}): ", peer_label(s, node_id))
}

/// The line a prompt shows for `line` done on `node_id`: the [`prefix`],
/// then `line`. Refused when the two do not fit one prompt whole: the
/// statement carries exactly the line the operator read, never a shortened
/// one.
pub(crate) fn summary_for(s: &AppState, node_id: &str, line: &str) -> Result<String, Refusal> {
    let summary = clean_text(&format!("{}{line}", prefix(s, node_id)), usize::MAX);
    if summary.chars().count() > MAX_SUMMARY {
        return Err(Refusal::Api(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "what this does on the peer does not fit one confirmation \
                 ({} characters, at most {MAX_SUMMARY}); split it",
                summary.chars().count()
            ),
        )));
    }
    Ok(summary)
}

/// Confirm the operation `op_hash` on peer `node_id` for this caller, the
/// prompt showing `summary` (from [`summary_for`]), and make the operator's
/// word the peer requires: an [`OperatorAssertion`] signed by the operator
/// key for exactly that operation on exactly that peer.
///
/// - Confirmed at home for that peer (the retry carries home's proof): home
///   signed it; it is checked here and carried as it is, and the peer spends
///   it.
/// - On a node that holds the operator key: confirmed as an admin action of
///   its own (a passkey off this machine, or at home for this node; nothing
///   at it), then signed here.
/// - Anywhere else, only home can vouch for the operator: the refusal sends
///   the operator there.
pub(crate) fn confirm(
    s: &AppState,
    parts: &Parts,
    node_id: &str,
    op_hash: &str,
    summary: &str,
) -> Result<OperatorAssertion, Refusal> {
    confirm_with(s, parts, node_id, op_hash, summary, true)
}

/// [`confirm`]; without `delegable`, neither this node's challenge nor
/// home's may be answered by a device approval (`NOT_DELEGABLE`): what is
/// confirmed is itself a device approval (#1657).
pub(crate) fn confirm_with(
    s: &AppState,
    parts: &Parts,
    node_id: &str,
    op_hash: &str,
    summary: &str,
    delegable: bool,
) -> Result<OperatorAssertion, Refusal> {
    if s.mesh.is_none() {
        return Err(Refusal::Api(ApiError::new(
            StatusCode::CONFLICT,
            "no hub configured; this node cannot reach peers",
        )));
    }
    let action = format!("{} {}", parts.method, parts.uri.path());
    let session = match passkey::caller(s, parts) {
        Caller::Local => "local".to_string(),
        Caller::Session(hash) => hash.chars().take(12).collect::<String>(),
        // A peer's request never administers a third node through this one.
        Caller::Other | Caller::Peer(_) => {
            return Err(Refusal::unavailable(
                "no_session",
                "an admin action on a peer needs a signed-in browser or the node itself",
            ))
        }
    };
    let home_proof = parts
        .headers
        .get(passkey::STEP_UP_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().strip_prefix(mesh_auth::HOME_PROOF));
    let holds = crate::policy::bundle::holds_key();
    if let Some(encoded) = home_proof {
        match mesh_auth::home_proof_for_peer(encoded, node_id, op_hash) {
            Ok(assertion) => return Ok(assertion),
            // A proof home made for this node (an admin action here) is
            // `authorize_op`'s to take.
            Err(_) if holds => {}
            Err(why) => {
                return Err(mesh_auth::home_step_up_for_peer_with(
                    s,
                    node_id,
                    op_hash,
                    &action,
                    Some(summary),
                    Some(format!("{why}; confirm it again")),
                    delegable,
                ))
            }
        }
    }
    if !holds {
        return Err(mesh_auth::home_step_up_for_peer_with(
            s,
            node_id,
            op_hash,
            &action,
            Some(summary),
            None,
            delegable,
        ));
    }
    passkey::authorize_op(
        s,
        parts,
        || op_hash.to_string(),
        &action,
        Some(summary),
        delegable,
    )?;
    let mut raw = [0u8; 16];
    rand::rng().fill_bytes(&mut raw);
    let issued_ms = now_ms();
    let mut assertion = OperatorAssertion {
        purpose: Purpose::Admin,
        target: node_id.to_ascii_lowercase(),
        nonce: hex::encode(raw),
        issued_ms,
        not_after_ms: issued_ms + MAX_TTL_MS,
        op_hash: Some(op_hash.to_string()),
        home_session: format!("{}-{session}", crate::mesh::admin::short(&s.node_id)),
        sig_hex: String::new(),
    };
    assertion.sig_hex =
        crate::policy::bundle::sign_as_operator(&assertion.message()).map_err(passkey::internal)?;
    Ok(assertion)
}

/// The most a peer admin request's body may be.
const MAX_REQUEST_BODY: usize = 256 * 1024;

/// A: `/api/nodes/{id}/admin/{*rest}`, any method: run `/api/{rest}` on peer
/// `id` as its own interface would, for an operator administering it from
/// here. Only what means nothing over the mesh is refused
/// (`peer_routes`). A read needs no confirmation; anything else is
/// confirmed here with a prompt naming the peer and what the request does
/// there, and signed for exactly this request on exactly that peer, which
/// checks it again. The peer's answer comes back as its own route gave it;
/// a refusal is relayed as this node's, never as a challenge to answer here.
pub(crate) async fn relay(
    axum::extract::State(s): axum::extract::State<AppState>,
    axum::extract::Path((node_id, rest)): axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> axum::response::Response {
    match relay_here(&s, &node_id, &rest, req).await {
        Ok(response) => response,
        Err(refused) => refused.into_response(),
    }
}

async fn relay_here(
    s: &AppState,
    node_id: &str,
    rest: &str,
    req: axum::extract::Request,
) -> Result<axum::response::Response, Refused> {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, MAX_REQUEST_BODY)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"))?;
    passkey::json_or_empty(&parts.headers, &bytes)?;
    if node_id == s.node_id {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "that is this node: use its own route",
        )
        .into());
    }
    if parts.uri.query().is_some() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "an admin request to a peer carries no query",
        )
        .into());
    }
    let body: Option<serde_json::Value> = match bytes.is_empty() {
        true => None,
        false => Some(serde_json::from_slice(&bytes).map_err(|e| {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, format!("bad body: {e}"))
        })?),
    };
    let method = parts.method.as_str().to_string();
    let path = format!("/api/{rest}");
    let line = super::peer_routes::describe(
        &method,
        &path,
        body.as_ref().unwrap_or(&serde_json::Value::Null),
    )
    .map_err(|why| ApiError::new(StatusCode::FORBIDDEN, why))?;
    // A read runs for no one, unless the route keeps it for an
    // administrator: then, as for a write, the operator's word goes with it.
    let read = line.is_none();
    let line = line.unwrap_or_else(|| format!("Read {}", clean_text(&path, 120)));
    let command = proto::frame::Command::AdminRequest {
        method,
        path,
        body,
        statement: None,
    };
    let signed = |command: &proto::frame::Command| -> Result<proto::frame::Command, Refused> {
        let summary = summary_for(s, node_id, &line)?;
        let op_hash = crate::mesh::admin::op_hash(node_id, command);
        let word = confirm(s, &parts, node_id, &op_hash, &summary)?;
        let mut command = command.clone();
        if let proto::frame::Command::AdminRequest { statement, .. } = &mut command {
            *statement = Some(Box::new(word));
        }
        Ok(command)
    };
    // A read retried with a confirmation is one the peer kept for an
    // administrator: confirm it now rather than ask the peer again.
    let confirming = !read || parts.headers.contains_key(passkey::STEP_UP_HEADER);
    let first = match confirming {
        true => signed(&command)?,
        false => command.clone(),
    };
    let (mut status, mut answer) = super::config_api::on_peer_answer(s, node_id, first).await?;
    if !confirming && status == Some(StatusCode::UNAUTHORIZED) {
        let again = signed(&command)?;
        (status, answer) = super::config_api::on_peer_answer(s, node_id, again).await?;
    }
    let (status, body) = super::config_api::peer_outcome(s, node_id, status, answer)?;
    Ok((status, axum::Json(body)).into_response())
}

/// B: a peer's `admin_request`, run through this node's own route for it.
/// `admitted` is the operator's word `mesh::admin::admit` checked and spent;
/// only a read runs without one. The route sees a [`passkey::PeerAdmin`]
/// caller, which stands for the operator here only when confirmed. A write
/// that went through is logged and pushed to the operator, naming the peer.
pub(crate) async fn run_for_peer(
    s: &AppState,
    sender: &str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
    admitted: Option<&crate::mesh::admin::Admitted>,
) -> Result<serde_json::Value, ApiError> {
    use tower::ServiceExt;
    let line = super::peer_routes::describe(
        method,
        path,
        body.as_ref().unwrap_or(&serde_json::Value::Null),
    )
    .map_err(|why| ApiError::new(StatusCode::FORBIDDEN, why))?;
    let peer = match (&line, admitted) {
        (_, Some(admitted)) => passkey::PeerAdmin {
            actor: admitted.actor(),
            confirmed: true,
        },
        (None, None) => passkey::PeerAdmin {
            actor: format!("peer {} (read)", crate::mesh::admin::short(sender)),
            confirmed: false,
        },
        (Some(_), None) => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "a change from a peer must carry the operator's word for it",
            ))
        }
    };
    let method_ = axum::http::Method::from_bytes(method.as_bytes())
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "bad method"))?;
    let mut builder = axum::http::Request::builder().method(method_).uri(path);
    let bytes = match &body {
        Some(body) => {
            builder = builder.header(axum::http::header::CONTENT_TYPE, "application/json");
            body.to_string()
        }
        None => String::new(),
    };
    let mut req = builder
        .body(axum::body::Body::from(bytes))
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let actor = peer.actor.clone();
    req.extensions_mut().insert(peer);
    // A route that answers as a stream (events, logs) never ends its body:
    // the peer gets what it sent within the command's time, and no more.
    let within = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
    let ran = tokio::time::timeout(within, async {
        let res = super::router(s.clone())
            .oneshot(req)
            .await
            .unwrap_or_else(|never| match never {});
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 4 << 20)
            .await
            .unwrap_or_default();
        (status, bytes)
    })
    .await;
    let Ok((status, bytes)) = ran else {
        return Err(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "that route did not finish its answer in time; a stream is not read from another node",
        ));
    };
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
    });
    let mut answer = serde_json::json!({ "status": status.as_u16(), "body": body });
    if let (Some(line), true) = (&line, status.is_success()) {
        tracing::info!(%actor, action = %line, "admin action run for a peer");
        let (store, cfg) = (s.store().clone(), s.cfg.clone());
        let (title, text) = (
            "Changed from a peer".to_string(),
            format!("{line}, by {actor}"),
        );
        let id = uuid::Uuid::now_v7().to_string();
        // What ran and for whom, beside the route's answer: the sender
        // relays only the body.
        answer["audit"] = serde_json::json!({ "actor": actor, "action": line, "push": id });
        tokio::spawn(async move {
            crate::notify::send_operator(&store, &cfg, &id, title, text, "/settings".into(), &[])
                .await;
        });
    }
    Ok(answer)
}
