//! Explicitly authenticated administration for the serving node.
//!
//! These routes deliberately sit apart from the ordinary operator surface.
//! Mesh administration requires an explicit [`Administrator`] session; its
//! bounded invitation, admission, removal, and selected-key handoff flows work
//! for an authenticated remote PWA, each confirmed there by a passkey
//! ([`AdminAction`]). Host lifecycle and fixed boundary checks additionally
//! require [`Loopback`], except restarting the node (`restart_node`), which
//! drains work first, works under every supervisor (systemd, launchd, a
//! container restarted on exit) and is confirmed like any other admin action.

use axum::{
    extract::{Path, State},
    http::{request::Parts, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    api::{self, ApiError, ApiResult, AppState},
    auth::{self, AdminAction, Administrator, Loopback},
};

fn enrollment_error(error: crate::mesh::enroll::EnrollError) -> ApiError {
    let code = match &error {
        crate::mesh::enroll::EnrollError::Transport(_) => StatusCode::BAD_GATEWAY,
        crate::mesh::enroll::EnrollError::Refused { status, .. } => {
            StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY)
        }
        crate::mesh::enroll::EnrollError::Local(_) => StatusCode::CONFLICT,
    };
    ApiError::new(code, error.to_string())
}

fn hub(s: &AppState) -> ApiResult<&crate::mesh::client::MeshClient> {
    s.mesh.as_deref().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "this node has no running hub client; pair a hub and restart the node before managing members",
        )
    })
}

fn ordinary_channel(name: &str) -> bool {
    !name.starts_with('@') && proto::frame::valid_channel(name)
}

fn peer_state<T: PartialEq + ?Sized>(
    self_row: bool,
    local: Option<&T>,
    peer: Option<&T>,
) -> &'static str {
    if self_row {
        return if local.is_some() { "local" } else { "unknown" };
    }
    match (local, peer) {
        (Some(local), Some(peer)) if local == peer => "compatible",
        (Some(_), Some(_)) => "mismatch",
        _ => "unknown",
    }
}

fn compatibility(
    node: &crate::store::NodeRow,
    local_policy: Option<&crate::policy::bundle::SignedBundle>,
) -> Value {
    let model_count = node
        .models_json
        .as_deref()
        .and_then(|models| serde_json::from_str::<Value>(models).ok())
        .and_then(|models| models.as_array().map(Vec::len));
    let runtime_state = |found: Option<&String>, pinned: &str| match (found, pinned) {
        (Some(found), pinned) if !pinned.is_empty() && found == pinned => "compatible",
        (Some(_), _) => "mismatch",
        (None, _) if node.checked_at_ms.is_some() => "not_found",
        (None, _) => "unknown",
    };
    let runtime = runtime_state(node.harness_found.as_ref(), &node.harness_pinned);
    let harnesses: Vec<Value> = node
        .harnesses()
        .into_iter()
        .map(|h| {
            json!({
                "id": h.id,
                "default": h.default,
                "runtime": runtime_state(h.found.as_ref(), &h.pinned),
                "pinned": (!h.pinned.is_empty()).then_some(&h.pinned),
                "found": h.found,
                "image": h.image,
                "image_state": h.image_state,
            })
        })
        .collect();
    let models = match model_count {
        None => "unknown",
        Some(0) => "none_offered",
        Some(_) => "offered",
    };
    let self_row = node.is_self != 0;
    let application_state = peer_state(
        self_row,
        Some(env!("CARGO_PKG_VERSION")),
        node.app_version.as_deref(),
    );
    let local_wire = proto::CONTRACT_VERSION;
    let wire_state = peer_state(self_row, Some(&local_wire), node.wire_contract.as_ref());
    let local_identity = local_policy.map(|bundle| bundle.pubkey_hex.as_str());
    let local_sha256 = local_policy.map(|bundle| bundle.sha256.as_str());
    let policy_identity_state =
        peer_state(self_row, local_identity, node.policy_identity.as_deref());
    let policy_bundle_state = peer_state(self_row, local_sha256, node.policy_sha256.as_deref());
    let receipt_state = if self_row || node.policy_receipt_v1 == Some(true) {
        "supported"
    } else if node.policy_receipt_v1 == Some(false) {
        "unsupported"
    } else {
        "unknown_or_legacy"
    };
    json!({
        "runtime": runtime,
        "pinned": (!node.harness_pinned.is_empty()).then_some(&node.harness_pinned),
        "found": node.harness_found,
        "harnesses": harnesses,
        "checked_at_ms": node.checked_at_ms,
        "models": { "state": models, "offered": model_count },
        "application": {
            "state": application_state,
            "local": env!("CARGO_PKG_VERSION"),
            "peer": node.app_version,
            "upgrade_needed": application_state == "mismatch",
        },
        "wire": {
            "state": wire_state,
            "local": local_wire,
            "peer": node.wire_contract,
            "upgrade_needed": wire_state == "mismatch",
        },
        "policy": {
            "identity": {
                "state": policy_identity_state,
                "local": local_identity,
                "peer": node.policy_identity,
            },
            "bundle": {
                "state": policy_bundle_state,
                "local": local_sha256,
                "peer": node.policy_sha256,
            },
            "receipt": {
                "state": receipt_state,
                "advertised": node.policy_receipt_v1,
                "upgrade_needed": receipt_state == "unknown_or_legacy",
            },
        },
    })
}

