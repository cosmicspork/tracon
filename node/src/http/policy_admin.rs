//! Privileged management of signed local policy, its mesh rollout, and the
//! operator key that signs it.
//!
//! The policy key is the operator key: one key for the operator across the
//! mesh, which any node holding its private half can sign policy with, and
//! which the operator can give another node from the machine of one that
//! holds it. The private half is used only to sign an in-memory preview and,
//! sealed to one peer's own key, to share it. It never appears in an API
//! response, a log line, a rollout row, or any other mesh frame.

use std::collections::BTreeSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    mesh::client::{MeshClient, PIN_OFFER_PREFIX},
    policy::bundle,
    store::{now_ms, PolicyRolloutRow},
};

use super::{
    api::{ApiError, ApiResult, AppState},
    auth::{AdminAction, Administrator, Loopback},
};

const MAX_POLICY_BYTES: usize = 1_048_576;
const MAX_TARGETS: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub toml: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitializeRequest {
    pub confirm: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyRequest {
    pub toml: String,
    /// A signature made earlier by `preview`, with the hash it signed. Left
    /// out, as the Settings card does, the node signs `toml` itself and
    /// installs it in the same request: one confirmation, not two.
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub bundle_sha256: Option<String>,
    /// The exact installed bundle the operator reviewed. A concurrent manual
    /// edit changes this value and fails closed rather than being overwritten.
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushRequest {
    /// The installed bundle the operator saw. A bundle installed since then
    /// (by a rollout from another node, say) fails closed.
    pub expected_sha256: String,
}
/// The verified bundle presently installed on disk, the policy the process is
/// actually running, and every durable rollout. These are separate because an
/// out-of-band file change does not reload the process policy. Receipts are
/// explicitly marked unconfirmed until a verified receiving envelope says it
/// installed the same hash.
pub async fn status(
    State(state): State<AppState>,
    _admin: Administrator,
) -> ApiResult<Json<Value>> {
    let policy = state.tools.policy.read();
    let (installed_bundle, installed_error) = match bundle::current() {
        Ok(bundle) => (Some(bundle), None),
        Err(bundle::BundleError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            (None, None)
        }
        Err(error) => (None, Some(error.to_string())),
    };
    let running = running_policy_json(&policy);
    let installation = state.store().policy_installation()?.filter(|record| {
        installed_bundle
            .as_ref()
            .is_some_and(|bundle| bundle.sha256 == record.bundle_sha256)
    });
    let installed = installed_bundle.map(bundle_json);
    let trust_identity = bundle::public_identity().ok();
    drop(policy);
    let rollouts = state
        .store()
        .policy_rollouts()?
        .into_iter()
        .map(|row| rollout_json(state.store(), row))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({
        "installed": installed,
        "installed_error": installed_error,
        "running": running,
        "trust_identity": trust_identity,
        "installation": installation,
        "rollouts": rollouts,
        "signing_key_present": bundle::holds_key(),
        "key_holders": holders(&state)?,
        "nodes": mesh_nodes(&state)?,
        // What this build ships, so a newer one than the installed bundle can
        // be previewed and applied through the same signed path.
        "shipped": {
            "version": crate::policy::Policy::shipped_version(),
            "toml": crate::policy::WORKING_AGREEMENTS,
        },
    })))
}

/// Explicit one-time local setup for a node that has no policy artifacts yet.
/// Existing keys, signatures, or bundles are an error — setup never turns into
/// key rotation or an overwrite of a custom policy.
pub async fn initialize(
    State(state): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
    Json(request): Json<InitializeRequest>,
) -> ApiResult<Json<Value>> {
    if !request.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm initial policy setup before creating a signing identity",
        ));
    }
    let mut loaded_policy = state.tools.policy.write();
    let signed = bundle::initialize_shipped().map_err(bundle_error)?;
    *loaded_policy = signed.policy.clone();
    state
        .store()
        .record_policy_installation(&signed.sha256, Some(&state.node_id), None)?;
    state.store().set_node_policy_metadata(
        &state.node_id,
        Some(&signed.pubkey_hex),
        Some(&signed.sha256),
        true,
    )?;
    Ok(Json(bundle_json(signed)))
}