fn overview(s: &AppState, local: bool) -> ApiResult<Value> {
    let policy = crate::policy::bundle::current().ok();
    let nodes = s.store().list_nodes()?;
    let list = crate::node_list::listed(s.store());
    // Every ordinary channel some member holds: a member shows the ones it
    // does not hold (#1297).
    let mut every: Vec<String> = Vec::new();
    for node in &nodes {
        for channel in s.store().node_channels(&node.id)? {
            if ordinary_channel(&channel) && !every.contains(&channel) {
                every.push(channel);
            }
        }
    }
    every.sort();
    let members = nodes
        .into_iter()
        .map(|node| {
            let channels = s.store().node_channels(&node.id)?;
            let listed = list
                .as_ref()
                .map(|ids| ids.iter().any(|id| id.eq_ignore_ascii_case(&node.id)));
            // A member the node list leaves out is shown nothing.
            let shows: Vec<&String> = match listed {
                Some(false) => Vec::new(),
                _ => every.iter().filter(|c| !channels.contains(c)).collect(),
            };
            Ok(json!({
                "id": node.id,
                "name": node.name,
                "self": node.is_self != 0,
                "reachable": node.reachable != 0,
                "last_seen_ms": node.last_seen_ms,
                "shows": shows,
                "channels": channels,
                // Whether the mesh's signed node list names it; null with
                // no list.
                "listed": listed,
                // Whether the operator declined it, as the hub records it
                // now (#1658): its frames are discarded, not held.
                "declined": listed == Some(false)
                    && crate::unlisted_members::entry(s.store(), &node.id)
                        .is_some_and(|e| crate::unlisted_members::is_declined(s.store(), &e)),
                "compatibility": compatibility(&node, policy.as_ref()),
            }))
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let channels = s
        .store()
        .channel_list()?
        .into_iter()
        .filter(|channel| ordinary_channel(&channel.name))
        .map(|channel| {
            Ok(json!({
                "name": channel.name,
                "nodes": s.store().nodes_in_channel(&channel.name)?,
            }))
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let mesh = s.mesh.as_ref().map(|mesh| mesh.snapshot());
    Ok(json!({
        "local": local,
        "inventory_source": "last signed hub directory refresh; missing runtime, application, wire, policy, or receipt metadata is shown as unknown or legacy",
        "mesh": mesh,
        "members": members,
        "channels": channels,
        "capabilities": {
            "invite": s.mesh.is_some(),
            "remove_member": s.mesh.is_some(),
            // Whether this node signs the mesh's node list: a member the hub
            // lists but the list does not is added here.
            "sign_node_list": crate::node_list::writer(&s.cfg).unwrap_or(false),
            "share_existing_channel_with_hub": s.mesh.is_some(),
            "edit_member_channels": {
                "available": false,
                "reason": "the current hub protocol can add handoffs but cannot retract one channel from a member; remove the member and enrol it again with the intended channels",
            },
        },
    }))
}

fn invite_view(s: &AppState, invite: &crate::mesh::enroll::Invite) -> Value {
    json!({
        "code": invite.code,
        "display_code": invite.display_code(),
        "url": invite.url,
        "qr_svg": crate::mesh::enroll::qr_svg(&invite.url),
        "channels": invite.channels,
        "expires_at": invite.expires_at,
        "state": if invite.admitted { "admitted" } else if invite.received.is_some() { "received" } else { "waiting" },
        "received": invite.received,
        "received_fingerprint": invite.received_fingerprint(),
        "own_fingerprint": proto::enroll::fingerprint_hex(&s.node_id),
    })
}

fn invitation_code(code: &str) -> ApiResult<String> {
    proto::enroll::normalize_code(code)
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "malformed invitation code"))
}

fn node_id(id: &str) -> ApiResult<&str> {
    let id = id.trim();
    if id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "member id must be the 64-character node identity",
        ))
    }
}