/// Parse and sign without touching policy files. Signing requires the existing
/// key pair; this endpoint can never create or rotate one. Any node that holds
/// the operator key signs, for an administrator: at the node, or from afar with
/// a passkey confirming this exact request.
pub async fn preview(
    _admin: Administrator,
    AdminAction(Json(request)): AdminAction<Json<PreviewRequest>>,
) -> ApiResult<Json<Value>> {
    holds_key()?;
    check_policy_size(&request.toml)?;
    let signed = bundle::preview(&request.toml).map_err(bundle_error)?;
    Ok(Json(bundle_json(signed)))
}

/// Sign `toml` and install it here, in one request, and optionally create a
/// durable rollout for selected peers. A signature made earlier by `preview`
/// is installed as it is instead. Done on a node that holds the operator
/// key, by an administrator: at the node, or from afar with a passkey
/// confirming this exact request.
pub async fn apply(
    State(state): State<AppState>,
    _admin: Administrator,
    AdminAction(Json(request)): AdminAction<Json<ApplyRequest>>,
) -> ApiResult<Json<Value>> {
    holds_key()?;
    check_policy_size(&request.toml)?;
    let (signature, bundle_sha256) = match (request.signature, request.bundle_sha256) {
        (Some(signature), Some(sha256)) => {
            if bundle::sha256(&request.toml) != sha256 {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "bundle hash does not match the previewed policy",
                ));
            }
            (signature, sha256)
        }
        (None, None) => {
            let signed = bundle::preview(&request.toml).map_err(bundle_error)?;
            (signed.sig_hex, signed.sha256)
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "a previewed signature needs its bundle_sha256, and the other way round",
            ))
        }
    };
    // Serialize the comparison, disk installation and effective-policy update
    // with other local applies and incoming signed mesh bundles.
    let mut loaded_policy = state.tools.policy.write();
    let current = installed_bundle()?;
    if current.as_ref().map(|bundle| bundle.sha256.as_str()) != request.expected_sha256.as_deref() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the installed policy changed after preview; refresh and review the current policy before applying",
        ));
    }
    let targets = selected_targets(&state, request.targets)?;
    if !targets.is_empty() && state.mesh.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "a mesh connection is required to select rollout targets",
        ));
    }
    let pubkey = bundle::public_identity().map_err(bundle_error)?;
    let applied =
        bundle::install(&request.toml, &signature, &pubkey, false).map_err(bundle_error)?;
    let policy_version = applied.version;
    *loaded_policy = applied;
    state.store().set_node_policy_metadata(
        &state.node_id,
        Some(&pubkey),
        Some(&bundle_sha256),
        true,
    )?;

    let rollout = if targets.is_empty() {
        None
    } else {
        let now = now_ms();
        let rollout = PolicyRolloutRow {
            id: uuid::Uuid::now_v7().to_string(),
            bundle_sha256: bundle_sha256.clone(),
            policy_version: i64::from(policy_version),
            toml: request.toml,
            sig_hex: signature,
            pubkey_hex: pubkey,
            source_node: state.node_id.clone(),
            created_ms: now,
            updated_ms: now,
        };
        state.store().create_policy_rollout(&rollout, &targets)?;
        Some(rollout)
    };
    if rollout.is_none() {
        // Nothing above superseded the older rollouts, but their bundles are
        // older than this one all the same and are never delivered again.
        state.store().supersede_policy_rollouts(&format!(
            "Superseded by v{policy_version}, installed here without a rollout."
        ))?;
    }
    state.store().record_policy_installation(
        &bundle_sha256,
        Some(&state.node_id),
        rollout.as_ref().map(|r| r.id.as_str()),
    )?;
    if let (Some(mesh), Some(rollout)) = (&state.mesh, &rollout) {
        mesh.dispatch_policy_rollout(&rollout.id)
            .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    }
    Ok(Json(json!({
        "installed": bundle_json(bundle::current().map_err(bundle_error)?),
        "rollout": rollout.map(|row| rollout_json(state.store(), row)).transpose()?,
    })))
}

/// Send the bundle installed here to every node of the mesh that runs
/// another. It signs nothing: the bundle is already signed with the operator
/// key, and each receiver verifies that signature before it installs, so the
/// push asks for no passkey of its own. A node that does not hold the key
/// pushes as well as one that does.
pub async fn push(
    State(state): State<AppState>,
    _admin: Administrator,
    Json(request): Json<PushRequest>,
) -> ApiResult<Json<Value>> {
    let mesh = state.mesh.as_ref().ok_or_else(|| {
        ApiError::new(StatusCode::CONFLICT, "this node is not connected to a mesh")
    })?;
    let _loaded = state.tools.policy.read();
    let installed = installed_bundle()?.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "no signed policy is installed here to push",
        )
    })?;
    if installed.sha256 != request.expected_sha256 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the installed policy changed since you looked; refresh before pushing",
        ));
    }
    let targets: Vec<String> = mesh_members(&state)?
        .into_iter()
        .filter(|node| node.is_self == 0)
        .filter(|node| node.policy_sha256.as_deref() != Some(installed.sha256.as_str()))
        .map(|node| node.id)
        .collect();
    if targets.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "every node already runs the policy installed here",
        ));
    }
    let now = now_ms();
    let rollout = PolicyRolloutRow {
        id: uuid::Uuid::now_v7().to_string(),
        bundle_sha256: installed.sha256.clone(),
        policy_version: i64::from(installed.policy.version),
        toml: installed.toml.clone(),
        sig_hex: installed.sig_hex.clone(),
        pubkey_hex: installed.pubkey_hex.clone(),
        source_node: state.node_id.clone(),
        created_ms: now,
        updated_ms: now,
    };
    state.store().create_policy_rollout(&rollout, &targets)?;
    mesh.dispatch_policy_rollout(&rollout.id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    Ok(Json(rollout_json(state.store(), rollout)?))
}

/// The nodes of the mesh: every node this one knows, narrowed to the
/// operator-signed node list where there is one.
fn mesh_members(state: &AppState) -> ApiResult<Vec<crate::store::NodeRow>> {
    let listed = crate::node_list::listed(state.store());
    Ok(state
        .store()
        .list_nodes()?
        .into_iter()
        .filter(|node| {
            node.is_self != 0
                || listed
                    .as_ref()
                    .is_none_or(|listed| listed.contains(&node.id))
        })
        .collect())
}

/// Each node of the mesh and the bundle it runs, by its last hello: the
/// version where this node knows that bundle (it is installed here, was
/// rolled out from here, or is the shipped one), and where it stands
/// against the bundle installed here. `sending` is a node a rollout of this
/// bundle is still on its way to.
fn mesh_nodes(state: &AppState) -> ApiResult<Vec<Value>> {
    let installed = bundle::current().ok();
    let mut known: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let shipped = crate::policy::WORKING_AGREEMENTS;
    known.insert(
        bundle::sha256(shipped),
        crate::policy::Policy::shipped_version(),
    );
    let rollouts = state.store().policy_rollouts()?;
    for rollout in &rollouts {
        if let Ok(version) = u32::try_from(rollout.policy_version) {
            known.insert(rollout.bundle_sha256.clone(), version);
        }
    }
    if let Some(bundle) = &installed {
        known.insert(bundle.sha256.clone(), bundle.policy.version);
    }
    let here = installed.as_ref().map(|bundle| bundle.sha256.clone());
    let mut sending = std::collections::HashSet::new();
    if let Some(here) = &here {
        for rollout in rollouts.iter().filter(|r| &r.bundle_sha256 == here) {
            for target in state.store().policy_rollout_targets(&rollout.id)? {
                if matches!(target.status.as_str(), "pending" | "sent" | "offline") {
                    sending.insert(target.node_id);
                }
            }
        }
    }
    let mut nodes: Vec<Value> = mesh_members(state)?
        .into_iter()
        .map(|node| {
            let is_self = node.is_self != 0;
            let sha256 = if is_self {
                here.clone()
            } else {
                node.policy_sha256.clone()
            };
            let same = sha256.is_some() && sha256 == here;
            let standing = match () {
                _ if is_self => "installed",
                _ if same => "applied",
                _ if sending.contains(&node.id) => "sending",
                _ if sha256.is_none() => "unknown",
                _ => "behind",
            };
            json!({
                "node_id": node.id,
                "name": node.name,
                "is_self": is_self,
                "reachable": is_self || node.reachable != 0,
                "app_version": if is_self { Some(env!("CARGO_PKG_VERSION").to_string()) } else { node.app_version.clone() },
                "bundle_sha256": sha256,
                "version": sha256.as_ref().and_then(|sha| known.get(sha)),
                "standing": standing,
            })
        })
        .collect();
    // This node first, then by name.
    nodes.sort_by_key(|node| {
        (
            !node["is_self"].as_bool().unwrap_or(false),
            node["name"].as_str().unwrap_or("").to_string(),
        )
    });
    Ok(nodes)
}