fn open_sessions(s: &AppState) -> ApiResult<usize> {
    Ok(s.store()
        .list_sessions(None)?
        .into_iter()
        .filter(|session| {
            !matches!(
                session.state.as_str(),
                "closed" | "killed_budget" | "failed"
            )
        })
        .count())
}

/// `GET /api/admin/access`: the only admin route that may be read before a
/// step-up. It exposes no token, hash, or active-session identifiers.
pub async fn access(State(s): State<AppState>, parts: Parts) -> Json<Value> {
    Json(json!({
        "authenticated": auth::administrator_authenticated(&s.auth, s.store(), &parts.headers),
        "token_configured": s.auth.token_configured(),
        "local": auth::parts_are_local(&parts),
        // Where a browser with no session here signs in instead: home.
        "home_sign_in": super::mesh_auth::home_sign_in_url(&s),
        "home_reachable": super::mesh_auth::home_reachable(&s),
    }))
}

/// `GET /api/admin/mesh`: local cached membership and the compatibility data
/// each node actually reported. It does not ask the hub to sign a new request.
pub async fn mesh(
    _admin: Administrator,
    State(s): State<AppState>,
    parts: Parts,
) -> ApiResult<Json<Value>> {
    Ok(Json(overview(&s, auth::parts_are_local(&parts))?))
}

#[derive(Deserialize)]
pub struct InvitationBody {
    channels: Vec<String>,
    #[serde(default)]
    ttl_secs: Option<u64>,
}

fn checked_channels(s: &AppState, channels: Vec<String>) -> ApiResult<Vec<String>> {
    if channels.len() > 32 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "an invitation can share at most 32 channels",
        ));
    }
    let mut checked = Vec::new();
    for raw in channels {
        let name = raw.trim();
        if !ordinary_channel(name) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invitations can share only existing ordinary channel names",
            ));
        }
        if s.store().channel_get(name)?.is_none() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                format!("this node does not hold channel {name}"),
            ));
        }
        if !checked.iter().any(|known| known == name) {
            checked.push(name.to_string());
        }
    }
    Ok(checked)
}

/// `POST /api/admin/mesh/invitations`: open an invitation that hands exactly
/// the selected existing channel keys to the verified new member.
pub async fn create_invitation(
    _admin: Administrator,
    State(s): State<AppState>,
    AdminAction(Json(body)): AdminAction<Json<InvitationBody>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if body
        .ttl_secs
        .is_some_and(|ttl| !(60..=604_800).contains(&ttl))
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invitation lifetime must be between one minute and seven days",
        ));
    }
    let channels = checked_channels(&s, body.channels)?;
    let mesh = hub(&s)?;
    let named = s
        .cfg
        .mesh
        .invited_hub()
        .unwrap_or_else(|| mesh.hub_url().to_string());
    let invite = crate::mesh::enroll::open_invite(
        mesh.identity(),
        &mesh.hub_url(),
        &named,
        &channels,
        body.ttl_secs,
    )
    .await
    .map_err(enrollment_error)?;
    {
        let mut invitations = mesh.invites().lock().map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invitation state lock failed",
            )
        })?;
        invitations.insert(invite.code.clone(), invite.clone());
    }
    Ok((StatusCode::CREATED, Json(invite_view(&s, &invite))))
}