/// Requeue the retained bundle to targets that have not sent an authenticated
/// application receipt. It never re-signs or reads a mutable policy file.
pub async fn retry(
    State(state): State<AppState>,
    _admin: Administrator,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let mesh = state.mesh.as_ref().ok_or_else(|| {
        ApiError::new(StatusCode::CONFLICT, "this node is not connected to a mesh")
    })?;
    let remaining: Vec<_> = state
        .store()
        .policy_rollout_targets(&id)?
        .into_iter()
        .filter(|target| target.status != "applied")
        .collect();
    if !remaining.is_empty() && remaining.iter().all(|target| target.status == "superseded") {
        let newest = state
            .store()
            .policy_rollouts()?
            .into_iter()
            .next()
            .filter(|newest| newest.id != id);
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            match newest {
                Some(newest) => format!("superseded by rollout {}", newest.id),
                None => "superseded by a newer policy installed here".to_string(),
            },
        ));
    }
    mesh.dispatch_policy_rollout(&id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    let rollout = state
        .store()
        .policy_rollout(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "policy rollout not found"))?;
    Ok(Json(rollout_json(state.store(), rollout)?))
}

/// Refuse unless this node holds the operator key.
fn holds_key() -> ApiResult<()> {
    if bundle::holds_key() {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "this node does not hold the operator key: change policy on a node that does, \
         or give this one the key with `tracon operator key share --to <this node>` there",
    ))
}

/// The nodes this node knows to hold the operator key, by their hellos.
fn holders(state: &AppState) -> ApiResult<Vec<Value>> {
    Ok(state
        .store()
        .list_nodes()?
        .into_iter()
        .filter(|node| {
            if node.is_self != 0 {
                bundle::holds_key()
            } else {
                node.holds_operator_key == Some(true)
            }
        })
        .map(|node| {
            json!({
                "node_id": node.id,
                "name": node.name,
                "is_self": node.is_self != 0,
            })
        })
        .collect())
}

/// `GET /api/admin/operator-key`: the operator key's fingerprint, whether
/// this node holds it, and which nodes do. Never the key.
pub async fn operator_key(
    State(state): State<AppState>,
    _admin: Administrator,
) -> ApiResult<Json<Value>> {
    let identity = bundle::public_identity().ok();
    let fingerprint = identity.as_deref().and_then(proto::enroll::fingerprint_hex);
    Ok(Json(json!({
        "identity": identity,
        "fingerprint": fingerprint,
        "held_here": bundle::holds_key(),
        "holders": holders(&state)?,
        "rotations": bundle::rotations().len(),
        "pin_offers": pin_offers(&state)?,
    })))
}

/// Pins members offered this node, which pins none yet: who offered each
/// and the key's fingerprint, for its operator to accept or not.
fn pin_offers(state: &AppState) -> ApiResult<Vec<Value>> {
    if bundle::public_identity().is_ok() {
        return Ok(Vec::new());
    }
    let mut offers = Vec::new();
    for (key, value, updated_ms) in state.store().kv_with_prefix(PIN_OFFER_PREFIX)? {
        let from = key[PIN_OFFER_PREFIX.len()..].to_string();
        let Ok(offer) = serde_json::from_str::<Value>(&value) else {
            continue;
        };
        let identity = offer["pubkey_hex"].as_str().unwrap_or_default().to_string();
        let name = state.store().get_node(&from)?.map(|node| node.name);
        let version = offer["toml"]
            .as_str()
            .and_then(|toml| toml::from_str::<toml::Value>(toml).ok())
            .and_then(|policy| policy.get("version").and_then(|v| v.as_integer()));
        // Supporting evidence, not proof: what listed peers announce in their
        // hellos. Anyone the hub routes for can announce anything.
        let (mut same, mut other) = (0, 0);
        for node in state.store().list_nodes()? {
            if node.id == state.node_id {
                continue;
            }
            match node.policy_identity.as_deref() {
                Some(announced) if announced.eq_ignore_ascii_case(&identity) => same += 1,
                Some(announced) if !announced.is_empty() => other += 1,
                _ => {}
            }
        }
        offers.push(json!({
            "from": from,
            "name": name,
            "fingerprint": proto::enroll::fingerprint_hex(&identity),
            "identity": identity,
            "offered_ms": updated_ms,
            "policy_version": version,
            "peers_same": same,
            "peers_other": other,
        }));
    }
    Ok(offers)
}

/// `GET /api/operator-key/pin-offers`: the pins offered this node, which
/// pins no key yet, for the home queue here and on peers (#1659). Not an
/// administrator's read: a peer showing the card reads it without the
/// operator's word, which this node could not check before it pins a key.
/// `public_origin` is where its own interface is, for a peer to link to:
/// a pin is accepted there, with this node's own passkey.
pub async fn pin_offers_route(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "node_id": state.node_id,
        "public_origin": state.cfg.public_origin(),
        "offers": pin_offers(&state)?,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RejectPinRequest {
    pub from: String,
}

/// `POST /api/admin/operator-key/reject-pin` with `{from}`: forget the pin
/// `from` offered. It grants nothing, so it needs no passkey, and a peer
/// showing the card may send it (`peer_routes` sends it unworded).
pub async fn reject_policy_pin(
    State(state): State<AppState>,
    parts: axum::http::request::Parts,
    Json(request): Json<RejectPinRequest>,
) -> ApiResult<Json<Value>> {
    let peer = parts
        .extensions
        .get::<super::passkey::PeerAdmin>()
        .is_some();
    if !peer
        && !super::auth::administrator_authenticated(&state.auth, state.store(), &parts.headers)
    {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "administrator authentication required; sign in with the operator token",
        ));
    }
    let key = format!("{PIN_OFFER_PREFIX}{}", request.from.trim());
    let had = state.store().kv_get(&key)?.is_some();
    if had {
        state.store().kv_delete(&key)?;
        pin_offers_changed(&state);
        tracing::info!(from = %request.from, "policy pin offer rejected");
    }
    Ok(Json(json!({ "from": request.from, "rejected": had })))
}

/// Tell the interface and the notifier the pins offered here changed.
fn pin_offers_changed(state: &AppState) {
    state
        .manager
        .bus()
        .publish_untapped(crate::stream::Frame::PinOffers);
}

fn mesh_of(state: &AppState) -> ApiResult<&MeshClient> {
    state
        .mesh
        .as_deref()
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "this node is not connected to a mesh"))
}