/// `GET /api/admin/mesh/invitations/{code}`: poll the existing invitation and
/// return a proved joining identity when one has answered.
pub async fn poll_invitation(
    _admin: Administrator,
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let mesh = hub(&s)?;
    let code = invitation_code(&code)?;
    let mut invite = {
        let invitations = mesh.invites().lock().map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invitation state lock failed",
            )
        })?;
        invitations
            .get(&code)
            .cloned()
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such invitation"))?
    };
    if invite.received.is_none() {
        if let Some(request) =
            crate::mesh::enroll::poll_invite(mesh.identity(), &mesh.hub_url(), &code)
                .await
                .map_err(enrollment_error)?
        {
            invite.received = Some(request);
            let mut invitations = mesh.invites().lock().map_err(|_| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "invitation state lock failed",
                )
            })?;
            invitations.insert(code, invite.clone());
        }
    }
    Ok(Json(invite_view(&s, &invite)))
}

#[derive(Deserialize)]
pub struct Confirmation {
    confirm: bool,
}

/// `POST /api/admin/mesh/invitations/{code}/admit`: the caller has compared the
/// displayed fingerprints and explicitly confirms before this node seals and
/// hands off the selected keys.
pub async fn admit_invitation(
    _admin: Administrator,
    State(s): State<AppState>,
    Path(code): Path<String>,
    AdminAction(Json(body)): AdminAction<Json<Confirmation>>,
) -> ApiResult<Json<Value>> {
    if !body.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm the compared fingerprint before admitting this member",
        ));
    }
    let mesh = hub(&s)?;
    let code = invitation_code(&code)?;
    let invite = {
        let invitations = mesh.invites().lock().map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invitation state lock failed",
            )
        })?;
        invitations
            .get(&code)
            .cloned()
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such invitation"))?
    };
    let request = invite.received.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "the other node has not answered this invitation yet",
        )
    })?;
    crate::mesh::enroll::admit(
        s.store(),
        mesh.identity(),
        &mesh.hub_url(),
        &request.node_id,
        &request.x25519_pub,
        &request.binding_sig,
        &request.name,
        &invite.channels,
    )
    .await
    .map_err(enrollment_error)?;
    mesh.send_mesh_settings();
    let mut admitted = invite;
    admitted.admitted = true;
    {
        let mut invitations = mesh.invites().lock().map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invitation state lock failed",
            )
        })?;
        invitations.insert(code, admitted.clone());
    }
    let directory_refresh_error = mesh
        .refresh_members()
        .await
        .err()
        .map(|error| error.to_string());
    Ok(Json(json!({
        "invitation": invite_view(&s, &admitted),
        "effect": "admitted this verified node and handed it exactly the invitation channels",
        "directory_refreshed": directory_refresh_error.is_none(),
        "directory_refresh_error": directory_refresh_error,
    })))
}

/// `DELETE /api/admin/mesh/invitations/{code}`: remove an unanswered
/// invitation. An already answered slot may already have been consumed by the
/// hub; the response only reports a successful cancellation from that hub.
pub async fn cancel_invitation(
    _admin: Administrator,
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let mesh = hub(&s)?;
    let code = invitation_code(&code)?;
    crate::mesh::enroll::cancel_invite(mesh.identity(), &mesh.hub_url(), &code)
        .await
        .map_err(enrollment_error)?;
    let mut invitations = mesh.invites().lock().map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invitation state lock failed",
        )
    })?;
    invitations.remove(&code);
    Ok(Json(json!({ "cancelled": code })))
}

/// `DELETE /api/admin/mesh/members/{id}`: revoke one hub membership. This
/// removes future hub routing and local channel grants after refresh; it cannot
/// retract frames, files, or data the member already received.
pub async fn remove_member(
    _admin: Administrator,
    State(s): State<AppState>,
    Path(id): Path<String>,
    AdminAction(Json(body)): AdminAction<Json<Confirmation>>,
) -> ApiResult<Json<Value>> {
    if !body.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm removal of this member",
        ));
    }
    let id = node_id(&id)?;
    if id == s.node_id {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "use the local mesh unpair flow for this serving node",
        ));
    }
    let mesh = hub(&s)?;
    // Off the signed node list first: the hub lets only the member itself or
    // the node that admitted it remove it, and the list holds either way.
    let listed = crate::node_list::remove(&s.cfg, s.store(), &s.node_id, id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?;
    if listed.is_some() {
        mesh.send_mesh_settings();
    }
    crate::mesh::enroll::remove_member(mesh.identity(), &mesh.hub_url(), id)
        .await
        .map_err(enrollment_error)?;
    let directory_refresh_error = mesh
        .refresh_members()
        .await
        .err()
        .map(|error| error.to_string());
    Ok(Json(json!({
        "removed": id,
        "effect": "removed the member from the hub and cleared its local channel grants when the directory refresh succeeds",
        "data_not_retracted": true,
        "directory_refreshed": directory_refresh_error.is_none(),
        "directory_refresh_error": directory_refresh_error,
    })))
}