/// `POST /api/admin/operator-key/rotate`: replace the operator key with a
/// new one, at a machine that holds it (`tracon operator key rotate`). The
/// rotation, signed by both keys, goes to every member that pins the old
/// one, and to any that was away when it comes back. Other holders of the
/// old key no longer hold the operator key; share the new one again.
pub async fn rotate_operator_key(
    State(state): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
) -> ApiResult<Json<Value>> {
    holds_key()?;
    let (rotation, sent) = match &state.mesh {
        Some(mesh) => mesh
            .rotate_operator_key()
            .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?,
        None => {
            let (rotation, signed) = {
                let mut cached = state.tools.policy.write();
                let (rotation, signed) = bundle::rotate().map_err(bundle_error)?;
                *cached = signed.policy.clone();
                (rotation, signed)
            };
            state.store().set_node_policy_metadata(
                &state.node_id,
                Some(&signed.pubkey_hex),
                Some(&signed.sha256),
                true,
            )?;
            state
                .store()
                .supersede_policy_rollouts("Superseded: the operator key was rotated.")?;
            (rotation, 0)
        }
    };
    tracing::info!(sent, "operator key rotated");
    Ok(Json(json!({
        "old_fingerprint": proto::enroll::fingerprint_hex(&rotation.old),
        "fingerprint": proto::enroll::fingerprint_hex(&rotation.new),
        "identity": rotation.new,
        "sent": sent,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferPinRequest {
    pub to: String,
}

/// `POST /api/admin/operator-key/offer-pin` with `{to}`: offer the operator
/// key's public half to a member that pins none (it joined before any
/// policy existed). Only at a machine that holds the key; the member's own
/// operator accepts it there with `tracon operator key accept`.
pub async fn offer_policy_pin(
    State(state): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
    Json(request): Json<OfferPinRequest>,
) -> ApiResult<Json<Value>> {
    holds_key()?;
    let mesh = mesh_of(&state)?;
    let node = state.store().get_node(&request.to)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            format!("no member {} is known here", request.to),
        )
    })?;
    if node.is_self != 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "this node already pins the key",
        ));
    }
    if let Some(pin) = node.policy_identity.as_deref() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!(
                "{} already pins an operator key ({}); a pin is replaced only by a rotation",
                node.name,
                proto::enroll::fingerprint_hex(pin).unwrap_or_else(|| pin.to_string())
            ),
        ));
    }
    mesh.offer_policy_pin(&node.id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    let identity = bundle::public_identity().map_err(bundle_error)?;
    Ok(Json(json!({
        "node_id": node.id,
        "name": node.name,
        "fingerprint": proto::enroll::fingerprint_hex(&identity),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptPinRequest {
    pub from: String,
    /// The key the operator confirmed: the offer must still be for it.
    pub identity: String,
    /// "I compared this fingerprint with the operator key's fingerprint on
    /// a node that holds it": required, every time.
    #[serde(default)]
    pub compared: bool,
}

/// `POST /api/admin/operator-key/accept-pin` with `{from, identity,
/// compared}`: make the key a member offered this node's pin, and install
/// the bundle it signs. Only once its operator says they compared the
/// fingerprint, only while the node pins no key, and confirmed with this
/// node's own passkey (or at its own machine): never with Confirm at home or
/// a peer's operator assertion, which would be checked against the very key
/// being offered (#1659).
pub async fn accept_policy_pin(
    State(state): State<AppState>,
    _admin: Administrator,
    req: super::passkey::AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let request: AcceptPinRequest = req.json()?;
    if !request.compared {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "compare the offered key's fingerprint with the operator key's on a node that holds \
             it, then say so (compared: true)",
        )
        .into());
    }
    let identity = request.identity.trim().to_ascii_lowercase();
    let fingerprint = proto::enroll::fingerprint_hex(&identity).unwrap_or(identity);
    let by = super::peer_admin::peer_label(&state, &request.from);
    req.confirm_own(
        &state,
        &format!("Pin operator key {fingerprint} offered by {by}"),
    )
    .await?;
    Ok(accept_pin(&state, request)?)
}

fn accept_pin(state: &AppState, request: AcceptPinRequest) -> ApiResult<Json<Value>> {
    let key = format!("{PIN_OFFER_PREFIX}{}", request.from);
    let offer = state
        .store()
        .kv_get(&key)?
        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                format!("{} has offered this node no pin", request.from),
            )
        })?;
    let field = |name: &str| offer[name].as_str().unwrap_or_default().to_string();
    let (toml, sig_hex, pubkey_hex) = (field("toml"), field("sig_hex"), field("pubkey_hex"));
    if pubkey_hex != request.identity.trim().to_ascii_lowercase() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the offer is for another key than the one confirmed",
        ));
    }
    let policy = {
        let mut cached = state.tools.policy.write();
        if bundle::public_identity().is_ok() {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "this node already pins an operator key; a pin is replaced only by a rotation",
            ));
        }
        let policy = bundle::install(&toml, &sig_hex, &pubkey_hex, true).map_err(bundle_error)?;
        *cached = policy.clone();
        policy
    };
    let sha256 = bundle::sha256(&toml);
    state
        .store()
        .record_policy_installation(&sha256, Some(&request.from), None)?;
    state.store().set_node_policy_metadata(
        &state.node_id,
        Some(&pubkey_hex),
        Some(&sha256),
        true,
    )?;
    for (offered, _, _) in state.store().kv_with_prefix(PIN_OFFER_PREFIX)? {
        state.store().kv_delete(&offered)?;
    }
    pin_offers_changed(state);
    match &state.mesh {
        Some(mesh) => mesh.note_holds_operator_key(),
        None => {
            let _ = state
                .store()
                .set_node_holds_operator_key(&state.node_id, false);
        }
    }
    tracing::info!(from = %request.from, "policy pin accepted");
    Ok(Json(json!({
        "fingerprint": proto::enroll::fingerprint_hex(&pubkey_hex),
        "policy_version": policy.version,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareRequest {
    pub to: String,
}

/// `POST /api/admin/operator-key/share` with `{to}`: seal the operator key to
/// one peer. Only at the node's own machine (`tracon operator key share`,
/// which shows the receiver's name and fingerprint first), and only from a
/// node that holds it.
pub async fn share_operator_key(
    State(state): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
    Json(request): Json<ShareRequest>,
) -> ApiResult<Json<Value>> {
    holds_key()?;
    let mesh = state.mesh.as_ref().ok_or_else(|| {
        ApiError::new(StatusCode::CONFLICT, "this node is not connected to a mesh")
    })?;
    let node = state.store().get_node(&request.to)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            format!("no member {} is known here", request.to),
        )
    })?;
    if node.is_self != 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "this node already holds the key",
        ));
    }
    let share_id = mesh
        .share_operator_key(&node.id)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error.to_string()))?;
    tracing::info!(to = %node.id, share = %share_id, "operator key shared");
    Ok(Json(json!({
        "share_id": share_id,
        "node_id": node.id,
        "name": node.name,
    })))
}

/// `POST /api/admin/operator-key/drop`: remove the operator key's private
/// half from this node, at its own machine. Its pin stays: it keeps
/// verifying the policy it can no longer sign.
pub async fn drop_operator_key(
    State(state): State<AppState>,
    _admin: Administrator,
    _local: Loopback,
) -> ApiResult<Json<Value>> {
    let dropped = {
        let _policy = state.tools.policy.write();
        bundle::drop_key().map_err(bundle_error)?
    };
    match &state.mesh {
        Some(mesh) => mesh.note_holds_operator_key(),
        None => {
            let _ = state
                .store()
                .set_node_holds_operator_key(&state.node_id, false);
        }
    }
    Ok(Json(json!({
        "dropped": dropped,
        "holders": holders(&state)?,
    })))
}

fn selected_targets(state: &AppState, targets: Vec<String>) -> ApiResult<Vec<String>> {
    if targets.len() > MAX_TARGETS {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "too many rollout targets",
        ));
    }
    let mut selected = BTreeSet::new();
    for target in targets {
        if target.trim().is_empty() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "a rollout target is empty",
            ));
        }
        let node = state.store().get_node(&target)?.ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                format!("unknown rollout target {target}"),
            )
        })?;
        if node.is_self != 0 {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "the local node is already applied; do not target it",
            ));
        }
        selected.insert(target);
    }
    Ok(selected.into_iter().collect())
}

fn installed_bundle() -> ApiResult<Option<bundle::SignedBundle>> {
    match bundle::current() {
        Ok(bundle) => Ok(Some(bundle)),
        Err(bundle::BundleError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(None)
        }
        Err(error) => Err(ApiError::new(
            StatusCode::CONFLICT,
            format!("the installed policy cannot be replaced until it is repaired: {error}"),
        )),
    }
}

fn check_policy_size(toml: &str) -> ApiResult<()> {
    if toml.len() > MAX_POLICY_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "policy bundle exceeds 1 MiB",
        ));
    }
    Ok(())
}

fn bundle_error(error: bundle::BundleError) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
}

fn policy_json(policy: &crate::policy::Policy) -> Value {
    json!({
        "version": policy.version,
        "rules": policy.rules,
        "trusted": policy.trusted,
    })
}

fn running_policy_json(policy: &crate::policy::Policy) -> Value {
    json!({
        "version": policy.version,
        "rule_count": policy.rules.len(),
        "trusted": policy.trusted,
    })
}

fn bundle_json(bundle: bundle::SignedBundle) -> Value {
    json!({
        "toml": bundle.toml,
        "signature": bundle.sig_hex,
        "trust_identity": bundle.pubkey_hex,
        "bundle_sha256": bundle.sha256,
        "policy": policy_json(&bundle.policy),
    })
}

fn rollout_json(store: &crate::store::Store, rollout: PolicyRolloutRow) -> Result<Value, ApiError> {
    let targets = store
        .policy_rollout_targets(&rollout.id)?
        .into_iter()
        .map(|target| {
            let confirmation = match target.status.as_str() {
                "applied" => "applied",
                "rejected" => "rejected",
                "superseded" => "superseded",
                _ => "unconfirmed",
            };
            let compatibility = if matches!(confirmation, "applied" | "rejected") {
                "receipt_capable"
            } else {
                "unknown_or_legacy"
            };
            json!({
                "node_id": target.node_id,
                "status": target.status,
                "confirmation": confirmation,
                "compatibility": compatibility,
                "detail": target.detail,
                "attempts": target.attempts,
                "last_sent_ms": target.last_sent_ms,
                "acknowledged_ms": target.acknowledged_ms,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "id": rollout.id,
        "bundle_sha256": rollout.bundle_sha256,
        "policy_version": rollout.policy_version,
        "source_node": rollout.source_node,
        "created_ms": rollout.created_ms,
        "updated_ms": rollout.updated_ms,
        "targets": targets,
    }))
}