/// `POST /api/admin/mesh/members/{id}/list`: name a member the hub lists in
/// the mesh's signed node list, so the mesh takes its frames. Only where the
/// operator key is held, for a node the hub already counts as a member.
pub async fn list_member(
    _admin: Administrator,
    State(s): State<AppState>,
    Path(id): Path<String>,
    AdminAction(Json(body)): AdminAction<Json<Confirmation>>,
) -> ApiResult<Json<Value>> {
    if !body.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm adding this member to the mesh's node list",
        ));
    }
    let id = node_id(&id)?.to_ascii_lowercase();
    let mesh = hub(&s)?;
    if !crate::node_list::writer(&s.cfg)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "this mesh has no signed node list: it pins no operator key",
        ));
    }
    // Every member of the hub's last directory has a node row here; one
    // the list does not name holds no channel, `@mesh` among them.
    if s.store().get_node(&id)?.is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "the hub does not list that node as a member; admit it with an invitation",
        ));
    }
    crate::node_list::add(&s.cfg, s.store(), &s.node_id, &id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?;
    mesh.send_mesh_settings();
    // Its held frames open, and its card for the mesh settles (#1658).
    mesh.after_membership_record(crate::node_list::KEY);
    Ok(Json(json!({ "listed": id })))
}

#[derive(Deserialize)]
pub struct HubShareBody {
    channels: Vec<String>,
    confirm: bool,
}

/// `POST /api/admin/mesh/hub-share`: share existing selected channel keys with
/// the hub replica so that its opt-in aggregate can process those channels.
pub async fn share_with_hub(
    _admin: Administrator,
    State(s): State<AppState>,
    AdminAction(Json(body)): AdminAction<Json<HubShareBody>>,
) -> ApiResult<Json<Value>> {
    if !body.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm sharing these existing channel keys with the hub replica",
        ));
    }
    let channels = checked_channels(&s, body.channels)?;
    if channels.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "select at least one existing channel to share with the hub",
        ));
    }
    let mesh = hub(&s)?;
    let shared =
        crate::mesh::enroll::share_with_hub(s.store(), mesh.identity(), &mesh.hub_url(), &channels)
            .await
            .map_err(enrollment_error)?;
    Ok(Json(json!({
        "shared": shared,
        "effect": "the hub replica now holds these channel keys for its declared processing role",
    })))
}

/// `GET /api/admin/maintenance`: bounded facts about this serving node's
/// service and runtime, not an arbitrary host command channel.
pub async fn maintenance(
    _admin: Administrator,
    State(s): State<AppState>,
    parts: Parts,
) -> ApiResult<Json<Value>> {
    let active_sessions = open_sessions(&s)?;
    let mut service = crate::service::diagnostics();
    if active_sessions > 0 {
        for capability in [&mut service.install, &mut service.uninstall] {
            if capability.available {
                capability.available = false;
                capability.reason = format!(
                    "{active_sessions} active session{} would be ended by a service lifecycle change",
                    if active_sessions == 1 { "" } else { "s" }
                );
                capability.recovery =
                    "Pause or stop every active session, then request this fixed lifecycle action again."
                        .into();
            }
        }
    }
    Ok(Json(json!({
        "local": auth::parts_are_local(&parts),
        "service": service,
        "active_sessions": active_sessions,
        "boundary": api::node_json(&s)?,
        "mesh": s.mesh.as_ref().map(|mesh| mesh.snapshot()),
    })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct StorageSweep {
    /// Remove what the sweep finds; without it, only say what it would.
    #[serde(default)]
    apply: bool,
    /// Dependency caches are candidates too.
    #[serde(default)]
    caches: bool,
    /// The image builder's cache is reclaimed too.
    #[serde(default)]
    builder: bool,
    /// Images sandbox images retired are candidates too.
    #[serde(default)]
    legacy: bool,
    /// Unlabelled images named as this node's are taken as its own.
    #[serde(default)]
    adopt_unlabelled: bool,
}

/// `POST /api/maintenance/storage`: runtime volumes, host directories and
/// images whose owner is over, removed only with `apply`. Done at the node,
/// like everything else that deletes what the node holds.
pub async fn storage(
    _local: Loopback,
    State(s): State<AppState>,
    body: Option<Json<StorageSweep>>,
) -> ApiResult<Json<Value>> {
    let body = body.map(|Json(body)| body).unwrap_or_default();
    // Removing waits for nothing: a scheduled run under way is said, and
    // this one is asked for again once it ends. A preview removes nothing
    // and needs no turn.
    let _held = match body.apply {
        true => Some(crate::gc_schedule::lock().try_lock().map_err(|_| {
            ApiError::new(
                StatusCode::CONFLICT,
                "a sweep is running; ask again once it has finished",
            )
        })?),
        false => None,
    };
    let items = crate::gc::sweep_each(
        &s.manager.backends().each(),
        &s.cfg,
        s.store(),
        &s.node_id,
        crate::gc::Sweep {
            caches: body.caches,
            builder: body.builder,
            apply: body.apply,
            legacy: body.legacy,
            adopt_unlabelled: body.adopt_unlabelled,
        },
    )
    .await
    .map_err(|error| ApiError::new(StatusCode::BAD_GATEWAY, error))?;
    let mut out = scheduled();
    out["applied"] = json!(body.apply);
    out["items"] = json!(items);
    Ok(Json(out))
}

/// The scheduled sweep (`[gc]`): when it last ran and what it did, when it
/// runs next, and all that as the line Settings and `tracon gc` show.
fn scheduled() -> Value {
    let scheduled = crate::gc_schedule::status();
    let line = crate::gc_schedule::describe(&scheduled, crate::store::now_ms());
    json!({ "scheduled": scheduled, "scheduled_line": line })
}

/// `GET /api/maintenance/storage`: the scheduled sweep alone, with nothing
/// listed or removed.
pub async fn storage_schedule() -> Json<Value> {
    Json(scheduled())
}

/// Where this node keeps its sandboxes' trees, the service volumes among
/// them.
fn service_files(s: &AppState) -> crate::runner::sandbox_files::FilesStore {
    s.manager
        .backend()
        .sandbox_files_store()
        .unwrap_or_else(crate::runner::sandbox_files::FilesStore::for_node)
}

/// `GET /api/maintenance/service-volumes`: each repository's persistent
/// volume for a catalogue service, what it weighs and whether a session
/// holds it now.
pub async fn service_volumes(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let store = s.store().clone();
    let cfg = s.cfg.clone();
    let files = service_files(&s);
    let volumes =
        tokio::task::spawn_blocking(move || crate::service_volume::list(&cfg, &store, &files))
            .await
            .map_err(|error| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            })??;
    Ok(Json(json!({ "volumes": volumes })))
}

#[derive(Debug, Deserialize)]
pub struct ResetServiceVolume {
    /// The volume, as the listing names it; or `repo` and `service`.
    #[serde(default)]
    pub volume: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
}

/// `POST /api/maintenance/service-volumes/reset`: remove a repository's
/// data for one service, so its next session starts the service empty. At
/// the node only, as the storage sweep is: no session's tool reaches it.
/// Refused while a running session holds the volume.
pub async fn reset_service_volume(
    _local: Loopback,
    State(s): State<AppState>,
    Json(body): Json<ResetServiceVolume>,
) -> ApiResult<Json<Value>> {
    let volume = match (body.volume, body.repo, body.service) {
        (Some(volume), _, _) => volume,
        (None, Some(repo), Some(service)) => {
            crate::service_volume::find(s.store(), &repo, &service)?.ok_or_else(|| {
                ApiError::new(
                    StatusCode::NOT_FOUND,
                    format!("no {service} volume for repository {repo} on this node"),
                )
            })?
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "name the volume, or the repository and the service",
            ))
        }
    };
    let held = s.store().service_volume(&volume)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            format!("no service volume {volume} on this node"),
        )
    })?;
    if crate::runner::sandbox_files::is_live(&volume) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!(
                "a running session on {} holds its {} data; reset it once that session has ended",
                held.repo_path, held.service
            ),
        ));
    }
    // On the runtime that holds it.
    let backend = s.manager.backends().holding(&volume).await.clone();
    let files = backend
        .sandbox_files_store()
        .unwrap_or_else(crate::runner::sandbox_files::FilesStore::for_node);
    crate::service_volume::reset(backend.as_ref(), s.store(), &files, &volume)
        .await
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?;
    tracing::info!(%volume, repo = %held.repo_path, service = %held.service, "the operator reset a service's data");
    Ok(Json(json!({
        "reset": volume,
        "repo": held.repo_path,
        "service": held.service,
    })))
}

/// `GET /api/maintenance/data`: what this node holds, kind by kind, how
/// much it weighs, and where each kind that can be deleted is deleted.
pub async fn data(State(s): State<AppState>) -> ApiResult<Json<crate::data::Inventory>> {
    let store = s.store().clone();
    let files = service_files(&s);
    let inventory =
        tokio::task::spawn_blocking(move || crate::data::inventory(&store, files.root()))
            .await
            .map_err(|error| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            })??;
    Ok(Json(inventory))
}

/// `GET /api/maintenance/export`: everything this node holds, as data
/// contract version 1 (`crate::contract`): one JSONL file, signed by the
/// node, with credentials and keys left out. At the node itself, or for an
/// explicitly authenticated administrator: it carries every transcript.
pub async fn export(
    _who: auth::LocalOrAdministrator,
    State(s): State<AppState>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let store = s.store().clone();
    let written = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let (identity, _) =
            crate::mesh::identity::load_or_generate().map_err(|error| error.to_string())?;
        let state_dir = crate::config::Config::state_dir();
        // Unnamed and private to this process: removed when it is closed.
        let mut file = tempfile::tempfile_in(&state_dir).map_err(|error| error.to_string())?;
        {
            let mut out = std::io::BufWriter::new(&mut file);
            crate::contract::export(&store, &identity, &state_dir, &mut out)
                .map_err(|error| error.to_string())?;
        }
        use std::io::Seek;
        file.rewind().map_err(|error| error.to_string())?;
        Ok((file, identity.node_id()))
    })
    .await;
    let (file, node_id) = match written {
        Ok(Ok(done)) => done,
        Ok(Err(error)) => {
            return ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error).into_response()
        }
        Err(error) => {
            return ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                .into_response()
        }
    };
    use tokio_stream::StreamExt;
    let body = tokio_util::codec::FramedRead::new(
        tokio::fs::File::from_std(file),
        tokio_util::codec::BytesCodec::new(),
    )
    .map(|chunk| chunk.map(|bytes| bytes.freeze()));
    let name = format!(
        "tracon-export-{}-{}.jsonl",
        &node_id[..node_id.len().min(12)],
        crate::store::now_ms()
    );
    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/x-ndjson")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        )
        .header("x-content-type-options", "nosniff")
        .header(axum::http::header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from_stream(body))
        .unwrap_or_else(|error| {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        })
}

/// `POST /api/admin/maintenance/boundary-check`: rerun the fixed boundary
/// checks for this serving node. It accepts no executable, command, or path.
pub async fn boundary_check(
    _admin: Administrator,
    _local: Loopback,
    State(s): State<AppState>,
) -> ApiResult<Json<Value>> {
    api::recheck_boundary_with(s, false).await
}

fn schedule_lifecycle(
    s: &AppState,
    confirm: bool,
    action: crate::service::LifecycleAction,
) -> ApiResult<Json<Value>> {
    if !confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm this lifecycle change for the serving node",
        ));
    }
    let active_sessions = open_sessions(s)?;
    if active_sessions > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!(
                "refusing lifecycle change: {active_sessions} active session{} would be ended; pause or stop them first",
                if active_sessions == 1 { "" } else { "s" }
            ),
        ));
    }
    crate::service::schedule(action)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    let (operation, effect) = match action {
        crate::service::LifecycleAction::Install => (
            "install",
            "the fixed user-service installation and start were scheduled after this response; reconnect when the node answers",
        ),
        crate::service::LifecycleAction::Uninstall => (
            "uninstall",
            "the fixed user service removal was scheduled after this response; this interface disconnects, while node state and credentials remain",
        ),
        // Restarting is `POST /api/admin/restart`, which drains work first
        // and covers every supervisor; no route schedules this one.
        crate::service::LifecycleAction::Restart => unreachable!(),
    };
    Ok(Json(json!({
        "scheduled": true,
        "operation": operation,
        "target": "this serving node's fixed user service",
        "effect": effect,
    })))
}

/// `POST /api/admin/maintenance/install`: schedule only the existing fixed
/// user-service installation/start, never a caller-provided host command.
pub async fn install(
    _admin: Administrator,
    _local: Loopback,
    State(s): State<AppState>,
    Json(body): Json<Confirmation>,
) -> ApiResult<Json<Value>> {
    schedule_lifecycle(&s, body.confirm, crate::service::LifecycleAction::Install)
}

/// `POST /api/admin/maintenance/uninstall`: schedule only the existing fixed
/// user-service removal. Node data and credentials are deliberately retained.
pub async fn uninstall(
    _admin: Administrator,
    _local: Loopback,
    State(s): State<AppState>,
    Json(body): Json<Confirmation>,
) -> ApiResult<Json<Value>> {
    schedule_lifecycle(&s, body.confirm, crate::service::LifecycleAction::Uninstall)
}

/// `GET /api/restart`: what a restart of this node would change, whether one
/// can be done here, and the one waiting, if any. An ordinary operator read:
/// it is what the interface's restart banner shows.
pub async fn restart_status(State(s): State<AppState>) -> Json<Value> {
    Json(crate::restart::status(&s.manager).await)
}

/// `POST /api/admin/restart`: restart this node into the `node.toml` the
/// caller read (`expected_hash`), `when_idle` by default. `now` answers 409
/// with the sessions it would end until the body confirms them.
///
/// An administrator's action: at the node, or from a signed-in browser off
/// it with a passkey confirming exactly this request (`AdminAction`). A
/// bearer token never suffices off the node.
pub async fn restart_node(
    _admin: Administrator,
    State(s): State<AppState>,
    AdminAction(Json(body)): AdminAction<Json<crate::restart::Request>>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    use crate::restart::Refused;
    let refusal = |message: String, extra: Value| {
        let mut v = json!({ "error": { "code": 409, "message": message } });
        if let (Some(v), Value::Object(extra)) = (v.as_object_mut(), extra) {
            v.extend(extra);
        }
        (StatusCode::CONFLICT, Json(v))
    };
    match crate::restart::request(&s.manager, body).await {
        Ok(status) => Ok((StatusCode::ACCEPTED, Json(status))),
        Err(Refused::Conflict(why)) | Err(Refused::Unavailable(why)) => {
            Err(refusal(why, Value::Null))
        }
        Err(Refused::ConfirmRequired(closing)) => Err(refusal(
            format!(
                "restarting now ends {} live session{}; confirm to go ahead",
                closing.len(),
                if closing.len() == 1 { "" } else { "s" }
            ),
            json!({ "confirm_required": true, "closing": closing }),
        )),
    }
}

/// `DELETE /api/admin/restart`: withdraw a restart that is still waiting for
/// running work, so the node takes new sessions and turns again.
pub async fn cancel_restart(
    _admin: Administrator,
    State(s): State<AppState>,
    AdminAction(()): AdminAction,
) -> ApiResult<Json<Value>> {
    if !crate::restart::cancel(&s.manager).await {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "no restart can be withdrawn: none is waiting, and one handed to the supervisor is withdrawn only once it has evidently not happened",
        ));
    }
    Ok(Json(crate::restart::status(&s.manager).await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveHomeRequest {
    /// The address members reach this node's home listener at.
    pub to: String,
}

/// `POST /api/admin/mesh/move-home` with `{to}`: move the mesh from the hub
/// this node dials to its own home (`tracon mesh move-home`). Only at the
/// node's own machine, on a node that is home and holds the operator key,
/// which signs the notice members follow.
pub async fn move_home(
    State(s): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
    Json(body): Json<MoveHomeRequest>,
) -> ApiResult<Json<Value>> {
    let mesh = hub(&s)?;
    let moved = crate::mesh::move_home::move_home(mesh, &body.to)
        .await
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?;
    Ok(Json(serde_json::to_value(moved).unwrap_or(Value::Null)))
}
