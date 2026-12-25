//! The operator API. Small on purpose: the interface reads snapshots and the
//! stream, and writes through a handful of commands.

use std::sync::Arc;

use axum::{
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    adapter::HarnessAdapter,
    config::{Config, Provider},
    session::{supervisor::Prompted, Manager, NewSession, Phase, SessionError},
    store::Store,
    transfers::{self, ContextSelection, SignedTransfer, TransferError},
};

/// The channels a standalone node offers before any has been created. The
/// form shows these, so anything keyed on a channel accepts them too.
pub const DEFAULT_CHANNELS: &[&str] = &["personal", "work"];

#[derive(Clone)]
pub struct AppState {
    pub manager: Manager,
    pub cfg: Arc<Config>,
    pub adapter: Arc<dyn HarnessAdapter>,
    pub node_id: String,
    pub tools: Arc<crate::mcp::Tools>,
    /// The hub client, when a hub is configured.
    pub mesh: Option<Arc<crate::mesh::client::MeshClient>>,
    /// Who the operator API answers to.
    pub auth: Arc<super::auth::AuthState>,
    /// An enrolment this node started from the interface, if any.
    pub enroll: Arc<std::sync::Mutex<EnrollJob>>,
}

impl AppState {
    pub fn store(&self) -> &Arc<Store> {
        self.manager.store()
    }
}

pub struct ApiError(StatusCode, String);

impl ApiError {
    pub fn new(code: StatusCode, message: impl Into<String>) -> Self {
        Self(code, message.into())
    }

    /// What it says, without its status.
    pub fn message(&self) -> &str {
        &self.1
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(json!({ "error": { "code": self.0.as_u16(), "message": self.1 } })),
        )
            .into_response()
    }
}

impl From<SessionError> for ApiError {
    fn from(e: SessionError) -> Self {
        let code = match e {
            // A missing model is a malformed request, not a conflict.
            SessionError::ModelRequired
            | SessionError::ModelNotOffered { .. }
            | SessionError::BadBudget
            | SessionError::BudgetSpent(_)
            | SessionError::UnknownChannel(_)
            | SessionError::NotReady(_)
            | SessionError::InSession(_)
            | SessionError::PlanRequired(_)
            | SessionError::Source(_)
            | SessionError::Unfit(_)
            | SessionError::Attachment(_) => StatusCode::UNPROCESSABLE_ENTITY,
            SessionError::Ceiling(_) => StatusCode::TOO_MANY_REQUESTS,
            SessionError::ChannelArchived(_) => StatusCode::CONFLICT,
            SessionError::NotFound => StatusCode::NOT_FOUND,
            SessionError::PeerUnreachable(_) | SessionError::OutcomeUnknown { .. } => {
                StatusCode::GATEWAY_TIMEOUT
            }
            SessionError::Remote(..) | SessionError::NoMesh => StatusCode::CONFLICT,
            // The node refusing to run harnesses, a version mismatch, or a
            // session that will not take the command are all state conflicts.
            SessionError::NodeRefused(_)
            | SessionError::VersionMismatch { .. }
            | SessionError::Legacy { .. }
            | SessionError::Rejected(_)
            | SessionError::Stale(_) => StatusCode::CONFLICT,
            SessionError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(code, e.to_string())
    }
}

impl From<crate::config::EditError> for ApiError {
    fn from(error: crate::config::EditError) -> Self {
        use crate::config::EditError as E;
        let status = match &error {
            // Another edit landed first, or the file is one the node will
            // not rewrite: the caller's view is stale, not its request.
            E::Conflict { .. } | E::Unparseable(_) => StatusCode::CONFLICT,
            E::Op(_) | E::Invalid(_) | E::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
            E::Audit(_) | E::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        // Said to a caller who may not be at the node: where the file is
        // wrong and why, not the lines of it the parser quotes.
        ApiError(
            status,
            crate::config::edit::without_excerpt(&error.to_string()),
        )
    }
}

impl From<crate::store::StoreError> for ApiError {
    fn from(e: crate::store::StoreError) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

impl From<TransferError> for ApiError {
    fn from(error: TransferError) -> Self {
        let status = match &error {
            TransferError::CandidateNotFound => StatusCode::NOT_FOUND,
            TransferError::DocumentNotFound(_)
            | TransferError::MemoryNotFound(_)
            | TransferError::UnsafePath(_)
            | TransferError::UnsafeFileMode(_)
            | TransferError::Invalid(_)
            | TransferError::BadDigest
            | TransferError::BadSignature
            | TransferError::BadOrigin
            | TransferError::SenderMismatch
            | TransferError::ChannelMismatch
            | TransferError::WrongTarget
            | TransferError::TooLarge
            | TransferError::TooManyFiles => StatusCode::UNPROCESSABLE_ENTITY,
            TransferError::OriginUnauthorized(_)
            | TransferError::ReceiverUnauthorized(_)
            | TransferError::DestinationUnauthorized(_)
            | TransferError::MeshUnavailable
            | TransferError::Workspace(_) => StatusCode::CONFLICT,
            TransferError::Store(_) | TransferError::Json(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError::new(status, error.to_string())
    }
}

pub(crate) type ApiResult<T> = Result<T, ApiError>;

#[derive(Deserialize)]
pub struct AuthorityGrantBody {
    action: String,
    verdict: String,
    target: String,
    channel: String,
    session_id: Option<String>,
    revision: Option<String>,
    expires_ms: Option<i64>,
    reason: String,
}

/// Local grants are intentionally data-only decisions. The signed policy
/// bundle, signing key, and trust root have no HTTP mutation endpoint.
pub async fn list_authority_grants(
    State(s): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let grants = s
        .store()
        .authority_grants(true)?
        .iter()
        .map(crate::authority::grant_visible)
        .collect::<Vec<_>>();
    let policy = s.tools.policy.read();
    Ok(Json(json!({
        "policy": {
            "version": policy.version,
            "rules": policy.rules,
            "trusted": policy.trusted,
        },
        "grants": grants,
    })))
}

pub async fn create_authority_grant(
    State(s): State<AppState>,
    super::auth::AdminAction(Json(b)): super::auth::AdminAction<Json<AuthorityGrantBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let action = b.action.trim();
    if !crate::authority::valid_action(action) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown authority action",
        ));
    }
    if !matches!(b.verdict.as_str(), "allow" | "ask" | "deny") {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "verdict must be allow, ask, or deny",
        ));
    }
    if b.target.trim().is_empty() || b.target.contains(char::is_whitespace) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "target must be a canonical non-empty identifier",
        ));
    }
    // A fetch grant's target is a pattern the channel's allow list holds,
    // held to what a card's "save to channel" would accept.
    if action == crate::authority::FETCH {
        if let Err(why) = crate::mcp::fetch::validate_pattern(&b.target) {
            return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, &why));
        }
    }
    if b.channel.trim().is_empty() || b.reason.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "channel and reason are required",
        ));
    }
    if b.verdict == "allow"
        && matches!(
            action,
            crate::authority::MERGE | crate::authority::PUBLISH | crate::authority::DEPLOY
        )
        && b.revision
            .as_deref()
            .is_none_or(|revision| revision.trim().is_empty())
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "merge, publish, and deploy allow grants must bind an immutable revision",
        ));
    }
    if b.expires_ms
        .is_some_and(|expires_ms| expires_ms <= crate::store::now_ms())
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "expiry must be in the future",
        ));
    }
    let row = crate::store::AuthorityGrantRow {
        id: uuid::Uuid::now_v7().to_string(),
        action: action.into(),
        verdict: b.verdict,
        target: b.target,
        channel: b.channel,
        session_id: b.session_id.filter(|v| !v.trim().is_empty()),
        revision: b.revision.filter(|v| !v.trim().is_empty()),
        expires_ms: b.expires_ms,
        revoked_ms: None,
        reason: b.reason,
        created_ms: crate::store::now_ms(),
    };
    // A grant for the whole channel is the channel's, signed by the
    // operator key where it governs the channel's settings.
    if row.session_id.is_none() {
        crate::channel_settings::writer(&s.cfg, s.store(), &row.channel)
            .map_err(|why| ApiError::new(StatusCode::CONFLICT, why))?;
    }
    s.store().authority_grant_insert(&row)?;
    publish_or_warn(
        crate::channel_settings::publish_grant(&s.cfg, s.store(), &row.id),
        &s,
    );
    Ok(Json(crate::authority::grant_visible(&row)))
}

/// Send a channel setting this node just signed, or say why it was not:
/// the change stands here either way.
fn publish_or_warn(published: Result<(), String>, s: &AppState) {
    match published {
        Ok(()) => {
            if let Some(mesh) = &s.mesh {
                mesh.send_settings();
            }
        }
        Err(error) => tracing::warn!(%error, "a channel setting changed here was not signed"),
    }
}

pub async fn revoke_authority_grant(
    State(s): State<AppState>,
    Path(id): Path<String>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(grant) = s.store().authority_grant(&id)? {
        if grant.session_id.is_none() {
            crate::channel_settings::writer(&s.cfg, s.store(), &grant.channel)
                .map_err(|why| ApiError::new(StatusCode::CONFLICT, why))?;
        }
    }
    if !s.store().authority_grant_revoke(&id)? {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no active authority grant",
        ));
    }
    publish_or_warn(
        crate::channel_settings::publish_grant(&s.cfg, s.store(), &id),
        &s,
    );
    Ok(Json(json!({ "revoked": id })))
}

pub async fn get_node(
    State(s): State<AppState>,
    parts: axum::http::request::Parts,
) -> ApiResult<Json<serde_json::Value>> {
    let mut v = node_json(&s)?;
    // Whether this client may change what the node *is*. The interface asks
    // rather than guesses, and disables those controls with a reason instead
    // of hiding them.
    v["loopback"] = json!(super::auth::parts_are_local(&parts));
    Ok(Json(v))
}

/// Every node this one knows: itself first, then peers as the mesh reports them.
pub async fn list_nodes(
    State(s): State<AppState>,
    parts: axum::http::request::Parts,
) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().list_nodes()?;
    let local = super::auth::parts_are_local(&parts);
    let mut out: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut v = node_row_json(r);
            // How far behind a peer's outbox is, as its last hello said: what
            // is mirrored from it may be stale while it is behind.
            if r.is_self != 1 {
                if let Some(lag) = crate::mesh::lag::of(&r.id) {
                    v["outbox"] = json!(lag);
                }
            }
            // Only ever on this node's own row: it is a fact about how the
            // client reached *here*, not about a peer. This list is what the
            // interface keeps its node in, so the answer has to live here too.
            if r.is_self == 1 {
                v["loopback"] = json!(local);
                v["reconciling"] = json!(crate::boundary::reconcile::running());
                v["setup"] = setup_json();
                v["default_channel"] = json!(s.cfg.live().session.default_channel);
                v["work"] = work_json(&s);
                build_facts(&mut v);
            }
            v
        })
        .collect();
    out.sort_by_key(|n| n["is_self"] != true);
    Ok(Json(json!(out)))
}

/// The channels this node holds keys for, and which nodes are bound to each.
/// A standalone node (no hub) reports the two Phase 1 labels so the form has
/// something to offer.
pub async fn list_channels(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let mut out = Vec::new();
    let rows = s.store().channel_list()?;
    // What an external submission's trigger defaults to on this node.
    let external_checks = s.cfg.external.check_submissions;
    if rows.is_empty() {
        for name in DEFAULT_CHANNELS.iter().copied() {
            let ceiling = crate::metrics::ceiling(s.store(), &json!({}), name);
            let review_trigger =
                crate::mcp::review::ReviewerBinding::of(&json!({}), external_checks).view();
            out.push(json!({
                "name": name, "nodes": [s.node_id], "bindings": {}, "ceiling": ceiling,
                "review_trigger": review_trigger,
            }));
        }
    }
    for c in rows {
        if c.name.starts_with('@') {
            continue;
        }
        let bindings: serde_json::Value =
            serde_json::from_str(&c.bindings_json).unwrap_or(json!({}));
        let ceiling = crate::metrics::ceiling(s.store(), &bindings, &c.name);
        // Defaults included, which the bindings leave out.
        let review_trigger =
            crate::mcp::review::ReviewerBinding::of(&bindings, external_checks).view();
        out.push(json!({
            "name": c.name, "nodes": s.store().nodes_in_channel(&c.name)?,
            "review_trigger": review_trigger,
            // Lifted out of the bindings it lives in, so a screen deciding
            // what to offer does not have to dig for it.
            "archived": bindings.get("archived").cloned(),
            "bindings": bindings, "ceiling": ceiling,
        }));
    }
    Ok(Json(json!(out)))
}

/// `PUT /api/channels/{name}/bindings`: merge keys into the channel's
/// bindings (a null value removes a key), then attempt distribution to the mesh.
/// A local save and a hub accepting envelopes are not peer acknowledgements.
/// Refuse a channel `model` or `phases.<phase>.model` this save changes to
/// one the sign-in serving the channel here does not list, when that list is
/// known (#1523). Advisory for this node only: bindings reach members that
/// may hold another sign-in, and each node checks again at session start.
fn refuse_unlisted_models(
    s: &AppState,
    channel: &str,
    before: &serde_json::Value,
    after: &serde_json::Value,
) -> ApiResult<()> {
    let mut changed: Vec<(String, &'static str)> = Vec::new();
    if let Some(model) = after["model"].as_str() {
        if before["model"].as_str() != Some(model) {
            changed.push((model.to_string(), "channel"));
        }
    }
    if let Some(phases) = after["phases"].as_object() {
        for (phase, binding) in phases {
            let Some(model) = binding["model"].as_str() else {
                continue;
            };
            if before["phases"][phase]["model"].as_str() != Some(model) {
                changed.push((model.to_string(), "channel_phase"));
            }
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let cfg = s.cfg.live();
    let broker = s.tools.broker.read().unwrap();
    for (model, source) in changed {
        let Some((name, id)) = model.split_once('/') else {
            continue;
        };
        let Some(provider) = cfg.providers.get(name) else {
            continue;
        };
        let Some(listed) =
            crate::catalogue::offered_on_channel(&broker, name, provider, channel, &s.node_id)
        else {
            continue;
        };
        if !listed.iter().any(|offered| offered == id) {
            return Err(SessionError::ModelNotOffered {
                model: model.clone(),
                provider: name.to_string(),
                channel: channel.to_string(),
                from: source,
                listed,
            }
            .into());
        }
    }
    Ok(())
}

pub async fn put_channel_bindings(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(Json(patch)): super::auth::AdminAction<Json<serde_json::Value>>,
) -> ApiResult<Json<serde_json::Value>> {
    let row = s.store().channel_get(&name)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no channel {name} on this node"),
    ))?;
    let mut bindings: serde_json::Value =
        serde_json::from_str(&row.bindings_json).unwrap_or(json!({}));
    let Some(obj) = patch.as_object() else {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "bindings must be an object".into(),
        ));
    };
    let before = bindings.clone();
    for (k, v) in obj {
        merge_path(&mut bindings, k, v.clone());
    }
    refuse_unlisted_models(&s, &name, &before, &bindings)?;
    let embeds = bindings["embed"]["model"] != before["embed"]["model"];
    if embeds && !bindings["embed"]["model"].is_null() {
        crate::embed::refuse_choice(&s.cfg.live(), &bindings["embed"]["model"])
            .map_err(|why| ApiError::new(StatusCode::BAD_REQUEST, why))?;
    }
    // Where the operator key governs the channel's settings, its shared
    // bindings are a signed record (`crate::channel_settings`): a change to
    // them takes the key, and reaches the members as the record rather than
    // with a key handoff. The bindings this node keeps for itself change
    // here alone either way.
    let recorded = crate::repo_records::record_mode(&s.cfg)
        || crate::channel_settings::governed(s.store(), &name);
    let shared = crate::channel_settings::shared_of(&bindings);
    let shared_changed = shared != crate::channel_settings::shared_of(&before);
    if recorded && shared_changed && !crate::policy::bundle::holds_key() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "channel {name}'s settings are signed by the operator key; change them on a node that holds it"
            ),
        ));
    }
    s.store()
        .channel_put(&name, &row.keyring, &bindings.to_string())?;
    if recorded {
        let mut signed = 0;
        if shared_changed {
            let record = crate::channel_settings::set_shared(s.store(), &name, &shared)
                .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error))?;
            s.cfg.recorded.send_settings(vec![record]);
            if let Some(mesh) = &s.mesh {
                signed = mesh.send_settings();
            }
        }
        return Ok(Json(json!({
            "name": name,
            "embedding_error": tried_embedding(&s, &name, embeds).await,
            "bindings": bindings,
            "handed_to": signed,
            "delivery": {
                "state": if shared_changed { "signed" } else { "local" },
                "handed_to": signed,
                "error": null,
            },
        })));
    }
    let (delivery, handed, delivery_error) = if let Some(hub) = s.cfg.mesh.hub().as_deref() {
        let result = match crate::mesh::identity::load_or_generate() {
            Ok((identity, _)) => {
                crate::mesh::enroll::rehand_channel(s.store(), &identity, hub, &name)
                    .await
                    .map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(count) => ("queued", Some(count), None),
            Err(error) => {
                tracing::warn!(%error, channel = %name, "channel saved locally; distribution incomplete");
                // Distribution may have reached some peers before failing.
                ("failed", None, Some(error))
            }
        }
    } else {
        ("local", Some(0), None)
    };
    Ok(Json(json!({
        "name": name,
        "embedding_error": tried_embedding(&s, &name, embeds).await,
        "bindings": bindings,
        "handed_to": handed,
        "delivery": {
            "state": delivery,
            "handed_to": handed,
            "error": delivery_error,
        },
    })))
}

/// After a save that changed the channel's embedding model: ask it for one
/// short string, start embedding, and answer why it failed, if it did. The
/// save stands either way, since another node may be the one that reaches it.
async fn tried_embedding(s: &AppState, channel: &str, changed: bool) -> Option<String> {
    if !changed || !crate::labs::on(s.store(), crate::embed::FLAG) {
        return None;
    }
    let tried = s.manager.embedder().check(channel).await;
    s.manager.embedding().wake();
    tried.err()
}

/// `GET /api/channels/{name}/embedding`: the channel's embedding model, how
/// much of the channel is embedded on this node, why it is not working when
/// it is not, and the providers here that could embed it. In Labs
/// (`embed::FLAG`): not found while that is off.
pub async fn channel_embedding(
    State(s): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if !crate::labs::on(s.store(), crate::embed::FLAG) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "a search model per channel is a Labs feature, and it is off",
        ));
    }
    let standing = s
        .manager
        .embedder()
        .standing(&name)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    use crate::embed::Choice;
    let at = |upstream: &str| {
        let host = reqwest::Url::parse(upstream)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        json!({ "host": host, "this_machine": crate::node_target::is_loopback(upstream) })
    };
    let cfg = s.cfg.live();
    let bindings = s.manager.bindings(&name);
    let bound = bindings["providers"].as_array();
    let broker = s.tools.broker.read().unwrap();
    let providers: Vec<serde_json::Value> = cfg
        .providers
        .iter()
        .filter(|(provider, p)| {
            p.shape == crate::config::SHAPE_OPENAI
                && bound.is_none_or(|b| b.iter().any(|v| v.as_str() == Some(provider)))
                && broker
                    .model_credential(provider, &p.credential, &name, &s.node_id)
                    .is_some()
        })
        .map(|(provider, p)| {
            let mut out = at(&p.upstream);
            out["name"] = json!(provider);
            out["models"] = json!(crate::catalogue::embedding_models(
                &broker, provider, p, &name, &s.node_id
            ));
            out
        })
        .collect();
    Ok(Json(json!({
        "choice": match standing.choice {
            Choice::Node => None,
            Choice::Off => Some(crate::embed::OFF.to_string()),
            Choice::Model(model) => Some(model),
        },
        "model": standing.model,
        "sent_to": standing.upstream.as_deref().map(at),
        "indexed": standing.indexed,
        "chunks": standing.chunks,
        "error": standing.error,
        // What a channel that makes no choice gets on this node.
        "node_model": s.cfg.embed.enabled.then(|| s.cfg.embed.model.clone()),
        "providers": providers,
    })))
}

/// `DELETE /api/channels/{name}`: forget an archived channel on this node.
/// Its key and membership rows go; sessions, work and documents keep their
/// channel column as history. Archiving first is required, so a channel
/// still taking sessions cannot vanish on a misclick, and a session that has
/// not ended keeps it here. The hub's member record still names the channel
/// (its admit call merges and never removes), which only matters if the same
/// name is created again.
pub async fn delete_channel(
    State(s): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if name.starts_with('@') {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("no channel {name} on this node"),
        ));
    }
    let row = s.store().channel_get(&name)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no channel {name} on this node"),
    ))?;
    let bindings: serde_json::Value = serde_json::from_str(&row.bindings_json).unwrap_or(json!({}));
    if bindings
        .get("archived")
        .is_none_or(serde_json::Value::is_null)
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("archive {name} before deleting it"),
        ));
    }
    let open = s.store().open_sessions_on_channel(&name)?;
    if open > 0 {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "{open} session{} on {name} {} not ended",
                if open == 1 { "" } else { "s" },
                if open == 1 { "has" } else { "have" }
            ),
        ));
    }
    s.store().channel_delete(&name)?;
    Ok(Json(json!({ "deleted": name })))
}

/// `a.b.c = v` into nested objects; a null removes the key.
fn merge_path(root: &mut serde_json::Value, path: &str, value: serde_json::Value) {
    let mut cur = root;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, part) in parts.iter().enumerate() {
        if !cur.is_object() {
            *cur = json!({});
        }
        let map = cur.as_object_mut().unwrap();
        if i == parts.len() - 1 {
            if value.is_null() {
                map.remove(*part);
            } else {
                map.insert(part.to_string(), value);
            }
            return;
        }
        cur = map.entry(part.to_string()).or_insert_with(|| json!({}));
    }
}

/// `GET /api/metrics?channel=&since_ms=`: per channel, the numbers that
/// matter. Default window: the last 30 days.
pub async fn metrics(
    State(s): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    let since = q
        .get("since_ms")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or_else(|| crate::store::now_ms() - 30 * 24 * 3600 * 1000);
    let channels: Vec<String> = match q.get("channel") {
        Some(c) => vec![c.clone()],
        None => {
            let mut names: Vec<String> = s
                .store()
                .channel_list()?
                .into_iter()
                .map(|c| c.name)
                .filter(|n| !n.starts_with('@'))
                .collect();
            if names.is_empty() {
                names = vec!["personal".into(), "work".into()];
            }
            names
        }
    };
    let mut out = Vec::new();
    for c in channels {
        out.push(crate::metrics::channel_metrics(
            s.store(),
            &s.cfg,
            &c,
            since,
        )?);
    }
    Ok(Json(json!({
        "since_ms": since, "node_id": s.node_id,
        "note": "as seen from this node: usage is counted where the model call was made.",
        "channels": out,
    })))
}

/// `GET /api/provenance/{sha}`: the trail behind a commit.
pub async fn provenance(
    State(s): State<AppState>,
    Path(sha): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let sha = sha.trim().to_ascii_lowercase();
    if sha.len() < 7 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "give at least seven hex characters of the commit".into(),
        ));
    }
    let v = crate::metrics::provenance(s.store(), &sha)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no review on this node reviewed or published {sha}"),
    ))?;
    Ok(Json(v))
}

/// Hub reachability and mesh counters. Until the mesh client lands this
/// reports `disabled`, which the interface treats as "no hub configured".
pub async fn get_mesh(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let state = match &s.mesh {
        Some(m) => m.snapshot(),
        None => crate::mesh::MeshState {
            node_id: s.node_id.clone(),
            fingerprint: proto::enroll::fingerprint_hex(&s.node_id),
            ..Default::default()
        },
    };
    Ok(Json(json!(state)))
}

#[derive(Deserialize)]
pub struct MeshRollupQuery {
    channel: String,
}

/// Proxy one bounded hub rollup read through the node's signed mesh client.
/// There is intentionally no local fallback: local metrics answer a different
/// API, and pretending they were a mesh aggregate would hide a hub outage.
pub async fn get_mesh_rollups(
    State(s): State<AppState>,
    Query(q): Query<MeshRollupQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    if !proto::frame::valid_channel(&q.channel) || q.channel.starts_with('@') {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "name one ordinary channel",
        ));
    }
    if s.store().channel_get(&q.channel)?.is_none() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this node does not hold that channel",
        ));
    }
    let mesh = s.mesh.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "hub rollups are optional and this node has no hub configured",
        )
    })?;
    mesh.rollups(&q.channel).await.map(Json).map_err(|error| {
        let status = match &error {
            crate::mesh::client::HubError::Refused { status: 403, .. } => StatusCode::FORBIDDEN,
            crate::mesh::client::HubError::Refused { status: 404, .. } => StatusCode::NOT_FOUND,
            crate::mesh::client::HubError::Local(_) => StatusCode::BAD_REQUEST,
            crate::mesh::client::HubError::Refused { .. }
            | crate::mesh::client::HubError::Transport(_) => StatusCode::BAD_GATEWAY,
        };
        ApiError::new(status, format!("hub rollup unavailable: {error}"))
    })
}

/// How the ledger names priorities here, for the interface's pickers.
fn work_json(s: &AppState) -> serde_json::Value {
    let work = s.cfg.live().work.clone();
    json!({
        "priority_levels": work.levels(),
        "default_priority": work.default_priority,
    })
}

/// The node's own setup when its last attempt failed: why, when it tries
/// again, and whether it has stopped. `null` otherwise. Settings offers to set
/// up again from it.
fn setup_json() -> serde_json::Value {
    use crate::boundary::reconcile;
    match reconcile::status() {
        reconcile::Status::Failed(error) => {
            let retry = reconcile::retry();
            json!({
                "error": error,
                "failures": retry.failures,
                "retry_at_ms": retry.next_ms,
                "stopped": retry.stopped(),
                "disk_full": retry.disk_full,
            })
        }
        _ => serde_json::Value::Null,
    }
}

pub(crate) fn node_json(s: &AppState) -> Result<serde_json::Value, ApiError> {
    let row = s.store().get_node(&s.node_id)?;
    let Some(n) = row else {
        let mut v =
            json!({ "id": s.node_id, "state": "unknown", "is_self": true, "reachable": true });
        build_facts(&mut v);
        return Ok(v);
    };
    let mut v = node_row_json(&n);
    v["reconciling"] = json!(crate::boundary::reconcile::running());
    v["setup"] = setup_json();
    v["providers"] = json!(providers_json(s));
    // The last model probe, when it failed: Settings says why and offers to
    // ask again. Only this node's own row carries it.
    v["models_probe_failure"] = json!(s.manager.probe_failure());
    v["default_channel"] = json!(s.cfg.live().session.default_channel);
    v["work"] = work_json(s);
    // The policy this node runs beside the one its build ships, so Home can
    // say when a newer bundle is waiting to be applied. Read without waiting:
    // a caller may already hold the policy, and the line can wait a frame.
    if let Some(policy) = s.tools.policy.try_read() {
        v["policy"] = json!({
            "running": policy.version,
            "trusted": policy.trusted,
            "shipped": crate::policy::Policy::shipped_version(),
        });
    }
    build_facts(&mut v);
    Ok(v)
}

/// Which build this node and the interface it serves are, on its own row
/// only: neither is carried to peers, whose rows keep the release alone.
fn build_facts(v: &mut serde_json::Value) {
    v["application_build"] = json!(crate::build_info::build());
    v["interface_build"] = json!(super::spa::interface_build());
    v["known_runtimes"] = known_runtimes();
}

/// Every runtime this build carries, in the order its drivers are
/// registered, each as its driver describes itself: what the interface
/// names a runtime by, for a session or a peer that names one this node
/// does not run.
fn known_runtimes() -> serde_json::Value {
    crate::driver::registry::DRIVERS
        .iter()
        .map(|def| {
            json!({
                "runtime": def.name,
                "title": def.described.title,
                "about": def.described.about,
                "tier": def.described.capabilities.tier.as_str(),
            })
        })
        .collect()
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransferDelivery {
    #[default]
    Portable,
    Mesh,
}
/// A local inbox of immutable packages. The package bytes remain behind the
/// transfer id; the list is enough to choose an explicit import.
pub async fn list_transfers(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let mut transfers = Vec::new();
    for transfer in s.store().transfer_summaries()? {
        let import = s.store().transfer_import(&transfer.id)?;
        transfers.push(json!({
            "id": transfer.id,
            "candidate_id": transfer.candidate_id,
            "channel": transfer.channel,
            "origin_node": transfer.origin_node,
            "target_node": transfer.target_node,
            "created_ms": transfer.created_ms,
            "files": transfer.file_count,
            "documents": transfer.document_count,
            "memories": transfer.memory_count,
            "note": transfer.handoff_note,
            "import_state": import.as_ref().map(|row| &row.state),
            "session_id": import.and_then(|row| row.session_id),
        }));
    }
    Ok(Json(json!({
        "transfers": transfers,
        "incoming": transfers::partial_deliveries(),
    })))
}

/// Where a staged package the operator dismissed from the home queue is
/// kept: it stays staged in the Import panel, and off the queue.
const TRANSFER_DISMISSED: &str = "transfer_dismissed:";
/// Where why a fork from a peer did not start by itself is kept, for its card.
const TRANSFER_START_ERROR: &str = "transfer_start_error:";

/// The staged packages that wait for this node's operator to import them
/// (#1654): delivered over the mesh or uploaded, verified, not imported, not
/// being imported, and not dismissed. A fork that started by itself is
/// imported, so it is not here; one whose start failed is, with why. A
/// package this node exported is not waiting on anyone here.
pub fn waiting_transfers(
    store: &crate::store::Store,
    node_id: &str,
) -> ApiResult<Vec<serde_json::Value>> {
    let mut out = Vec::new();
    for summary in store.transfer_summaries()? {
        if summary.origin_node == node_id {
            continue;
        }
        let import = store.transfer_import(&summary.id)?;
        if import
            .as_ref()
            .is_some_and(|row| row.state == "imported" || row.state == "preparing")
        {
            continue;
        }
        if store
            .kv_get(&format!("{TRANSFER_DISMISSED}{}", summary.id))?
            .is_some()
        {
            continue;
        }
        let Some(row) = store.transfer(&summary.id)? else {
            continue;
        };
        let Ok(transfer) = serde_json::from_str::<SignedTransfer>(&row.package_json) else {
            continue;
        };
        let source = transfer.payload.source.as_ref();
        let kind = match source.map(|source| source.intent) {
            Some(transfers::TransferIntent::Move) => "move",
            Some(transfers::TransferIntent::Fork) => "fork",
            _ => "handoff",
        };
        let start_error = match kind {
            "fork" => store.kv_get(&format!("{TRANSFER_START_ERROR}{}", summary.id))?,
            _ => None,
        };
        // A fork that has not tried to start yet starts by itself.
        if kind == "fork" && start_error.is_none() && import.is_none() {
            continue;
        }
        // What the panel's defaults cannot give: a moved session that spent
        // its budget needs one named.
        let needs = source
            .filter(|source| source.intent == transfers::TransferIntent::Move)
            .and_then(|source| moved_budget(source).err())
            .map(|ApiError(_, why)| why);
        out.push(json!({
            "id": summary.id,
            "candidate_id": summary.candidate_id,
            "kind": kind,
            "channel": summary.channel,
            "origin_node": summary.origin_node,
            "source_session": source.map(|source| &source.session_id),
            "branch": transfer.payload.git.as_ref().map(|git| &git.branch),
            "created_ms": summary.created_ms,
            "files": summary.file_count,
            "documents": summary.document_count,
            "memories": summary.memory_count,
            "note": summary.handoff_note,
            "closes_source": kind == "move",
            "start_error": start_error,
            "import_error": import.filter(|row| row.state == "failed").and_then(|row| row.detail),
            "needs_panel": needs,
        }));
    }
    Ok(out)
}

/// `GET /api/transfers/waiting`: what the home queue lists of staged packages.
pub async fn waiting_transfers_route(
    State(s): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(
        json!({ "transfers": waiting_transfers(s.store(), &s.node_id)? }),
    ))
}

/// `POST /api/transfers/{id}/dismiss`: off the home queue, still staged in
/// the Import panel.
pub async fn dismiss_transfer(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if s.store().transfer_summary(&id)?.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "transfer not found"));
    }
    s.store().kv_put(
        &format!("{TRANSFER_DISMISSED}{id}"),
        &crate::store::now_ms().to_string(),
    )?;
    transfers_changed(&s);
    Ok(StatusCode::NO_CONTENT)
}

/// Tell the interface and the notifier the waiting packages changed.
fn transfers_changed(s: &AppState) {
    s.manager
        .bus()
        .publish_untapped(crate::stream::Frame::Transfers);
}

#[derive(Deserialize)]
pub struct ExportTransferBody {
    candidate_id: String,
    #[serde(default)]
    context: ContextSelection,
    #[serde(default)]
    destination_node: Option<String>,
    #[serde(default)]
    delivery: TransferDelivery,
    /// `move` carries the candidate's session over: the new session takes
    /// its work item, project and budget, and links back to it. Absent: a
    /// handoff, which leaves the source as it is.
    #[serde(default)]
    intent: transfers::TransferIntent,
    /// A move sends the session's whole log (`conversation.md`) and its
    /// harness's own record (`transcript/`) with its handoff bundle, capped
    /// and redacted. Off: they stay on this node.
    #[serde(default)]
    send_transcript: bool,
}

/// The branch's history out of `session`'s workspace, for a package.
async fn capture_branch(
    s: &AppState,
    session: &crate::store::SessionRow,
    head_sha: &str,
) -> Result<transfers::TransferGit, String> {
    let snapshot = s
        .manager
        .snapshot_workspace(&session.id)
        .await
        .map_err(|error| error.to_string())?;
    capture_branch_from(s, session, &snapshot, head_sha).await
}

/// `capture_branch`, from a snapshot of the session's workspace already
/// taken.
pub(super) async fn capture_branch_from(
    s: &AppState,
    session: &crate::store::SessionRow,
    snapshot: &std::path::Path,
    head_sha: &str,
) -> Result<transfers::TransferGit, String> {
    let origin = crate::environment::origin_repo(s.store(), Some(&session.id))?
        .and_then(|repo| crate::forge::managed_identity(&crate::config::Config::state_dir(), &repo))
        .filter(|identity| crate::forge::valid_identity(identity).is_ok());
    transfers::capture_git(
        &s.cfg.live().publish.git,
        snapshot,
        head_sha,
        &session.branch,
        origin,
    )
    .await
    .map_err(|error| error.to_string())
}

/// What a moved session has left of its source's budget: none stays none,
/// and a spent one needs a budget named on import.
fn moved_budget(source: &transfers::TransferSource) -> ApiResult<i64> {
    if source.budget_tokens == 0 {
        return Ok(0);
    }
    let left = source.budget_tokens - source.tokens_used;
    if left <= 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "the moved session spent its budget ({} of {} tokens); name a budget to import it",
                source.tokens_used, source.budget_tokens
            ),
        ));
    }
    Ok(left)
}

/// Create a signed portable package. Choosing `mesh` delivers the same package
/// direct-sealed to that exact peer and never substitutes a local import when
/// mesh delivery is unavailable.
pub async fn export_transfer(
    State(s): State<AppState>,
    Json(body): Json<ExportTransferBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let (identity, _) = crate::mesh::identity::load_or_generate()
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let candidate = s
        .store()
        .candidate(&body.candidate_id)?
        .ok_or(TransferError::CandidateNotFound)?;
    // The session the candidate came from, when it is one this node runs:
    // its workspace holds the branch's history.
    let owner = candidate
        .owner_session_id
        .as_deref()
        .map(|id| s.store().get_session(id))
        .transpose()?
        .flatten()
        .filter(|row| {
            row.node_id == s.node_id
                && row.harness_id != crate::session::external::HARNESS_ID
                && row.phase != Phase::Review.as_str()
        });
    if body.intent == transfers::TransferIntent::Fork {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a fork starts from a session: POST /api/sessions/{id}/fork",
        ));
    }
    let moving = body.intent == transfers::TransferIntent::Move;
    if moving && owner.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "a move takes the candidate's own session over, and that session is not one this \
             node runs; export a handoff instead",
        ));
    }
    let mut extras = transfers::Extras::default();
    if let Some(session) = &owner {
        match capture_branch(&s, session, &candidate.head_sha).await {
            Ok(git) => extras.git = Some(git),
            Err(error) if moving => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    format!("the branch's history could not be read for the move: {error}"),
                ))
            }
            // A handoff still has the candidate's files to carry.
            Err(error) => tracing::warn!(
                session = %session.id, %error,
                "transfer exported without the branch's history"
            ),
        }
        if moving {
            extras.source = Some(transfers::describe_source(
                s.store(),
                session,
                transfers::TransferIntent::Move,
                s.manager.waits().of(&session.id),
            )?);
            // A peer that reads no version 3 package gets the version 2
            // package it always did; a portable one carries the bundle.
            let to = match body.delivery {
                TransferDelivery::Mesh => body.destination_node.as_deref(),
                TransferDelivery::Portable => None,
            };
            extras.handoff = s
                .manager
                .transfer_handoff(
                    session,
                    crate::session::handoff::Kind::Move,
                    body.send_transcript,
                    to,
                )
                .await;
        }
    }
    let transfer = transfers::export_with(
        s.store(),
        &identity,
        &body.candidate_id,
        body.context,
        body.destination_node.clone(),
        extras,
    )?;
    match body.delivery {
        TransferDelivery::Portable => Ok(Json(json!({
            "delivery": "portable",
            "transfer": transfer,
            "note": "Save this signed package and confirm import on the receiving node.",
        }))),
        TransferDelivery::Mesh => {
            let destination = body.destination_node.ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "online delivery needs one destination node",
                )
            })?;
            let pieces = deliver_mesh(&s, &transfer, &destination, None)?;
            Ok(Json(json!({
                "delivery": "mesh_queued",
                "transfer": transfer,
                "destination_node": destination,
                "pieces": pieces,
                "note": if moving {
                    "The recipient must explicitly confirm import; this session closes once it has."
                } else {
                    "The recipient must explicitly confirm import; no session has moved."
                },
            })))
        }
    }
}

/// Queue a package for `destination` over the mesh: whole when it fits one
/// frame, else in pieces (`only` sends just those pieces again). Returns how
/// many frames were queued. The outbox is durable, so a delivery cut off by
/// a restart carries on, and the receiver keeps the pieces it has.
pub(super) fn deliver_mesh(
    s: &AppState,
    transfer: &SignedTransfer,
    destination: &str,
    only: Option<&[u32]>,
) -> ApiResult<usize> {
    if !s
        .store()
        .nodes_in_channel(&transfer.payload.channel)?
        .iter()
        .any(|node| node == destination)
    {
        return Err(
            TransferError::DestinationUnauthorized(transfer.payload.channel.clone()).into(),
        );
    }
    let mesh = s.mesh.as_ref().ok_or(TransferError::MeshUnavailable)?;
    let queue = |payload: &proto::frame::Payload| {
        mesh.enqueue_direct(&transfer.payload.channel, destination, payload)
            .map_err(|error| ApiError::new(StatusCode::BAD_GATEWAY, error.to_string()))
    };
    let pieces =
        if transfer.serialized_len()? <= transfers::MAX_MESH_TRANSFER_BYTES && only.is_none() {
            queue(&proto::frame::Payload::CandidateTransfer {
                transfer: serde_json::to_value(transfer).map_err(|error| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                })?,
            })?;
            1
        } else {
            let chunks = transfers::mesh_chunks(transfer, only)?;
            for chunk in &chunks {
                queue(&proto::frame::Payload::CandidateTransferChunk {
                    transfer_id: chunk.transfer_id.clone(),
                    index: chunk.index,
                    count: chunk.count,
                    sha256: chunk.sha256.clone(),
                    data_b64: chunk.data_b64.clone(),
                })?;
            }
            chunks.len()
        };
    s.store()
        .append_transfer_event(transfer.id(), "mesh_queued", Some(destination), None)?;
    Ok(pieces)
}

#[derive(Deserialize)]
pub struct SendTransferBody {
    destination_node: String,
    /// Just these pieces again, as the receiver lacks them. Absent: the
    /// whole package.
    #[serde(default)]
    pieces: Option<Vec<u32>>,
}

/// Send a package this node holds over the mesh again: one whose delivery
/// was lost, or the pieces a receiver is missing. The receiver takes what it
/// does not have yet and ignores the rest.
pub async fn send_transfer(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SendTransferBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let row = s
        .store()
        .transfer(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "transfer not found"))?;
    let transfer: SignedTransfer = serde_json::from_str(&row.package_json).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored transfer is corrupt",
        )
    })?;
    if transfer
        .payload
        .target_node
        .as_deref()
        .is_some_and(|target| target != body.destination_node)
    {
        return Err(TransferError::WrongTarget.into());
    }
    let pieces = deliver_mesh(
        &s,
        &transfer,
        &body.destination_node,
        body.pieces.as_deref(),
    )?;
    Ok(Json(json!({
        "delivery": "mesh_queued",
        "transfer_id": id,
        "destination_node": body.destination_node,
        "pieces": pieces,
    })))
}

#[derive(Deserialize)]
pub struct StageTransferBody {
    transfer: SignedTransfer,
}

/// Verify and persist a portable package before showing the explicit import
/// confirmation. Staging never constructs a workspace or starts a session.
pub async fn stage_transfer(
    State(s): State<AppState>,
    Json(body): Json<StageTransferBody>,
) -> ApiResult<Json<serde_json::Value>> {
    transfers::authorize_receiver(s.store(), &s.node_id, &body.transfer)?;
    transfers::record_portable_receipt(s.store(), &body.transfer)?;
    transfers_changed(&s);
    Ok(Json(json!({
        "id": body.transfer.id(),
        "candidate_id": body.transfer.payload.candidate_id,
        "channel": body.transfer.payload.channel,
        "origin_node": body.transfer.payload.origin_node,
        "target_node": body.transfer.payload.target_node,
        "files": body.transfer.payload.files.len(),
        "documents": body.transfer.payload.context.documents.len(),
        "memories": body.transfer.payload.context.memories.len(),
        "confirmation_required": true,
    })))
}

#[derive(Deserialize, Default)]
pub struct ImportTransferBody {
    /// A package can be inspected and staged automatically, but materializing
    /// its code and starting a harness always needs this explicit operator bit.
    /// A fork is the one exception: its origin's operator chose to start it
    /// here, so it starts once staged (`start_staged_fork`).
    confirm: bool,
    #[serde(default)]
    model: String,
    #[serde(default)]
    budget_tokens: Option<i64>,
    #[serde(default)]
    branch: Option<String>,
    /// The runtime the imported session executes on, of those this node
    /// offers. Absent or empty: a fork's own choice, else this node's
    /// placement rules.
    #[serde(default, deserialize_with = "crate::provider::de_execute_on")]
    execute_on: Option<crate::provider::ProviderKind>,
}

/// Turn one staged, verified transfer into a new, local session. A version 2
/// package's branch is recreated with its commits on this node's own clone of
/// its origin; a move's session takes over the source's work item, project
/// and budget, links back to it, and is told the export note and the source's
/// last state as its first prompt. A fork's session starts on its own
/// branch, links to its source by `forked_from`, and its source is told. A
/// version 1 package imports its files as it always has.
pub async fn import_transfer(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ImportTransferBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if !body.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "set confirm=true to materialize this staged transfer",
        ));
    }
    let imported = import_staged(&s, id, body).await;
    // Imported, or failed: the home queue's card says so either way.
    transfers_changed(&s);
    Ok((StatusCode::CREATED, Json(imported?)))
}

/// A fork's package arrived from its origin and is staged: start the fork,
/// as its origin's operator asked. A member of the channel may already start
/// a session here (a forwarded create), and the package is signed by the
/// node that sent it and names this node, so nothing else is asked. Anything
/// that is not such a fork stays staged for an operator to import.
pub async fn start_staged_fork(
    s: &AppState,
    sender: &str,
    id: &str,
) -> ApiResult<Option<serde_json::Value>> {
    let Some(row) = s.store().transfer(id)? else {
        return Ok(None);
    };
    let transfer: SignedTransfer = serde_json::from_str(&row.package_json).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored transfer is corrupt",
        )
    })?;
    let forked = transfer
        .payload
        .source
        .as_ref()
        .is_some_and(|source| source.intent == transfers::TransferIntent::Fork);
    if !forked
        || transfer.payload.origin_node != sender
        || transfer.payload.target_node.as_deref() != Some(s.node_id.as_str())
    {
        return Ok(None);
    }
    // Delivered again (a resend): the fork it started is the one.
    if s.store()
        .transfer_import(id)?
        .is_some_and(|row| row.session_id.is_some())
    {
        return Ok(None);
    }
    let body = ImportTransferBody {
        confirm: true,
        ..Default::default()
    };
    import_staged(s, id.to_string(), body).await.map(Some)
}

/// What `import_transfer` does once confirmed.
pub(super) async fn import_staged(
    s: &AppState,
    id: String,
    body: ImportTransferBody,
) -> ApiResult<serde_json::Value> {
    let row = s
        .store()
        .transfer(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "transfer not found"))?;
    let transfer: SignedTransfer = serde_json::from_str(&row.package_json).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored transfer is corrupt",
        )
    })?;
    transfers::authorize_receiver(s.store(), &s.node_id, &transfer)?;
    match s.store().reserve_transfer_import(&id)? {
        crate::store::ImportReservation::Reserved => {}
        crate::store::ImportReservation::Imported => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "this transfer has already been imported",
            ));
        }
        crate::store::ImportReservation::Preparing => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "this transfer may already be importing; its outcome is intentionally not guessed",
            ));
        }
    }
    let channel = transfer.payload.channel.clone();
    let carried = transfer.payload.git.as_ref();
    let moving = transfer
        .payload
        .source
        .as_ref()
        .filter(|source| source.intent == transfers::TransferIntent::Move);
    let forking = transfer
        .payload
        .source
        .as_ref()
        .filter(|source| source.intent == transfers::TransferIntent::Fork);
    let fork = forking.and(transfer.payload.fork.as_ref());
    // The real branch (a fork's own), unless the operator names another.
    let branch = body
        .branch
        .clone()
        .or_else(|| fork.map(|fork| fork.branch.clone()))
        .or_else(|| carried.map(|git| git.branch.clone()))
        .unwrap_or_else(|| format!("continuation/{}", id.get(..12).unwrap_or(&id)));
    // What a move takes over, as far as this node can see it. The source
    // session is linked when this node holds its row (a peer's sessions
    // mirror here); the work item when it is on this channel here.
    let continued_from = match moving {
        Some(source) => s.store().get_session(&source.session_id)?.map(|row| row.id),
        None => None,
    };
    let mut work_item_id = match moving.and_then(|source| source.work_item_id.as_deref()) {
        Some(item) => s
            .store()
            .work_get(item)?
            .filter(|row| row.channel == channel)
            .map(|row| row.id),
        None => None,
    };
    let carried_project = moving
        .or(forking)
        .and_then(|source| source.project.as_ref());
    let project_id = match (carried_project, carried) {
        (Some(project), _) => {
            if s.store().project_get(&project.id)?.is_none() {
                s.store().project_put(&crate::store::ProjectRow {
                    id: project.id.clone(),
                    channel: channel.clone(),
                    name: project.name.clone(),
                    remote_url: project.remote_url.clone(),
                    created_ms: crate::store::now_ms(),
                })?;
            }
            Some(project.id.clone())
        }
        (None, Some(git)) => match git.origin.as_deref() {
            Some(origin) => {
                let project = crate::corpus::project::project_id(&channel, origin);
                if s.store().project_get(&project)?.is_none() {
                    s.store().project_put(&crate::store::ProjectRow {
                        id: project.clone(),
                        channel: channel.clone(),
                        name: origin.rsplit('/').next().unwrap_or("repo").to_string(),
                        remote_url: Some(origin.to_string()),
                        created_ms: crate::store::now_ms(),
                    })?;
                }
                Some(project)
            }
            None => None,
        },
        (None, None) => None,
    };
    let mut phase = match moving {
        Some(source) if source.phase == Phase::Plan.as_str() => Phase::Plan,
        _ => Phase::Execute,
    };
    // A fork takes the task it was given, or a new one made for it here
    // (once: a retried import reuses it), never its source's.
    if let (Some(source), Some(fork)) = (forking, fork) {
        let made = s
            .store()
            .transfer_events(&id)?
            .into_iter()
            .find(|event| event.kind == "fork_item_created")
            .and_then(|event| event.detail);
        let chosen = match made {
            Some(item) => super::fork::ForkTask::Made(item),
            None => {
                let chosen = super::fork::fork_task(
                    s,
                    &channel,
                    project_id.as_deref(),
                    source.work_item_id.as_deref(),
                    fork,
                )?;
                if let super::fork::ForkTask::Made(item) = &chosen {
                    s.store()
                        .append_transfer_event(&id, "fork_item_created", Some(item), None)?;
                }
                chosen
            }
        };
        phase = super::fork::fork_phase(s, &channel, &chosen);
        work_item_id = chosen.item().map(str::to_string);
    }
    let mut spec = NewSession {
        channel: channel.clone(),
        repo_path: String::new(),
        branch: Some(branch.clone()),
        base: None,
        work_item_id: work_item_id.clone(),
        model: match body.model.trim() {
            "" => fork
                .and_then(|fork| fork.model.clone())
                .or_else(|| moving.or(forking).map(|source| source.model.clone()))
                .unwrap_or_default(),
            named => named.to_string(),
        },
        // A move takes what the source had left of its budget; a fork has
        // its own, the source's whole budget unless one was named.
        budget_tokens: match (body.budget_tokens, moving) {
            (Some(named), _) => Some(named),
            (None, Some(source)) => Some(moved_budget(source)?),
            (None, None) => fork
                .and_then(|fork| fork.budget_tokens)
                .or_else(|| forking.map(|source| source.budget_tokens)),
        },
        initial_prompt: None,
        node_id: None,
        phase,
        review_id: None,
        base_sha: None,
        workspace_id: None,
        parent_session: continued_from.clone(),
        continued_from: continued_from.clone(),
        forked_from: forking.map(|source| source.session_id.clone()),
        harness: fork.and_then(|fork| fork.harness.clone()),
        on_exhaustion: None,
        told_reviews: Vec::new(),
        execute_on: body
            .execute_on
            .or_else(|| fork.and_then(|fork| fork.execute_on)),
        // A move keeps whatever started its source, as its package says.
        started_by: moving
            .and(transfer.payload.handoff.as_ref())
            .map(|bundle| crate::session::StartedBy::from_row(bundle.started_by.as_deref()))
            .unwrap_or(crate::session::StartedBy::Operator),
        sessions_budget_tokens: None,
        also_read: None,
        request_id: None,
        project_id: project_id.clone(),
    };
    // Everything `create` would reject outright (an archived channel,
    // no resolvable model) is checked before materializing or reusing a
    // workspace, so a request doomed to fail never leaks one. The source's
    // model is only a preference: one this node cannot run falls back to
    // the node's own resolution.
    let mut preflight = s.manager.preflight(&spec);
    let chosen_model = fork.is_some_and(|fork| fork.model.is_some());
    if preflight.is_err() && body.model.trim().is_empty() && !chosen_model && !spec.model.is_empty()
    {
        spec.model = String::new();
        preflight = s.manager.preflight(&spec);
    }
    if let Err(error) = preflight {
        let detail = error.to_string();
        s.store().fail_transfer_import(&id, &detail, None)?;
        s.store()
            .append_transfer_event(&id, "import_failed", Some(&detail), None)?;
        return Err(error.into());
    }
    // A prior failed attempt may have already materialized and recorded a
    // workspace (e.g. `create` rejected it after import succeeded).
    // Reuse it rather than importing — and leaking a runtime volume — again
    // on every retry. `export` is the real existence probe: a volume the
    // backend can no longer produce a valid tree from is not reusable.
    let reused = match s
        .store()
        .transfer_import(&id)?
        .and_then(|row| row.workspace_id)
    {
        Some(workspace_id) => {
            let workspace = crate::workspace::Workspace {
                id: workspace_id.clone(),
                volume: crate::workspace::volume_name(&workspace_id),
                snapshot: crate::workspace::snapshot_path(&workspace_id),
            };
            crate::workspace::export(
                s.manager
                    .backends()
                    .holding(&workspace.volume)
                    .await
                    .as_ref(),
                &workspace,
            )
            .await
            .ok()
            .map(|_| workspace)
        }
        None => None,
    };
    let git_bin = s.cfg.live().publish.git.clone();
    let (workspace, history) = match reused {
        Some(workspace) => {
            let history = s.store().transfer_events(&id)?.iter().any(|event| {
                event.kind == "history_imported"
                    && event.detail.as_deref() == Some(workspace.id.as_str())
            });
            (workspace, history)
        }
        None => {
            let recreated = match carried {
                Some(_) => Some(
                    transfers::import_onto_origin(
                        &transfer, &s.manager, &s.node_id, &git_bin, &branch,
                    )
                    .await,
                ),
                None => None,
            };
            match recreated {
                Some(Ok((workspace, clone))) => {
                    s.store().record_workspace_origin(
                        &workspace.id,
                        clone.as_deref().and_then(|clone| clone.to_str()),
                    )?;
                    s.store().append_transfer_event(
                        &id,
                        "history_imported",
                        Some(&workspace.id),
                        None,
                    )?;
                    (workspace, true)
                }
                // The history could not be recreated here (the base is not
                // on this node's clone of the forge, or the forge could not
                // be reached): the files still travel, and the session is
                // told it has them without their history.
                other => {
                    if let Some(Err(error)) = &other {
                        let detail = error.to_string();
                        tracing::warn!(transfer = %id, error = %detail, "transfer imported without its history");
                        s.store().append_transfer_event(
                            &id,
                            "history_unavailable",
                            Some(&detail),
                            None,
                        )?;
                    }
                    match transfers::import_workspace(
                        &transfer,
                        &git_bin,
                        s.manager.backend().as_ref(),
                    )
                    .await
                    {
                        Ok(workspace) => (workspace, false),
                        Err(error) => {
                            let detail = error.to_string();
                            s.store().fail_transfer_import(&id, &detail, None)?;
                            s.store().append_transfer_event(
                                &id,
                                "import_failed",
                                Some(&detail),
                                None,
                            )?;
                            return Err(error.into());
                        }
                    }
                }
            }
        }
    };
    spec.workspace_id = Some(workspace.id.clone());
    // What the source left, kept for the session's scratch volume
    // (`handoff/<source-id>/`, its scratchpad copied), which its start
    // writes in. A fork is told the task it is on here, which may be one
    // just made.
    if let (Some(bundle), Some(source)) = (
        transfer.payload.handoff.as_ref(),
        transfer.payload.source.as_ref(),
    ) {
        if let Err(error) =
            crate::session::handoff::stage_inbound(&workspace.id, &source.session_id, bundle)
        {
            tracing::warn!(transfer = %id, %error, "the handoff bundle that came with the package was not kept");
        }
    }
    spec.initial_prompt =
        transfers::first_prompt(&transfer, &branch, history, work_item_id.as_deref());
    let session = match s.manager.create(spec).await {
        Ok(session) => session,
        Err(error) => {
            let detail = error.to_string();
            s.store()
                .fail_transfer_import(&id, &detail, Some(&workspace.id))?;
            s.store()
                .append_transfer_event(&id, "import_failed", Some(&detail), None)?;
            return Err(error.into());
        }
    };
    s.store()
        .complete_transfer_import(&id, &workspace.id, &session.id)?;
    s.store()
        .append_transfer_event(&id, "imported", Some(&workspace.id), Some(&session.id))?;
    // A move closes its source once the import is confirmed: the origin is
    // told, through the outbox, so an origin that is offline closes it when
    // it is back. Without the mesh nothing can tell it, and the operator
    // stops the source there.
    // The source is told: a move's closes once the import is confirmed, a
    // fork's records the fork and carries on. The origin is told through the
    // outbox, so an origin that is offline hears when it is back. Without the
    // mesh nothing can tell it, and the operator stops a moved source there.
    let told_source = moving.or(forking);
    let source_close = match told_source {
        None => None,
        Some(source) if transfer.payload.origin_node == s.node_id => {
            if forking.is_some() {
                super::fork::record_forked(
                    s,
                    &source.session_id,
                    super::fork::Forked {
                        to_session: &session.id,
                        to_node: &s.node_id,
                        branch: &session.branch,
                        head_sha: transfer.payload.candidate["head_sha"]
                            .as_str()
                            .unwrap_or_default(),
                        transfer_id: Some(&id),
                    },
                );
                Some("recorded")
            } else {
                match s
                    .manager
                    .end_moved(&source.session_id, &session.id, &s.node_id, &id)
                    .await
                {
                    Ok(_) => Some("closed"),
                    Err(error) => {
                        tracing::warn!(transfer = %id, %error, "moved source not closed");
                        Some("not_closed")
                    }
                }
            }
        }
        Some(_) => match s.mesh.as_ref() {
            Some(mesh) => match mesh.send_command(
                &transfer.payload.origin_node,
                proto::frame::Command::TransferImported {
                    transfer_id: id.clone(),
                    session_id: session.id.clone(),
                },
            ) {
                Ok(_) => {
                    s.store().append_transfer_event(
                        &id,
                        "source_close_queued",
                        Some(&transfer.payload.origin_node),
                        Some(&session.id),
                    )?;
                    Some("queued")
                }
                Err(error) => {
                    tracing::warn!(transfer = %id, %error, "origin not told of the import");
                    Some("not_sent")
                }
            },
            None => Some("not_sent"),
        },
    };
    Ok(json!({
        "transfer_id": id,
        "workspace_id": workspace.id,
        "session": session,
        "history": history,
        "branch": branch,
        "source_session": told_source.map(|source| &source.session_id),
        "continued_from": continued_from,
        "forked_from": forking.map(|source| &source.session_id),
        "work_item_id": work_item_id,
        "project_id": session.project_id,
        "source_close": moving.and(source_close),
        "source_notice": forking.and(source_close),
        "source_session_changed": moving.is_some() && source_close == Some("closed"),
    }))
}

pub async fn get_transfer(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let transfer = s
        .store()
        .transfer_summary(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "transfer not found"))?;
    let events = s.store().transfer_events(&id)?;
    Ok(Json(json!({ "transfer": transfer, "events": events })))
}

pub(crate) fn node_row_json(n: &crate::store::NodeRow) -> serde_json::Value {
    n.to_json()
}

#[derive(Deserialize)]
pub struct ListSessions {
    state: Option<String>,
}

pub async fn list_sessions(
    State(s): State<AppState>,
    Query(q): Query<ListSessions>,
) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().list_sessions(q.state.as_deref())?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
pub struct ListReviews {
    /// `needs_look`, `open`, `published`, `decided` or `all` (the default
    /// is `all`). `state=decided` is the older spelling of `view=decided`.
    view: Option<String>,
    state: Option<String>,
    /// `external`: only reviews from a harness the operator runs.
    source: Option<String>,
    channel: Option<String>,
    /// The forge project, `owner/name`.
    repo: Option<String>,
    /// Matched against the title, the branch and the change's address.
    q: Option<String>,
    /// The `next` of the page before: `{at_ms}:{id}`.
    before: Option<String>,
    limit: Option<usize>,
}

/// How many recent published reviews "needs a look" weighs: it is worked
/// out from the follow snapshots, so it is not a query the store can page.
const NEEDS_LOOK_SCAN: usize = 300;

/// The review history: every code review this node holds or mirrors, in one
/// view, newest first, a page at a time, each once with the node that holds
/// it. A published row carries `standing`, what the forge says about the
/// change now. `next` is what `before` takes for the page after, or null on
/// the last.
pub async fn list_reviews(
    State(s): State<AppState>,
    Query(q): Query<ListReviews>,
) -> ApiResult<Json<serde_json::Value>> {
    use crate::store::{ReviewListing, ReviewView};
    let view = match (
        q.view.as_deref().filter(|v| !v.is_empty()),
        q.state.as_deref(),
    ) {
        (None, None | Some("")) | (Some("all"), _) => Some(ReviewView::All),
        (None, Some("decided")) | (Some("decided"), _) => Some(ReviewView::Decided),
        (None, Some(other)) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "{other:?} is not a state to list; use view (needs_look, open, published, all)"
                ),
            ))
        }
        (Some("open"), _) => Some(ReviewView::Open),
        (Some("published"), _) => Some(ReviewView::Published),
        (Some("needs_look"), _) => None,
        (Some(other), _) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "{other:?} is not a view; needs_look, open, published, decided and all are"
                ),
            ))
        }
    };
    let external = match q.source.as_deref() {
        None | Some("") | Some("any") => false,
        Some("external") => true,
        Some(other) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("{other:?} is not a source to filter by; external is"),
            ))
        }
    };
    let before = match q.before.as_deref().filter(|b| !b.is_empty()) {
        None => None,
        Some(cursor) => {
            let parsed = cursor
                .split_once(':')
                .and_then(|(ms, id)| Some((ms.parse::<i64>().ok()?, id)));
            match parsed {
                Some(before) => Some(before),
                None => {
                    return Err(ApiError(
                        StatusCode::BAD_REQUEST,
                        "before is the next value a page gave".into(),
                    ))
                }
            }
        }
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let listing = ReviewListing {
        view: view.unwrap_or(ReviewView::Published),
        channel: q.channel.as_deref().filter(|c| !c.is_empty()),
        external,
        project: q.repo.as_deref().map(str::trim).filter(|r| !r.is_empty()),
        search: q.q.as_deref().map(str::trim).filter(|r| !r.is_empty()),
    };
    let store = s.store();
    let standing_of = |id: &str| -> Result<Option<crate::follow::Standing>, ApiError> {
        Ok(match store.get_review(id)? {
            Some(review) if review.state == "approved" => crate::follow::standing(store, &review)?,
            _ => None,
        })
    };
    let mut rows: Vec<(crate::store::DecidedReview, Option<crate::follow::Standing>)> = Vec::new();
    let more = if view.is_some() {
        // One more than asked, to know whether there is a page after.
        let mut page = store.review_history(&listing, before, limit + 1)?;
        let more = page.len() > limit;
        page.truncate(limit);
        for row in page {
            let standing = standing_of(&row.id)?;
            rows.push((row, standing));
        }
        more
    } else {
        let mut seen = 0;
        let mut cursor = before.map(|(ms, id)| (ms, id.to_string()));
        let mut more = false;
        'scan: while seen < NEEDS_LOOK_SCAN {
            let page = store.review_history(
                &listing,
                cursor.as_ref().map(|(ms, id)| (*ms, id.as_str())),
                100,
            )?;
            let last = page.len() < 100;
            for row in page {
                seen += 1;
                cursor = Some((row.at_ms, row.id.clone()));
                let standing = standing_of(&row.id)?;
                if standing
                    .as_ref()
                    .is_some_and(|st| !st.needs_look.is_empty())
                {
                    if rows.len() == limit {
                        more = true;
                        break 'scan;
                    }
                    rows.push((row, standing));
                }
            }
            if last {
                break;
            }
        }
        more
    };
    let next = more
        .then(|| rows.last().map(|(r, _)| format!("{}:{}", r.at_ms, r.id)))
        .flatten();
    let nodes: std::collections::HashMap<String, (bool, Option<i64>)> = store
        .list_nodes()?
        .into_iter()
        .map(|n| {
            (
                n.id.clone(),
                (n.is_self != 0 || n.reachable != 0, n.last_seen_ms),
            )
        })
        .collect();
    let reviews: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(r, standing)| {
            let held_here = r.node_id == s.node_id;
            let (reachable, last_seen) = if held_here {
                (true, None)
            } else {
                nodes.get(&r.node_id).cloned().unwrap_or((false, None))
            };
            let mut row = json!(r);
            row["held_here"] = json!(held_here);
            row["reachable"] = json!(reachable);
            if !reachable {
                row["mirrored_ms"] = json!(last_seen);
            }
            row["standing"] = json!(standing);
            row
        })
        .collect();
    Ok(Json(json!({ "reviews": reviews, "next": next })))
}

/// Where sessions have run before, most recent first, so the form can offer a
/// pick instead of demanding a typed path. Managed clones ride along, so a
/// repo cloned from a forge is offered before it has ever run a session.
pub async fn recent_repos(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().recent_repos(20)?;
    let managed: Vec<serde_json::Value> = crate::forge::managed_repos(&Config::state_dir())
        .into_iter()
        .map(|r| {
            let path = crate::forge::managed_root(&Config::state_dir())
                .join(&r.host)
                .join(&r.owner)
                .join(&r.name);
            json!({ "repo_path": path, "full_name": r.full_name, "host": r.host })
        })
        .collect();
    Ok(Json(json!({ "repos": rows, "managed": managed })))
}

#[derive(Deserialize)]
pub struct RepoBranchesQuery {
    repo: String,
}

/// A managed repository's forge branches as its clone last fetched them, for
/// the composer to offer as a base. Named by identity or by the clone's path,
/// as a new session names it; a repository this node has not cloned yet has
/// none to offer.
pub async fn repo_branches(
    Query(q): Query<RepoBranchesQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let clone = crate::forge::session_repo(&Config::state_dir(), q.repo.trim())
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if !clone.join(".git").is_dir() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "this node has not cloned that repository yet",
        ));
    }
    let (default, branches) = crate::forge::remote_branches(&clone)
        .await
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    Ok(Json(json!({ "default": default, "branches": branches })))
}

/// What a repository's `[[repo]]` entry says its sessions need, for the
/// composer to hold each runtime's figures to before a start: memory in
/// bytes and CPUs, null where it says nothing.
pub async fn repo_needs(
    State(s): State<AppState>,
    Query(q): Query<RepoBranchesQuery>,
) -> Json<serde_json::Value> {
    let needs = crate::session::placing::needs_of(&s.cfg, &q.repo);
    Json(json!({ "memory_bytes": needs.memory_bytes, "cpu": needs.cpu }))
}

#[derive(Deserialize)]
pub struct ForgeQuery {
    channel: String,
    forge: Option<String>,
    cursor: Option<String>,
}

/// The operator's repositories on every forge whose credential this channel
/// may use. A forge with no credential at all is absent; one this channel is
/// not bound to answers with the refusal, per forge, so one dead forge never
/// hides another's list. A cursor is valid only with its named forge, so a
/// client cannot accidentally advance every configured provider.
pub async fn forge_repos(
    State(s): State<AppState>,
    Query(q): Query<ForgeQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    if q.cursor.is_some() && q.forge.is_none() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a forge is required with a repository page cursor",
        ));
    }
    let forge = match q.forge.as_deref() {
        Some(forge) => Some(
            crate::forge::Forge::parse(forge)
                .ok_or_else(|| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "no such forge"))?,
        ),
        None => None,
    };
    let out = crate::forge::list_repos(
        &s.tools.broker,
        &q.channel,
        &s.node_id,
        forge,
        q.cursor.as_deref(),
    )
    .await;
    Ok(Json(json!({ "forges": out })))
}

#[derive(Deserialize)]
pub struct ReadinessQuery {
    channel: String,
    repo: String,
    work_item: Option<String>,
}

/// Whether a repository is ready to investigate, to verify and to publish
/// from, with what each path lacks, before a session is spent finding out.
#[derive(Deserialize, Default)]
pub struct McpServersQuery {
    #[serde(default)]
    pub refresh: bool,
}

/// Every `[[mcp_server]]`, listed again first when it is stale (or every one,
/// with `refresh`), with each tool and how a call to it is answered now.
pub async fn mcp_servers(
    State(s): State<AppState>,
    Query(q): Query<McpServersQuery>,
) -> Json<serde_json::Value> {
    s.tools.refresh_upstream(&s.node_id, q.refresh).await;
    Json(json!({ "servers": s.tools.upstream_status() }))
}

pub async fn readiness(
    State(s): State<AppState>,
    Query(q): Query<ReadinessQuery>,
) -> ApiResult<Json<crate::readiness::Readiness>> {
    let repo = q.repo.trim();
    if repo.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "repo is required",
        ));
    }
    Ok(Json(
        crate::readiness::readiness(
            &s.manager,
            &s.tools,
            &s.node_id,
            &q.channel,
            repo,
            q.work_item.as_deref().filter(|id| !id.is_empty()),
        )
        .await,
    ))
}

#[derive(Deserialize)]
pub struct CloneBody {
    channel: String,
    forge: String,
    host: String,
    owner: String,
    name: String,
}

/// Clone into the managed root, with the forge credential injected through
/// the environment. Idempotent: an existing clone answers with its path.
pub async fn clone_repo(
    State(s): State<AppState>,
    Json(b): Json<CloneBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let forge = crate::forge::Forge::parse(&b.forge)
        .ok_or_else(|| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "no such forge"))?;
    let dest = crate::forge::ensure_clone(
        &s.tools.broker,
        &b.channel,
        &s.node_id,
        forge,
        (&b.host, &b.owner, &b.name),
    )
    .await
    .map_err(|e| ApiError::new(clone_status(&e), e.to_string()))?;
    Ok(Json(json!({ "repo_path": dest })))
}

/// The status a clone that could not be made is answered with.
pub(super) fn clone_status(e: &crate::forge::CloneError) -> StatusCode {
    use crate::forge::CloneError;
    match e {
        CloneError::Name(_) => StatusCode::UNPROCESSABLE_ENTITY,
        CloneError::Credential(_) => StatusCode::CONFLICT,
        CloneError::TimedOut => StatusCode::GATEWAY_TIMEOUT,
        CloneError::Failed(_) => StatusCode::BAD_GATEWAY,
    }
}

/// Import explicitly uploaded files into a new durable workspace. Browser
/// uploads carry bytes and checked relative paths; this endpoint never accepts
/// a host path and never writes to the selected source.
pub async fn import_workspace(
    State(s): State<AppState>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let id = uuid::Uuid::now_v7().to_string();
    let selected = Config::state_dir().join("workspace-imports").join(&id);
    std::fs::create_dir_all(&selected)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut files = std::collections::BTreeSet::new();
    let mut total = 0u64;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?
    {
        if field.name() != Some("files") {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "only files fields are accepted",
            ));
        }
        let relative = field
            .file_name()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                ApiError::new(StatusCode::BAD_REQUEST, "each file needs a relative name")
            })?
            .to_string();
        if relative.split('/').any(|part| part == ".git") {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Git metadata cannot be imported",
            ));
        }
        if !files.insert(relative.clone()) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("duplicate selected file {relative}"),
            ));
        }
        if files.len() > crate::workspace::MAX_IMPORT_FILES {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "selected files exceed the managed workspace import limit",
            ));
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
        total = total.saturating_add(bytes.len() as u64);
        if total > crate::workspace::MAX_IMPORT_BYTES {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "selected files exceed the managed workspace import limit",
            ));
        }
        let destination = crate::workspace::selected_path(&selected, &relative)
            .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        std::fs::write(destination, bytes)
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    if files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "select at least one file or folder",
        ));
    }
    let workspace = crate::workspace::seed_from_files(&s.cfg.live().publish.git, &selected, &id)
        .await
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    let result = crate::workspace::import(
        s.manager.backend().as_ref(),
        &workspace,
        &crate::workspace::staging_path(&id),
    )
    .await
    .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, e.to_string()));
    let _ = std::fs::remove_dir_all(&selected);
    result?;
    Ok(Json(
        json!({ "workspace_id": workspace.id, "files": files.len() }),
    ))
}

/// Materialize a node-owned snapshot for an explicit export operation.
pub async fn export_workspace(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let _snapshot = s.manager.snapshot_workspace_or_session(&id).await?;
    Ok(Json(json!({ "workspace_id": id, "exported": true })))
}

#[derive(Deserialize)]
pub struct PreparationQuery {
    repo: String,
}

/// What preparing a checkout on this node would do, and what in it the node
/// would not do, before a session is launched on it. Reads files; runs
/// nothing, builds nothing.
pub async fn preparation_preview(
    State(s): State<AppState>,
    Query(q): Query<PreparationQuery>,
) -> ApiResult<Json<crate::preparation::PreparationPreview>> {
    let repo = std::path::Path::new(q.repo.trim());
    if !repo.is_absolute() || !repo.is_dir() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "repo must be an absolute path to a directory on this node",
        ));
    }
    let environment = crate::environment::environment_for(&s.cfg, s.store(), Some(repo));
    Ok(Json(crate::preparation::preview(
        &s.cfg,
        repo,
        &environment,
    )))
}

/// Prepare lockfile dependencies in a separate, credential-free runtime. The
/// project can select only a pinned or explicitly approved image; it cannot
/// supply a setup command.
pub async fn prepare_workspace(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<crate::environment::PreparedEnvironment>> {
    let snapshot = s.manager.snapshot_workspace_or_session(&id).await?;
    let workspace = crate::workspace::Workspace {
        id: id.clone(),
        volume: crate::workspace::volume_name(&id),
        snapshot,
    };
    // Prepare in the repository's own toolchain image, so what preparation
    // validates is what its required checks will run in. `id` is a session or
    // the workspace a session imported, which carries that session's id, so
    // either is traced back to the repository it came from.
    let repo = crate::environment::origin_repo(s.store(), Some(&id))
        .ok()
        .flatten();
    // On the runtime that holds the workspace.
    let backend = s
        .manager
        .backends()
        .holding(&workspace.volume)
        .await
        .clone();
    let environment =
        crate::repo_image::environment(backend.as_ref(), &s.cfg, s.store(), repo.as_deref())
            .await
            .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let plan = crate::environment::inspect(&workspace.snapshot, &environment)
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    let prepared =
        crate::environment::prepare(backend.as_ref(), &s.cfg, &workspace, &plan, &environment)
            .await
            .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(prepared))
}

/// Download a workspace snapshot as a bounded zip. Symlinks were refused at
/// import and again at runtime export, so this archive cannot carry an escape.
pub async fn download_workspace(State(s): State<AppState>, Path(id): Path<String>) -> Response {
    let snapshot = match s.manager.snapshot_workspace_or_session(&id).await {
        Ok(path) => path,
        Err(error) => return ApiError::from(error).into_response(),
    };
    let bytes = match zip_workspace(&snapshot) {
        Ok(bytes) => bytes,
        Err(error) => return ApiError(StatusCode::CONFLICT, error).into_response(),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/zip")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename=\"workspace-{}.zip\"",
                safe_download_name(&id)
            ),
        )
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|error| {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        })
}

fn zip_workspace(root: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::{Cursor, Write};

    crate::workspace::validate_tree(root).map_err(|e| e.to_string())?;
    fn add(
        root: &std::path::Path,
        dir: &std::path::Path,
        archive: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
        options: zip::write::SimpleFileOptions,
    ) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            let link = metadata.file_type().is_symlink();
            if !link && !metadata.is_file() && !metadata.is_dir() {
                return Err(format!("refusing unsafe workspace path {}", path.display()));
            }
            let name = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if link {
                // `validate_tree` admitted it, so it resolves inside the tree;
                // it is archived as the link it is, never followed.
                let target = std::fs::read_link(&path).map_err(|e| e.to_string())?;
                archive
                    .add_symlink(name, target.to_string_lossy(), options)
                    .map_err(|e| e.to_string())?;
            } else if metadata.is_dir() {
                add(root, &path, archive, options)?;
            } else {
                #[cfg(unix)]
                let options = {
                    use std::os::unix::fs::PermissionsExt;
                    match metadata.permissions().mode() & 0o111 {
                        0 => options,
                        _ => options.unix_permissions(0o755),
                    }
                };
                archive
                    .start_file(name, options)
                    .map_err(|e| e.to_string())?;
                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                archive.write_all(&bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    let mut cursor = Cursor::new(Vec::new());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    {
        let mut archive = zip::ZipWriter::new(&mut cursor);
        add(root, root, &mut archive, options)?;
        archive.finish().map_err(|e| e.to_string())?;
    }
    Ok(cursor.into_inner())
}

/// The body is read strictly here and only here: a key `NewSession` has no
/// field for is refused by name, where serde would drop it and the request
/// fail later for want of what it did send. A peer's forwarded spec is read
/// leniently, so an older node still takes a newer one's.
///
/// A create sent to another node that did not answer in time is a 504 whose
/// error says so in its own terms: `kind` is `outcome_unknown` (the session
/// may exist; send the same body again with `request_id`, which is safe) or
/// `unreachable` (nothing was sent).
pub async fn create_session(
    State(s): State<AppState>,
    super::strict::StrictJson(spec): super::strict::StrictJson<NewSession>,
) -> Response {
    match s.manager.create(spec).await {
        Ok(row) => (StatusCode::CREATED, Json(json!(row))).into_response(),
        Err(e) => {
            let (kind, node, request_id) = match &e {
                SessionError::OutcomeUnknown { node, request_id } => {
                    ("outcome_unknown", node.clone(), request_id.clone())
                }
                SessionError::PeerUnreachable(node) => ("unreachable", node.clone(), None),
                _ => return ApiError::from(e).into_response(),
            };
            let message = e.to_string();
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({ "error": {
                    "code": StatusCode::GATEWAY_TIMEOUT.as_u16(),
                    "kind": kind,
                    "message": message,
                    "node_id": node,
                    "request_id": request_id,
                } })),
            )
                .into_response()
        }
    }
}

/// One prompt: the work item and the session that starts on it.
#[derive(serde::Deserialize)]
pub struct ComposeBody {
    pub channel: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// Unset: `[work] default_priority`.
    #[serde(default)]
    pub priority: Option<i64>,
    pub repo_path: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default = "plan_phase")]
    pub phase: Phase,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub budget_tokens: Option<i64>,
    #[serde(default)]
    pub node_id: Option<String>,
    /// The harness to run on, for a model either harness runs; absent, the
    /// model's credential decides.
    #[serde(default)]
    pub harness: Option<String>,
    /// The runtime to execute on, of those `node_id` offers; empty, the
    /// node's placement rules decide (`NewSession::execute_on`).
    #[serde(default, deserialize_with = "crate::provider::de_execute_on")]
    pub execute_on: Option<crate::provider::ProviderKind>,
}

fn plan_phase() -> Phase {
    Phase::Plan
}

/// Start work from a prompt: the item is written first, then the session on
/// it. A session refused after the item exists keeps the item — the operator
/// typed it, and it is the only copy — and the refusal carries the item's id
/// so the interface can say where the words went.
///
/// Read strictly, as `create_session` is: an unknown key is refused by name.
pub async fn compose(
    State(s): State<AppState>,
    super::strict::StrictJson(c): super::strict::StrictJson<ComposeBody>,
) -> Response {
    match compose_inner(s, c).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

async fn compose_inner(s: AppState, c: ComposeBody) -> ApiResult<Response> {
    // A new item has no plan, and execute requires one, so this could only
    // ever write an item and then refuse the session. Refused before the write.
    if c.phase == Phase::Execute {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "compose starts a new item, which has no plan yet: compose with phase plan, \
             then run execute on the item"
                .into(),
        ));
    }
    // A runtime that cannot be asked for is refused before the item is
    // written, like the phase above.
    s.manager
        .check_runtime_choice(c.node_id.as_deref(), c.execute_on)?;
    let item = crate::corpus::work::create(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        crate::corpus::work::NewWork {
            channel: c.channel.clone(),
            project_id: None,
            title: c.title,
            body: c.body,
            deps: vec![],
            priority: c.priority.unwrap_or(s.cfg.live().work.default_priority),
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .map_err(work_err)?;
    let spec = NewSession {
        channel: c.channel,
        repo_path: c.repo_path,
        workspace_id: c.workspace_id,
        parent_session: None,
        continued_from: None,
        forked_from: None,
        harness: c.harness,
        on_exhaustion: None,
        told_reviews: Vec::new(),
        execute_on: c.execute_on,
        started_by: crate::session::StartedBy::Operator,
        sessions_budget_tokens: None,
        also_read: None,
        request_id: None,
        project_id: None,
        branch: c.branch,
        base: c.base,
        work_item_id: Some(item.id.clone()),
        model: c.model,
        budget_tokens: c.budget_tokens,
        initial_prompt: None,
        node_id: c.node_id,
        phase: c.phase,
        review_id: None,
        base_sha: None,
    };
    match s.manager.create(spec).await {
        Ok(row) => Ok((
            StatusCode::CREATED,
            Json(json!({ "work": item, "session": row })),
        )
            .into_response()),
        Err(e) => {
            let ApiError(code, message) = ApiError::from(e);
            Ok((
                code,
                Json(json!({
                    "error": { "code": code.as_u16(), "message": message },
                    "work_item_id": item.id,
                })),
            )
                .into_response())
        }
    }
}

pub async fn get_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let row = s
        .store()
        .get_session(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such session".into()))?;
    // Opening a peer's session: ask its owner for whatever history this node
    // has not mirrored yet. The answer arrives as events on the stream.
    if row.node_id != s.node_id {
        if let Some(mesh) = &s.mesh {
            mesh.request_backfill(&row.node_id, &id);
        }
    }
    let waiting: Vec<_> = s
        .store()
        .open_permission_views()?
        .into_iter()
        .filter(|p| p.request.session_id.as_deref() == Some(id.as_str()))
        .collect();
    let questions = s.store().session_operator_questions(&id)?;
    // Both usage sources and the verdict between them. The session row's
    // `tokens_used` is the charge; this is how the charge was arrived at.
    let usage = crate::metrics::session_usage(s.store(), &id);
    let ceiling =
        crate::metrics::ceiling(s.store(), &s.manager.bindings(&row.channel), &row.channel);
    // The policy this session runs under on exhaustion, and its latest one:
    // what it waits for, when, or what carried it on.
    let exhaustion = s.store().exhaustion(&id)?;
    Ok(Json(json!({
        "session": row,
        "waiting": waiting,
        // Waiting for a new sign-in to its provider (`session::sign_in`).
        "sign_in_wait": s.manager.sign_in_wait(&id),
        // Its repository's setup being rebuilt, to carry it on in the new one.
        "setup_rebuild": crate::repo_setup::rebuilding(&id),
        "questions": questions,
        "publications": s.store().session_publications(&id).unwrap_or_default()
            .into_iter()
            .map(|(review_id, url)| json!({ "review_id": review_id, "url": url }))
            .collect::<Vec<_>>(),
        "usage": usage,
        // How current the node's copy of its sandboxed work is: null for
        // an external session and one whose files are mounted.
        "files_sync": crate::session::files_sync(s.store(), &s.node_id, &row),
        "ceiling": ceiling,
        "exhaustion": exhaustion,
        "shown_work": s
            .store()
            .shown_work_for_session(&id)?
            .into_iter()
            .filter(|shown| !crate::mcp::show::is_note(&shown.row))
            .collect::<Vec<_>>(),
        // The plan it wrote, whole.
        "plan": s.store().session_plan(&id)?.map(|plan| {
            json!({ "hash": plan.hash, "body": plan.body, "written_ms": plan.written_ms })
        }),
        // The repositories it reads beside its own, read-only.
        "also_read": s.store().also_read_of(&id)?,
    })))
}

#[derive(serde::Deserialize)]
pub struct AlsoReadQuery {
    /// A forge identity, or this node's clone of one.
    repo: String,
}

/// The repositories a new session on `repo` reads beside it unless its start
/// names others: its `[[repo]]` entry's `also_read`.
pub async fn also_read_default(
    State(s): State<AppState>,
    Query(q): Query<AlsoReadQuery>,
) -> ApiResult<Json<Value>> {
    let named = q.repo.trim();
    let path = crate::forge::session_repo(&crate::config::Config::state_dir(), named)
        .unwrap_or_else(|_| std::path::PathBuf::from(named));
    let also_read = s
        .cfg
        .repos()
        .iter()
        .find(|entry| entry.matches(&path))
        .map(|entry| entry.also_read.clone())
        .unwrap_or_default();
    Ok(Json(json!({ "also_read": also_read })))
}

#[derive(Deserialize)]
pub struct EventsQuery {
    #[serde(default)]
    after: i64,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    500
}

pub async fn session_events(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let rows = s
        .store()
        .events_after(&id, q.after, q.limit.clamp(0, 2000))?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
pub struct PromptBody {
    #[serde(default)]
    text: String,
    /// Files sent with the prompt (`name`, `type`, base64 `data`), staged
    /// into the session's workspace before it is sent
    /// (`session::attachments`). A file the node does not take refuses the
    /// whole prompt, with why.
    #[serde(default)]
    attachments: Vec<crate::session::attachments::Upload>,
}

/// `POST /api/sessions/{id}/prompt`. A session whose turn is running holds
/// the prompt rather than refusing it: the answer says which, and a queued
/// one names the message whose delivery the log will show. A prompt for an
/// unreachable owner is queued too, on this node, and names the owner instead.
/// Its attachments, when it has any, are staged first and listed in the
/// answer as `attachments`.
pub async fn prompt(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<PromptBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let (prompted, staged) = s.manager.prompt_with(&id, b.text, &b.attachments).await?;
    let mut body = match prompted {
        Prompted::Sent => json!({ "queued": false }),
        Prompted::Queued { message_id } => json!({ "queued": true, "message_id": message_id }),
        Prompted::QueuedForOwner { node_id } => json!({ "queued": true, "owner": node_id }),
    };
    if !staged.is_empty() {
        body["attachments"] = json!(staged);
    }
    Ok((StatusCode::ACCEPTED, Json(body)))
}
/// Whether a session that ended or was suspended can be asked again in its
/// own conversation, and why not when it cannot.
pub async fn askable(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(json!(s.manager.askable(&id).await?)))
}

/// Ask a session that ended or was suspended: the same session, its harness
/// started again in its own conversation, the message its next turn.
pub async fn ask_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<PromptBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let row = s.manager.ask_with(&id, b.text, &b.attachments).await?;
    Ok((StatusCode::ACCEPTED, Json(json!(row))))
}

/// `GET /api/sessions/{id}/saved`: what the session saved before each
/// compaction and restart of its harness, oldest first.
pub async fn saved_contexts(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let saves = s.manager.saved_contexts(&id).await?;
    Ok(Json(json!({ "saves": saves })))
}

/// `GET /api/sessions/{id}/saved/{index}`: one save, its manifest, the
/// full-text conversation and the files it holds.
pub async fn saved_context(
    State(s): State<AppState>,
    Path((id, index)): Path<(String, u32)>,
) -> ApiResult<Json<serde_json::Value>> {
    let (saved, _) = s.manager.saved_context(&id, index, false).await?;
    Ok(Json(json!(saved)))
}

/// `GET /api/sessions/{id}/saved/{index}/export`: one save as a single JSON
/// document with every file's contents, downloaded, readable with nothing
/// running.
pub async fn export_saved_context(
    State(s): State<AppState>,
    Path((id, index)): Path<(String, u32)>,
) -> Response {
    let (saved, contents) = match s.manager.saved_context(&id, index, true).await {
        Ok(found) => found,
        Err(error) => return ApiError::from(error).into_response(),
    };
    let body = crate::session::saved::export(&id, &saved, contents);
    let bytes = match serde_json::to_vec_pretty(&body) {
        Ok(bytes) => bytes,
        Err(error) => {
            return ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename=\"saved-context-{}-{}.json\"",
                safe_download_name(&id),
                saved.manifest.name
            ),
        )
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|error| {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        })
}

/// Compact a session's conversation with its harness's own compaction.
pub async fn compact(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    s.manager.compact(&id).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
pub struct SubagentMessageBody {
    text: String,
}

/// The operator's message to one of a session's sub-agents.
pub async fn subagent_message(
    State(s): State<AppState>,
    Path((id, subagent)): Path<(String, String)>,
    Json(body): Json<SubagentMessageBody>,
) -> ApiResult<StatusCode> {
    s.manager.subagent(&id, &subagent, Some(body.text)).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Stops one of a session's sub-agents, and nothing else of the session.
pub async fn subagent_stop(
    State(s): State<AppState>,
    Path((id, subagent)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    s.manager.subagent(&id, &subagent, None).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
pub struct MuteBody {
    /// The sender a `session_message` event names (`sender`).
    sender: String,
    #[serde(default)]
    label: Option<String>,
    /// False lifts the mute.
    #[serde(default = "muted_default")]
    muted: bool,
}

fn muted_default() -> bool {
    true
}

/// The senders muted for a session: a `session_message` from one of them is
/// refused before it reaches the session.
pub async fn session_mutes(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    s.manager
        .store()
        .get_session(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such session"))?;
    Ok(Json(json!({ "mutes": s.manager.store().mutes(&id)? })))
}

/// The sessions this session started with `session_start`, as rows, with
/// the budget a coordinator's sessions share: its page's lane.
pub async fn started_sessions(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let store = s.manager.store();
    let row = store
        .get_session(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such session"))?;
    let mut sessions = Vec::new();
    for started in store.started_by_caller(&row.channel, &format!("session:{id}"))? {
        if let Some(row) = store.get_session(&started.session_id)? {
            sessions.push(row);
        }
    }
    Ok(Json(json!({
        "sessions_budget_tokens": store.coordinator_budget(&id)?,
        "sessions": sessions,
    })))
}

/// Who started each session an agent started: `session:<id>` or `external`.
pub async fn session_starters(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({ "starters": s.manager.store().all_starters()? }),
    ))
}

/// Mute a sender of `session_message` for a session, or lift the mute.
pub async fn mute_sender(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<MuteBody>,
) -> ApiResult<Json<Value>> {
    let store = s.manager.store();
    store
        .get_session(&id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such session"))?;
    let sender = body.sender.trim();
    if sender.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "name the sender to mute",
        ));
    }
    store.set_mute(&id, sender, body.label.as_deref(), body.muted)?;
    Ok(Json(json!({ "mutes": store.mutes(&id)? })))
}

#[derive(Deserialize)]
pub struct SessionControlBody {
    #[serde(default)]
    reason: Option<String>,
}

pub async fn pause(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SessionControlBody>,
) -> ApiResult<StatusCode> {
    s.manager
        .pause(
            &id,
            body.reason
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or_else(|| "operator paused the session".into()),
        )
        .await?;
    Ok(StatusCode::OK)
}

pub async fn resume(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SessionControlBody>,
) -> ApiResult<StatusCode> {
    s.manager
        .resume(
            &id,
            body.reason
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or_else(|| "operator resumed the session".into()),
        )
        .await?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct BudgetBody {
    budget_tokens: i64,
}

/// `POST /api/sessions/{id}/budget`. Raises (or clears, with `0`) a
/// session's token budget; one held at its budget carries on.
pub async fn set_budget(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<BudgetBody>,
) -> ApiResult<StatusCode> {
    s.manager.set_budget(&id, body.budget_tokens).await?;
    Ok(StatusCode::OK)
}

pub async fn stop(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    s.manager.stop(&id).await?;
    Ok(StatusCode::OK)
}

pub async fn kill(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    s.manager.kill(&id).await?;
    Ok(StatusCode::OK)
}

/// Put an ended session away, or bring it back. Presentation only: nothing
/// about the session changes but whether the home still lists it.
pub async fn archive_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    set_archived(&s, &id, Some(crate::store::now_ms()))
}

pub async fn unarchive_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    set_archived(&s, &id, None)
}

fn set_archived(s: &AppState, id: &str, ms: Option<i64>) -> ApiResult<Json<serde_json::Value>> {
    let row = s
        .store()
        .set_session_archived(id, ms)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such session".into()))?;
    s.manager
        .bus()
        .publish_untapped(crate::stream::Frame::Session(Box::new(row.clone())));
    Ok(Json(json!(row)))
}

/// Put away everything that has ended, in one gesture. Running sessions are
/// left alone.
pub async fn archive_ended(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().archive_ended_sessions(crate::store::now_ms())?;
    for row in &rows {
        s.manager
            .bus()
            .publish_untapped(crate::stream::Frame::Session(Box::new(row.clone())));
    }
    Ok(Json(json!({ "archived": rows.len() })))
}

#[derive(Deserialize, Default)]
pub struct ArchiveLegacyBody {
    /// The retired harness to put away. Defaults to every harness this node
    /// no longer has (`adapter::RETIRED`); named explicitly so a node that
    /// ran some other harness a build or two ago can be migrated with the
    /// same gesture.
    #[serde(default)]
    pub harness: Option<String>,
}

/// Put every session that ran a retired harness away read-only.
///
/// The migration step when a harness is retired: the sessions keep their
/// harness identity and version, their transcripts, their evidence and their
/// workspaces, and lose only the ability to run — which they had already
/// lost, because nothing resolves their harness any more. What this adds is
/// that the node says so, once, in a form the interface and `tracon session`
/// can both render.
pub async fn archive_legacy(
    State(s): State<AppState>,
    body: Option<Json<ArchiveLegacyBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let harnesses: Vec<String> = match body.and_then(|Json(b)| b.harness) {
        Some(harness) => vec![harness],
        None => crate::adapter::RETIRED
            .iter()
            .map(|h| h.to_string())
            .collect(),
    };
    if let Some(harness) = harnesses.iter().find(|harness| {
        crate::adapter::KNOWN
            .iter()
            .chain(crate::adapter::EXPERIMENTAL)
            .any(|id| id == harness)
    }) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("`{harness}` is a harness this node still runs; it has no legacy sessions"),
        ));
    }
    let mut archived = crate::store::LegacyArchive::default();
    for harness in &harnesses {
        let one = s
            .store()
            .archive_legacy_sessions(harness, crate::store::now_ms())?;
        archived.sessions.extend(one.sessions);
        archived.approvals_closed += one.approvals_closed;
        archived.workspaces.extend(one.workspaces);
    }
    // Named by what was archived, not by every retired harness searched:
    // the header says which harnesses these sessions ran.
    let mut ran: Vec<&str> = archived
        .sessions
        .iter()
        .map(|row| row.harness_id.as_str())
        .collect();
    ran.sort_unstable();
    ran.dedup();
    let harness = match ran.is_empty() {
        true => harnesses.join(", "),
        false => ran.join(", "),
    };
    // A session that moved between meshed nodes carries the path its
    // workspace had on whichever node last held it: only one here, under
    // this node's own state, is a workspace this node kept.
    let state_dir = crate::config::Config::state_dir();
    let (retained, elsewhere): (Vec<String>, Vec<String>) = archived
        .workspaces
        .into_iter()
        .partition(|path| kept_here(std::path::Path::new(path), &state_dir));
    for row in &archived.sessions {
        s.manager
            .bus()
            .publish_untapped(crate::stream::Frame::Session(Box::new(row.clone())));
    }
    Ok(Json(json!({
        "harness": harness,
        "archived": archived.sessions.len(),
        "sessions": archived.sessions.iter().map(|row| json!({
            "id": row.id,
            "channel": row.channel,
            "branch": row.branch,
            "harness": format!("{} {}", row.harness_id, row.harness_version),
            "state": row.state,
        })).collect::<Vec<_>>(),
        "approvals_closed": archived.approvals_closed,
        "workspaces_retained": retained,
        "workspaces_elsewhere": elsewhere.len(),
    })))
}

/// Whether `path` is a workspace this node holds: under its state directory,
/// and there.
fn kept_here(path: &std::path::Path, state_dir: &std::path::Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && path.starts_with(state_dir)
        && path.exists()
}

#[derive(Deserialize)]
pub struct ReopenBody {
    /// The harness the new session runs: either supported one, since the
    /// node holds an image for each.
    pub harness: String,
    /// The model it runs; the old session's when absent.
    #[serde(default)]
    pub model: Option<String>,
}

/// Carry an archived session's work forward under a supported harness. The
/// old session is untouched and still read-only; this is a new session, with
/// a new id, that says where it came from.
pub async fn reopen_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReopenBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let row = s
        .manager
        .reopen(&id, &body.harness, body.model.as_deref())
        .await?;
    Ok((StatusCode::CREATED, Json(json!(row))))
}

/// What a task is linked to: its plan, its sessions, their reviews and the
/// requests those were published as, and the branch. Recorded state only.
pub async fn work_links(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    links(&s, crate::lifecycle::Subject::Item(id))
}

/// The same, reached from a session: its task's links, or else its
/// lineage's.
pub async fn session_links(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    links(&s, crate::lifecycle::Subject::Session(id))
}

fn links(s: &AppState, subject: crate::lifecycle::Subject) -> ApiResult<Json<serde_json::Value>> {
    let links = crate::lifecycle::links(s.store(), &subject)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such work".into()))?;
    Ok(Json(json!(links)))
}

/// What a session is continued with: everything but what to continue from,
/// which the path names.
#[derive(Deserialize, Default)]
pub struct ContinueBody {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    harness: Option<String>,
    #[serde(default, deserialize_with = "crate::provider::de_execute_on")]
    execute_on: Option<crate::provider::ProviderKind>,
    #[serde(default)]
    budget_tokens: Option<i64>,
}

/// Continue the work from an ended or suspended session, from its
/// workspace: carried on in place where a node restart, an exhausted
/// provider or its harness's death cut it off, otherwise a new session on its
/// workspace, branch and task (`lifecycle::carry_on`).
pub async fn continue_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<ContinueBody>>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let row = crate::lifecycle::carry_on(
        &s.manager,
        crate::lifecycle::CarryOn {
            session_id: id,
            model: body.model,
            harness: body.harness,
            execute_on: body.execute_on,
            budget_tokens: body.budget_tokens,
            ..Default::default()
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!(row))))
}

/// Close the task, whatever state it is in: the item closes and any session
/// holding it ends, a suspended one at once. The operator's call alone; no
/// session closes the item it holds.
pub async fn close_task(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let item = crate::lifecycle::close_task(&s.manager, &id).await?;
    Ok(Json(json!(item)))
}

/// Whether this node is holding its machine awake, why, and the last
/// suspend it noticed.
pub async fn awake() -> Json<crate::awake::Status> {
    Json(
        crate::awake::current()
            .map(|a| a.status())
            .unwrap_or_default(),
    )
}

#[derive(Deserialize)]
pub struct DraftBody {
    text: String,
}

/// The node holds unsent drafts, so a closed tab or an evicted phone loses
/// nothing typed. One draft per session, which on a node is one draft per
/// (session, operator): the operator token is one credential for one
/// operator, and every client holding it is the same person at another
/// screen — which is the point, since picking a half-typed prompt up on the
/// phone is the behaviour being bought.
///
/// A draft is never dispatched. It exists only to be handed back to whoever
/// typed it; the harness sees it when — and only when — it is sent as a
/// prompt, and sending clears it.
pub async fn put_draft(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<DraftBody>,
) -> ApiResult<StatusCode> {
    if s.store().get_session(&id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such session".into()));
    }
    let text = (!b.text.is_empty()).then_some(b.text);
    s.store().set_draft(&id, text.as_deref())?;
    Ok(StatusCode::NO_CONTENT)
}

/// The unsent prompt this session is holding. Separate from the session
/// fetch so a client that has just reconnected can ask for the one thing it
/// cannot reconstruct without waiting for anything else.
pub async fn get_draft(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if s.store().get_session(&id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such session".into()));
    }
    let draft = s.store().get_draft(&id)?;
    Ok(Json(json!({
        "text": draft.as_ref().map(|(t, _)| t.as_str()).unwrap_or(""),
        "updated_ms": draft.as_ref().map(|(_, at)| *at),
    })))
}

#[derive(Deserialize)]
pub struct AnswerBody {
    option_id: String,
    #[serde(default)]
    arguments: Option<serde_json::Value>,
    /// Why the operator refused. Kept for the caller in place of the
    /// generic refusal.
    #[serde(default)]
    reason: Option<String>,
    /// What the operator wants changed, with `request_changes`, or a remark
    /// with any other answer.
    #[serde(default)]
    notes: Option<String>,
    /// The `arguments_hash` of the approval as the operator read it: an
    /// answer that names one applies only to a call that still holds it.
    #[serde(default)]
    arguments_hash: Option<String>,
    /// The `token_sha256` of the plugin preview the operator's card showed:
    /// an answer that names one applies only while that preview is kept.
    #[serde(default)]
    preview_hash: Option<String>,
}

/// Who an answer came from, as an approval's audit names them. One operator
/// runs a node; what differs is where they answered from.
fn answered_by(s: &AppState, parts: &axum::http::request::Parts) -> String {
    match super::passkey::caller(s, parts) {
        super::passkey::Caller::Local => "operator (at the node)".into(),
        super::passkey::Caller::Session(h) => {
            format!("operator (browser {})", &h[..12.min(h.len())])
        }
        super::passkey::Caller::Other => "operator (token)".into(),
        super::passkey::Caller::Peer(actor) => format!("operator ({actor})"),
    }
}

/// Whether answering approval `id` with `option_id` changes the node rather
/// than letting one call run, and if so, what it changes. Allowing a
/// repository setup proposal writes its `[[repo]]` entry (checks, preparation,
/// egress, image) into `node.toml`; allowing a Dockerfile trial builds that
/// Dockerfile with the network, outside the boundary; allowing an egress ask
/// for the repository saves the host to the repository's egress for every
/// session after this one; allowing a plugin's install card installs a
/// program the node will run. Each is a config write, networked work or a
/// program outside the boundary, so each is an admin action. Refusing, or asking for
/// changes, never is.
pub(crate) fn admin_answer(
    s: &AppState,
    id: &str,
    option_id: &str,
    edited: Option<&serde_json::Value>,
) -> ApiResult<Option<AdminAnswer>> {
    let Some(approval) = s.store().get_approval(id)? else {
        return Ok(None);
    };
    // The summary is the stored approval's, never the answer's: it says what
    // the operator is confirming in the node's words.
    let args: serde_json::Value = serde_json::from_str(&approval.arguments).unwrap_or_default();
    Ok(admin_answer_of(
        &approval.tool,
        &args,
        &approval.channel,
        option_id,
        edited,
    ))
}

/// The card `id`, when answering it with `option_id` is an admin action on
/// the node that holds it: that node, and what the answer does there. A
/// card is this node's own approval or a peer's approval mirrored here, which
/// carries its tool and arguments as its owner listed them
/// (`ApprovalRow::as_card`). Here that only words the prompt: the owner
/// decides from its own record whether the answer is an admin action.
fn card_admin_answer(
    s: &AppState,
    id: &str,
    option_id: &str,
    edited: Option<&serde_json::Value>,
) -> ApiResult<Option<(String, AdminAnswer)>> {
    if let Some(approval) = s.store().get_approval(id)? {
        return Ok(admin_answer(s, id, option_id, edited)?.map(|a| (approval.node_id, a)));
    }
    let Some(card) = s.store().get_permission(id)? else {
        return Ok(None);
    };
    if card.node_id == s.node_id {
        return Ok(None);
    }
    let listed: serde_json::Value = card
        .raw_input
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    if listed["approval_id"].as_str() != Some(id) {
        return Ok(None);
    }
    let tool = listed["tool"].as_str().unwrap_or_default();
    let channel = s.store().permission_channel(id)?.unwrap_or_default();
    Ok(
        admin_answer_of(tool, &listed["arguments"], &channel, option_id, edited)
            .map(|a| (card.node_id, a)),
    )
}

/// The tool of card `id`, held here or mirrored from a peer.
fn card_tool(s: &AppState, id: &str) -> Option<String> {
    if let Ok(Some(approval)) = s.store().get_approval(id) {
        return Some(approval.tool);
    }
    let card = s.store().get_permission(id).ok().flatten()?;
    let listed: serde_json::Value = serde_json::from_str(card.raw_input.as_deref()?).ok()?;
    (listed["approval_id"].as_str() == Some(id))
        .then(|| listed["tool"].as_str().map(str::to_string))
        .flatten()
}

fn admin_answer_of(
    tool: &str,
    args: &serde_json::Value,
    channel: &str,
    option_id: &str,
    edited: Option<&serde_json::Value>,
) -> Option<AdminAnswer> {
    let allow = option_id == crate::adapter::types::OPTION_ALLOW_ONCE;
    // An agent wrote these: cleaned and bounded before they are put in front
    // of the operator, here and in another browser's approval page.
    let field = |key: &str| super::passkey::clean_text(args[key].as_str().unwrap_or(""), 100);
    // The node's own cards on `@mesh` (#1658): every answer that signs is an
    // admin action, and the line is the node's, never an edit's.
    if tool == crate::mesh_cards::MESH_ADMIT_TOOL {
        let name = field("name");
        let who = match name.is_empty() {
            true => "the joining node".to_string(),
            false => name,
        };
        let channels: Vec<String> = args["channels"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str())
                    .map(|c| super::passkey::clean_text(c, 40))
                    .collect()
            })
            .unwrap_or_default();
        let with = match channels.is_empty() {
            true => "no ordinary channel".to_string(),
            false => channels.join(", "),
        };
        return (option_id == crate::adapter::types::OPTION_ALLOW_ONCE).then(|| AdminAnswer {
            what: "admitting a node hands it the invitation's channel keys",
            summary: format!("Admit {who} ({}) with {with}", field("fingerprint")),
        });
    }
    // A window's device approval (#1657): approving signs that window in, or
    // confirms the admin action it asked for. The line names the request,
    // never the code typed for it.
    if crate::mesh_cards::is_device_card(tool) {
        if !allow {
            return None;
        }
        let id = edited
            .and_then(|e| e["request_id"].as_str())
            .or(args["request_id"].as_str())
            .unwrap_or_default();
        let entry = crate::device_cards::entry(args, id);
        let text = |key: &str| {
            entry
                .and_then(|e| e[key].as_str())
                .map(|t| super::passkey::clean_text(t, 100))
                .filter(|t| !t.is_empty())
        };
        let from = text("addr").map(|a| format!(" at {a}")).unwrap_or_default();
        return Some(match tool {
            crate::mesh_cards::DEVICE_STEP_UP_TOOL => AdminAnswer {
                what: "approving another window's request confirms an admin action for it",
                summary: format!(
                    "Confirm for another window{from}: {}",
                    text("summary")
                        .or_else(|| text("action"))
                        .unwrap_or_else(|| "an admin action".into())
                ),
            },
            _ => AdminAnswer {
                what: "approving another window's request signs it in",
                summary: format!("Sign in another window{from}"),
            },
        });
    }
    if tool == crate::mesh_cards::UNLISTED_MEMBER_TOOL {
        let name = field("name");
        let who = match (name.is_empty(), field("fingerprint")) {
            (true, fingerprint) => format!("node {fingerprint}"),
            (false, fingerprint) => format!("{name} ({fingerprint})"),
        };
        return match option_id {
            crate::adapter::types::OPTION_ALLOW_ONCE => Some(AdminAnswer {
                what: "adding a member to the mesh's node list signs it with the operator key",
                summary: format!("Add {who} to the mesh's node list"),
            }),
            crate::adapter::types::OPTION_REJECT_ONCE => Some(AdminAnswer {
                what: "declining a member signs a record with the operator key",
                summary: format!("Decline {who}"),
            }),
            crate::mesh_cards::OPTION_DECLINE_REMOVE => Some(AdminAnswer {
                what: "declining a member signs a record with the operator key",
                summary: format!("Decline {who} and remove it from the hub"),
            }),
            _ => None,
        };
    }
    let repo = field("repo");
    let repo = if repo.is_empty() {
        "this repository".to_string()
    } else {
        repo
    };
    let answer = match tool {
        crate::mcp::setup::PROPOSE if allow => Some(AdminAnswer {
            what: "allowing a repository setup proposal writes node.toml",
            summary: format!("Allow repository setup for {repo}"),
        }),
        crate::mcp::setup::PROPOSE
            if option_id == crate::store::approvals::OPTION_ALLOW_RESTART =>
        {
            Some(AdminAnswer {
                what: "allowing a repository setup proposal writes node.toml and rebuilds the \
                       repository's image",
                summary: format!("Allow repository setup for {repo} and restart the session"),
            })
        }
        crate::mcp::setup::TRY if allow => Some(AdminAnswer {
            what: "allowing a Dockerfile trial builds it with the network, outside the boundary",
            summary: {
                let dockerfile = field("dockerfile");
                let dockerfile = if dockerfile.is_empty() {
                    "its Dockerfile".to_string()
                } else {
                    dockerfile
                };
                format!("Build {dockerfile} for {repo} with the network")
            },
        }),
        crate::store::approvals::PLUGIN_INSTALL_TOOL if allow => Some(AdminAnswer {
            what: "allowing a plugin's install card installs a program the node will run",
            summary: format!(
                "Install plugin {} {} from {repo}",
                field("name"),
                field("version")
            ),
        }),
        crate::mcp::fetch::WEB_FETCH if option_id == crate::mcp::fetch::OPTION_SAVE => {
            Some(AdminAnswer {
                what: "saving a fetch pattern lets every session on the channel fetch what it \
                       covers without asking",
                summary: format!(
                    "Save {} to {}'s fetch allow list",
                    field("pattern"),
                    super::passkey::clean_text(channel, 100)
                ),
            })
        }
        crate::mcp::egress::REQUEST | crate::mcp::egress::PREPARE
            if option_id == crate::store::approvals::OPTION_ALLOW_REPO =>
        {
            Some(AdminAnswer {
                what: "allowing a host for the repository saves it to the repository's egress",
                summary: format!("Save {} to the repository's egress", field("host")),
            })
        }
        _ => None,
    };
    // An answer that edits the arguments says which, by name and first, so
    // no length cuts it off: the line is the stored request's, so without
    // this an approver could not tell that what runs differs from it.
    answer.map(|mut a| {
        if let Some(edited) = edited {
            a.summary = format!("{}: {}", edited_line(args, edited), a.summary);
        }
        a
    })
}

/// "Edited host, repo": the argument names an answer changes from the
/// stored request, cleaned, at most six named.
fn edited_line(stored: &serde_json::Value, edited: &serde_json::Value) -> String {
    let mut keys: Vec<String> = match edited.as_object() {
        Some(map) => map
            .iter()
            .filter(|(k, v)| stored.get(k.as_str()) != Some(*v))
            .map(|(k, _)| super::passkey::clean_text(k, 40))
            .collect(),
        None => vec!["the arguments".into()],
    };
    keys.sort();
    let more = keys.len().saturating_sub(6);
    keys.truncate(6);
    match (keys.is_empty(), more) {
        (true, _) => "Edited nothing".into(),
        (false, 0) => format!("Edited {}", keys.join(", ")),
        (false, n) => format!("Edited {} and {n} more", keys.join(", ")),
    }
}

/// An approval answer that is an admin action: why, and what the operator
/// is confirming, in a line.
pub(crate) struct AdminAnswer {
    pub what: &'static str,
    pub summary: String,
}

/// An answer the node cannot act on as sent is a 422 that names each field,
/// so the operator can fix their edit and answer again; nothing was decided.
pub async fn answer_permission(
    State(s): State<AppState>,
    Path(id): Path<String>,
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
) -> Response {
    if let Err(e) = super::passkey::json_or_empty(&parts.headers, &body) {
        return e.into_response();
    }
    let b: AnswerBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(e) => {
            return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, format!("bad answer: {e}"))
                .into_response()
        }
    };
    let mut answer = crate::session::OperatorAnswer {
        option_id: b.option_id,
        arguments: b.arguments,
        reason: b.reason,
        notes: b.notes,
        arguments_hash: b.arguments_hash,
        preview_hash: b.preview_hash,
        by: Some(answered_by(&s, &parts)),
        statement: None,
    };
    // An answer that writes config or runs networked work outside the
    // boundary is an admin action: away from the node it needs a passkey,
    // bound to this answer (option and any edited arguments included).
    // A device approval's card (#1657) is never confirmed by yet another
    // device approval: the passkey, or the word, is the operator's own.
    let delegable = !card_tool(&s, &id).is_some_and(|t| crate::mesh_cards::is_device_card(&t));
    match card_admin_answer(&s, &id, &answer.option_id, answer.arguments.as_ref()) {
        Ok(Some((owner, AdminAnswer { summary, .. }))) if owner == s.node_id => {
            let refused = match delegable {
                true => super::passkey::authorize_as(&s, &parts, &body, Some(summary)).await,
                false => super::passkey::authorize_body(&s, &parts, &body, &summary, false),
            };
            if let Err(refusal) = refused {
                return refusal.into_response();
            }
        }
        // A peer's card is decided by the peer, which takes this answer only
        // with the operator's word for exactly the answer it receives.
        Ok(Some((owner, AdminAnswer { summary, .. }))) => {
            let op_hash = crate::mesh::admin::op_hash(&owner, &answer.clone().into_frame(&id));
            let statement =
                super::peer_admin::summary_for(&s, &owner, &summary).and_then(|summary| {
                    super::peer_admin::confirm_with(
                        &s, &parts, &owner, &op_hash, &summary, delegable,
                    )
                });
            match statement {
                Ok(statement) => answer.statement = Some(statement),
                Err(refusal) => return refusal.into_response(),
            }
        }
        Ok(None) => {}
        Err(e) => return e.into_response(),
    }
    // This node's own cards on `@mesh` are decided here (#1658).
    if let Some(answered) = super::mesh_cards::answer(&s, &id, &answer).await {
        return match answered {
            Ok(()) => StatusCode::OK.into_response(),
            Err(e) => answer_refused(e),
        };
    }
    match s.manager.answer(&id, answer).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => answer_refused(e),
    }
}

/// An answer the node did not act on, as the page reads it: a 422 naming
/// each field to fix, a 409 `stale` when the card moved under the operator
/// (the page reloads it with the fresh preview and says so), or the error's
/// own status.
fn answer_refused(e: SessionError) -> Response {
    match e {
        SessionError::Unfit(fields) => {
            let code = StatusCode::UNPROCESSABLE_ENTITY;
            let message = SessionError::Unfit(fields.clone()).to_string();
            let error = json!({ "code": code.as_u16(), "message": message, "fields": fields });
            (code, Json(json!({ "error": error }))).into_response()
        }
        SessionError::Stale(message) => {
            let code = StatusCode::CONFLICT;
            let error = json!({
                "code": code.as_u16(), "kind": "stale", "message": message, "stale": true,
            });
            (code, Json(json!({ "error": error, "stale": true }))).into_response()
        }
        e => ApiError::from(e).into_response(),
    }
}

/// One approval as the operator decides it: the row, the tool's input
/// schema, how it is laid out (its prose fields, how they are written, and
/// what may not be edited), and the lane that asked. Opening it
/// claims it, so another tab can see it is in front of someone.
pub async fn get_approval(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let missing = || ApiError(StatusCode::NOT_FOUND, "no such approval".into());
    let before = s.store().get_approval(&id)?.ok_or_else(missing)?;
    s.store().claim_approval(&id)?;
    let a = s.store().get_approval(&id)?.ok_or_else(missing)?;
    let parse = |text: Option<&str>| {
        text.map(|t| serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::from(t)))
    };
    let arguments = parse(Some(&a.arguments));
    let args = arguments.as_ref().unwrap_or(&Value::Null);
    let pending = arguments.is_some() && a.state == crate::store::approvals::PENDING;
    // What the call would change, read now: only while it is still
    // undecided. For a plugin's tool, the plugin's own preview.
    let context = match pending {
        true => match crate::mcp::approval_context(s.store(), &a.channel, &a.tool, args)? {
            Some(context) => Some(context),
            // The issue an edit lands on is the forge's, read as the page
            // opens with the channel's credential.
            None if a.tool == crate::mcp::issues::ISSUE_EDIT => {
                let ctx = crate::mcp::CallContext {
                    caller: crate::mcp::Caller::Operator {
                        lane: "approval".into(),
                    },
                    channel: a.channel.clone(),
                    node_id: s.node_id.clone(),
                };
                Some(
                    crate::mcp::issues::edit_approval_context(
                        &s.tools.broker,
                        &s.tools.http,
                        &ctx,
                        args,
                    )
                    .await,
                )
            }
            None => s.tools.approval_preview(&a, args).await,
        },
        false => None,
    };
    // A shown preview may have retitled it.
    let a = match context.is_some() {
        true => s.store().get_approval(&id)?.ok_or_else(missing)?,
        false => a,
    };
    let shown = s.tools.presentation_for(&a.tool, args);
    // Prose in a plugin's format, rendered by its owner. The arguments stay
    // the source.
    let rendered = s.tools.approval_rendering(&a.channel, &shown, args).await;
    let mut details = json!({
        "approval": a,
        "arguments": arguments,
        "arguments_hash": a.arguments_hash(),
        "edited_arguments": parse(a.edited_arguments.as_deref()),
        "result": parse(a.result.as_deref()),
        "input_schema": crate::mcp::schema::input_schema(&a.tool)
            .cloned()
            .or_else(|| s.tools.upstream_schema(&a.tool))
            .or_else(|| s.tools.plugin_schema(&a.tool)),
        "format": shown.format,
        "plugin_format": shown.plugin_format,
        "prose_fields": shown.prose_fields,
        "locked_fields": shown.locked_fields,
        "item_list": shown.item_list,
        "lane": a.lane,
        // Someone already had it open, unless that was this same client.
        "claimed_before_ms": before.claimed_ms,
        "options": serde_json::from_str::<Value>(crate::store::approvals::options_of(&a))
            .unwrap_or_default(),
        // A plugin's build, what it says the tool does and reaches, and what
        // an approved run is lent: facts about the build, not a live read.
        "plugin": s.tools.plugin_approval_context(&a, None),
    });
    // Asked only because the running policy predates a rule the shipped one
    // has: said while it waits, read against the policy running now.
    if pending {
        let ctx = crate::mcp::CallContext {
            caller: crate::mcp::Caller::Operator {
                lane: "approval".into(),
            },
            channel: a.channel.clone(),
            node_id: s.node_id.clone(),
        };
        if let Some(note) = s.tools.policy_note(&ctx, &a.tool, args) {
            details["policy_note"] = note;
        }
    }
    // Once decided, the plugin preview its card last showed of the call as
    // decided (the operator's edit, if the answer carried one): what the
    // operator decided on, read-only.
    if !pending {
        let decided = match a.edited_arguments.as_deref() {
            Some(edited) => crate::store::approvals::arguments_hash(edited),
            None => a.arguments_hash(),
        };
        if let Some(shown) = parse(s.store().preview_shown(&id, &decided)?.as_deref()) {
            details["preview_shown"] = shown;
        }
    }
    if let Some(out) = details.as_object_mut() {
        for extra in [context, rendered].into_iter().flatten() {
            if let Value::Object(extra) = extra {
                out.extend(extra);
            }
        }
    }
    Ok(Json(details))
}

#[derive(Deserialize)]
pub struct RenderBody {
    text: String,
}

/// `POST /api/approvals/{id}/render`: one text in the format the approval's
/// prose is written in, rendered as Markdown by the plugin that owns it, so
/// the page shows the operator's draft as it would read.
pub async fn render_approval(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<RenderBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let a = s
        .store()
        .get_approval(&id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such approval".into()))?;
    let args = serde_json::from_str::<Value>(&a.arguments).unwrap_or(Value::Null);
    let format = s
        .tools
        .presentation_for(&a.tool, &args)
        .plugin_format
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "this approval's prose is not in a plugin's format".into(),
            )
        })?;
    let markdown = s
        .tools
        .convert(&a.channel, &format, "markdown", &body.text)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(json!({ "markdown": markdown })))
}

#[derive(Deserialize)]
pub struct PreviewBody {
    /// The call as the operator has edited it, whole.
    arguments: Value,
}

/// `POST /api/approvals/{id}/preview`: the plugin's preview of the call as
/// the operator has edited it, asked as the card's own preview is when the
/// page opens. Its token replaces the one kept, so an answer that names this
/// preview applies against what it showed, and one that names the preview
/// before the edit is refused as changed. An edit an answer would refuse is
/// refused here the same way. `{}` for a call no plugin previews.
pub async fn preview_approval(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PreviewBody>,
) -> Response {
    let a = match s.store().get_approval(&id) {
        Ok(Some(a)) => a,
        Ok(None) => {
            return ApiError(StatusCode::NOT_FOUND, "no such approval".into()).into_response()
        }
        Err(e) => return ApiError::from(e).into_response(),
    };
    if a.state != crate::store::approvals::PENDING || a.expires_ms <= crate::store::now_ms() {
        return ApiError(
            StatusCode::CONFLICT,
            "this approval is no longer waiting".into(),
        )
        .into_response();
    }
    match s.tools.preview_edit(&a, &body.arguments).await {
        Ok(preview) => Json(preview.unwrap_or_else(|| json!({}))).into_response(),
        Err(fields) => {
            let code = StatusCode::UNPROCESSABLE_ENTITY;
            let message = SessionError::Unfit(fields.clone()).to_string();
            let error = json!({ "code": code.as_u16(), "message": message, "fields": fields });
            (code, Json(json!({ "error": error }))).into_response()
        }
    }
}

pub async fn release_approval(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.store().release_approval(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Clone)]
pub struct VerdictBody {
    /// "approve" or "reject". Anything else is refused rather than guessed at.
    pub verdict: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// The operator's edits to what gets published, if they made any.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    /// A unified diff the operator edited by hand, sent with "revise". The
    /// agent applies it and resubmits, so an edit is a request for changes
    /// rather than an approval of something the operator changed.
    #[serde(default)]
    pub patch: Option<String>,
    /// The commit the operator was looking at when they decided. A verdict is
    /// about particular bytes, so when this is sent and the review has since
    /// moved to a new revision, the verdict is refused rather than applied to
    /// a diff nobody read. Optional for compatibility with a caller that
    /// cannot name one; the interface always sends it.
    #[serde(default)]
    pub head_sha: Option<String>,
    /// The review revision the operator actually inspected. The commit alone
    /// does not identify it — a resubmission may carry the same `head_sha`
    /// with different requirements or prose — so this, not the commit, is
    /// what the decision is bound to, compared atomically as it is recorded.
    /// Optional for compatibility with a caller that cannot name one; the
    /// interface always sends it.
    #[serde(default)]
    pub revision_id: Option<String>,
    /// The operator's edits to what an approval sends to the forge: the
    /// description, the comment, or neither. Absent means the revision's own.
    #[serde(default)]
    pub outputs: Option<crate::review::publish::Outputs>,
    /// The operator's own opening words for the description an approval
    /// sends, under `[review] generated_details`. The node composes the
    /// published description from it and the agent's text
    /// (`review::publish::compose_generated_details`), and refuses an
    /// approval that sends a description without one. Ignored otherwise.
    #[serde(default)]
    pub opener: Option<String>,
}

/// What an old tab is told when the review it is showing has been superseded.
/// The commit may well be unchanged, so the message does not lean on it.
const SUPERSEDED: &str = "this review moved to a new revision while it was being decided; the \
     same commit may have been resubmitted with different requirements or prose, so reload it \
     and decide again";

pub async fn get_review(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    // Claim on open, then read: a response that showed the row as it stood
    // before the claim would tell the operator something already untrue.
    // Reading publishes nothing; a claim that changed the review does.
    if s.store().claim_review(&s.node_id, &id).unwrap_or(false) {
        s.manager.publish_queue().await;
    }
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    // A narrative report deliberately has no worktree, candidate, diff, or
    // publication evidence. Returning empty code-review fields prevents the
    // presentation layer from treating its content hash as a commit.
    if r.kind == crate::store::reports::KIND {
        return Ok(Json(json!({
            "review": r,
            // A report's version is its content hash, carried on the row and
            // compared atomically by the report transitions. It has no code
            // revision, and none is invented here.
            "revision": null,
            "stale": [],
            "requirements": null,
            "surrounding_code": [],
            "evidence": null,
            "legacy_check_events": [],
            "publications": [],
            "shown_work": [],
        })));
    }
    let mut detail = review_detail(&s, &r).await?;
    if r.node_id != s.node_id {
        read_from_owner(&s, &r, &mut detail).await;
    }
    // Opening it is the look "needs a look" asks for.
    if let Err(e) = crate::follow::mark_seen(s.store(), &r) {
        tracing::warn!(review = %id, "marking a review seen: {e}");
    }
    Ok(Json(detail))
}

/// What a review's detail leaves to the forge, asked of it now: where each
/// review it publishes after that is waiting on a merge stands, and what
/// protects the base a direct push lands on. Kept out of `get_review` so the
/// page opens on what the node holds and fills these in when they arrive.
/// Node-local: only the owner holds the credential, so a mirror's is empty.
pub async fn review_forge(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.node_id != s.node_id || r.kind == crate::store::reports::KIND {
        return Ok(Json(json!({})));
    }
    let protection = match serde_json::from_str::<crate::review::publish::Target>(&r.target) {
        Ok(target) if asks_protection(&r) => Some(
            crate::mcp::review::base_protection(&s.manager, &r.channel, &s.node_id, &target).await,
        ),
        _ => None,
    };
    let after = crate::review::dependencies::after(s.store(), &r)?;
    let after = crate::review::dependencies::looked(&s.tools, s.store(), &s.node_id, after).await;
    let dependencies = crate::review::dependencies::view(s.store(), &r, &after)?;
    Ok(Json(json!({
        "dependencies": dependencies,
        "protection": protection,
    })))
}

/// Whether the base's protection is worth asking about: a direct push not
/// yet decided.
fn asks_protection(r: &crate::store::ReviewRow) -> bool {
    !matches!(
        r.state.as_str(),
        "approved" | "rejected" | "acknowledged" | "gone"
    ) && serde_json::from_str::<crate::review::publish::Target>(&r.target)
        .is_ok_and(|target| target.direct)
}

/// A code review as this node holds it.
///
/// A review mirrored from another node is shown here but owned there: its
/// worktree, candidate and checks never leave the owner, and a verdict is
/// forwarded to it, where staleness is checked again before anything is
/// published. Reading them here would only report their absence as if it
/// were a finding about the change, so they are left empty for
/// [`read_from_owner`] to fill.
async fn review_detail(s: &AppState, r: &crate::store::ReviewRow) -> ApiResult<serde_json::Value> {
    let id = r.id.clone();
    let remote_owner = (r.node_id != s.node_id).then(|| r.node_id.clone());
    let stale = if remote_owner.is_some() {
        Vec::new()
    } else {
        staleness_of(s, r).await
    };
    let revision = s.store().latest_review_revision(&id)?;
    let evidence = match (&remote_owner, revision.as_ref()) {
        (None, Some(revision)) => Some(s.store().candidate_evidence(&revision.candidate_id)?),
        _ => None,
    };
    // Pinned on the revision at submit time: what the operator is deciding
    // on must never silently drift because the work item was re-scoped after
    // this candidate was reviewed.
    let requirements = revision.as_ref().and_then(|revision| {
        revision
            .requirements_work_item_id
            .as_ref()
            .map(|work_item_id| {
                json!({
                    "id": work_item_id,
                    "title": revision.requirements_title.clone().unwrap_or_default(),
                    "body": revision.requirements_body.clone().unwrap_or_default(),
                    "hash": revision.requirements_hash.clone().unwrap_or_default(),
                })
            })
    });
    let surrounding_code = revision
        .as_ref()
        .and_then(|revision| serde_json::from_str::<serde_json::Value>(&revision.context_json).ok())
        .unwrap_or_else(|| json!([]));
    let legacy_check_events = match r.session_id.as_deref() {
        Some(id) => s.store().legacy_check_runs_for_session(id)?,
        None => Vec::new(),
    };
    // What publication has already done outside this node. An interrupted
    // attempt is visible here — including the `uncertain` one an operator has
    // to verify on the forge — rather than only in the log.
    let publications = s.store().publications_for_review(&id)?;
    // Whether this node could publish it, and how the latest attempt ended,
    // with the remedy. Node-local: only the owner holds the credential and
    // the journal, and only the owner can retry.
    let publication = match remote_owner {
        Some(_) => serde_json::Value::Null,
        None => json!({
            "readiness": crate::authority::publication_readiness(&s.tools.broker, r, &s.node_id),
            "latest": publications
                .first()
                .map(|row| crate::authority::publication_view(s.store(), r, row)),
        }),
    };
    // Where the latest published request stands on the forge, as following
    // it last saw: `open`, `merged` or `closed`, and whether it is a draft.
    // Node-local: the owner opened it and is the one following it.
    let forge_state = match &remote_owner {
        None => crate::follow::forge_state(s.store(), r)?,
        Some(_) => None,
    }
    .unwrap_or(serde_json::Value::Null);
    // Whether the change it updates is a draft and why, with the revision on
    // its way that is not on the review yet: what Mark ready and Back to
    // draft are shown from. Node-local: the owner marks it and follows it.
    let change_draft = match &remote_owner {
        None => crate::mcp::review::change_draft_view(s.store(), &s.manager, r),
        Some(_) => None,
    }
    .unwrap_or(serde_json::Value::Null);
    // What the agent showed of its work, each marked stale once the candidate
    // moved past the commit it was shown at. Node-local, like the checks: a
    // mirror never had the workspace it was read from.
    let (notes, shown_work): (Vec<_>, Vec<_>) = match remote_owner {
        Some(_) => Vec::new(),
        None => s.store().shown_work_for_review(r)?,
    }
    .into_iter()
    .partition(|shown| crate::mcp::show::is_note(&shown.row));
    // The submitter's newest `note`: the review's summary for the operator,
    // at the commit it was written at. Never shown work, and never sent to
    // the forge.
    let summary = notes
        .into_iter()
        .max_by_key(|note| note.row.created_ms)
        .map(|note| {
            json!({
                "markdown": note.row.markdown,
                "head_sha": note.row.head_sha,
                "created_ms": note.row.created_ms,
                "stale": note.stale,
                "stale_reason": note.stale_reason,
            })
        });
    // The identity a verdict from this screen must name. The commit is not
    // it: a resubmission may carry the same one with different requirements
    // or prose, and a decision written against this screen must not settle
    // that one.
    let revision_ref = revision.as_ref().map(|revision| {
        json!({
            "id": revision.id,
            "head_sha": revision.head_sha,
            "created_ms": revision.created_ms,
        })
    });
    // What approval would send to the forge, as this revision asked for it;
    // the screen edits a copy and sends it back with the verdict.
    // Null for a mirrored review: the owner publishes its revision's own
    // outputs, and a default invented here would be sent back as an edit.
    let revision_intent = match remote_owner {
        Some(_) => None,
        None => Some(
            crate::authority::revision_intent(
                s.store(),
                revision.as_ref().map(|revision| revision.id.as_str()),
            )
            .unwrap_or_default(),
        ),
    };
    let intent = match &revision_intent {
        Some(intent) => json!(intent),
        None => serde_json::Value::Null,
    };
    // What changed since the operator last decided, beside the full diff.
    // Read from the owner's worktree, so a mirror has none.
    let since_reviewed = match (&remote_owner, revision.as_ref()) {
        (None, Some(revision)) => {
            let worktree = worktree_of(s, r);
            crate::review::since::since_reviewed(s.store(), worktree.as_deref(), &id, revision)
                .await?
        }
        _ => None,
    };
    // Who the commits are by, against the account approval would publish as,
    // so a commit the forge would not attribute to it is named before anyone
    // approves. Node-local: the worktree is here. On an existing change,
    // what its branch held at submit is not this review's to answer for.
    let authorship = match (remote_owner.as_ref(), worktree_of(s, r)) {
        (None, Some(worktree)) => {
            let target = serde_json::from_str::<crate::review::publish::Target>(&r.target).ok();
            let change = target
                .as_ref()
                .zip(revision_intent.as_ref())
                .and_then(|(target, intent)| crate::review::OnChange::of(target, intent));
            // A repository's first commit has no base: all its history is new.
            let base = target
                .as_ref()
                .is_none_or(|target| !target.initial)
                .then(|| format!("origin/{}", r.base_ref));
            crate::review::authorship(
                &s.tools.broker,
                &r.provider,
                &r.channel,
                &s.node_id,
                &worktree,
                base.as_deref(),
                &r.head_sha,
                change.as_ref(),
            )
            .await
        }
        _ => None,
    };
    // What protects the base a direct push lands on is asked of the forge
    // again, since rules change between submit and approval, but not here:
    // `review_forge` asks, so the page does not wait on the forge to open.
    let protection_asked = remote_owner.is_none() && asks_protection(r);
    // Why no reviewer is reading it, as the node last found when it tried.
    // Node-local: the owner is what starts one, and a mirror reads these
    // three from it (`OWNER_FIELDS`).
    let review_session_reason = match remote_owner {
        Some(_) => None,
        None => s.store().review_session_reason(&id)?,
    };
    // A reviewer being started here, which the review row does not show
    // until it has started.
    let review_session_starting = remote_owner.is_none() && s.manager.review_starts().pending(&id);
    // What became of this revision's reviewer, and how one starts here.
    let reviewer = match remote_owner {
        Some(_) => serde_json::Value::Null,
        None => crate::mcp::review::reviewer_view(s.store(), &s.manager, r),
    };
    // The operator's threads, each read on the latest revision. Held by the
    // owner, which a mirror reads them from (`OWNER_FIELDS`).
    let threads = match remote_owner {
        Some(_) => Vec::new(),
        None => crate::review::threads::of_review(s.store(), &id, false)?,
    };
    // What it publishes after, each with where it stands, and what publishes
    // after it. The owner's account wins over a mirror's (`OWNER_FIELDS`):
    // it is the one that follows the dependencies' changes.
    // As following last saw them: `review_forge` looks again at any still
    // waiting on a merge, which approval does too before it goes ahead.
    let after = crate::review::dependencies::after(s.store(), r)?;
    let forge_pending = protection_asked
        || (remote_owner.is_none() && after.iter().any(|d| d.says == "waiting on merge"));
    let dependencies = crate::review::dependencies::view(s.store(), r, &after)?;
    Ok(json!({
        "review": r,
        "threads": threads,
        "dependencies": dependencies,
        "review_session_reason": review_session_reason,
        "review_session_starting": review_session_starting,
        "reviewer": reviewer,
        "remote_owner": remote_owner,
        "revision": revision_ref,
        "intent": intent,
        "since_reviewed": since_reviewed,
        "stale": stale,
        "requirements": requirements,
        "surrounding_code": surrounding_code,
        "evidence": evidence,
        "legacy_check_events": legacy_check_events,
        "publications": publications,
        "publication": publication,
        "forge_state": forge_state,
        "follow_up": crate::follow::follow_up_view(s.store(), &s.manager.bindings(&r.channel), r),
        "change_draft": change_draft,
        "shown_work": shown_work,
        "summary": summary,
        "authorship": authorship,
        "protection": serde_json::Value::Null,
        "forge_pending": forge_pending,
        // Whether an approval's description goes out behind an opener the
        // operator writes (`[review] generated_details`), as this node holds
        // it now; a mirror reads its owner's, which is what decides.
        "generated_details": s.cfg.live().review.generated_details,
    }))
}

/// What a mirrored review is watched or read with from its owner: the owner
/// and the channel both named, so the owner can refuse a relay through a
/// third node or a lookup across channels. `renew` only extends a watch.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReviewDetailRequest {
    review_id: String,
    channel: String,
    owner: String,
    #[serde(default)]
    renew: bool,
}

/// The fields of a review only its owner can fill: what the checks, the
/// worktree and the revision's own requests say, and what became of the
/// reviewer it starts.
const OWNER_FIELDS: &[&str] = &[
    "reviewer",
    "review_session_reason",
    "review_session_starting",
    "stale",
    "evidence",
    "shown_work",
    "summary",
    "intent",
    "requirements",
    "surrounding_code",
    "publications",
    "publication",
    "forge_state",
    "change_draft",
    "protection",
    "generated_details",
    "threads",
    "dependencies",
];

/// The review row's own fields the owner's reviewer writes, taken from the
/// owner over the mirror's copy when its detail is read.
const OWNER_REVIEW_FIELDS: &[&str] = &[
    "review_session_id",
    "ai_verdict_json",
    "diff",
    "body",
    "edited_title",
    "edited_body",
    "checks_json",
    "revision_patch",
    "verdict_reason",
];

/// A mirrored review's detail as the node that owns it holds it, over the
/// mesh; the error says why it could not be read.
async fn owner_review_detail(
    s: &AppState,
    r: &crate::store::ReviewRow,
) -> Result<serde_json::Value, String> {
    let mesh = s
        .mesh
        .as_ref()
        .ok_or("this node has no mesh connection to the node that holds it")?;
    if !mesh.peer_reachable(&r.node_id) {
        return Err("the node that holds it is unreachable; reload when it returns".into());
    }
    // Watching already: the owner pushes what changes, so nothing is asked.
    if let Some(held) = mesh.watches().held(&r.id, crate::store::now_ms()) {
        return Ok(held);
    }
    let request = serde_json::to_value(ReviewDetailRequest {
        review_id: r.id.clone(),
        channel: r.channel.clone(),
        owner: r.node_id.clone(),
        renew: false,
    })
    .map_err(|error| error.to_string())?;
    let detail = mesh
        .command(
            &r.node_id,
            proto::frame::Command::ReviewWatch { request },
            std::time::Duration::from_secs(15),
        )
        .await
        .map_err(|error| error.to_string())?;
    // Held while it waits: a decided one is pushed nothing, so is read again.
    if detail["review"]["state"]
        .as_str()
        .is_some_and(|state| crate::mesh::review_events::OPEN_STATES.contains(&state))
    {
        mesh.watches()
            .hold(&r.id, &r.node_id, detail.clone(), crate::store::now_ms());
    }
    Ok(detail)
}

/// A request naming `r` as its owner holds it.
fn review_request(r: &crate::store::ReviewRow, renew: bool) -> serde_json::Value {
    serde_json::to_value(ReviewDetailRequest {
        review_id: r.id.clone(),
        channel: r.channel.clone(),
        owner: r.node_id.clone(),
        renew,
    })
    .unwrap_or_default()
}

/// Fill a mirrored review's detail from the node that owns it, over the
/// mesh, as candidate evidence is read. `owner_detail` says how that went:
/// `fetched`, `moved` when the owner holds a newer revision than this node
/// has mirrored (its evidence would be about another attempt), or
/// `unreachable` with the reason, so an empty review is never shown as if
/// it were the change's own.
async fn read_from_owner(
    s: &AppState,
    r: &crate::store::ReviewRow,
    detail: &mut serde_json::Value,
) {
    let state = match owner_review_detail(s, r).await {
        Err(reason) => json!({ "state": "unreachable", "reason": reason }),
        Ok(owned) => {
            let mirrored = detail["revision"]["id"].as_str().map(str::to_string);
            let held = owned["revision"]["id"].as_str().map(str::to_string);
            if mirrored.is_some() && mirrored != held {
                json!({
                    "state": "moved",
                    "reason": "the node that holds it has a newer revision than this node has \
                               mirrored; reload once it arrives",
                })
            } else {
                for field in OWNER_FIELDS {
                    if let Some(value) = owned.get(*field) {
                        detail[*field] = value.clone();
                    }
                }
                if mirrored.is_none() {
                    detail["revision"] = owned["revision"].clone();
                }
                // The page derives its reviewer control from the owner's
                // reviewer and its verdict card from this row, so both come
                // from one read: the mirror can lag the owner's `done`. The
                // diff and description are the owner's alone: the mirror
                // holds metadata.
                for field in OWNER_REVIEW_FIELDS {
                    if let Some(value) = owned["review"].get(*field) {
                        detail["review"][*field] = value.clone();
                    }
                }
                if let Some(t) = owned.get("diff_truncated") {
                    detail["diff_truncated"] = t.clone();
                }
                json!({ "state": "fetched" })
            }
        }
    };
    detail["owner_detail"] = state;
}

/// What the owner answers a peer asking for a review it does not hold: the
/// one refusal that tells the peer its copy is gone, not merely unread.
pub const NO_SUCH_REVIEW: &str = "no review this node holds on that channel";

/// The review a peer's request names, as this node owns it: the sender and
/// this node must both be on the review's channel, and this node must be the
/// owner it was asked of (a review mirrored here from a third node is that
/// node's to answer for).
fn requested_review(
    s: &AppState,
    sender: &str,
    request: serde_json::Value,
) -> ApiResult<(ReviewDetailRequest, crate::store::ReviewRow)> {
    let request: ReviewDetailRequest = serde_json::from_value(request).map_err(|error| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("review detail request is malformed: {error}"),
        )
    })?;
    if request.owner != s.node_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "the review's owner does not match this node",
        ));
    }
    if !shown_to(s, sender, &request.channel) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "sender and receiver must belong to the review's channel",
        ));
    }
    let r = s
        .store()
        .get_review(&request.review_id)?
        .filter(|r| r.channel == request.channel && r.node_id == s.node_id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, NO_SUCH_REVIEW))?;
    Ok((request, r))
}

/// A review's detail as a peer is given it: a diff too large for a frame is
/// cut and says so.
async fn detail_for_peer(
    s: &AppState,
    r: &crate::store::ReviewRow,
) -> ApiResult<serde_json::Value> {
    let mut detail = review_detail(s, r).await?;
    crate::mesh::review_events::truncate_diff(&mut detail);
    crate::http::evidence::within_mesh_limit(&detail, "the review's detail")?;
    Ok(detail)
}

/// A peer watching a review this node owns: answered with the whole detail,
/// then pushed what changes while the watch holds (`push_watched_reviews`).
/// A renewal only extends the watch, or starts it again if it lapsed.
pub async fn forwarded_review_watch(
    s: &AppState,
    sender: &str,
    request: serde_json::Value,
) -> ApiResult<serde_json::Value> {
    let (request, r) = requested_review(s, sender, request)?;
    if r.kind == crate::store::reports::KIND {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "a report has no detail held on its node",
        ));
    }
    // One that left the queue is read, not watched: nothing more will change.
    if !crate::mesh::review_events::OPEN_STATES.contains(&r.state.as_str()) {
        if request.renew {
            return Ok(json!({ "watching": false }));
        }
        return detail_for_peer(s, &r).await;
    }
    let Some(mesh) = s.mesh.as_ref() else {
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "no mesh"));
    };
    let fresh = mesh.watches().watch(&r.id, sender, crate::store::now_ms());
    // A peer with it open keeps the claim fresh, as an open page here does.
    let claimed = s.store().claim_review(&s.node_id, &r.id).unwrap_or(false);
    if !claimed {
        let _ = s.store().touch_claim(&s.node_id, &r.id);
    }
    if claimed {
        s.manager.publish_queue().await;
    } else if fresh {
        mesh.send_review_events();
    }
    if request.renew {
        return Ok(json!({ "watching": true }));
    }
    let r = s.store().get_review(&r.id)?.unwrap_or(r);
    let detail = detail_for_peer(s, &r).await?;
    mesh.watches().sent(
        &r.id,
        sender,
        &r.head_sha,
        crate::mesh::review_events::hash(&detail),
    );
    Ok(detail)
}

/// A peer no longer watching a review this node owns.
pub async fn forwarded_review_unwatch(
    s: &AppState,
    sender: &str,
    request: serde_json::Value,
) -> ApiResult<serde_json::Value> {
    let (_, r) = requested_review(s, sender, request)?;
    if let Some(mesh) = s.mesh.as_ref() {
        if mesh.watches().unwatch(&r.id, sender) {
            mesh.send_review_events();
        }
    }
    Ok(json!({ "watching": false }))
}

/// A review's metadata and, once it has left the queue, what became of it:
/// how a peer settles one a snapshot no longer lists.
pub async fn forwarded_review_read(
    s: &AppState,
    sender: &str,
    request: serde_json::Value,
) -> ApiResult<serde_json::Value> {
    use crate::mesh::review_events::{ReviewClosed, ReviewMeta, OPEN_STATES};
    let (_, r) = requested_review(s, sender, request)?;
    let claimers = s
        .mesh
        .as_ref()
        .map(|m| m.watches().claimers(&r.id))
        .unwrap_or_default();
    let outcome = (!OPEN_STATES.contains(&r.state.as_str())).then(|| ReviewClosed::of(&r));
    Ok(json!({ "review": ReviewMeta::of(&r, claimers), "outcome": outcome }))
}

/// This node's snapshot of `channel`, as it lists it there, for a member
/// whose copies of its cards may be stale (`Command::ListingRead`).
pub fn forwarded_listing_read(s: &AppState, channel: &str) -> ApiResult<serde_json::Value> {
    let snapshot = crate::mesh::frames::snapshots(s.store(), &s.node_id)
        .into_iter()
        .find_map(|(c, payload)| (c == channel).then_some(payload))
        .ok_or(ApiError(
            StatusCode::NOT_FOUND,
            "this node lists nothing on that channel".into(),
        ))?;
    Ok(json!({ "snapshot": snapshot }))
}

/// Push each watching peer what changed in the detail of a review this node
/// owns, now: one frame per watcher whose last detail differs, without the
/// diff when it already holds that head's. A review that left the queue
/// ends its watches instead (the channel's `closed` event says so).
pub async fn push_watched_reviews(s: &AppState, ids: &[String]) {
    use crate::mesh::review_events::{hash, OPEN_STATES};
    let Some(mesh) = s.mesh.as_ref() else {
        return;
    };
    for id in ids {
        let watchers = mesh.watches().watchers(id);
        if watchers.is_empty() {
            continue;
        }
        let Ok(Some(r)) = s.store().get_review(id) else {
            mesh.watches().end(id);
            continue;
        };
        if r.node_id != s.node_id || !OPEN_STATES.contains(&r.state.as_str()) {
            continue;
        }
        let detail = match detail_for_peer(s, &r).await {
            Ok(detail) => detail,
            Err(error) => {
                tracing::warn!(review = %id, error = %error.1, "watched review's detail not pushed");
                continue;
            }
        };
        let digest = hash(&detail);
        for (node, watcher) in watchers {
            if watcher.sent_hash == Some(digest) {
                continue;
            }
            let mut push = detail.clone();
            if watcher.sent_head.as_deref() == Some(r.head_sha.as_str())
                && push.get("diff_truncated").is_none()
            {
                push["review"]["diff"] = serde_json::Value::Null;
                push["diff_omitted"] = json!(true);
            }
            let payload = proto::frame::Payload::ReviewUpdate {
                review_id: r.id.clone(),
                detail: push,
            };
            // A watcher that does not hold the channel reads it on `@mesh`.
            let on = if s
                .store()
                .nodes_in_channel(&r.channel)
                .is_ok_and(|members| members.contains(&node))
            {
                r.channel.as_str()
            } else {
                proto::frame::MESH_CHANNEL
            };
            match mesh.enqueue_direct(on, &node, &payload) {
                Ok(_) => mesh.watches().sent(id, &node, &r.head_sha, digest),
                Err(error) => {
                    tracing::warn!(review = %id, to = %node, %error, "watched review's detail not queued")
                }
            }
        }
    }
}

/// Where a review's diff was captured: the operator's worktree for a harness
/// they run themselves, else the submitting session's own.
fn worktree_of(s: &AppState, r: &crate::store::ReviewRow) -> Option<String> {
    serde_json::from_str::<crate::review::publish::Target>(&r.target)
        .ok()
        .and_then(|t| t.worktree)
        .or_else(|| {
            r.session_id
                .as_deref()
                .and_then(|id| s.store().get_session(id).ok().flatten())
                .and_then(|session| session.worktree_path)
        })
}

/// What changed in the worktree since submit. An empty list means the diff
/// still describes the branch.
async fn staleness_of(s: &AppState, r: &crate::store::ReviewRow) -> Vec<String> {
    let submitter = r
        .session_id
        .as_deref()
        .and_then(|id| s.store().get_session(id).ok().flatten());
    if let Some(session) = submitter {
        if session.node_id == s.node_id
            && session.harness_id != crate::session::external::HARNESS_ID
            && s.manager.snapshot_workspace(&session.id).await.is_err()
        {
            return vec!["the runtime workspace could not be safely snapshotted".into()];
        }
    }
    let Some(worktree) = worktree_of(s, r) else {
        return vec!["the worktree is gone".into()];
    };
    let files: Vec<crate::review::FileAtSubmit> =
        serde_json::from_str(&r.files).unwrap_or_default();
    crate::review::staleness(&worktree, &r.head_sha, &files).await
}

#[derive(Deserialize)]
pub struct FileQuery {
    pub path: String,
}

/// One reviewed file as it was submitted, for the diff editor. Read by the
/// blob hash recorded at submit, so it is the text the diff was taken against
/// even if the worktree has moved since.
pub async fn review_file(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<FileQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s.store().get_review(&id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        "no review with that id".into(),
    ))?;
    if r.kind == crate::store::reports::KIND {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "standalone narrative reports have no reviewed files",
        ));
    }
    // The worktree lives on the owning node, so a peer's review cannot be
    // edited here. Saying so beats an empty editor.
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node; editing happens where the worktree is".into(),
        ));
    }
    let worktree = worktree_of(&s, &r).ok_or(ApiError(
        StatusCode::CONFLICT,
        "the worktree is gone".into(),
    ))?;
    let files: Vec<crate::review::FileAtSubmit> =
        serde_json::from_str(&r.files).unwrap_or_default();
    let text = crate::review::file_at_submit(&worktree, &files, &q.path)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(json!({ "path": q.path, "text": text })))
}

#[derive(Deserialize)]
pub struct ContextQuery {
    pub path: String,
    /// An earlier revision of the same review: its commit is the base side,
    /// for the diff since the last verdict. Absent, the base is the one the
    /// revision's own diff was taken against.
    pub from: Option<String>,
}

/// One reviewed file whole on both sides of the latest revision, for showing
/// the lines around a hunk. Both sides are pinned: the base by the blob the
/// revision's diff names (or an earlier revision's commit), the candidate by
/// the revision's commit, falling back to the tree the evidence store kept.
/// Never the worktree's files as they stand now. A side that cannot be read
/// says why, so the screen can label the context missing rather than guess.
pub async fn review_context(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ContextQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s.store().get_review(&id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        "no review with that id".into(),
    ))?;
    if r.kind == crate::store::reports::KIND {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "standalone narrative reports have no reviewed files",
        ));
    }
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the reviewed files are kept on the node that owns this review".into(),
        ));
    }
    // A review from before revisions were recorded pinned the same two
    // things on its own row.
    let (revision_id, diff, head_sha, candidate) = match s.store().latest_review_revision(&id)? {
        Some(revision) => (
            Some(revision.id),
            revision.diff,
            revision.head_sha,
            revision.candidate_id,
        ),
        None => (
            None,
            r.diff.clone(),
            r.head_sha.clone(),
            crate::store::candidate_id(&r.head_sha, &r.channel),
        ),
    };
    let from = match q.from.as_deref() {
        Some(from) => {
            let earlier = s
                .store()
                .review_revision(from)?
                .filter(|earlier| earlier.review_id == id)
                .ok_or(ApiError(
                    StatusCode::NOT_FOUND,
                    "no revision of this review with that id".into(),
                ))?;
            Some(earlier)
        }
        None => None,
    };
    let worktree = worktree_of(&s, &r);
    let base = crate::review::context::base_side(
        worktree.as_deref(),
        &diff,
        &q.path,
        from.as_ref().map(|f| f.head_sha.as_str()),
    )
    .await;
    let store = s.store().clone();
    let path = q.path.clone();
    let head =
        crate::review::context::head_side(worktree.as_deref(), &head_sha, &q.path, move || {
            store.candidate_file(&candidate, &path).ok().flatten()
        })
        .await;
    Ok(Json(json!({
        "path": q.path,
        "revision_id": revision_id,
        "from_revision_id": from.map(|f| f.id),
        "base": base,
        "head": head,
    })))
}

#[allow(clippy::too_many_arguments)]
fn record_evidence_decision(
    store: &Store,
    revision: Option<&crate::store::ReviewRevisionRow>,
    review_id: &str,
    decision: &str,
    reason: Option<&str>,
    title: Option<&str>,
    body: Option<&str>,
    patch: Option<&str>,
    outputs: Option<&crate::review::publish::Outputs>,
) -> Result<Option<i64>, crate::store::StoreError> {
    let Some(revision) = revision else {
        // A row directly written by an old node/test fixture has no immutable
        // revision to honestly associate with a new decision.
        return Ok(None);
    };
    let decided_ms = crate::store::now_ms();
    store.record_review_decision(&crate::store::ReviewDecisionRow {
        id: uuid::Uuid::now_v7().to_string(),
        review_id: review_id.to_string(),
        revision_id: revision.id.clone(),
        source: "operator".into(),
        decision: decision.to_string(),
        reason: reason.map(str::to_string),
        title: title.map(str::to_string),
        body: body.map(str::to_string),
        patch: patch.map(str::to_string),
        decided_ms,
        outputs_json: outputs.and_then(|outputs| serde_json::to_string(outputs).ok()),
    })?;
    Ok(Some((decided_ms - revision.created_ms).max(0)))
}

fn record_operator_decision_event(
    s: &AppState,
    session_id: Option<&str>,
    review_id: &str,
    decision: &str,
    waiting_ms: Option<i64>,
) {
    if let (Some(session_id), Some(waiting_ms)) = (session_id, waiting_ms) {
        s.manager.record_event(
            session_id,
            crate::session::state::event_kind::REVIEW_DECISION,
            json!({ "source": "operator", "review_id": review_id, "decision": decision, "waiting_ms": waiting_ms }),
        );
    }
}

#[derive(Deserialize)]
pub struct CandidateLookup {
    pub channel: String,
}

/// Candidate evidence is selected by a persisted immutable id, never by a
/// worktree path. The channel query makes commit lookup explicit across the
/// node's isolated channels.
pub async fn candidate_by_commit(
    State(s): State<AppState>,
    Path(head_sha): Path<String>,
    Query(query): Query<CandidateLookup>,
) -> ApiResult<Json<serde_json::Value>> {
    let candidate = s
        .store()
        .candidate_by_commit(&query.channel, &head_sha)?
        .ok_or(ApiError(
            StatusCode::NOT_FOUND,
            "no candidate on that channel for this commit".into(),
        ))?;
    let evidence = s.store().candidate_evidence(&candidate.id)?;
    Ok(Json(json!({ "evidence": evidence })))
}

pub async fn candidate_evidence(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let evidence = s
        .store()
        .candidate_evidence(&id)
        .map_err(|error| match error {
            crate::store::StoreError::Invalid(_) => {
                ApiError(StatusCode::NOT_FOUND, "no such candidate".into())
            }
            other => ApiError::from(other),
        })?;
    Ok(Json(json!({ "evidence": evidence })))
}

#[derive(Deserialize)]
pub struct DemonstrationBody {
    pub slug: String,
    pub label: String,
}

/// Link a curated document snapshot to a candidate. This deliberately does
/// not execute the document — Showboat-style command blocks remain a human
/// authored demonstration, not an untrusted command surface in review.
pub async fn attach_demonstration(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<DemonstrationBody>,
) -> ApiResult<Json<crate::store::DemonstrationRow>> {
    let candidate = s
        .store()
        .candidate(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such candidate".into()))?;
    let label = body.label.trim();
    if label.is_empty() || label.chars().count() > 200 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "demonstration label must be between 1 and 200 characters".into(),
        ));
    }
    let document = s
        .store()
        .doc_get(&candidate.channel, &body.slug)?
        .ok_or(ApiError(
            StatusCode::NOT_FOUND,
            "no current document with that slug on the candidate channel".into(),
        ))?;
    let demonstration = crate::store::DemonstrationRow {
        id: uuid::Uuid::now_v7().to_string(),
        candidate_id: candidate.id,
        channel: candidate.channel,
        document_id: document.id,
        document_slug: document.slug,
        document_hash: document.hash,
        label: label.to_string(),
        created_ms: crate::store::now_ms(),
    };
    s.store().attach_demonstration(&demonstration)?;
    Ok(Json(demonstration))
}

/// Called when the operator leaves the review screen. Explicit release is the
/// common case; the sweeper is for clients that vanish without saying so.
///
/// A peer's review is unwatched instead: its owner stops pushing to this
/// node, and the claim is the owner's to let go.
pub async fn release_review(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if let Some(r) = s
        .store()
        .get_review(&id)?
        .filter(|r| r.node_id != s.node_id)
    {
        if let Some(mesh) = s.mesh.clone() {
            if mesh.watches().release_held(&r.id) {
                ask_owner(
                    mesh,
                    &r,
                    proto::frame::Command::ReviewUnwatch {
                        request: review_request(&r, false),
                    },
                );
            }
        }
        return Ok(StatusCode::NO_CONTENT);
    }
    if s.store().release_review(&s.node_id, &id)? {
        s.manager.publish_queue().await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Called by the review page while it stays open on a peer's review, well
/// inside [`crate::mesh::review_events::WATCH_TTL_MS`]: renews this node's
/// watch with the owner. `watching: false` when none is held any more (it
/// lapsed, or the review closed): the page reads the review again, which
/// watches anew.
pub async fn watch_review(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.node_id == s.node_id {
        return Ok(Json(json!({ "watching": true })));
    }
    let Some(mesh) = s.mesh.clone() else {
        return Ok(Json(json!({ "watching": false })));
    };
    // An owner gone away pushes nothing: the page says so rather than show
    // what was held as current.
    if !mesh.peer_reachable(&r.node_id) {
        mesh.watches().release_held(&id);
        return Ok(Json(json!({ "watching": false })));
    }
    let held = mesh.watches().renew_held(&id, crate::store::now_ms());
    if held {
        ask_owner(
            mesh,
            &r,
            proto::frame::Command::ReviewWatch {
                request: review_request(&r, true),
            },
        );
    }
    Ok(Json(json!({ "watching": held })))
}

/// Send `command` about `r` to its owner without waiting on the answer, but
/// with a deadline, so one that sat out an absence never runs late.
fn ask_owner(
    mesh: Arc<crate::mesh::client::MeshClient>,
    r: &crate::store::ReviewRow,
    command: proto::frame::Command,
) {
    let owner = r.node_id.clone();
    tokio::spawn(async move {
        if let Err(error) = mesh
            .command(&owner, command, std::time::Duration::from_secs(15))
            .await
        {
            tracing::debug!(%error, to = %owner, "review watch not renewed or released");
        }
    });
}

/// What `POST /api/reviews/{id}/ready` takes: true marks the change ready,
/// false turns it back into a draft.
#[derive(Deserialize)]
pub struct ReadyBody {
    pub ready: bool,
}

/// `POST /api/reviews/{id}/ready`: the operator marks the change a review
/// updates ready for review, or turns it back into a draft, with or without
/// a revision pending: merging revision 1 as it stands after an agent drafted
/// it is a Mark ready and a merge. Answers with the change's draft state as
/// the page shows it. Only the node that owns the review holds its forge
/// credential.
pub async fn mark_review_ready(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<ReadyBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node; mark its change there".into(),
        ));
    }
    let target: crate::review::publish::Target = serde_json::from_str(&r.target)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if target.change.is_none() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review has no change on the forge yet".into(),
        ));
    }
    crate::mcp::review::mark_change(&s.manager, &r, &target, b.ready, "operator", None)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(json!({
        "change_draft": crate::mcp::review::change_draft_view(s.store(), &s.manager, &r),
    })))
}

/// `GET /api/reviews/{id}/review-session`: what became of a review's
/// reviewer, without the rest of the review: what the review page polls
/// while one starts or runs. `reviewer` is null for a review another node
/// owns, which starts its own.
pub async fn get_review_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    let local = r.node_id == s.node_id;
    Ok(Json(json!({
        "state": r.state,
        "review_session_id": r.review_session_id,
        "ai_verdict_json": r.ai_verdict_json,
        "review_session_reason": if local { s.store().review_session_reason(&id)? } else { None },
        "review_session_starting": local && s.manager.review_starts().pending(&id),
        "reviewer": if local {
            crate::mcp::review::reviewer_view(s.store(), &s.manager, &r)
        } else {
            serde_json::Value::Null
        },
    })))
}

/// What a start of a reviewer by hand may name: the revision the operator
/// was reading, which a peer that owns the review holds the start to.
#[derive(Deserialize, Default)]
pub struct StartReviewerBody {
    #[serde(default)]
    pub revision_id: Option<String>,
}

/// `POST /api/reviews/{id}/review-session`: start a fresh review session on
/// a review by hand, on one that never had one or again after changes were
/// requested. Refused while one is starting or still running, and on a review already
/// approved or rejected, which takes no reviewer's verdict. It starts a
/// session on the operator's models and budget, so it is an admin action.
///
/// A review a peer owns is started there, with the operator's word for that
/// start on that peer (`peer_admin::confirm`). What
/// the owner answers, a refusal included, is what this returns.
pub async fn start_review_session(
    State(s): State<AppState>,
    Path(id): Path<String>,
    parts: axum::http::request::Parts,
    bytes: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    use super::peer_admin::refused;
    let body: StartReviewerBody = admin_body(&parts, &bytes)?;
    let r = s
        .store()
        .get_review(&id)
        .map_err(|error| refused(ApiError::from(error)))?
        .ok_or_else(|| refused(ApiError(StatusCode::NOT_FOUND, "no such review".into())))?;
    if r.node_id == s.node_id {
        super::passkey::authorize(&s, &parts, &bytes)
            .await
            .map_err(refused)?;
        return start_reviewer_here(&s, &id, body.revision_id.as_deref())
            .await
            .map(Json)
            .map_err(refused);
    }
    if r.kind == crate::store::reports::KIND {
        return Err(refused(ApiError(
            StatusCode::CONFLICT,
            "a report has no diff for a reviewer to read".into(),
        )));
    }
    let Some(mesh) = s.mesh.as_ref() else {
        return Err(refused(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node and this node is not on a mesh".into(),
        )));
    };
    if !mesh.peer_reachable(&r.node_id) {
        return Err(refused(ApiError(
            StatusCode::GATEWAY_TIMEOUT,
            "the node that owns this review is unreachable; its reviewer cannot be started \
             until it returns"
                .into(),
        )));
    }
    let review_kind = if r.kind == "report" {
        crate::names::kind::REPORT
    } else {
        crate::names::kind::REVIEW
    };
    let named = crate::names::generated(review_kind, &id);
    // What this node holds of the owner's detail is read again after it.
    if let Some(mesh) = s.mesh.as_ref() {
        mesh.watches().release_held(&id);
    }
    admin_on_peer(
        &s,
        &parts,
        &r.node_id,
        &format!("Start a reviewer on {named}"),
        |statement| proto::frame::Command::StartReviewer {
            review_id: id.clone(),
            revision_id: body.revision_id.clone(),
            statement,
        },
        std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1)),
    )
    .await
}

/// Start a fresh reviewer on review `id`, which this node owns, by hand:
/// from this node's review page, or for an admin peer (`StartReviewer`).
/// `seen` is the revision the operator was reading; the start is refused
/// once the review has a newer one.
async fn start_reviewer_here(
    s: &AppState,
    id: &str,
    seen: Option<&str>,
) -> ApiResult<serde_json::Value> {
    let r = s
        .store()
        .get_review(id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.kind == crate::store::reports::KIND {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "a report has no diff for a reviewer to read".into(),
        ));
    }
    // Files still being kept from a submission that started no reviewer
    // are waited for, not found missing. Waited for before the claim, so a
    // resubmission meanwhile can claim its own start; and the revision is
    // read again once claimed, so this one never starts on a later
    // revision with an earlier one's word on its files.
    let latest = |s: &AppState| -> ApiResult<String> {
        Ok(s.store().review_revision_ids(id)?.pop().unwrap_or_default())
    };
    let mut revision = latest(s)?;
    let mut tries = 0;
    let (start, unkept) = loop {
        let unkept = s.manager.review_starts().kept(id, &revision).await;
        // Held from before the review is read again until the new reviewer
        // is recorded. The checks below run on that second read, so they
        // see any session another start recorded before it let go of its
        // claim, and two starts cannot both find none running.
        let Some(start) = s.manager.review_starts().claim(id) else {
            return Err(ApiError(
                StatusCode::CONFLICT,
                crate::mcp::review::ALREADY_STARTING.into(),
            ));
        };
        let now = latest(s)?;
        tries += 1;
        if now == revision || tries >= 3 {
            break (start, (now == revision).then_some(unkept).flatten());
        }
        drop(start);
        revision = now;
    };
    // Checked with the start claimed, so no resubmission slips in between.
    if seen.is_some_and(|seen| latest(s).is_ok_and(|latest| latest != seen)) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the node that owns this review has a newer revision of it than the one you were \
             reading; reload"
                .into(),
        ));
    }
    let r = s
        .store()
        .get_review(id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if !matches!(r.state.as_str(), "new" | "claimed" | "revising") {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "this review was already decided ({}); a reviewer's verdict now would be about a \
                 decision that has already been made",
                r.state
            ),
        ));
    }
    if let Some(running) = r
        .review_session_id
        .as_deref()
        .and_then(|session| s.store().get_session(session).ok().flatten())
        .filter(|session| {
            !crate::session::state::SessionState::TERMINAL.contains(&session.state.as_str())
        })
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "a review session is already reading this review ({}); wait for its verdict",
                running.id
            ),
        ));
    }
    let started = crate::mcp::review::spawn_claimed_review_session(
        s.store(),
        &s.manager,
        start,
        unkept,
        crate::mcp::review::StartedBy::Operator,
    )
    .await;
    // "starting": the review's checks run first, and the reviewer starts
    // once they are done (`check_before_reviewer`).
    if started["state"] != "started" && started["state"] != "starting" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            started["reason"]
                .as_str()
                .unwrap_or("no review session started")
                .to_string(),
        ));
    }
    Ok(started)
}

/// Record a verdict; what the operator had written toward it stops being a
/// draft once it is recorded.
pub async fn decide_review(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<VerdictBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let decided = detached(decide_review_inner(
        State(s.clone()),
        Path(id.clone()),
        Json(b),
    ))
    .await?;
    if let Err(error) = s.store().clear_review_draft(&id) {
        tracing::warn!(%error, review = %id, "could not clear a decided review's draft");
    }
    Ok(decided)
}

/// Run work that may publish to completion even when the request that asked
/// for it goes away. Dropped with the request, a publication is cut off
/// between its side effects: the forge holds the change, the journal still
/// says the attempt is running, and nothing on this process can retry or
/// reconcile it until the node restarts.
async fn detached<T: Send + 'static>(
    work: impl std::future::Future<Output = ApiResult<T>> + Send + 'static,
) -> ApiResult<T> {
    tokio::spawn(work).await.map_err(|error| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the publication task ended without an answer: {error}"),
        )
    })?
}

#[derive(Deserialize)]
pub struct ReviewDraftBody {
    /// The version this device last saw; 0 when it has seen none.
    #[serde(default)]
    pub base_version: i64,
    #[serde(default)]
    pub revision_id: Option<String>,
    pub draft: serde_json::Value,
}

/// The operator's unsent words on a review, whichever device wrote them.
pub async fn get_review_draft(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if s.store().get_review(&id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such review".into()));
    }
    Ok(Json(json!({ "draft": s.store().review_draft(&id)? })))
}

/// Save a draft on top of the version this device last saw. A save on any
/// other version is a 409 carrying what is there now, so the device can say
/// so and let the operator choose rather than overwrite it.
pub async fn put_review_draft(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<ReviewDraftBody>,
) -> Response {
    match s.store().get_review(&id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return ApiError(StatusCode::NOT_FOUND, "no such review".into()).into_response()
        }
        Err(error) => return ApiError::from(error).into_response(),
    }
    if !b.draft.is_object() {
        return ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a draft is an object".into(),
        )
        .into_response();
    }
    if b.draft.to_string().len() > crate::store::review_draft::MAX_BYTES {
        return ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "a review draft is kept up to {} KiB",
                crate::store::review_draft::MAX_BYTES / 1024
            ),
        )
        .into_response();
    }
    match s
        .store()
        .save_review_draft(&id, b.revision_id.as_deref(), b.base_version, &b.draft)
    {
        Ok(crate::store::review_draft::Saved::Saved {
            version,
            updated_ms,
        }) => Json(json!({ "version": version, "updated_ms": updated_ms })).into_response(),
        Ok(crate::store::review_draft::Saved::Conflict(current)) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": {
                    "code": 409,
                    "message": "this draft was changed on another device since you loaded it",
                },
                "draft": current,
            })),
        )
            .into_response(),
        Err(error) => ApiError::from(error).into_response(),
    }
}

async fn decide_review_inner(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<VerdictBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    // A verdict is node-local by construction: staleness and publishing need
    // the worktree and the broker on the owner. Forward it there.
    if r.node_id != s.node_id {
        let mesh = s.mesh.as_ref().ok_or(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node and this node is not on a mesh".into(),
        ))?;
        if !mesh.peer_reachable(&r.node_id) {
            return Err(ApiError(
                StatusCode::GATEWAY_TIMEOUT,
                "the node that owns this review is unreachable; it cannot be decided until it returns".into(),
            ));
        }
        let timeout = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
        // What this node holds of the owner's detail is read again after it.
        mesh.watches().release_held(&id);
        return match mesh
            .command(
                &r.node_id,
                proto::frame::Command::Verdict {
                    review_id: id.clone(),
                    verdict: b.verdict.clone(),
                    reason: b.reason.clone(),
                    title: b.title.clone(),
                    body: b.body.clone(),
                    patch: b.patch.clone(),
                    head_sha: b.head_sha.clone(),
                    // Carried, not re-derived on the owner: what the deciding
                    // operator inspected is theirs to name, and the owning
                    // node compares it against its own latest revision.
                    revision_id: b.revision_id.clone(),
                    outputs: b
                        .outputs
                        .as_ref()
                        .and_then(|outputs| serde_json::to_value(outputs).ok()),
                    opener: b.opener.clone(),
                },
                timeout,
            )
            .await
        {
            Ok(v) => Ok(Json(v)),
            Err(crate::mesh::forward::CommandError::Timeout) => Err(ApiError(
                StatusCode::GATEWAY_TIMEOUT,
                "the node that owns this review did not answer".into(),
            )),
            Err(e) => Err(ApiError(StatusCode::CONFLICT, e.to_string())),
        };
    }
    decide_local(&s, &id, b).await.map(Json)
}

/// The verdict as executed on the owning node. A session held on the review
/// takes the verdict as its next prompt.
pub(crate) async fn decide_local(
    s: &AppState,
    id: &str,
    b: VerdictBody,
) -> ApiResult<serde_json::Value> {
    let decided = decide_review_here(s, id, b).await;
    if decided.is_ok() {
        crate::mcp::review::review_decided(&s.manager, id);
        if let Ok(Some(session_id)) = s
            .store()
            .get_review(id)
            .map(|r| r.and_then(|r| r.session_id))
        {
            s.manager.wait_moved(&session_id).await;
        }
    }
    decided
}

/// The note a request for changes carries when the operator wrote none
/// beside its unresolved threads.
pub const THREADS_SAY: &str = "See the unresolved review threads.";

async fn decide_review_here(
    s: &AppState,
    id: &str,
    b: VerdictBody,
) -> ApiResult<serde_json::Value> {
    let s = s.clone();
    let id = id.to_string();
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.kind == crate::store::reports::KIND {
        return decide_report_local(&s, &id, &r, b).await;
    }
    if r.state == "approved" || r.state == "rejected" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("this review was already {}", r.state),
        ));
    }
    // Bound once, here: every branch below records its decision against
    // exactly the revision the operator saw when the verdict was decided,
    // never a revision a concurrent resubmit created afterward.
    let revision = s.store().latest_review_revision(&id)?;
    // A verdict is about the screen the operator read, and the revision — not
    // the commit — is what identifies that screen. A resubmission may carry
    // the same `head_sha` with different requirements or prose, so an old tab
    // naming a superseded revision is refused here and, should one land in
    // the moments after this read, again atomically in the write below.
    let decided_revision = match b.revision_id.as_deref().filter(|seen| !seen.is_empty()) {
        Some(seen) => {
            if Some(seen) != revision.as_ref().map(|revision| revision.id.as_str()) {
                return Err(ApiError(StatusCode::CONFLICT, SUPERSEDED.into()));
            }
            Some(seen.to_string())
        }
        // A caller that cannot name a revision — an older client, or a peer
        // on an older build — is held to the commit alone, as before. It
        // binds to the revision carrying that commit, so the atomic check
        // below still refuses a resubmission that lands from here on.
        None => {
            if let Some(seen) = b.head_sha.as_deref().filter(|seen| !seen.is_empty()) {
                if seen != r.head_sha {
                    return Err(ApiError(StatusCode::CONFLICT, SUPERSEDED.into()));
                }
            }
            revision.as_ref().map(|revision| revision.id.clone())
        }
    };

    match b.verdict.as_str() {
        "revise" => {
            // Changes requested. The review stays open as one evolving thread,
            // and the notes go back to the agent, which is still the only
            // writer to the worktree. Unresolved threads say what to change
            // on their own, so with any open the note may be left out.
            let notes = match b.reason.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
                Some(notes) => notes,
                None if s.store().review_has_open_threads(&id)? => THREADS_SAY,
                None => {
                    return Err(ApiError(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "asking for changes needs a note saying what to change, or an \
                         unresolved thread"
                            .into(),
                    ))
                }
            };
            // Not trimmed: a patch's trailing newline is part of it, and
            // `git apply` calls a patch without one corrupt.
            let patch = b.patch.as_deref().filter(|p| !p.trim().is_empty());
            if !s
                .store()
                .request_changes(&id, notes, patch, decided_revision.as_deref())?
            {
                return Err(verdict_refused(&s, &id, decided_revision.as_deref()));
            }
            let waiting_ms = record_evidence_decision(
                s.store(),
                revision.as_ref(),
                &id,
                "revise",
                Some(notes),
                None,
                None,
                patch,
                None,
            )?;
            record_operator_decision_event(&s, r.session_id.as_deref(), &id, "revise", waiting_ms);
            s.manager.publish_queue().await;
            Ok(json!({ "state": "revising" }))
        }
        "reject" => {
            // A bare rejection teaches the agent nothing.
            let reason = b
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .ok_or(ApiError(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "a rejection needs a reason".into(),
                ))?;
            // The guards are in the UPDATE — still awaiting a verdict, and
            // still on the revision that was read — so a rejection that did
            // not land is reported as what it is rather than as a decision.
            let resolved = s.store().resolve_review(
                &id,
                "rejected",
                Some(reason),
                None,
                None,
                None,
                0,
                decided_revision.as_deref(),
            )?;
            if !resolved {
                return Err(verdict_refused(&s, &id, decided_revision.as_deref()));
            }
            let waiting_ms = record_evidence_decision(
                s.store(),
                revision.as_ref(),
                &id,
                "rejected",
                Some(reason),
                None,
                None,
                None,
                None,
            )?;
            record_operator_decision_event(
                &s,
                r.session_id.as_deref(),
                &id,
                "rejected",
                waiting_ms,
            );
            s.manager.publish_queue().await;
            Ok(json!({ "state": "rejected" }))
        }
        "approve" => {
            // A review that publishes after others waits for them, unless the
            // operator says why it goes first: that is kept as its reason.
            let unmet: Vec<_> = crate::review::dependencies::looked(
                &s.tools,
                s.store(),
                &s.node_id,
                crate::review::dependencies::unmet(s.store(), &r)?,
            )
            .await
            .into_iter()
            .filter(|d| !d.satisfied)
            .collect();
            let anyway = b.reason.as_deref().map(str::trim).filter(|x| !x.is_empty());
            if !unmet.is_empty() && anyway.is_none() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!(
                        "this review {}; approve it anyway with a reason to publish it first",
                        crate::review::dependencies::waits_on(&unmet)
                    ),
                ));
            }
            // Before anything is claimed or pushed. The review screen's
            // preview of the outgoing text is read from the same function.
            let (title, body, edited_outputs) = approval_text(
                &s,
                &r,
                decided_revision.as_deref(),
                &Approving {
                    title: b.title.as_deref(),
                    body: b.body.as_deref(),
                    outputs: b.outputs.as_ref(),
                    opener: b.opener.as_deref(),
                },
            )?;
            match crate::authority::publish_review(
                &crate::authority::PublishContext {
                    store: s.store(),
                    manager: &s.manager,
                    broker: &s.tools.broker,
                    cfg: &s.cfg,
                    node_id: &s.node_id,
                },
                crate::authority::PublishRequest {
                    review: &r,
                    title: &title,
                    body: &body,
                    require_evidence: false,
                    recheck_authority: None,
                    // What the operator decided on, bound above: a resubmit
                    // landing from here on loses, rather than having its
                    // bytes published under this approval.
                    decided_revision_id: decided_revision.as_deref(),
                    outputs: edited_outputs.as_ref(),
                    recover: false,
                    operator: true,
                },
            )
            .await
            {
                Ok(crate::authority::Published {
                    url: published,
                    outputs,
                }) => {
                    if let Some(reason) = anyway.filter(|_| !unmet.is_empty()) {
                        s.store().record_approved_anyway(&id, reason)?;
                        s.manager.publish_queue().await;
                    }
                    let waiting_ms = record_evidence_decision(
                        s.store(),
                        revision.as_ref(),
                        &id,
                        "approved",
                        None,
                        Some(&title),
                        Some(&body),
                        None,
                        Some(&outputs),
                    )?;
                    record_operator_decision_event(
                        &s,
                        r.session_id.as_deref(),
                        &id,
                        "approved",
                        waiting_ms,
                    );
                    Ok(json!({ "state": "approved", "published": published }))
                }
                Err(crate::authority::PublishError::Conflict(message)) => {
                    Err(ApiError(StatusCode::CONFLICT, message))
                }
                Err(crate::authority::PublishError::External(message))
                | Err(crate::authority::PublishError::Uncertain(message)) => {
                    Err(ApiError(StatusCode::BAD_GATEWAY, message))
                }
            }
        }
        other => Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("{other:?} is not a verdict"),
        )),
    }
}

/// What an approval was asked to send, as the operator edited it.
struct Approving<'a> {
    title: Option<&'a str>,
    body: Option<&'a str>,
    outputs: Option<&'a crate::review::publish::Outputs>,
    opener: Option<&'a str>,
}

/// The title, body and edited outputs an approval hands publication: the
/// operator's edits over the review's own text and, under
/// `[review] generated_details`, the description behind the operator's own
/// opener, composed here and nowhere else. The approval publishes exactly
/// this, and `POST /api/reviews/{id}/outgoing` previews it, so what the
/// operator reads is what the forge gets.
fn approval_text(
    s: &AppState,
    r: &crate::store::ReviewRow,
    decided_revision: Option<&str>,
    asked: &Approving<'_>,
) -> ApiResult<(String, String, Option<crate::review::publish::Outputs>)> {
    let title = asked.title.unwrap_or(r.approved_title()).to_string();
    let mut body = asked.body.unwrap_or(r.approved_body()).to_string();
    let mut edited_outputs = asked.outputs.cloned();
    if s.cfg.live().review.generated_details {
        with_generated_details(
            s,
            r,
            decided_revision,
            asked.opener,
            &mut body,
            &mut edited_outputs,
        )?;
    }
    Ok((title, body, edited_outputs))
}

/// What `POST /api/reviews/{id}/outgoing` takes: the approval as the screen
/// would send it now.
#[derive(Deserialize)]
pub struct OutgoingBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub outputs: Option<crate::review::publish::Outputs>,
    #[serde(default)]
    pub opener: Option<String>,
    /// The revision the screen is showing; the latest when absent.
    #[serde(default)]
    pub revision_id: Option<String>,
}

/// `POST /api/reviews/{id}/outgoing`: the exact text an approval with these
/// edits would publish, without publishing anything. `description` is the
/// title and body a new change opens with or an existing one is given, null
/// when approval sends none; `comment` is the comment it posts; `refusal`
/// is why the approval would be refused as written (an opener missing under
/// `[review] generated_details`), with `description` then null. A review
/// another node holds is composed there, so it is refused here.
pub async fn review_outgoing(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<OutgoingBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.kind == crate::store::reports::KIND {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a report publishes nothing to a forge".into(),
        ));
    }
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node, which composes what it publishes".into(),
        ));
    }
    let target: crate::review::publish::Target = serde_json::from_str(&r.target)
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("unreadable target: {e}")))?;
    let revision = match b.revision_id.as_deref().filter(|id| !id.is_empty()) {
        Some(seen) => Some(seen.to_string()),
        None => s.store().latest_review_revision(&id)?.map(|rev| rev.id),
    };
    let intent = crate::authority::revision_intent(s.store(), revision.as_deref())
        .map_err(|message| ApiError(StatusCode::CONFLICT, message))?;
    let asked = Approving {
        title: b.title.as_deref(),
        body: b.body.as_deref(),
        outputs: b.outputs.as_ref(),
        opener: b.opener.as_deref(),
    };
    let (outputs, refusal) = match approval_text(&s, &r, revision.as_deref(), &asked) {
        Ok((title, body, edited)) => (
            crate::review::publish::Outputs::approved(
                edited.as_ref(),
                &intent.forge,
                &target,
                &title,
                &body,
            ),
            None,
        ),
        Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, refusal)) => {
            let mut outputs = crate::review::publish::Outputs::approved(
                b.outputs.as_ref(),
                &intent.forge,
                &target,
                r.approved_title(),
                r.approved_body(),
            );
            outputs.description = None;
            (outputs, Some(refusal))
        }
        Err(error) => return Err(error),
    };
    // A repository's first push and a push straight to the base open no
    // change, so publication sends neither text (`review::publish`).
    let opens = !target.initial && !target.direct;
    Ok(Json(json!({
        "description": outputs.description.filter(|_| opens),
        "comment": outputs.comment.filter(|_| opens),
        "refusal": refusal,
    })))
}

/// Put the operator's opener over the description an approval sends, under
/// `[review] generated_details`: a new change's (the edited outputs', else
/// the approved body) or the one replacing an open change's. A push-only
/// update of an open change, and a repository's first push, send none and
/// need none. Without an opener the approval is refused.
fn with_generated_details(
    s: &AppState,
    r: &crate::store::ReviewRow,
    decided_revision: Option<&str>,
    opener: Option<&str>,
    body: &mut String,
    outputs: &mut Option<crate::review::publish::Outputs>,
) -> ApiResult<()> {
    let Ok(target) = serde_json::from_str::<crate::review::publish::Target>(&r.target) else {
        return Ok(());
    };
    if target.initial {
        return Ok(());
    }
    // The description that would go: as the operator edited it, else as the
    // revision asked for it, which is what publication would fall back to.
    let mut sent = match outputs.clone() {
        Some(outputs) => outputs,
        None => {
            crate::authority::revision_intent(s.store(), decided_revision)
                .map_err(|message| ApiError(StatusCode::CONFLICT, message))?
                .forge
        }
    };
    if sent.description.is_none() && target.change.is_some() {
        return Ok(());
    }
    let compose = |text: &str| {
        crate::review::publish::compose_generated_details(opener.unwrap_or_default(), text).ok_or(
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                crate::review::publish::OPENER_MISSING.into(),
            ),
        )
    };
    match sent.description.as_mut() {
        Some(description) => {
            description.body = compose(&description.body)?;
            *outputs = Some(sent);
        }
        None => *body = compose(body)?,
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct RecoverBody {
    /// The publication record the operator is retrying, as the review screen
    /// showed it. A retry is of a recorded attempt, not of the review.
    pub publication_id: String,
}

/// Retry a publication exactly as it was approved: the recorded revision,
/// commit, target, title, body and outputs, read back from the journal. It
/// is not a second approval and takes no prose from the caller; anything
/// that changed since is refused with what to do instead. An uncertain
/// attempt is resumed by looking at the forge before anything is repeated.
pub async fn recover_publication(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<RecoverBody>,
) -> ApiResult<Json<serde_json::Value>> {
    detached(recover_publication_here(s, id, b)).await
}

async fn recover_publication_here(
    s: AppState,
    id: String,
    b: RecoverBody,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review is published by the node that owns it; retry it there".into(),
        ));
    }
    let row = s
        .store()
        .publication(&b.publication_id)?
        .filter(|row| row.review_id == id)
        .ok_or(ApiError(
            StatusCode::NOT_FOUND,
            "no such publication for this review".into(),
        ))?;
    if let Some(refusal) = crate::authority::recovery_refusal(s.store(), &r, &row) {
        return Err(ApiError(StatusCode::CONFLICT, refusal));
    }
    // Checked as present just above.
    let title = row.title.clone().unwrap_or_default();
    let body = row.body.clone().unwrap_or_default();
    let outputs: crate::review::publish::Outputs =
        serde_json::from_str(row.outputs_json.as_deref().unwrap_or_default()).map_err(|e| {
            ApiError(
                StatusCode::CONFLICT,
                format!("the recorded outputs are unreadable ({e}); approve it again"),
            )
        })?;
    let revision = match row.revision_id.as_deref() {
        Some(revision) => s.store().review_revision(revision)?,
        None => None,
    };
    match crate::authority::publish_review(
        &crate::authority::PublishContext {
            store: s.store(),
            manager: &s.manager,
            broker: &s.tools.broker,
            cfg: &s.cfg,
            node_id: &s.node_id,
        },
        crate::authority::PublishRequest {
            review: &r,
            title: &title,
            body: &body,
            require_evidence: false,
            recheck_authority: None,
            decided_revision_id: row.revision_id.as_deref(),
            outputs: Some(&outputs),
            recover: true,
            operator: true,
        },
    )
    .await
    {
        Ok(crate::authority::Published {
            url: published,
            outputs,
        }) => {
            let waiting_ms = record_evidence_decision(
                s.store(),
                revision.as_ref(),
                &id,
                "approved",
                Some("published by retrying the publication approved earlier"),
                Some(&title),
                Some(&body),
                None,
                Some(&outputs),
            )?;
            record_operator_decision_event(
                &s,
                r.session_id.as_deref(),
                &id,
                "approved",
                waiting_ms,
            );
            Ok(Json(json!({ "state": "approved", "published": published })))
        }
        Err(crate::authority::PublishError::Conflict(message)) => {
            Err(ApiError(StatusCode::CONFLICT, message))
        }
        Err(crate::authority::PublishError::External(message))
        | Err(crate::authority::PublishError::Uncertain(message)) => {
            Err(ApiError(StatusCode::BAD_GATEWAY, message))
        }
    }
}

#[derive(Deserialize)]
pub struct ReconcileBody {
    /// The publication record the operator is settling, as the review screen
    /// showed it.
    pub publication_id: String,
    /// The change the operator opened by hand: its web address or number.
    pub change: String,
}

/// Record that a publication which stopped after its push was finished by
/// hand: the operator names the change they opened, and this node asks the
/// forge whether it is exactly this publication's before settling the review
/// as published there (`authority::reconcile_publication`). An admin action,
/// since it settles a review on the operator's say-so about the forge; a
/// change that does not match is refused and the review is left as it was.
pub async fn reconcile_publication(
    State(s): State<AppState>,
    Path(id): Path<String>,
    super::auth::AdminAction(Json(b)): super::auth::AdminAction<Json<ReconcileBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let r = s
        .store()
        .get_review(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
    if r.node_id != s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this review belongs to another node; reconcile it on the node that owns it".into(),
        ));
    }
    let row = s
        .store()
        .publication(&b.publication_id)?
        .filter(|row| row.review_id == id)
        .ok_or(ApiError(
            StatusCode::NOT_FOUND,
            "no such publication for this review".into(),
        ))?;
    let revision = match row.revision_id.as_deref() {
        Some(revision) => s.store().review_revision(revision)?,
        None => None,
    };
    match crate::authority::reconcile_publication(
        &crate::authority::PublishContext {
            store: s.store(),
            manager: &s.manager,
            broker: &s.tools.broker,
            cfg: &s.cfg,
            node_id: &s.node_id,
        },
        &r,
        &row,
        &b.change,
    )
    .await
    {
        Ok(published) => {
            let waiting_ms = record_evidence_decision(
                s.store(),
                revision.as_ref(),
                &id,
                "approved",
                Some(&format!(
                    "reconciled by the operator: published at {published}, opened outside \
                     this node"
                )),
                row.title.as_deref(),
                row.body.as_deref(),
                None,
                None,
            )?;
            // The operator's decision, marked as the reconciliation it was
            // rather than an approval that published.
            if let Some(session_id) = r.session_id.as_deref() {
                s.manager.record_event(
                    session_id,
                    crate::session::state::event_kind::REVIEW_DECISION,
                    json!({
                        "source": "operator",
                        "review_id": id,
                        "decision": "approved",
                        "reconciled": published,
                        "waiting_ms": waiting_ms,
                    }),
                );
            }
            Ok(Json(json!({ "state": "approved", "published": published })))
        }
        Err(crate::authority::PublishError::Conflict(message)) => {
            Err(ApiError(StatusCode::CONFLICT, message))
        }
        Err(crate::authority::PublishError::External(message))
        | Err(crate::authority::PublishError::Uncertain(message)) => {
            Err(ApiError(StatusCode::BAD_GATEWAY, message))
        }
    }
}

/// Why a verdict did not land. The decision was already refused atomically by
/// the statement that would have recorded it; this only reads back enough to
/// say which precondition failed, so the operator learns whether to reload the
/// review or that someone else has already settled it.
fn verdict_refused(s: &AppState, id: &str, decided_revision: Option<&str>) -> ApiError {
    let current = s
        .store()
        .latest_review_revision(id)
        .ok()
        .flatten()
        .map(|revision| revision.id);
    if decided_revision.is_some() && current.as_deref() != decided_revision {
        return ApiError(StatusCode::CONFLICT, SUPERSEDED.into());
    }
    let state = s.store().get_review(id).ok().flatten().map(|r| r.state);
    ApiError(
        StatusCode::CONFLICT,
        format!(
            "this review is no longer awaiting a verdict ({})",
            state.as_deref().unwrap_or("gone")
        ),
    )
}

/// Resolve a standalone narrative report. This bypasses every code-review
/// publication and evidence path: acknowledgement is a durable receipt, not
/// an approval to run a brokered forge operation.
async fn decide_report_local(
    s: &AppState,
    id: &str,
    report: &crate::store::ReviewRow,
    b: VerdictBody,
) -> ApiResult<serde_json::Value> {
    if report.state == crate::store::reports::ACKNOWLEDGED {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "this report was already acknowledged",
        ));
    }
    if b.title.is_some() || b.body.is_some() || b.patch.is_some() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a report decision cannot alter or attach code; request changes with a note instead",
        ));
    }
    // A report has no code revision. A caller that names one is deciding
    // something other than this, and is told so rather than having the
    // precondition it sent quietly ignored.
    if b.revision_id.is_some() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a report has no code revision; name the content version it was read at instead",
        ));
    }
    let seen = b
        .head_sha
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .ok_or(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "a report decision must name the content version that was read",
        ))?;
    if seen != report.head_sha {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "this report was resubmitted while it was being decided; reload it and decide again",
        ));
    }
    let note = b
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty());
    let state = match b.verdict.as_str() {
        "acknowledge" => {
            if !s.store().acknowledge_report(id, note, seen)? {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "this report is no longer awaiting an acknowledgement",
                ));
            }
            crate::store::reports::ACKNOWLEDGED
        }
        "request_changes" => {
            let note = note.ok_or(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "requesting report changes needs a note saying what to change",
            ))?;
            if !s.store().request_report_changes(id, note, seen)? {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "this report is no longer awaiting a decision",
                ));
            }
            "revising"
        }
        other => {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("{other:?} is not a narrative report decision"),
            ))
        }
    };
    s.manager.publish_queue().await;
    Ok(json!({ "state": state }))
}

/// How far back `GET /api/external` looks for lanes.
const LANE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether this node answers harnesses outside the boundary, which channels
/// one could register with, which are stopped, and the lanes that called in
/// the last day. The CLI prints the line to register with; the interface
/// shows the same.
#[derive(Deserialize, Default)]
pub struct ExternalQuery {
    /// Also resolve each channel's forge identity. Asked for by `tracon
    /// external show`, not by the interface's polling, since it may ask the
    /// forge.
    #[serde(default)]
    pub identities: bool,
}

pub async fn external(
    State(s): State<AppState>,
    Query(q): Query<ExternalQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().channel_list()?;
    // Listed on their own rather than folded into `channels`, which callers
    // read as names: a stopped channel is still one a harness registers with.
    // A pause an older node left fences the same way.
    let stopped: Vec<String> = rows
        .iter()
        .filter(|c| !c.name.starts_with('@'))
        .filter(|c| {
            serde_json::from_str::<serde_json::Value>(&c.bindings_json)
                .is_ok_and(|b| b["external_stopped"] == true || b["external_paused"] == true)
        })
        .map(|c| c.name.clone())
        .collect();
    let channels: Vec<String> = if rows.is_empty() {
        DEFAULT_CHANNELS.iter().map(|c| c.to_string()).collect()
    } else {
        rows.into_iter()
            .filter(|c| !c.name.starts_with('@'))
            .filter(|c| {
                serde_json::from_str::<serde_json::Value>(&c.bindings_json)
                    .map(|b| b["archived"].is_null())
                    .unwrap_or(true)
            })
            .map(|c| c.name)
            .collect()
    };
    let mut lanes = Vec::new();
    for lane in s
        .store()
        .external_lanes(crate::store::now_ms() - LANE_WINDOW_MS)?
    {
        let running = s
            .manager
            .liveness()
            .running(&lane.channel, lane.lane.as_deref())
            .await;
        let mut row = json!(lane);
        row["running"] = json!(running);
        lanes.push(row);
    }
    // What a harness the operator runs should commit as on each channel, so
    // its work reads as theirs on the forge. The node launches nothing for
    // it, so this is offered, to apply as repository-local config.
    let mut identities = serde_json::Map::new();
    for channel in channels.iter().filter(|_| q.identities) {
        if let Some(identity) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            crate::forge::identity_for(&s.tools.broker, channel, &s.node_id, None),
        )
        .await
        .ok()
        .flatten()
        {
            identities.insert(channel.clone(), json!(identity));
        }
    }
    Ok(Json(json!({
        "enabled": s.cfg.external.enabled,
        "channels": channels,
        "lanes": lanes,
        "stopped": stopped,
        "identities": identities,
    })))
}

#[derive(Deserialize)]
pub struct ExternalEventsQuery {
    #[serde(default)]
    pub after: i64,
}

/// `GET /api/external/{channel}/events?after=<seq>`: the channel's external
/// log, oldest first, a page at a time.
pub async fn external_events(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    Query(q): Query<ExternalEventsQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let events = s.store().external_events_after(&channel, q.after, 500)?;
    Ok(Json(json!({ "events": events })))
}

/// `POST /api/external/{channel}/stop`: refuse every external harness on the
/// channel.
pub async fn external_stop(
    State(s): State<AppState>,
    Path(channel): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    s.manager.set_external_stopped(&channel, true).await?;
    Ok(Json(json!({ "channel": channel, "stopped": true })))
}

/// `POST /api/external/{channel}/start` (and, as before, `DELETE .../stop`):
/// allow external harnesses on the channel again. Stopping is ordinary;
/// reopening hands the node's tools back to a harness outside the boundary,
/// so it is an admin action.
pub async fn external_start(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    s.manager.set_external_stopped(&channel, false).await?;
    Ok(Json(json!({ "channel": channel, "stopped": false })))
}

/// `GET /api/remote`: whether this node admits agents through `[remote]`
/// gateways, each gateway with its door's URL for each channel it lists,
/// which channels have remote agents stopped, and the remote lanes that
/// called in the last day (or still have something open), by gateway.
pub async fn remote(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let remote = &s.cfg.remote;
    let stopped: Vec<String> = s
        .store()
        .channel_list()?
        .into_iter()
        .filter(|c| {
            serde_json::from_str::<serde_json::Value>(&c.bindings_json)
                .is_ok_and(|b| b["remote_stopped"] == true)
        })
        .map(|c| c.name)
        .collect();
    let gateways: Vec<serde_json::Value> = remote
        .gateways
        .iter()
        .map(|g| {
            json!({
                "name": g.name,
                "issuer": g.issuer,
                "audience": g.audience,
                "channels": g.channels,
                "subjects": g.subjects,
                "max_ttl_secs": g.max_ttl_secs,
                "doors": g.channels.iter().map(|c| json!({
                    "channel": c,
                    "url": format!("http://{}/mcp/remote/{c}", remote.listen),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let lanes: Vec<serde_json::Value> = s
        .store()
        .remote_lanes(crate::store::now_ms() - LANE_WINDOW_MS)?
        .into_iter()
        .map(|lane| {
            let (gateway, subject) = lane
                .lane
                .as_deref()
                .and_then(crate::remote::parse_lane)
                .map(|(g, s)| (g.to_string(), s.to_string()))
                .unwrap_or_default();
            let mut row = json!(lane);
            row["gateway"] = json!(gateway);
            row["subject"] = json!(subject);
            row
        })
        .collect();
    Ok(Json(json!({
        "enabled": remote.enabled,
        "listen": remote.listen.to_string(),
        "gateways": gateways,
        "lanes": lanes,
        "stopped": stopped,
    })))
}

/// `POST /api/remote/{channel}/stop`: refuse every remote agent on the
/// channel. External harnesses are left as they are.
pub async fn remote_stop(
    State(s): State<AppState>,
    Path(channel): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    s.manager.set_remote_stopped(&channel, true).await?;
    Ok(Json(json!({ "channel": channel, "stopped": true })))
}

/// `POST /api/remote/{channel}/start` (and `DELETE .../stop`): admit remote
/// agents on the channel again. As reopening external harnesses is, an
/// admin action.
pub async fn remote_start(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    s.manager.set_remote_stopped(&channel, false).await?;
    Ok(Json(json!({ "channel": channel, "stopped": false })))
}

/// The queue, ordered on the node: waiting-on-you first, oldest first within
/// it. The interface renders this order rather than deciding it.
pub async fn queue(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let waiting = s.store().open_permission_views()?;
    // Permission requests before reviews: requests expire, reviews do not.
    let reviews = s.store().open_reviews()?;
    // Bounded and filtered in SQL: the home shows what landed lately, not
    // every session the node has ever run.
    let (running, ended) = s.store().queue_sessions(20)?;
    let promotions = s.store().open_promotions()?;
    // Allowed calls that did not run, lately: an operator who allowed one
    // and left before it settled learns here that nothing (or not surely
    // anything) was sent.
    let failed: Vec<_> = s
        .store()
        .failed_allowed_approvals(crate::store::now_ms() - FAILED_ALLOWED_WINDOW_MS, 20)?
        .iter()
        .map(failed_allowed_view)
        .collect();
    Ok(Json(json!({
        "waiting": waiting, "reviews": reviews, "promotions": promotions, "running": running,
        "ended": ended, "failed": failed
    })))
}

/// How far back the home feed looks for allowed calls that did not run.
const FAILED_ALLOWED_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// An allowed call that did not run, as the home feed lists it.
fn failed_allowed_view(a: &crate::store::approvals::ApprovalRow) -> serde_json::Value {
    let stale = a.state == crate::store::approvals::FAILED
        && a.reason
            .as_deref()
            .is_some_and(|r| r.starts_with(crate::store::approvals::STALE_REASON));
    json!({
        "id": a.id, "tool": a.tool, "title": a.title, "channel": a.channel,
        "session_id": a.session_id, "state": a.state, "reason": a.reason,
        "stale": stale, "finished_ms": a.finished_ms,
    })
}

/// An answer picks one of the question's choices, says something in the
/// operator's own words, or both. `answer` is the older single-field form:
/// on a question with choices it is the choice, otherwise it is the text.
#[derive(Deserialize)]
pub struct OperatorAnswerBody {
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

pub async fn operator_questions(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(
        json!({ "questions": s.store().open_operator_questions()? }),
    ))
}

pub async fn answer_operator_question(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<OperatorAnswerBody>,
) -> ApiResult<Json<serde_json::Value>> {
    answer_question(&s, &id, b).await.map(Json)
}

/// Answer a question here, or on the node that asked it when it is a
/// peer's question mirrored here: that node records the answer and releases
/// its session, as it would for its own operator.
async fn answer_question(
    s: &AppState,
    id: &str,
    b: OperatorAnswerBody,
) -> ApiResult<serde_json::Value> {
    let question = s.store().operator_question(id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        "no such operator question".into(),
    ))?;
    // A session-less caller asked on its channel, which has no end.
    if let Some(session_id) = question.session_id.as_deref() {
        let origin = s.store().get_session(session_id)?.ok_or(ApiError(
            StatusCode::CONFLICT,
            "question origin session is unavailable".into(),
        ))?;
        if origin.harness_id != crate::session::external::HARNESS_ID
            && matches!(origin.state.as_str(), "closed" | "killed_budget" | "failed")
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this question's session ended; it remains inspectable but cannot be answered"
                    .into(),
            ));
        }
    }
    let choices: Vec<String> = serde_json::from_str(&question.choices_json).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored question choices are invalid".into(),
        )
    })?;
    let answer = operator_answer(&choices, b)?;
    if question.node_id != s.node_id {
        if question.state != "unanswered" {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this question was already answered or cancelled".into(),
            ));
        }
        let command = proto::frame::Command::AnswerQuestion {
            question_id: id.to_string(),
            choice: answer["choice"].as_str().map(str::to_string),
            text: answer["text"].as_str().map(str::to_string),
        };
        let timeout = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
        // An owner that is away takes the answer when it returns: the
        // question waits there for the operator, and the outbox keeps it.
        if let Some(mesh) = s
            .mesh
            .as_ref()
            .filter(|m| !m.peer_reachable(&question.node_id))
        {
            mesh.send_command(&question.node_id, command)
                .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            return Ok(json!({ "answered": true, "queued_for_owner": question.node_id }));
        }
        match peer_command(s, &question.node_id, command, timeout).await {
            Ok(_) => {}
            // The owner no longer has it waiting: the copy here closes now
            // rather than at the owner's next list.
            Err(ApiError(_, why)) if crate::mesh::forward::no_longer_waiting(&why) => {
                if s.store()
                    .cancel_mirrored_operator_question(id, &s.node_id)?
                {
                    crate::mcp::operator::publish_questions(s.store(), s.manager.bus());
                }
                let owner = s
                    .store()
                    .get_node(&question.node_id)?
                    .map(|n| n.name)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| question.node_id.clone());
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("no longer waiting on {owner}: {why}"),
                ));
            }
            Err(error) => return Err(error),
        }
        // The owner's next list says so too; this shows it answered now.
        if s.store()
            .answer_mirrored_operator_question(id, &s.node_id, &answer.to_string())?
        {
            if let Ok(waiting) = s.store().open_operator_questions() {
                s.manager
                    .bus()
                    .publish_untapped(crate::stream::Frame::Questions { waiting });
            }
        }
        return Ok(json!({ "answered": true }));
    }
    if s.store()
        .answer_operator_question(id, &answer.to_string())?
        .is_none()
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this question was already answered or cancelled".into(),
        ));
    }
    crate::mcp::operator::publish_questions(s.store(), s.manager.bus());
    // A session held on this question takes the answer as its next prompt.
    if let Some(session_id) = question.session_id.as_deref() {
        s.manager.wait_moved(session_id).await;
    }
    Ok(json!({ "answered": true }))
}

/// The stored answer: `{choice, text}`, each present only when given, and
/// at least one of them. A choice must be one the question offered.
fn operator_answer(choices: &[String], b: OperatorAnswerBody) -> ApiResult<serde_json::Value> {
    fn given(v: Option<String>) -> Option<String> {
        v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }
    let (choice, text) = match b.answer {
        Some(_) if b.choice.is_some() || b.text.is_some() => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "send `answer`, or `choice` and `text`, not both".into(),
            ))
        }
        Some(answer) if choices.is_empty() => (None, given(Some(answer))),
        Some(answer) => (given(Some(answer)), None),
        None => (given(b.choice), given(b.text)),
    };
    if choice.is_none() && text.is_none() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "an answer needs a choice or some text".into(),
        ));
    }
    if text.as_ref().is_some_and(|t| t.len() > 8 * 1024) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "answer text must be at most 8192 bytes".into(),
        ));
    }
    let mut answer = serde_json::Map::new();
    if let Some(choice) = choice {
        if !choices.contains(&choice) {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "answer must select one offered choice".into(),
            ));
        }
        answer.insert("choice".into(), choice.into());
    }
    if let Some(text) = text {
        answer.insert("text".into(), text.into());
    }
    Ok(serde_json::Value::Object(answer))
}

pub async fn cancel_operator_question(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    // Withdrawing is the asking node's to do: a mirror that cancelled its
    // copy would show nothing waiting while the agent there still waits.
    if s.store()
        .operator_question(&id)?
        .is_some_and(|question| question.node_id != s.node_id)
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this question was asked on another node; withdraw it there".into(),
        ));
    }
    if !s.store().cancel_operator_question(&id)? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this question was already answered or cancelled".into(),
        ));
    }
    if let Some(session_id) = s
        .store()
        .operator_question(&id)?
        .and_then(|question| question.session_id)
    {
        s.manager.wait_moved(&session_id).await;
    }
    crate::mcp::operator::publish_questions(s.store(), s.manager.bus());
    Ok(Json(json!({ "cancelled": true })))
}

pub async fn operator_notification(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(json!({
        "notification_id": id,
        "attempts": s.store().notification_attempts(&id)?,
        "receipt": "device push-service attempts and peer acknowledgements only; human receipt is unknown",
    })))
}

pub async fn operator_notifications(
    State(s): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let notifications = s.store().operator_notifications()?;
    let rows: Vec<_> = notifications
        .into_iter()
        .map(|notification| {
            let attempts = s.store().notification_attempts(&notification.id).unwrap_or_default();
            json!({ "notification_id": notification.id, "expires_ms": notification.expires_ms, "attempts": attempts })
        })
        .collect();
    Ok(Json(json!({
        "notifications": rows,
        "receipt": "device push-service attempts and peer acknowledgements only; human receipt is unknown",
    })))
}

pub async fn operator_issues(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(json!({ "issues": s.store().issue_drafts(false)? })))
}

pub async fn operator_issue(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let issue = s.store().issue_draft(&id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        "no such issue draft".into(),
    ))?;
    Ok(Json(json!({ "issue": issue })))
}

/// An issue can leave only through the node-side broker, targeting tracon's
/// repository. The row is claimed before spawning `gh`, so double-clicks and
/// concurrent clients cannot publish two copies.
#[derive(Deserialize)]
pub struct ReconcileIssueBody {
    /// The operator has searched cosmicspork/tracon for this draft's marker
    /// and confirmed no issue was created. This is never inferred.
    pub confirmed_absent: bool,
}

pub async fn reconcile_operator_issue(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReconcileIssueBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if !body.confirmed_absent {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirm the draft marker is absent before retrying".into(),
        ));
    }
    if !s.store().retry_uncertain_issue_publication(&id)? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "only an uncertain issue draft can be reconciled".into(),
        ));
    }
    Ok(Json(json!({ "reconciled": true, "state": "draft" })))
}

#[derive(Deserialize)]
pub struct DiscardIssueBody {
    #[serde(default)]
    pub reason: Option<String>,
}

pub async fn discard_operator_issue(
    State(s): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<DiscardIssueBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let reason = body
        .and_then(|Json(b)| b.reason)
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    if reason.as_ref().is_some_and(|r| r.chars().count() > 2000) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the reason is limited to 2000 characters".into(),
        ));
    }
    if s.store().issue_draft(&id)?.is_none() {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "no such issue draft".into(),
        ));
    }
    if !s.store().discard_issue_draft(&id, reason.as_deref())? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "only an unpublished draft can be discarded".into(),
        ));
    }
    Ok(Json(
        json!({ "discarded": true, "state": "discarded", "reason": reason }),
    ))
}

pub async fn publish_operator_issue(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let issue = s.store().issue_draft(&id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        "no such issue draft".into(),
    ))?;
    // Checked before the draft is marked as publishing, so a channel with no
    // GitHub credential leaves it a draft rather than a failed publication.
    s.tools
        .broker
        .read()
        .unwrap()
        .env_for("gh", &issue.channel, &s.node_id)
        .map_err(|e| ApiError(StatusCode::CONFLICT, e.to_string()))?;
    let attachments: serde_json::Value =
        serde_json::from_str(&issue.attachments_json).map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "stored issue attachments are invalid".into(),
            )
        })?;
    let body = crate::mcp::operator::published_issue_body(&issue.body, &attachments, &issue.id);
    if !s.store().begin_issue_publication(&id)? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "this issue was already authorized or is no longer a draft".into(),
        ));
    }
    // The same code `issue_create` runs, with the channel's credential.
    let ctx = crate::mcp::CallContext {
        caller: crate::mcp::Caller::Operator {
            lane: "report_issue".into(),
        },
        channel: issue.channel.clone(),
        node_id: s.node_id.clone(),
    };
    use crate::mcp::issues::{publish_report, Publication};
    match publish_report(
        &s.tools.broker,
        &s.tools.http,
        &ctx,
        crate::mcp::operator::REPORT_REPOSITORY,
        &issue.title,
        &body,
    )
    .await
    {
        Publication::Created(made) => {
            let url = made["url"].as_str().unwrap_or_default().to_string();
            s.store().finish_issue_publication(&id, &url)?;
            Ok(Json(json!({ "published": true, "url": url })))
        }
        // Nothing reached GitHub: the draft stays a draft the operator can
        // publish again, not an uncertain one.
        Publication::Refused(err) => {
            s.store().fail_issue_publication(&id, &err)?;
            Err(ApiError(StatusCode::BAD_GATEWAY, err))
        }
        Publication::Uncertain(err) => {
            s.store().mark_issue_publication_uncertain(
                &id,
                &format!("publication dispatch outcome unknown: {err}; reconcile draft marker before retrying"),
            )?;
            Err(ApiError(StatusCode::BAD_GATEWAY, err))
        }
    }
}
// ---- promotions ----

pub async fn get_promotion(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let p = s
        .store()
        .promotion_get(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such batch".into()))?;
    let mut items: serde_json::Value = serde_json::from_str(&p.items_json).unwrap_or(json!([]));
    // A correction is shown beside the memory it would replace, as that
    // memory reads now, so the operator decides the pair rather than one half.
    for item in items.as_array_mut().into_iter().flatten() {
        let Some(old) = item["supersedes"].as_str().map(str::to_string) else {
            continue;
        };
        if let Some(m) = s.store().memory_get(&old)?.filter(|m| m.deleted == 0) {
            item["replaces"] = json!({ "id": m.id, "kind": m.kind, "scope": m.scope, "scope_ref": m.scope_ref, "body": m.body, "state": m.state });
        }
    }
    let verdicts: serde_json::Value = p
        .verdicts_json
        .as_deref()
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or(json!({}));
    Ok(Json(
        json!({ "promotion": p, "items": items, "verdicts": verdicts }),
    ))
}

#[derive(Deserialize)]
pub struct PromotionVerdicts {
    /// `memory_id → "promote" | "reject"` (legacy), or
    /// `memory_id → {"verdict": "promote" | "reject", "body": "edited text"}`
    /// to carry an edited body alongside a promoted item's verdict.
    pub verdicts: serde_json::Map<String, serde_json::Value>,
}

pub async fn decide_promotion(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PromotionVerdicts>,
) -> ApiResult<Json<serde_json::Value>> {
    let done =
        crate::corpus::promote::decide(s.store(), s.manager.bus(), &s.node_id, &id, &body.verdicts)
            .map_err(|e| ApiError(StatusCode::CONFLICT, e))?;
    if !done {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "no open batch by that id".into(),
        ));
    }
    let p = s.store().promotion_get(&id)?;
    Ok(Json(
        json!({ "state": p.map(|p| p.state).unwrap_or_default() }),
    ))
}

/// `POST /api/promotions/batch`: build the batches now rather than tonight.
pub async fn batch_promotions(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let ids = crate::corpus::promote::batch_now(s.store(), s.manager.bus(), &s.node_id, 0);
    Ok(Json(json!({ "created": ids })))
}

// ---- corpus: documents, memories, recall ----

#[derive(Deserialize, Default)]
pub struct DocQuery {
    pub channel: Option<String>,
    pub q: Option<String>,
    pub kind: Option<String>,
    /// Include archived documents in the list. Search leaves them out.
    #[serde(default)]
    pub archived: bool,
}

/// `POST /api/docs/reindex`: throw this node's vector index away and build it
/// again from the corpus it holds.
///
/// Vectors are derived data — node-local, unreplicated, and reconstructible
/// from the documents and memories alone — so this is the whole of their
/// backup story. It runs inline rather than in the background because the
/// operator asking for it is waiting to hear whether the embedding endpoint
/// answered.
pub async fn reindex_docs(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let done = crate::embed::rebuild(&s.manager.embedder())
        .await
        .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error.to_string()))?;
    Ok(Json(json!({
        "records": done.records,
        "chunks": done.chunks,
        "model": s.cfg.embed.model,
        "dim": s.cfg.embed.dim,
        // Each model in use: a channel may be on one of its own.
        "models": done.models.iter()
            .map(|(model, dim)| json!({ "model": model, "dim": dim }))
            .collect::<Vec<_>>(),
    })))
}

/// `GET /api/docs?channel=&q=&kind=&archived=`: the list (no bodies), or
/// search hits.
pub async fn list_docs(
    State(s): State<AppState>,
    Query(q): Query<DocQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(text) = q.q.as_deref().filter(|t| !t.trim().is_empty()) {
        let near = s
            .manager
            .embedder()
            .neighbours(q.channel.as_deref(), text, 50)
            .await;
        let live = s.cfg.live();
        let kind = q.kind.as_deref().map(|kind| crate::mcp::docs::KindFilter {
            kinds: &live.docs.kind,
            kind,
        });
        let hits = s
            .store()
            .doc_search_hybrid(q.channel.as_deref(), kind, text, 50, &near.hits)?;
        return Ok(Json(json!({ "hits": hits, "text_only": near.degraded })));
    }
    let docs = s.store().doc_list(q.channel.as_deref())?;
    let live = s.cfg.live();
    let docs: Vec<_> = docs
        .into_iter()
        .map(|d| classified(&live.docs.kind, d))
        .filter(|d| q.kind.as_deref().is_none_or(|k| k == d.kind))
        .filter(|d| q.archived || d.archived == 0)
        .collect();
    Ok(Json(json!({ "docs": docs })))
}

/// `GET /api/docs/kinds`: every kind a document is filed under, configured
/// and reserved, then `other`, in the order the Documents screen shows them.
/// The one list the interface and the CLI classify and group by.
pub async fn doc_kinds(State(s): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({ "kinds": crate::mcp::docs::kind_list(&s.cfg.live().docs.kind) }))
}

/// A document as it reads now: its kind from its slug and the configured
/// kinds, not the one stored when it was written, so a kind renamed or
/// removed applies to every document already there.
fn classified(
    kinds: &[crate::config::DocKind],
    mut doc: crate::store::DocumentRow,
) -> crate::store::DocumentRow {
    doc.kind = crate::mcp::docs::kind_of(kinds, &doc.slug).to_string();
    doc
}

pub async fn get_doc(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
) -> ApiResult<Json<serde_json::Value>> {
    let doc = s.store().doc_get(&channel, &slug)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no document {slug} on {channel}"),
    ))?;
    let doc = classified(&s.cfg.live().docs.kind, doc);
    let mut value = json!(doc);
    if doc.format == "html" {
        value["bundle_files"] = json!(s.store().html_bundle_metadata(&doc)?);
    }
    Ok(Json(value))
}

pub async fn preview_doc(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Response {
    let document = match s.store().doc_get(&channel, &slug) {
        Ok(Some(document)) => document,
        Ok(None) => {
            return ApiError(
                StatusCode::NOT_FOUND,
                format!("no document {slug} on {channel}"),
            )
            .into_response();
        }
        Err(error) => return ApiError::from(error).into_response(),
    };
    if document.format != "html" {
        return ApiError(StatusCode::CONFLICT, "document is not HTML".into()).into_response();
    }
    let forwarded_https = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("https"))
        || headers
            .get("forwarded")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .any(|part| part.trim().eq_ignore_ascii_case("proto=https"))
            });
    if forwarded_https && s.cfg.docs.preview_url.is_none() {
        return ApiError(
            StatusCode::CONFLICT,
            "docs.preview_url must name a separate HTTPS preview origin when the operator UI uses HTTPS"
                .into(),
        )
        .into_response();
    }
    let Some(entry_path) = document.entry_path.as_deref() else {
        return ApiError(
            StatusCode::CONFLICT,
            "HTML document has no entry path".into(),
        )
        .into_response();
    };
    let (token, expires_ms) = s.manager.previews().mint(super::preview::PreviewBinding {
        channel,
        document_id: document.id,
        document_hash: document.hash,
    });
    let mut url = match url::Url::parse(
        &s.cfg
            .docs
            .preview_origin()
            .expect("validated preview origin"),
    ) {
        Ok(url) => url,
        Err(error) => {
            return ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    {
        let mut segments = url.path_segments_mut().expect("HTTP(S) origin");
        segments.clear();
        segments.push("p");
        segments.push(&token);
        for segment in entry_path.split('/') {
            segments.push(segment);
        }
    }
    Json(json!({ "url": url.as_str(), "expires_ms": expires_ms })).into_response()
}

pub async fn download_doc(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
) -> Response {
    use std::io::{Cursor, Write};

    let document = match s.store().doc_get(&channel, &slug) {
        Ok(Some(document)) => document,
        Ok(None) => {
            return ApiError(
                StatusCode::NOT_FOUND,
                format!("no document {slug} on {channel}"),
            )
            .into_response();
        }
        Err(error) => return ApiError::from(error).into_response(),
    };
    if document.format != "html" {
        return ApiError(
            StatusCode::CONFLICT,
            "original downloads are available for HTML documents only".into(),
        )
        .into_response();
    }
    let files = match s.store().read_html_bundle(&document) {
        Ok(files) => files,
        Err(crate::store::HtmlReadError::Corrupt(error)) => {
            return ApiError(StatusCode::CONFLICT, error).into_response();
        }
        Err(crate::store::HtmlReadError::Sqlite(error)) => {
            return ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    let source_name = document.source_name.as_deref().unwrap_or("document");
    let (bytes, media_type, filename) = if files.len() == 1 {
        (
            files.into_iter().next().expect("one file").bytes,
            "application/octet-stream",
            safe_download_name(source_name),
        )
    } else {
        let mut output = Cursor::new(Vec::new());
        let zip_result = (|| -> Result<(), zip::result::ZipError> {
            let mut archive = zip::ZipWriter::new(&mut output);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o644);
            for file in files {
                archive.start_file(file.path, options)?;
                archive.write_all(&file.bytes)?;
            }
            archive.finish()?;
            Ok(())
        })();
        if let Err(error) = zip_result {
            return ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
        let mut name = safe_download_name(source_name);
        if !name.to_ascii_lowercase().ends_with(".zip") {
            name.push_str(".zip");
        }
        (output.into_inner(), "application/zip", name)
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, media_type)
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|error| {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        })
}

fn safe_download_name(source_name: &str) -> String {
    let safe: String = source_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        "document".into()
    } else {
        safe
    }
}

/// Import one exact HTML file or relative-path bundle under an explicit
/// optimistic-concurrency precondition.
pub async fn import_html(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    mut multipart: Multipart,
) -> Response {
    use crate::corpus::html::{
        HtmlBundleError, HtmlFile, MAX_BUNDLE_BYTES, MAX_FILES, MAX_FILE_BYTES,
    };
    use crate::store::HtmlWriteError;

    if !crate::mcp::docs::valid_slug(&slug) {
        return ApiError(
            StatusCode::BAD_REQUEST,
            format!("slug {slug:?} is not usable"),
        )
        .into_response();
    }
    let if_match = headers
        .get("if-match")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim_matches('"').to_string());
    let create_only = headers
        .get("if-none-match")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "*");
    if if_match.is_some() == create_only {
        return ApiError(
            StatusCode::BAD_REQUEST,
            "HTML import requires either If-None-Match: * or If-Match: <current hash>".into(),
        )
        .into_response();
    }

    let mut source_name = None;
    let mut entry_path = None;
    let mut files = Vec::new();
    let mut total_bytes = 0usize;
    let mut saw_file = false;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => {
                return ApiError(StatusCode::BAD_REQUEST, error.to_string()).into_response();
            }
        };
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "source_name" if !saw_file && source_name.is_none() => {
                match multipart_text(field, 1024).await {
                    Ok(value) => source_name = Some(value),
                    Err(error) => return error.into_response(),
                }
            }
            "entry_path" if !saw_file && source_name.is_some() && entry_path.is_none() => {
                match multipart_text(field, 1024).await {
                    Ok(value) => entry_path = Some(value),
                    Err(error) => return error.into_response(),
                }
            }
            "files" if source_name.is_some() && entry_path.is_some() => {
                saw_file = true;
                if files.len() == MAX_FILES {
                    return ApiError(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        HtmlBundleError::TooManyFiles.to_string(),
                    )
                    .into_response();
                }
                let Some(path) = field.file_name().map(str::to_string) else {
                    return ApiError(
                        StatusCode::BAD_REQUEST,
                        "each files field requires a relative-path filename".into(),
                    )
                    .into_response();
                };
                let mut field = field;
                let mut bytes = Vec::new();
                loop {
                    match field.chunk().await {
                        Ok(Some(chunk)) => {
                            if bytes.len() + chunk.len() > MAX_FILE_BYTES
                                || total_bytes + chunk.len() > MAX_BUNDLE_BYTES
                            {
                                return ApiError(
                                    StatusCode::PAYLOAD_TOO_LARGE,
                                    "HTML bundle exceeds its size limit".into(),
                                )
                                .into_response();
                            }
                            total_bytes += chunk.len();
                            bytes.extend_from_slice(&chunk);
                        }
                        Ok(None) => break,
                        Err(error) => {
                            return ApiError(StatusCode::BAD_REQUEST, error.to_string())
                                .into_response();
                        }
                    }
                }
                files.push(HtmlFile { path, bytes });
            }
            _ => {
                return ApiError(
                    StatusCode::BAD_REQUEST,
                    "multipart fields must be source_name, entry_path, then repeated files".into(),
                )
                .into_response();
            }
        }
    }

    let (Some(source_name), Some(entry_path)) = (source_name, entry_path) else {
        return ApiError(
            StatusCode::BAD_REQUEST,
            "source_name and entry_path are required".into(),
        )
        .into_response();
    };
    match s.store().write_html_document_change(
        &s.cfg.live().docs.kind,
        &s.node_id,
        &channel,
        &slug,
        &source_name,
        &entry_path,
        files,
        if_match.as_deref(),
        create_only,
        None,
        None,
    ) {
        Ok((doc, changes)) => {
            for change in changes {
                s.manager.bus().publish(crate::stream::Frame::Changes {
                    channel: channel.clone(),
                    changes: vec![change],
                });
            }
            Json(json!(doc)).into_response()
        }
        Err(HtmlWriteError::Conflict { hash, body }) => (
            StatusCode::PRECONDITION_FAILED,
            Json(json!({
                "error": { "message": "the document changed since it was read" },
                "hash": hash,
                "body": body,
            })),
        )
            .into_response(),
        Err(HtmlWriteError::Bundle(error)) => {
            let status = match error {
                HtmlBundleError::TooManyFiles
                | HtmlBundleError::FileTooLarge(_)
                | HtmlBundleError::BundleTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::BAD_REQUEST,
            };
            ApiError(status, error.to_string()).into_response()
        }
        Err(HtmlWriteError::InvalidSourceName) => {
            ApiError(StatusCode::BAD_REQUEST, "source name is invalid".into()).into_response()
        }
        Err(HtmlWriteError::Sqlite(error)) => {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
        Err(HtmlWriteError::Sync(error)) => {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn multipart_text(
    mut field: axum::extract::multipart::Field<'_>,
    max_bytes: usize,
) -> ApiResult<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?
    {
        if bytes.len() + chunk.len() > max_bytes {
            return Err(ApiError(
                StatusCode::PAYLOAD_TOO_LARGE,
                "multipart text field is too large".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "multipart text must be UTF-8".into(),
        )
    })
}

#[derive(Deserialize)]
pub struct PutDoc {
    #[serde(default)]
    pub body: Option<String>,
    /// Archive or restore it with this write; absent keeps it as it was.
    #[serde(default)]
    pub archived: Option<bool>,
    /// Pin or unpin it with this write; absent keeps it as it was.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// `markdown` (when absent) or `html`: what `body` is. Writing the other
    /// format converts the document in place; HTML is a single-file bundle.
    #[serde(default)]
    pub format: Option<String>,
}

/// `PUT /api/docs/{channel}/{slug}` with `If-Match: <hash>` to refuse
/// overwriting an edit not yet seen; a conflict returns 412 with the current
/// hash and body, the editor contract the corpus inherited. A body is written
/// in `format`, converting the document when it was the other one. A
/// document's archived or pinned flag can also change without one, in either
/// format, leaving its body and hash as they were (`tracon doc archive`, and
/// the store path `doc_archive` takes).
pub async fn put_doc(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    Json(body): Json<PutDoc>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let if_match = headers
        .get("if-match")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim_matches('"').to_string());
    let create_only = headers
        .get("if-none-match")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "*");
    if if_match.is_some() && create_only {
        return ApiError(
            StatusCode::BAD_REQUEST,
            "if-match and if-none-match cannot be combined".into(),
        )
        .into_response();
    }
    let existing = match s.store().doc_get(&channel, &slug) {
        Ok(document) => document,
        Err(error) => return ApiError::from(error).into_response(),
    };
    if let (None, Some(document)) = (body.body.as_deref(), existing) {
        if body.archived.is_none() && body.pinned.is_none() {
            return ApiError(
                StatusCode::BAD_REQUEST,
                "body, archived or pinned is required".into(),
            )
            .into_response();
        }
        if create_only {
            return document_conflict_response(document.hash, document.body);
        }
        let mut last_row = None;
        let mut changes = Vec::new();
        if let Some(archived) = body.archived {
            match s.store().set_document_archived_change(
                &s.node_id,
                &channel,
                &slug,
                archived,
                if_match.as_deref(),
            ) {
                Ok(crate::store::DocumentWrite::Written { row, changes: made }) => {
                    last_row = Some(*row);
                    changes.extend(made);
                }
                Ok(crate::store::DocumentWrite::Conflict { hash, body }) => {
                    return document_conflict_response(hash, body);
                }
                Err(error) => return ApiError::from(error).into_response(),
            }
        }
        if let Some(pinned) = body.pinned {
            match s.store().set_document_pinned_change(
                &s.node_id,
                &channel,
                &slug,
                pinned,
                if_match.as_deref(),
            ) {
                Ok(crate::store::DocumentWrite::Written { row, changes: made }) => {
                    last_row = Some(*row);
                    changes.extend(made);
                }
                Ok(crate::store::DocumentWrite::Conflict { hash, body }) => {
                    return document_conflict_response(hash, body);
                }
                Err(error) => return ApiError::from(error).into_response(),
            }
        }
        let row = last_row.expect("archived or pinned checked above");
        s.manager
            .bus()
            .publish(crate::stream::Frame::Changes { channel, changes });
        return Json(json!(row)).into_response();
    }
    let Some(text) = body.body.as_deref() else {
        if body.archived.is_some() || body.pinned.is_some() {
            return ApiError(
                StatusCode::NOT_FOUND,
                format!("no document {slug} on channel {channel}"),
            )
            .into_response();
        }
        return ApiError(
            StatusCode::BAD_REQUEST,
            "body is required for a new document".into(),
        )
        .into_response();
    };
    use crate::corpus::html::HtmlBundleError;
    use crate::mcp::docs::{Format, WriteError};
    let format = match Format::parse(body.format.as_deref()) {
        Ok(format) => format,
        Err(error) => return ApiError(StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    match crate::mcp::docs::write_document_as(
        s.store(),
        s.manager.bus(),
        &s.cfg.live().docs.kind,
        &s.node_id,
        &channel,
        &slug,
        format,
        text,
        if_match.as_deref(),
        create_only,
        body.archived,
        body.pinned,
    ) {
        Ok(doc) => Json(json!(doc)).into_response(),
        Err(WriteError::Conflict { hash, body }) => document_conflict_response(hash, body),
        Err(WriteError::Slug(m)) => {
            ApiError(StatusCode::BAD_REQUEST, format!("slug {m:?} is not usable")).into_response()
        }
        Err(error @ WriteError::Format(_)) => {
            ApiError(StatusCode::BAD_REQUEST, error.to_string()).into_response()
        }
        Err(WriteError::Html(error)) => {
            let status = match error {
                HtmlBundleError::TooManyFiles
                | HtmlBundleError::FileTooLarge(_)
                | HtmlBundleError::BundleTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::BAD_REQUEST,
            };
            ApiError(status, error.to_string()).into_response()
        }
        Err(WriteError::Store(e)) => ApiError::from(e).into_response(),
    }
}

fn document_conflict_response(hash: String, body: String) -> Response {
    (
        StatusCode::PRECONDITION_FAILED,
        Json(json!({
            "error": { "message": "the document changed since it was read" },
            "hash": hash,
            "body": body,
        })),
    )
        .into_response()
}

/// `DELETE /api/docs/{channel}/{slug}`, with `If-Match: <hash>` to refuse
/// removing an edit not yet seen.
pub async fn delete_doc(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Response {
    let if_match = headers
        .get("if-match")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim_matches('"').to_string());
    match crate::mcp::docs::delete_document(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        &channel,
        &slug,
        if_match.as_deref(),
    ) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => ApiError(
            StatusCode::NOT_FOUND,
            format!("no document {slug} on {channel}"),
        )
        .into_response(),
        Err(crate::mcp::docs::WriteError::Conflict { hash, body }) => {
            document_conflict_response(hash, body)
        }
        Err(crate::mcp::docs::WriteError::Store(e)) => ApiError::from(e).into_response(),
        Err(error) => ApiError(StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

// ---- work ledger ----

#[derive(Deserialize, Default)]
pub struct WorkQuery {
    pub channel: Option<String>,
    /// A project's id, or `none` for items that belong to no project.
    pub project_id: Option<String>,
    /// `ready`, `blocked`, `in_session`, `published` (open, its change
    /// published and not merged), `open` (all but closed), or
    /// `closed`; default all.
    pub state: Option<String>,
    /// Words every item must contain (`corpus::work::matches`).
    pub q: Option<String>,
}

/// `GET /api/work?channel=&project_id=&state=&q=`: the ledger with derived
/// readiness, in the deterministic order every node agrees on.
pub async fn list_work(
    State(s): State<AppState>,
    Query(q): Query<WorkQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let channel = q.channel.clone().ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "channel is required".into(),
    ))?;
    let items = crate::corpus::work::select(
        s.store(),
        &channel,
        q.project_id.as_deref(),
        q.state.as_deref(),
        q.q.as_deref(),
    )?;
    Ok(Json(json!({ "items": items })))
}

/// `GET /api/work/export`: every item of every channel this node holds, for
/// `tracon work export`.
pub async fn export_work(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(json!({ "items": s.store().work_export()? })))
}

/// `GET /api/projects?channel=`: the projects this node knows on a channel,
/// each with how many items belong to it, open and in all.
pub async fn list_projects(
    State(s): State<AppState>,
    Query(q): Query<WorkQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    use tracon_sync::work::Readiness;
    let channel = q.channel.clone().ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "channel is required".into(),
    ))?;
    let items = s.store().work_status(&channel, None)?;
    let count = |id: Option<&str>| {
        let mine = items.iter().filter(|v| v.item.project_id.as_deref() == id);
        let total = mine.clone().count();
        let open = mine.filter(|v| v.readiness != Readiness::Closed).count();
        (open, total)
    };
    let projects: Vec<_> = s
        .store()
        .project_list(&channel)?
        .into_iter()
        .map(|p| {
            let (open, total) = count(Some(&p.id));
            json!({ "id": p.id, "name": p.name, "remote_url": p.remote_url, "open": open, "total": total })
        })
        .collect();
    let (open, total) = count(None);
    Ok(Json(json!({
        "projects": projects,
        "none": { "open": open, "total": total },
    })))
}

/// `GET /api/work/ready?channel=&project_id=`: what a session may pick.
pub async fn ready_work(
    State(s): State<AppState>,
    Query(q): Query<WorkQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let channel = q.channel.clone().ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "channel is required".into(),
    ))?;
    let items = s.store().work_ready(&channel, q.project_id.as_deref())?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Deserialize)]
pub struct NewWorkBody {
    pub channel: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub deps: Vec<String>,
    /// Unset: `[work] default_priority`.
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub discovered_from: Option<String>,
}

pub async fn add_work(
    State(s): State<AppState>,
    Json(w): Json<NewWorkBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let item = crate::corpus::work::create(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        crate::corpus::work::NewWork {
            channel: w.channel,
            project_id: w.project_id,
            title: w.title,
            body: w.body,
            deps: w.deps,
            priority: w.priority.unwrap_or(s.cfg.live().work.default_priority),
            discovered_from: w.discovered_from,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .map_err(work_err)?;
    Ok(Json(json!(item)))
}

pub async fn get_work(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let item = s
        .store()
        .work_get(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let view = s
        .store()
        .work_status(&item.channel, None)?
        .into_iter()
        .find(|v| v.item.id == id);
    let sessions = s.store().sessions_of_work_item(&id)?;
    let discovered: Vec<_> = s
        .store()
        .work_list(&item.channel, None)?
        .into_iter()
        .filter(|w| w.discovered_from.as_deref() == Some(id.as_str()))
        .map(|w| json!({ "id": w.id, "title": w.title, "state": w.state }))
        .collect();
    Ok(Json(json!({
        "item": view,
        "sessions": sessions,
        "discovered": discovered,
    })))
}

/// `PUT /api/work/{id}` with any of title, body, deps, priority, state.
pub async fn put_work(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<crate::corpus::work::Patch>,
) -> ApiResult<Json<serde_json::Value>> {
    let closing = patch.state.as_deref() == Some(tracon_sync::work::CLOSED);
    let holder = if closing {
        s.store().session_holding(&id)?
    } else {
        None
    };
    let item = crate::corpus::work::update(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        &id,
        patch,
        holder.as_ref().map(|h| h.id.as_str()),
    )
    .map_err(work_err)?;
    if let Some(h) = holder {
        s.manager
            .item_closed(&h.id, "closed by the operator", false)
            .await;
    }
    Ok(Json(json!(item)))
}

pub async fn delete_work(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let removed = crate::corpus::work::remove(s.store(), s.manager.bus(), &s.node_id, &id)
        .map_err(work_err)?;
    if !removed {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no task {id}")));
    }
    Ok(Json(json!({ "ok": true })))
}

pub(super) fn work_err(e: crate::corpus::work::WorkError) -> ApiError {
    use crate::corpus::work::WorkError::*;
    match e {
        Title => ApiError(StatusCode::BAD_REQUEST, e.to_string()),
        Refused(_) => ApiError(StatusCode::CONFLICT, e.to_string()),
        Missing(_) => ApiError(StatusCode::NOT_FOUND, e.to_string()),
        Store(e) => ApiError::from(e),
    }
}

#[derive(Deserialize, Default)]
pub struct MemoryQuery {
    pub channel: Option<String>,
    pub state: Option<String>,
    pub q: Option<String>,
    pub project_id: Option<String>,
}

/// `GET /api/memories?channel=&state=` lists; with `q=` it recalls.
pub async fn list_memories(
    State(s): State<AppState>,
    Query(q): Query<MemoryQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let channel = q.channel.clone().ok_or(ApiError(
        StatusCode::BAD_REQUEST,
        "channel is required".into(),
    ))?;
    if let Some(text) = q.q.as_deref().filter(|t| !t.trim().is_empty()) {
        let near = s
            .manager
            .embedder()
            .neighbours(Some(&channel), text, 20)
            .await;
        let hits = s.store().recall_hybrid(
            &channel,
            text,
            q.project_id.as_deref(),
            None,
            None,
            20,
            &near.hits,
        )?;
        return Ok(Json(json!({ "hits": hits, "text_only": near.degraded })));
    }
    let rows = s.store().memory_list(&channel, q.state.as_deref(), 200)?;
    Ok(Json(json!({ "memories": rows })))
}

#[derive(Deserialize)]
pub struct NewMemory {
    pub channel: String,
    /// `directive` is the operator's kind; anything else is allowed too.
    #[serde(default = "directive")]
    pub kind: String,
    #[serde(default = "global")]
    pub scope: String,
    #[serde(default)]
    pub scope_ref: Option<String>,
    pub body: String,
    /// `active` unless the operator wants it to wait for a batch (`candidate`).
    #[serde(default = "active")]
    pub state: String,
    #[serde(default = "one")]
    pub confidence: f64,
}
fn active() -> String {
    "active".into()
}
fn one() -> f64 {
    1.0
}
fn directive() -> String {
    "directive".into()
}
fn global() -> String {
    "global".into()
}

/// `POST /api/memories`: the operator writes a memory, a directive by default.
pub async fn add_memory(
    State(s): State<AppState>,
    Json(m): Json<NewMemory>,
) -> ApiResult<Json<serde_json::Value>> {
    if m.body.trim().is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "body is required".into()));
    }
    let id = crate::corpus::new_id();
    let now = crate::store::now_ms();
    crate::corpus::write(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        &m.channel,
        "memory",
        tracon_sync::ChangeOp::Upsert,
        &id,
        json!({
            "channel": m.channel, "scope": m.scope, "scope_ref": m.scope_ref, "kind": m.kind, "body": m.body.trim(),
            "source_session": null, "source_node": s.node_id, "confidence": m.confidence, "state": m.state,
            "created_ms": now, "updated_ms": now,
        }),
    )?;
    Ok(Json(json!({ "id": id })))
}

pub async fn delete_memory(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let row = s
        .store()
        .memory_get(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such memory".into()))?;
    crate::corpus::write(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        &row.channel,
        "memory",
        tracon_sync::ChangeOp::Delete,
        &id,
        serde_json::Value::Null,
    )?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PatchMemory {
    pub body: String,
}

/// `PATCH /api/memories/{id}`: edit an existing memory's body in place.
/// Narrow by design — kind, scope, confidence, and state are unaffected;
/// retiring or changing a memory's lifecycle goes through the other routes.
pub async fn edit_memory(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(m): Json<PatchMemory>,
) -> ApiResult<Json<serde_json::Value>> {
    if m.body.trim().is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "body is required".into()));
    }
    let row = s
        .store()
        .memory_get(&id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such memory".into()))?;
    let change_row = row.with_body(m.body.trim(), crate::store::now_ms());
    crate::corpus::write(
        s.store(),
        s.manager.bus(),
        &s.node_id,
        &row.channel,
        "memory",
        tracon_sync::ChangeOp::Upsert,
        &id,
        change_row,
    )?;
    Ok(Json(json!({ "ok": true })))
}

// ---- providers ----

fn providers_of(s: &AppState) -> ApiResult<Arc<crate::providers::Providers>> {
    s.manager.providers().cloned().ok_or(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "providers are not available on this node".into(),
    ))
}

fn provider_err(e: crate::providers::ProviderError) -> ApiError {
    use crate::providers::ProviderError::*;
    let status = match &e {
        Unknown(_) => StatusCode::NOT_FOUND,
        NoLogin(_)
        | NotPending(_)
        | Busy(_)
        | WrongOwner
        // The node did what it could; the credential simply cannot be renewed
        // without the operator signing in again.
        | Conflict(_)
        | ReconnectRequired(_) => StatusCode::CONFLICT,
        Failed(_) => StatusCode::BAD_GATEWAY,
    };
    ApiError(status, e.to_string())
}

/// What the broker holds: names, kinds, bindings, env key names. Never a
/// value — the response shape is the broker's `summaries`, which cannot
/// carry one. Each also lists the `[[repo]]` entries its `repos` covers,
/// since a group prefix reaches repositories nobody wrote down.
pub async fn list_credentials(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let state = Config::state_dir();
    let root = crate::forge::managed_root(&state);
    let clones: Vec<std::path::PathBuf> = crate::forge::managed_repos(&state)
        .into_iter()
        .map(|r| root.join(&r.host).join(&r.owner).join(&r.name))
        .collect();
    let entries = s.cfg.repos();
    let b = s.tools.broker.read().unwrap();
    let mut summaries = b.summaries();
    for summary in &mut summaries {
        let covers = summary["name"]
            .as_str()
            .and_then(|name| b.get(name))
            .map(|cred| cred.covers(&entries, &clones))
            .unwrap_or_default();
        summary["covers"] = json!(covers);
    }
    Ok(Json(json!({ "credentials": summaries })))
}

/// The channels a credential is asked to serve: at least one, each a
/// visible channel this node holds, and open unless `archived_ok`.
fn chosen_channels(
    store: &crate::store::Store,
    mut channels: Vec<String>,
    archived_ok: bool,
) -> ApiResult<Vec<String>> {
    channels.sort();
    channels.dedup();
    if channels.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "choose at least one channel".into(),
        ));
    }
    let existing = store
        .channel_list()?
        .into_iter()
        .filter(|channel| !channel.name.starts_with('@'))
        .map(|channel| {
            let archived = serde_json::from_str::<serde_json::Value>(&channel.bindings_json)
                .ok()
                .is_some_and(|bindings| !bindings["archived"].is_null());
            (channel.name, archived)
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    for channel in &channels {
        match existing.get(channel) {
            None => {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("no visible channel named {channel}"),
                ))
            }
            Some(true) if !archived_ok => {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("channel {channel} is archived"),
                ))
            }
            Some(_) => {}
        }
    }
    Ok(channels)
}

struct ForgeCredential {
    name: &'static str,
    token_key: &'static str,
    alias_key: &'static str,
}

fn forge_credential(forge: &str) -> ApiResult<ForgeCredential> {
    match forge {
        "github" => Ok(ForgeCredential {
            name: "gh",
            token_key: "GH_TOKEN",
            alias_key: "GITHUB_TOKEN",
        }),
        "gitlab" => Ok(ForgeCredential {
            name: "glab",
            token_key: "GITLAB_TOKEN",
            alias_key: "GLAB_TOKEN",
        }),
        _ => Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("no forge credential route for {forge}"),
        )),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeCredentialBody {
    token: String,
    channels: Vec<String>,
}

pub async fn put_forge_credential(
    State(s): State<AppState>,
    Path(forge): Path<String>,
    super::auth::AdminAction(Json(body)): super::auth::AdminAction<Json<ForgeCredentialBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let forge = forge_credential(&forge)?;
    let token = body.token.trim();
    if token.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "token must not be empty".into(),
        ));
    }
    let channels = chosen_channels(s.store(), body.channels, true)?;

    let key = crate::mesh::identity::load_or_generate()
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .0
        .credential_store_key();
    let mut broker = s.tools.broker.write().unwrap();
    let mut staged = broker.clone();
    let mut credential = if let Some(existing) = staged.get(forge.name).cloned() {
        if existing.kind != crate::broker::KIND_ENV {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "credential {} is not an environment credential and cannot be replaced here",
                    forge.name
                ),
            ));
        }
        existing
    } else {
        crate::broker::Credential::default()
    };
    credential.kind = crate::broker::KIND_ENV.into();
    credential.channels = channels;
    credential.provider = None;
    credential.expires_ms = None;
    credential.identity = None;
    credential.env.remove(forge.alias_key);
    credential
        .env
        .insert(forge.token_key.into(), token.to_string());
    staged.put(forge.name, credential);
    staged
        .save(&key)
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    *broker = staged;
    Ok(Json(json!({ "saved": forge.name })))
}

pub async fn delete_forge_credential(
    State(s): State<AppState>,
    Path(forge): Path<String>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    let forge = forge_credential(&forge)?;
    let key = crate::mesh::identity::load_or_generate()
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .0
        .credential_store_key();
    let mut broker = s.tools.broker.write().unwrap();
    let mut staged = broker.clone();
    if !staged.remove(forge.name) {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("no credential named {}", forge.name),
        ));
    }
    staged
        .save(&key)
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    *broker = staged;
    Ok(Json(json!({ "removed": forge.name })))
}

#[derive(Deserialize)]
pub struct ShareBody {
    to: String,
}

/// Send one credential to another member that holds a channel it is bound
/// to. The operator sharing from the interface is the explicit widening of
/// the node pin the CLI refuses to do implicitly: the target is added to
/// `nodes` (and this node too, where the list was empty and meant "here
/// only"), sealed to the store, and the credential's record queued on each
/// of its channels, sealed to the nodes that hold it.
pub async fn share_credential(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(Json(body)): super::auth::AdminAction<Json<ShareBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let to = body.to;
    if to == s.node_id {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "that credential is already here".into(),
        ));
    }
    let mesh = s.mesh.as_ref().ok_or(ApiError(
        StatusCode::CONFLICT,
        "no hub configured; there is nobody to share with".into(),
    ))?;
    let node = s.store().get_node(&to)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no node {to} in this mesh"),
    ))?;
    if node.x25519_pub.is_none() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "{} has not said hello yet; nothing can be sealed to it",
                node.name
            ),
        ));
    }
    let identity = crate::mesh::identity::load_or_generate()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .0;
    let rows = {
        let mut broker = s.tools.broker.write().unwrap();
        let mut cred = broker.get(&name).cloned().ok_or(ApiError(
            StatusCode::NOT_FOUND,
            format!("no credential named {name}"),
        ))?;
        if let Some(origin) = cred.shared_from(&s.node_id) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "{name} is a copy of {origin}'s sign-in; only that node can share it, so that its revoke reaches every copy"
                ),
            ));
        }
        let holds = |channel: &String| {
            s.store()
                .nodes_in_channel(channel)
                .unwrap_or_default()
                .contains(&to)
        };
        if !cred.channels.iter().any(holds) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "{} holds none of the channels {name} is bound to; a credential reaches only the nodes that hold its channels",
                    node.name
                ),
            ));
        }
        // A share names its sign-in, and this node as its origin, so a
        // revoke and a tombstone can tell it from a later one.
        let minted = cred.ensure_grant(&s.node_id);
        if minted || !cred.nodes.iter().any(|n| n == &to) {
            // An empty list means "the node holding the file": pinning the
            // target without also pinning this node would lock it out here.
            if cred.nodes.is_empty() {
                cred.nodes.push(s.node_id.clone());
            }
            if !cred.nodes.iter().any(|n| n == &to) {
                cred.nodes.push(to.clone());
            }
            broker.put(&name, cred.clone());
            broker
                .save(&identity.credential_store_key())
                .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        cred
    };
    mesh.publish_credential(&name, &rows)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "shared": name, "to": to })))
}

pub async fn list_providers(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    match s.manager.providers() {
        Some(p) => Ok(Json(json!(p.list_private()))),
        None => Ok(Json(json!(providers_json(&s)))),
    }
}

#[derive(Deserialize)]
pub struct ConnectBody {
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub local_callback: bool,
    /// Share the credential with every other node in `channels` once signed
    /// in. On unless asked otherwise.
    #[serde(default = "share_by_default")]
    pub share: bool,
    /// Accepted from clients that confirm a sign-in replacing another; there
    /// is nothing left to confirm, since a sign-in now takes over only the
    /// channels it is made for.
    #[serde(default)]
    pub confirm: bool,
    /// Sign in again for the sign-in held under this credential, in its
    /// place (`Providers::connect_again`): its own channels and sharing,
    /// whatever `channels` and `share` say.
    #[serde(default)]
    pub replace: Option<String>,
}

fn share_by_default() -> bool {
    true
}

impl Default for ConnectBody {
    fn default() -> Self {
        Self {
            channels: Vec::new(),
            local_callback: false,
            share: share_by_default(),
            confirm: false,
            replace: None,
        }
    }
}

/// Start the harness's login for a provider; the response carries the URL to
/// open. The card then takes the paste-back.
pub async fn connect_provider(
    State(s): State<AppState>,
    super::auth::Local(local): super::auth::Local,
    Path(name): Path<String>,
    super::auth::AdminAction(body): super::auth::AdminAction<Option<Json<ConnectBody>>>,
) -> ApiResult<Json<serde_json::Value>> {
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let local_callback = callback_allowed(&s, local, body.local_callback);
    connect_local(&s, &name, body, local_callback)
        .await
        .map(Json)
}

/// A login callback on this machine's loopback is only reachable by a browser
/// on this machine, so it is offered only to a [local](super::auth::is_local)
/// caller.
fn callback_allowed(s: &AppState, local: bool, requested: bool) -> bool {
    requested && local && crate::provider::described::facts(&s.cfg).local_browser
}

async fn connect_local(
    s: &AppState,
    name: &str,
    body: ConnectBody,
    local_callback: bool,
) -> ApiResult<serde_json::Value> {
    let owner = crate::providers::LoginOwner::Local;
    let result = match body.replace.as_deref() {
        Some(credential) => {
            providers_of(s)?
                .connect_again(name, credential, owner, local_callback)
                .await
        }
        None => {
            // The channels are refused before any provider is asked.
            let channels = chosen_channels(s.store(), body.channels, false)?;
            providers_of(s)?
                .connect(name, channels, body.share, owner, local_callback)
                .await
        }
    }
    .map_err(provider_err)?;
    serde_json::to_value(result).map_err(|error| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("provider response: {error}"),
        )
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelsBody {
    channels: Vec<String>,
    /// The credential of the sign-in to change; the only one when absent.
    #[serde(default)]
    sign_in: Option<String>,
}

/// `PUT /api/providers/{name}/channels`: the channels one of a connected
/// provider's sign-ins serves. A peer's sign-in is changed on the node that
/// holds it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKeyBody {
    key: String,
    channels: Vec<String>,
}

/// Seal an API key for a provider this node already runs, under the
/// credential its `[providers.<name>]` names. The key is never echoed back.
pub async fn put_provider_key(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(Json(body)): super::auth::AdminAction<Json<ProviderKeyBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let key = body.key.trim();
    if key.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "key must not be empty".into(),
        ));
    }
    let channels = chosen_channels(s.store(), body.channels, false)?;
    providers_of(&s)?
        .set_key(&name, key, channels.clone())
        .map_err(provider_err)?;
    Ok(Json(json!({ "name": name, "channels": channels })))
}

pub async fn set_provider_channels(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(Json(body)): super::auth::AdminAction<Json<ChannelsBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let channels = chosen_channels(s.store(), body.channels, false)?;
    providers_of(&s)?
        .set_channels(&name, body.sign_in.as_deref(), channels.clone())
        .map_err(provider_err)?;
    Ok(Json(json!({ "name": name, "channels": channels })))
}

#[derive(Deserialize)]
pub struct CodeBody {
    pub code: String,
}

pub async fn provider_code(
    State(s): State<AppState>,
    Path(name): Path<String>,
    Json(body): Json<CodeBody>,
) -> ApiResult<Json<serde_json::Value>> {
    code_local(&s, &name, &body.code).await.map(Json)
}

async fn code_local(s: &AppState, name: &str, code: &str) -> ApiResult<serde_json::Value> {
    providers_of(s)?
        .code(name, code, &crate::providers::LoginOwner::Local)
        .await
        .map_err(provider_err)?;
    Ok(json!({ "ok": true }))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DisconnectBody {
    /// Go ahead although the channels the sign-in serves lose it here
    /// ([`confirm_displaced`]).
    #[serde(default)]
    pub confirm: bool,
    /// The credential of the sign-in to remove: the only one, or a sign-in
    /// in progress, when absent.
    #[serde(default)]
    pub sign_in: Option<String>,
}

pub async fn disconnect_provider(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(body): super::auth::AdminAction<Option<Json<DisconnectBody>>>,
) -> ApiResult<Json<serde_json::Value>> {
    let body = body.map(|Json(body)| body).unwrap_or_default();
    disconnect_local(&s, &name, body).await.map(Json)
}

/// Refuse to remove one of the sign-ins `name` holds here, when that takes
/// the provider from channels no other sign-in here serves, or leaves
/// shared copies behind, unless the caller confirmed it. The refusal names
/// what would be lost, which is also what a client shows before it asks
/// again with `confirm`. The peers are named because their copies outlive
/// it: a disconnect here revokes nothing.
fn confirm_displaced(
    s: &AppState,
    name: &str,
    sign_in: Option<&str>,
    confirm: bool,
) -> ApiResult<()> {
    if confirm {
        return Ok(());
    }
    let Some(displaced) = providers_of(s)?
        .displaced(name, sign_in)
        .map_err(provider_err)?
    else {
        return Ok(());
    };
    let peers: Vec<String> = displaced
        .peers
        .iter()
        .map(|id| {
            s.store()
                .get_node(id)
                .ok()
                .flatten()
                .map(|node| node.name)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone())
        })
        .collect();
    let mut message = if displaced.channels.is_empty() {
        format!(
            "Disconnecting the {name} sign-in {} leaves no channel on this node without {name}",
            displaced.sign_in
        )
    } else {
        format!(
            "Disconnecting the {name} sign-in {} takes {name} from {} on this node",
            displaced.sign_in,
            displaced.channels.join(", ")
        )
    };
    if !peers.is_empty() {
        message.push_str(&format!(
            "; the shared copies on {} stay there",
            peers.join(", ")
        ));
    }
    message.push_str(". Send \"confirm\": true to go ahead.");
    Err(ApiError(StatusCode::CONFLICT, message))
}

async fn disconnect_local(
    s: &AppState,
    name: &str,
    body: DisconnectBody,
) -> ApiResult<serde_json::Value> {
    disconnect_as(s, name, body, &crate::providers::LoginOwner::Local).await
}

/// Remove a sign-in of `name` here for `owner`: this node's operator, or a
/// peer carrying the operator's word for exactly this removal.
async fn disconnect_as(
    s: &AppState,
    name: &str,
    body: DisconnectBody,
    owner: &crate::providers::LoginOwner,
) -> ApiResult<serde_json::Value> {
    let sign_in = body.sign_in.as_deref();
    confirm_displaced(s, name, sign_in, body.confirm)?;
    providers_of(s)?
        .disconnect(name, sign_in, owner)
        .await
        .map_err(provider_err)?;
    // The provider's models leave the pickers with it.
    reprobe_models(s);
    Ok(json!({ "ok": true }))
}

/// The login URL scrape inside a connect can take up to a minute on the
/// owner, so its command gets more rope than `[mesh] command_timeout_secs`.
const PROVIDER_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// Run a provider command on `node_id`: here when it is this node, sealed to
/// the owner otherwise. The owner's refusal comes back as it phrased it.
async fn peer_command(
    s: &AppState,
    node_id: &str,
    command: proto::frame::Command,
    timeout: std::time::Duration,
) -> ApiResult<serde_json::Value> {
    use crate::mesh::forward::CommandError;
    let mesh = s.mesh.as_ref().ok_or(ApiError(
        StatusCode::CONFLICT,
        "no hub configured; this node cannot reach peers".into(),
    ))?;
    if !mesh.peer_reachable(node_id) {
        return Err(ApiError(
            StatusCode::GATEWAY_TIMEOUT,
            "that node is unreachable; try again when it returns".into(),
        ));
    }
    mesh.command(node_id, command, timeout)
        .await
        .map_err(|e| match e {
            CommandError::Timeout | CommandError::OlderPeer { .. } => {
                ApiError(StatusCode::GATEWAY_TIMEOUT, e.to_string())
            }
            CommandError::Refused(m) => ApiError(StatusCode::CONFLICT, m),
            CommandError::Local(m) => ApiError(StatusCode::INTERNAL_SERVER_ERROR, m),
        })
}

/// Run an admin command on peer `node_id`, confirmed here first: the
/// operator confirms exactly `command` on that peer (`peer_admin::confirm`),
/// and the statement this node signs for it goes with it.
async fn admin_on_peer(
    s: &AppState,
    parts: &axum::http::request::Parts,
    node_id: &str,
    line: &str,
    command: impl Fn(Option<proto::operator_assertion::OperatorAssertion>) -> proto::frame::Command,
    timeout: std::time::Duration,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    let op_hash = crate::mesh::admin::op_hash(node_id, &command(None));
    let summary =
        super::peer_admin::summary_for(s, node_id, line).map_err(super::peer_admin::refused)?;
    let statement = super::peer_admin::confirm(s, parts, node_id, &op_hash, &summary)
        .map_err(super::peer_admin::refused)?;
    peer_command(s, node_id, command(Some(statement)), timeout)
        .await
        .map(Json)
        .map_err(super::peer_admin::refused)
}

/// An admin request's body, read as `T` once it is known to be JSON or
/// nothing; an empty body reads as `T`'s default.
fn admin_body<T: serde::de::DeserializeOwned + Default>(
    parts: &axum::http::request::Parts,
    body: &[u8],
) -> Result<T, super::config_api::Refused> {
    super::passkey::json_or_empty(&parts.headers, body).map_err(super::peer_admin::refused)?;
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| {
        super::peer_admin::refused(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("the request body does not read: {e}"),
        ))
    })
}

/// `POST /api/nodes/{id}/providers/{name}/connect`. Here, an admin action
/// as on the direct route. On a peer, run there with the operator's word for
/// exactly that command on that peer (`peer_admin::confirm`).
pub async fn node_connect_provider(
    State(s): State<AppState>,
    super::auth::Local(local): super::auth::Local,
    Path((node_id, name)): Path<(String, String)>,
    parts: axum::http::request::Parts,
    bytes: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    let body: ConnectBody = admin_body(&parts, &bytes)?;
    if node_id == s.node_id {
        super::passkey::authorize(&s, &parts, &bytes)
            .await
            .map_err(super::peer_admin::refused)?;
        let local_callback = callback_allowed(&s, local, body.local_callback);
        return connect_local(&s, &name, body, local_callback)
            .await
            .map(Json)
            .map_err(super::peer_admin::refused);
    }
    admin_on_peer(
        &s,
        &parts,
        &node_id,
        &match &body.replace {
            Some(credential) => format!("Sign in to {name} again for {credential}"),
            None => format!("Sign in to {name}"),
        },
        |statement| proto::frame::Command::ProviderConnect {
            name: name.clone(),
            channels: body.channels.clone(),
            share: body.share,
            replace: body.replace.clone(),
            statement,
        },
        PROVIDER_CONNECT_TIMEOUT,
    )
    .await
}

/// `POST /api/nodes/{id}/providers/{name}/code`: finish a paste-back sign-in.
/// Here it needs nothing more than the sign-in it finishes did; on a peer it
/// is confirmed here like the connect, since the peer takes no provider
/// command from another node without a confirmation of its own.
pub async fn node_provider_code(
    State(s): State<AppState>,
    Path((node_id, name)): Path<(String, String)>,
    parts: axum::http::request::Parts,
    bytes: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    let body: CodeBody = serde_json::from_slice(&bytes).map_err(|e| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("the request body does not read: {e}"),
        )
        .into_response()
    })?;
    if node_id == s.node_id {
        return code_local(&s, &name, &body.code)
            .await
            .map(Json)
            .map_err(super::peer_admin::refused);
    }
    let timeout = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
    // The code for a sign-in this node started on the peer with a confirmed
    // connect rides on that confirmation, so it is sent as it is first. Only
    // if the peer wants a confirmation of its own (the sign-in is another's,
    // or too old) is it confirmed here; a retry carrying the proof goes
    // straight there.
    if !parts.headers.contains_key(super::passkey::STEP_UP_HEADER) {
        let unconfirmed = proto::frame::Command::ProviderCode {
            name: name.clone(),
            code: body.code.clone(),
            statement: None,
        };
        match peer_command(&s, &node_id, unconfirmed, timeout).await {
            Err(ApiError(_, message)) if message.contains("carry the operator's word") => {}
            other => return other.map(Json).map_err(super::peer_admin::refused),
        }
    }
    admin_on_peer(
        &s,
        &parts,
        &node_id,
        &format!("Finish signing in to {name}"),
        |statement| proto::frame::Command::ProviderCode {
            name: name.clone(),
            code: body.code.clone(),
            statement,
        },
        timeout,
    )
    .await
}

pub async fn node_disconnect_provider(
    State(s): State<AppState>,
    Path((node_id, name)): Path<(String, String)>,
    parts: axum::http::request::Parts,
    bytes: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    if node_id == s.node_id {
        let body: DisconnectBody = admin_body(&parts, &bytes)?;
        super::passkey::authorize(&s, &parts, &bytes)
            .await
            .map_err(super::peer_admin::refused)?;
        return disconnect_local(&s, &name, body)
            .await
            .map(Json)
            .map_err(super::peer_admin::refused);
    }
    let body: DisconnectBody = admin_body(&parts, &bytes)?;
    let what = match &body.sign_in {
        Some(sign_in) => format!(
            "Sign out of {name} ({})",
            super::passkey::clean_text(sign_in, 60)
        ),
        None => format!("Sign out of {name}"),
    };
    let timeout = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
    admin_on_peer(
        &s,
        &parts,
        &node_id,
        &what,
        |statement| proto::frame::Command::ProviderDisconnect {
            name: name.clone(),
            sign_in: body.sign_in.clone(),
            confirm: body.confirm,
            statement,
        },
        timeout,
    )
    .await
}

/// Each configured provider and whether a credential for it is usable here.
pub(crate) fn providers_json(s: &AppState) -> Vec<serde_json::Value> {
    if let Some(providers) = s.manager.providers() {
        return providers.list_public();
    }
    let broker = s.tools.broker.read().unwrap();
    s.cfg
        .providers
        .keys()
        .map(|name| {
            let cred = s.cfg.providers.get(name).and_then(|provider| {
                broker
                    .primary_sign_in(name, &provider.credential, &s.node_id)
                    .filter(|(_, c)| c.is_model())
            });
            json!({
                "name": name,
                "state": if cred.is_some() { "connected" } else { "disconnected" },
                "identity": cred.and_then(|(_, c)| c.identity.as_deref()),
                "expires_ms": cred.and_then(|(_, c)| c.expires_ms),
                "kind": null,
                "can_login": false,
                "declared": s.cfg.declared_providers.contains(name),
                "channels": cred.map_or(&[][..], |(_, c)| c.channels.as_slice()),
                "updated_ms": null,
            })
        })
        .collect()
}

/// Probe the harness for its model list through the gateway and record it on
/// this node's row. Skipped when no model credential is usable here: the
/// harness would list its catalogue, but nothing could be run against it.
///
/// One probe runs at a time. A probe that fails is remembered, with why, for
/// Settings to say beside its retry; one that answers, or that finds nothing
/// to probe, clears it. Either way the node is pushed to live clients.
pub async fn probe_models_into_store(
    s: &AppState,
    backend: &dyn crate::boundary::Backend,
) -> Result<Vec<crate::adapter::ModelOption>, String> {
    probe_models_into_store_of(s, backend, None).await
}

/// [`probe_models_into_store`], asking only `only`'s lists again (a
/// provider, and one of its sign-ins): a sign-in's own List again.
pub async fn probe_models_into_store_of(
    s: &AppState,
    backend: &dyn crate::boundary::Backend,
    only: Option<(&str, Option<&str>)>,
) -> Result<Vec<crate::adapter::ModelOption>, String> {
    let _one = s.manager.probing().await;
    // The picker lists what each provider lists now, so the lists are asked
    // for first: on start, a sign-in, a provider saved or removed, and the
    // card's retry all come through here.
    refresh_catalogues_of(s, only).await;
    let outcome = probe_models_once(s, backend).await;
    // With no model credential left (the last provider removed) nothing on
    // the list could run, so the list goes too.
    let list = match &outcome {
        Ok(models) => Some(models.as_slice()),
        Err(ProbeEnd::NoCredential) => Some(&[][..]),
        Err(ProbeEnd::Skipped(_) | ProbeEnd::Failed(_)) => None,
    };
    let failure = match &outcome {
        Err(ProbeEnd::Failed(error)) => Some(crate::session::ProbeFailure {
            error: error.clone(),
            at_ms: crate::store::now_ms(),
        }),
        _ => None,
    };
    let mut changed = s.manager.probe_failure() != failure;
    s.manager.set_probe_failure(failure);
    if let (Some(models), Ok(Some(mut node))) = (list, s.store().get_node(&s.node_id)) {
        let listed = serde_json::to_string(models).ok();
        if node.models_json != listed || outcome.is_ok() {
            node.models_json = listed;
            let _ = s.store().put_node(&node);
            changed = true;
        }
    }
    // Push the node to any live client, so a model list (or why it could
    // not be had) reaches the interface without a reload.
    if changed {
        if let Ok(v) = node_json(s) {
            s.manager.bus().publish(crate::stream::Frame::Node(v));
        }
    }
    outcome.map_err(|end| match end {
        ProbeEnd::NoCredential => "no model credential".into(),
        ProbeEnd::Skipped(why) | ProbeEnd::Failed(why) => why,
    })
}

/// Ask every provider with `discover` on for its model list, once for each
/// of its sign-ins some channel on this node could use, through the node's
/// own gateway with the probe token and that sign-in's credential
/// (`catalogue`), and keep what came back under the sign-in. One that fails
/// keeps its last good list, with the failure beside it, and the rest are
/// asked all the same. A sign-in no longer held loses its list. `only`
/// narrows it to one provider, or one sign-in of it.
pub async fn refresh_catalogues(s: &AppState) {
    refresh_catalogues_of(s, None).await
}

/// [`refresh_catalogues`] for `only` (a provider, and one of its sign-ins).
pub async fn refresh_catalogues_of(s: &AppState, only: Option<(&str, Option<&str>)>) {
    let providers: Vec<(String, crate::config::Provider)> = s
        .cfg
        .live()
        .providers
        .iter()
        .filter(|(_, p)| p.discover)
        .filter(|(n, _)| only.is_none_or(|(name, _)| name == n.as_str()))
        .map(|(n, p)| (n.clone(), p.clone()))
        .collect();
    for (name, provider) in providers {
        let (sign_ins, held): (Vec<String>, Vec<String>) = {
            let broker = s.tools.broker.read().unwrap();
            (
                broker.usable_sign_ins(&name, &provider.credential, &s.node_id),
                broker
                    .family(&name, &provider.credential)
                    .map(|(n, _)| n.to_string())
                    .collect(),
            )
        };
        // A sign-in that is gone (disconnected, removed, revoked) takes its
        // list with it.
        for gone in crate::catalogue::of_provider(&name)
            .into_keys()
            .filter(|c| !held.contains(c))
        {
            crate::catalogue::forget(&name, &gone);
            if let Err(error) = s.store().delete_sign_in_catalogue(&name, &gone) {
                tracing::warn!(provider = %name, sign_in = %gone, %error, "could not drop a removed sign-in's model list");
            }
        }
        for sign_in in sign_ins
            .into_iter()
            .filter(|c| only.and_then(|(_, one)| one).is_none_or(|one| one == c))
        {
            let fetched = crate::catalogue::fetch(&provider.shape, |rest| {
                let s = s.clone();
                let name = name.clone();
                let shape = provider.shape.clone();
                let sign_in = sign_in.clone();
                async move { through_gateway(&s, &name, &shape, &rest, Some(sign_in)).await }
            })
            .await;
            if let Err(error) = &fetched {
                tracing::warn!(provider = %name, %sign_in, %error, "could not list the sign-in's models");
            }
            let settled = crate::catalogue::settle(
                crate::catalogue::get(&name, &sign_in),
                fetched,
                crate::store::now_ms(),
            );
            if let Err(error) = s.store().put_sign_in_catalogue(&name, &sign_in, &settled) {
                tracing::warn!(provider = %name, %sign_in, %error, "could not keep the sign-in's model list");
            }
            crate::catalogue::set(&name, &sign_in, settled);
        }
    }
}

/// One `GET` of `rest` (a path under the provider, with its query) through
/// the node's model gateway as the probe caller, answered as its status and
/// body: the same route, credential and refusals a harness's call meets,
/// with the headers the provider's `shape` requires of a list request.
/// `sign_in` names the provider's sign-in whose credential is used; without
/// it, the probe's own.
async fn through_gateway(
    s: &AppState,
    provider: &str,
    shape: &str,
    rest: &str,
    sign_in: Option<String>,
) -> Result<(u16, Vec<u8>), String> {
    let uri: axum::http::Uri = format!("/model/{provider}/{rest}")
        .parse()
        .map_err(|e| format!("bad model list path: {e}"))?;
    let path = rest.split('?').next().unwrap_or_default().to_string();
    let mut headers = axum::http::HeaderMap::new();
    let bearer = format!("Bearer {}", s.manager.probe_token());
    headers.insert(
        "authorization",
        bearer
            .parse()
            .map_err(|_| "the probe token is not a header value".to_string())?,
    );
    for (name, value) in crate::catalogue::list_headers(shape) {
        headers.insert(*name, axum::http::HeaderValue::from_static(value));
    }
    let response = match sign_in {
        Some(sign_in) => {
            crate::gateway::model::handle_for_sign_in(
                s.clone(),
                provider.to_string(),
                path,
                uri,
                headers,
                sign_in,
            )
            .await
        }
        None => {
            crate::gateway::model::handle(
                State(s.clone()),
                axum::extract::Path((provider.to_string(), path)),
                axum::http::Method::GET,
                uri,
                headers,
                axum::body::Bytes::new(),
            )
            .await
        }
    };
    let status = response.status().as_u16();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        axum::body::to_bytes(response.into_body(), 64 << 20),
    )
    .await
    .map_err(|_| "the model list did not arrive within 60s".to_string())?
    .map_err(|e| format!("could not read the model list: {e}"))?;
    Ok((status, body.to_vec()))
}

/// Why a model probe ended without a list: no model credential is usable
/// here, there was nothing else to probe, or the harness could not be asked.
enum ProbeEnd {
    NoCredential,
    Skipped(String),
    Failed(String),
}

/// Probe the models again, in the background: after a save of the declared
/// models, or a provider removed, so the pickers follow without a refresh.
pub(crate) fn reprobe_models(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        let backend = s.manager.backend().clone();
        let _ = probe_models_into_store(&s, backend.as_ref()).await;
    });
}

/// Whether an edit of `node.toml` that changed `keys` changed a provider,
/// and so what the model probe would find.
pub(crate) fn touches_providers<S: AsRef<str>>(keys: &[S]) -> bool {
    keys.iter().any(|key| {
        let key = key.as_ref();
        key == "providers" || key.starts_with("providers.")
    })
}

async fn probe_models_once(
    s: &AppState,
    backend: &dyn crate::boundary::Backend,
) -> Result<Vec<crate::adapter::ModelOption>, ProbeEnd> {
    let Ok(Some(node)) = s.store().get_node(&s.node_id) else {
        return Err(ProbeEnd::Skipped("node row missing".into()));
    };
    if node.state != "ready" {
        return Err(ProbeEnd::Skipped("node is refused; no probe".into()));
    }
    if !s
        .tools
        .broker
        .read()
        .unwrap()
        .has_model_credential(&s.node_id)
    {
        tracing::warn!(
            "no model credential on this node; connect a provider on the Nodes screen. \
             Sessions cannot start until one is connected."
        );
        return Err(ProbeEnd::NoCredential);
    }
    // The probe is offered exactly the providers a session could be: one the
    // gateway would refuse it contributes a catalogue of models that cannot
    // run, and those crowd out — and shadow the names of — the ones that can.
    let wiring = {
        let broker = s.tools.broker.read().unwrap();
        crate::gateway::model::harness_wiring(
            &s.cfg.live(),
            &backend.harness_host(),
            s.manager.probe_token(),
            |name, provider| {
                broker
                    .inject_for_probe_provider(
                        name,
                        &provider.credential,
                        &s.node_id,
                        &provider.shape,
                    )
                    .is_ok()
            },
            // Every sign-in's models at once; each is then marked with the
            // channels whose sign-in lists it.
            crate::catalogue::merged_union,
        )
    };
    let scratch = crate::session::materialize::probe_scratch(
        crate::sandbox_images::HOME,
        s.adapter.as_ref(),
        &wiring,
    )
    .map_err(|e| ProbeEnd::Failed(e.to_string()))?;
    backend
        .import_volume(&scratch.volume, &scratch.dir)
        .await
        .map_err(|e| ProbeEnd::Failed(e.to_string()))?;
    let runner = backend.runner(scratch.mounts);
    let mut models = s
        .adapter
        .probe_models(runner.as_ref(), &wiring)
        .await
        .map_err(|e| e.to_string());
    // The picker lists every model this node can run, whichever harness runs
    // it: a session's harness follows its model's credential. Both supported
    // adapters answer from the wiring alone and launch nothing, so the other
    // one is asked through the same runner. A harness with nothing to offer
    // (tracon-agent with no models declared) leaves the other's list standing.
    if crate::adapter::is_enabled(&s.cfg, s.adapter.id()) {
        for id in crate::adapter::enabled(&s.cfg)
            .into_iter()
            .filter(|id| *id != s.adapter.id())
        {
            let Ok(other) = crate::adapter::adapter_for_id(&s.cfg, id) else {
                continue;
            };
            match (
                other.probe_models(runner.as_ref(), &wiring).await,
                &mut models,
            ) {
                (Ok(more), Ok(list)) => {
                    *list = crate::adapter::merge_catalogues(std::mem::take(list), more)
                }
                (Ok(more), Err(error)) => {
                    tracing::info!(harness = s.adapter.id(), %error, "no models from the configured harness");
                    models = Ok(more);
                }
                (Err(error), _) => {
                    tracing::info!(harness = id, %error, "no models from this harness");
                }
            }
        }
    }
    let mut models = models.map_err(ProbeEnd::Failed)?;
    for model in &mut models {
        model.harnesses = s
            .manager
            .model_harnesses(&model.value)
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    annotate_channels(s, &mut models);
    tracing::info!(models = models.len(), "model list probed");
    Ok(models)
}

/// Mark each `provider/model` of a provider with sign-ins to more than one
/// account with the channels on this node whose serving sign-in offers it
/// (`ModelOption::channels`). A provider with one sign-in, and a
/// provider-less alias, stay unmarked: offered as before.
fn annotate_channels(s: &AppState, models: &mut [crate::adapter::ModelOption]) {
    let cfg = s.cfg.live();
    let channels: Vec<String> = s
        .store()
        .channel_list()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.name)
        .collect();
    let broker = s.tools.broker.read().unwrap();
    for model in models.iter_mut() {
        let Some((name, id)) = model.value.split_once('/') else {
            continue;
        };
        let Some(provider) = cfg.providers.get(name) else {
            continue;
        };
        if broker
            .usable_sign_ins(name, &provider.credential, &s.node_id)
            .len()
            < 2
        {
            continue;
        }
        model.channels = channels
            .iter()
            .filter(|channel| {
                crate::catalogue::offered_on_channel(&broker, name, provider, channel, &s.node_id)
                    .is_none_or(|ids| ids.iter().any(|offered| offered == id))
                    && broker
                        .model_credential(name, &provider.credential, channel, &s.node_id)
                        .is_some()
            })
            .cloned()
            .collect();
    }
}

/// `GET /api/node/catalogue`: each provider's model list as this node last
/// fetched it (`catalogue`), when, and why the last fetch failed, beside the
/// merged list the picker offers and whether discovery is on; and the same
/// for each of its sign-ins (`sign_ins`, by credential, with the channels
/// each serves). `catalogue` and `merged` describe the primary sign-in, for
/// a reader that knows no `sign_ins`. Node data, read by Settings' provider
/// cards; a peer's is its own.
pub async fn get_catalogue(State(s): State<AppState>) -> Json<serde_json::Value> {
    let cfg = s.cfg.live();
    let broker = s.tools.broker.read().unwrap();
    let listed = |models: Vec<crate::config::ModelDecl>| -> Vec<serde_json::Value> {
        models
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "name": m.name,
                    "context": m.context,
                    "parallel_tools": m.parallel_tools,
                    "reasoning_effort": m.reasoning_effort,
                    "efforts": m.efforts,
                    "default_effort": m.default_effort,
                    "retires_at": m.retires_at,
                })
            })
            .collect()
    };
    let providers: serde_json::Map<String, serde_json::Value> = cfg
        .providers
        .iter()
        .map(|(name, p)| {
            let primary = broker
                .primary_sign_in(name, &p.credential, &s.node_id)
                .map(|(n, _)| n.to_string());
            let sign_ins: serde_json::Map<String, serde_json::Value> = broker
                .family(name, &p.credential)
                .filter(|(_, c)| c.allows_node(&s.node_id))
                .map(|(credential, c)| {
                    (
                        credential.to_string(),
                        json!({
                            "channels": c.channels,
                            "catalogue": crate::catalogue::get(name, credential),
                            "merged": listed(crate::catalogue::merged(name, p, Some(credential))),
                        }),
                    )
                })
                .collect();
            (
                name.clone(),
                json!({
                    "discover": p.discover,
                    "catalogue": primary.as_deref().and_then(|c| crate::catalogue::get(name, c)),
                    "merged": listed(crate::catalogue::merged(name, p, primary.as_deref())),
                    "primary_sign_in": primary,
                    "sign_ins": sign_ins,
                }),
            )
        })
        .collect();
    Json(json!({ "providers": providers }))
}

/// Re-probe the harness for its model list, for when the probe failed at
/// startup or a provider was connected since.
/// What `POST /api/node/refresh-models` may name: one provider's lists, or
/// one sign-in's of it (#1523). Neither: every list.
#[derive(serde::Deserialize, Default)]
pub struct RefreshModels {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    sign_in: Option<String>,
}

pub async fn refresh_models(
    State(s): State<AppState>,
    body: Option<Json<RefreshModels>>,
) -> ApiResult<Json<serde_json::Value>> {
    let Json(body) = body.unwrap_or_default();
    if body.sign_in.is_some() && body.provider.is_none() {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "sign_in needs the provider it belongs to".into(),
        ));
    }
    let only = body
        .provider
        .as_deref()
        .map(|provider| (provider, body.sign_in.as_deref()));
    let backend = s.manager.backend().clone();
    let models = probe_models_into_store_of(&s, backend.as_ref(), only)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, e))?;
    Ok(Json(serde_json::json!(models)))
}

/// The window and grouping a usage request asks for, from its query:
/// `channel`, `since_ms` (default: the last 24 hours), `until_ms`
/// (exclusive), `provider`, `model`, `session_id` and `group` (`model`,
/// `day` or `session`) and `tz_offset_minutes` (minutes east of UTC, default:
/// the node's offset). Unparsable times, and offsets that don't parse or lie
/// past 18 hours either side of UTC, fall back to their defaults, as they
/// always have; an unknown grouping is refused.
///
/// The offset is the caller's at the window's start, fixed for the whole
/// window: one that crosses a DST change can put one day's boundary an hour
/// off from the caller's wall clock.
fn usage_query(
    q: &std::collections::HashMap<String, String>,
) -> ApiResult<crate::store::UsageQuery<'_>> {
    let since_ms = q
        .get("since_ms")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or_else(|| crate::store::now_ms() - 24 * 3600 * 1000);
    let group = match q.get("group").map(String::as_str) {
        None | Some("") => crate::store::UsageGroup::Model,
        Some(g) => crate::store::UsageGroup::parse(g).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "group must be model, day or session".into(),
            )
        })?,
    };
    let text = |k: &str| q.get(k).map(String::as_str).filter(|v| !v.is_empty());
    Ok(crate::store::UsageQuery {
        channel: text("channel"),
        since_ms,
        until_ms: q.get("until_ms").and_then(|v| v.parse::<i64>().ok()),
        provider: text("provider"),
        model: text("model"),
        session_id: text("session_id"),
        group,
        // Real zones run from UTC-12 to UTC+14.
        tz_offset_minutes: q
            .get("tz_offset_minutes")
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|m| (-18 * 60..=18 * 60).contains(m)),
    })
}

/// `GET /api/usage?channel=&since_ms=&until_ms=&provider=&model=&session_id=&group=&tz_offset_minutes=`:
/// what the gateway counted, priced where the provider carries a price.
/// Defaults to the last 24 hours across every channel, per provider and model.
pub async fn usage(
    State(s): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    let query = usage_query(&q)?;
    let mut totals = s.store().usage_report(&query)?;
    crate::metrics::price_usage(&s.cfg, &mut totals);
    // Per channel and subscription provider, the newest limit snapshot in
    // the window. A bounded window (`until_ms`, exclusive) does not show a
    // snapshot taken after it.
    let codex_limits =
        s.store()
            .latest_limit_snapshots(query.channel, query.since_ms, query.until_ms)?;
    Ok(Json(json!({
        "since_ms": query.since_ms,
        "until_ms": query.until_ms,
        "totals": totals,
        "codex_limits": codex_limits,
    })))
}

/// `GET /api/usage.csv`: the rows `GET /api/usage` returns for the same
/// query, as a CSV file to hand to someone outside Tracon.
pub async fn usage_csv(
    State(s): State<AppState>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let query = match usage_query(&q) {
        Ok(query) => query,
        Err(error) => return error.into_response(),
    };
    let mut totals = match s.store().usage_report(&query) {
        Ok(totals) => totals,
        Err(error) => return ApiError::from(error).into_response(),
    };
    crate::metrics::price_usage(&s.cfg, &mut totals);
    // Named for the days the caller picked, in the caller's zone.
    let offset = query
        .tz_offset_minutes
        .unwrap_or_else(crate::corpus::promote::chrono_free::offset_minutes);
    let date = |ms| crate::corpus::promote::chrono_free::local_date_at(ms, offset);
    // The last day the window covers: `until_ms` is exclusive.
    let to = query.until_ms.map_or_else(crate::store::now_ms, |u| {
        u.max(query.since_ms.saturating_add(1)).saturating_sub(1)
    });
    let name = format!(
        "tracon-usage-{}-{}-{}.csv",
        safe_download_name(query.channel.unwrap_or("all")),
        date(query.since_ms),
        date(to)
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        )
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from(usage_csv_text(&totals)))
        .unwrap_or_else(|error| {
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        })
}

/// A usage report as CSV: a header line, then one line per row in the
/// report's own order. Every column is always present, empty where the
/// grouping does not fill it.
fn usage_csv_text(rows: &[crate::store::UsageTotal]) -> String {
    fn field(v: &str) -> String {
        // A title is an agent's text; a spreadsheet would run one that
        // starts like a formula, a leading tab or CR included.
        let v = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            format!("'{v}")
        } else {
            v.to_string()
        };
        if v.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", v.replace('"', "\"\""))
        } else {
            v
        }
    }
    let mut out = String::from(
        "channel,provider,model,day,session_id,title,work_item_id,review,requests,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,sessions,cost_usd\r\n",
    );
    for r in rows {
        let text = |v: &Option<String>| field(v.as_deref().unwrap_or(""));
        let line = [
            field(&r.channel),
            field(&r.provider),
            text(&r.model),
            text(&r.day),
            text(&r.session_id),
            text(&r.title),
            text(&r.work_item_id),
            text(&r.review),
            r.requests.to_string(),
            r.input_tokens.to_string(),
            r.output_tokens.to_string(),
            r.cache_read_tokens.to_string(),
            r.cache_write_tokens.to_string(),
            r.sessions.to_string(),
            r.cost_usd.map(|c| format!("{c:.6}")).unwrap_or_default(),
        ];
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

pub async fn health() -> Json<serde_json::Value> {
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "build": crate::build_info::build(),
    }))
}

fn valid_operator_notification(title: &str, body: &str, path: &str, device_ids: &[String]) -> bool {
    !title.trim().is_empty()
        && !body.trim().is_empty()
        && title.len() <= 8 * 1024
        && body.len() <= 8 * 1024
        && device_ids.len() <= 32
        && device_ids
            .iter()
            .all(|id| !id.is_empty() && id.len() <= 256)
        && path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !path.contains('%')
        && !path.split('/').any(|part| part == "..")
}

/// Who may run a forwarded command here, checked before it runs. The mesh
/// envelope proves which node sent it; membership of `@mesh` alone does not
/// let that node drive this one. A command on a session, or on a permission
/// or approval, needs the sender in that channel, and the target must be this
/// node's own: a command is never relayed on to a third node under this
/// node's identity. A provider command needs the sender in every channel the
/// sign-in binds and in every one the credential it would replace serves. The
/// commands not named here check their own scope as they run.
///
/// An admin command (a provider sign-in, a read or edit of `node.toml`, a
/// reviewer start) is decided first, and needs more than a channel: the
/// operator's word, signed by the operator key, for exactly that command
/// here ([`admin_peer`]). An answer that allows one of
/// this node's admin cards needs the same once its channel is checked
/// ([`admin_answer_peer`]). What either admits is returned, for the audit
/// log.
fn authorise_forwarded(
    s: &AppState,
    sender: &str,
    command: &proto::frame::Command,
) -> ApiResult<Option<crate::mesh::admin::Admitted>> {
    let admitted = admin_peer(s, sender, command)?;
    forwarded_scope(s, sender, command)?;
    // After the scope, so an answer refused for its channel leaves its
    // statement unspent.
    let answered = admin_answer_peer(s, sender, command)?;
    Ok(admitted.or(answered))
}

/// Whether `sender` may give an answer that is an admin action here
/// ([`admin_answer`]): what any admin command from a peer needs, the
/// operator's word for exactly this answer (card, option and any edited
/// arguments), which this spends. `Ok(None)` for any other command or
/// answer.
fn admin_answer_peer(
    s: &AppState,
    sender: &str,
    command: &proto::frame::Command,
) -> ApiResult<Option<crate::mesh::admin::Admitted>> {
    let proto::frame::Command::Answer {
        permission_id,
        option_id,
        arguments,
        ..
    } = command
    else {
        return Ok(None);
    };
    let Some(AdminAnswer { what, .. }) =
        admin_answer(s, permission_id, option_id, arguments.as_ref())?
    else {
        return Ok(None);
    };
    crate::mesh::admin::admit_answer(
        s.store(),
        &s.cfg,
        &s.node_id,
        sender,
        command,
        crate::store::now_ms(),
    )
    .map(Some)
    .map_err(|why| ApiError(StatusCode::FORBIDDEN, format!("{what}: {why}")))
}

fn forwarded_scope(s: &AppState, sender: &str, command: &proto::frame::Command) -> ApiResult<()> {
    use proto::frame::Command as C;
    match command {
        C::Prompt { session_id, .. }
        | C::Kill { session_id }
        | C::Pause { session_id, .. }
        | C::Resume { session_id, .. } => forwarded_session(s, sender, session_id),
        C::Answer {
            permission_id,
            option_id,
            arguments,
            ..
        } => {
            if let Some(approval) = s.store().get_approval(permission_id)? {
                owned_here(s, &approval.node_id, "approval")?;
                // An answer that is an admin action still needs the card's
                // channel; any other is shown, and answered, mesh-wide.
                if admin_answer(s, permission_id, option_id, arguments.as_ref())?.is_some() {
                    return sender_in_channel(s, sender, &approval.channel, "approval");
                }
                return sender_shown(s, sender, &approval.channel, "approval");
            }
            let permission = s
                .store()
                .get_permission(permission_id)?
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such permission".into()))?;
            owned_here(s, &permission.node_id, "permission")?;
            let session_id = permission
                .session_id
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such permission".into()))?;
            answered_session(s, sender, &session_id)
        }
        C::AnswerQuestion { question_id, .. } => {
            let question = s.store().operator_question(question_id)?.ok_or(ApiError(
                StatusCode::NOT_FOUND,
                "no such operator question".into(),
            ))?;
            owned_here(s, &question.node_id, "question")?;
            sender_shown(s, sender, &question.channel, "question")?;
            // A question with no session is answered where it was asked, as
            // a session-less permission is; one on a session is the session's
            // owner's to release.
            let session_id = question.session_id.ok_or(ApiError(
                StatusCode::NOT_FOUND,
                "no such operator question".into(),
            ))?;
            answered_session(s, sender, &session_id)
        }
        // A sign-in takes over only the channels it is made for: it replaces
        // a sign-in here serving those alone, and takes those from one that
        // serves more. Being in each of them is what a peer needs, unless
        // the provider's credential here is bound to no channel: that is
        // this node's alone, and the sign-in would take it over.
        // Signing in again takes the place of a sign-in held here, so it is
        // held to the channels that one binds, whatever the command says;
        // one bound to none is this node's alone.
        C::ProviderConnect {
            name,
            replace: Some(credential),
            ..
        } => {
            let binds = providers_of(s)?
                .sign_in_channels(name, credential)
                .map_err(provider_err)?;
            if binds.is_empty() {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    format!(
                        "the {name} sign-in {credential} on this node is bound to no channel; \
                         sign in again on this node itself"
                    ),
                ));
            }
            for channel in &binds {
                sender_in_channel(s, sender, channel, "sign-in")?;
            }
            Ok(())
        }
        C::ProviderConnect { name, channels, .. } => {
            for channel in channels {
                sender_in_channel(s, sender, channel, "sign-in")?;
            }
            if providers_of(s)?.holds_unbound(name).map_err(provider_err)? {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    format!(
                        "the {name} credential on this node is bound to no channel; \
                         a sign-in from a peer would replace it"
                    ),
                ));
            }
            Ok(())
        }
        C::ProviderCode { name, .. } | C::ProviderDisconnect { name, .. } => {
            // A sign-in in flight is reachable only by the node that started
            // it (the provider refuses another owner's), held to the channels
            // it binds in case the sender has left them since. A stored one
            // is removed on the operator's word alone, as here.
            match providers_of(s)?.login_channels(name) {
                Some(binds) if !binds.iter().any(|c| shares(s, sender, c)) => Err(ApiError(
                    StatusCode::FORBIDDEN,
                    format!("sender shares no channel with the {name} sign-in"),
                )),
                _ => Ok(()),
            }
        }
        // A reviewer starts on a review this node owns, for a member of its
        // channel; one mirrored here is its owner's to start.
        C::StartReviewer { review_id, .. } => {
            let review = s
                .store()
                .get_review(review_id)?
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
            owned_here(s, &review.node_id, "review")?;
            sender_in_channel(s, sender, &review.channel, "review")
        }
        // A verdict is decided where its review is owned, for a member of
        // the review's channel; one mirrored here is its owner's to decide,
        // and deciding it here would record a second outcome beside the
        // owner's.
        C::Verdict { review_id, .. } => {
            let review = s
                .store()
                .get_review(review_id)?
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
            owned_here(s, &review.node_id, "review")?;
            sender_shown(s, sender, &review.channel, "review")
        }
        // A thread is changed where its review is owned, for a member of the
        // review's channel; one mirrored here is its owner's to change.
        C::ReviewThread { review_id, .. } => {
            let review = s
                .store()
                .get_review(review_id)?
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
            owned_here(s, &review.node_id, "review")?;
            sender_shown(s, sender, &review.channel, "review")
        }
        // What this node lists on a channel goes to the nodes it is shown
        // on: its members, and the mesh's members that do not hold it.
        C::ListingRead { channel } => sender_shown(s, sender, channel, "listing"),
        _ => Ok(()),
    }
}

/// Whether `sender` may run the admin command `command` here: a listed
/// member of the mesh, and (for anything but a read) carrying the operator's
/// word for exactly this command on this node, which this spends
/// (`mesh::admin`).
fn admin_peer(
    s: &AppState,
    sender: &str,
    command: &proto::frame::Command,
) -> ApiResult<Option<crate::mesh::admin::Admitted>> {
    let now = crate::store::now_ms();
    let owner = crate::providers::LoginOwner::Peer(sender.to_string());
    let login_confirmed = |name: &str| {
        s.manager
            .providers()
            .is_some_and(|p| p.confirmed_login(name, &owner, now).is_some())
    };
    crate::mesh::admin::admit(
        s.store(),
        &s.cfg,
        &s.node_id,
        sender,
        command,
        now,
        &login_confirmed,
    )
    .map_err(|refusal| ApiError(StatusCode::FORBIDDEN, refusal))
}

fn forwarded_session(s: &AppState, sender: &str, session_id: &str) -> ApiResult<()> {
    let row = s
        .store()
        .get_session(session_id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such session".into()))?;
    owned_here(s, &row.node_id, "session")?;
    sender_in_channel(s, sender, &row.channel, "session")
}

fn owned_here(s: &AppState, owner: &str, what: &str) -> ApiResult<()> {
    if owner == s.node_id {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            format!("this {what} belongs to another node; send the command to its owner"),
        ))
    }
}

fn sender_in_channel(s: &AppState, sender: &str, channel: &str, what: &str) -> ApiResult<()> {
    if shares(s, sender, channel) {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            format!("sender is not a member of this {what}'s channel"),
        ))
    }
}

/// A session's card answered from a peer: the session is this node's, and
/// the sender is shown its channel.
fn answered_session(s: &AppState, sender: &str, session_id: &str) -> ApiResult<()> {
    let row = s
        .store()
        .get_session(session_id)?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such session".into()))?;
    owned_here(s, &row.node_id, "session")?;
    sender_shown(s, sender, &row.channel, "session")
}

fn sender_shown(s: &AppState, sender: &str, channel: &str, what: &str) -> ApiResult<()> {
    if shown_to(s, sender, channel) {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            format!("sender is not a member of this {what}'s channel or of the mesh"),
        ))
    }
}

/// Whether `channel`'s cards are shown on `sender` (#1297): this node is a
/// member of the channel, and the sender is too or is a member of the mesh
/// (which, where the operator key signs a node list, that list names). Such
/// a sender may answer the channel's cards, decide its reviews and read
/// them, diffs included; it starts, prompts and stops nothing there.
fn shown_to(s: &AppState, sender: &str, channel: &str) -> bool {
    if shares(s, sender, channel) {
        return true;
    }
    let held_here = s
        .store()
        .nodes_in_channel(channel)
        .is_ok_and(|members| members.contains(&s.node_id));
    let in_mesh = s
        .store()
        .nodes_in_channel(proto::frame::MESH_CHANNEL)
        .is_ok_and(|members| members.iter().any(|m| m == sender));
    held_here && in_mesh && crate::node_list::admits(s.store(), sender)
}

/// Whether `sender` and this node are both members of `channel`.
fn shares(s: &AppState, sender: &str, channel: &str) -> bool {
    s.store()
        .nodes_in_channel(channel)
        .is_ok_and(|members| members.iter().any(|m| m == sender) && members.contains(&s.node_id))
}

/// A peer confirmed it imported a package this node exported as a move:
/// close the session the package moved, naming the session that carries the
/// work on. Only the package's destination may confirm it (any member of its
/// channel, for a portable package with none), and only a move closes
/// anything. A repeated confirmation changes nothing.
async fn close_moved_source(
    s: &AppState,
    sender: &str,
    transfer_id: &str,
    session_id: &str,
) -> ApiResult<serde_json::Value> {
    let row = s
        .store()
        .transfer(transfer_id)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such transfer"))?;
    let transfer: SignedTransfer = serde_json::from_str(&row.package_json).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stored transfer is corrupt",
        )
    })?;
    if transfer.payload.origin_node != s.node_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this transfer was not exported by this node",
        ));
    }
    let allowed = match transfer.payload.target_node.as_deref() {
        Some(target) => target == sender,
        None => shares(s, sender, &transfer.payload.channel),
    };
    if !allowed {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "only the node this transfer was sent to can confirm its import",
        ));
    }
    let source = transfer
        .payload
        .source
        .as_ref()
        .filter(|source| {
            matches!(
                source.intent,
                transfers::TransferIntent::Move | transfers::TransferIntent::Fork
            )
        })
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "this transfer is not a move; its source is left as it is",
            )
        })?;
    if session_id.is_empty() || session_id.len() > 64 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the importing session id is malformed",
        ));
    }
    // A fork leaves its source running: the source only records where its
    // fork started, so its page lists it.
    if source.intent == transfers::TransferIntent::Fork {
        let recorded = super::fork::record_forked(
            s,
            &source.session_id,
            super::fork::Forked {
                to_session: session_id,
                to_node: sender,
                branch: transfer
                    .payload
                    .fork
                    .as_ref()
                    .map(|fork| fork.branch.as_str())
                    .unwrap_or_default(),
                head_sha: transfer.payload.candidate["head_sha"]
                    .as_str()
                    .unwrap_or_default(),
                transfer_id: Some(transfer_id),
            },
        );
        if recorded {
            s.store().append_transfer_event(
                transfer_id,
                "fork_started",
                Some(session_id),
                Some(&source.session_id),
            )?;
        }
        return Ok(json!({
            "source_session": source.session_id,
            "closed": false,
            "forked": recorded,
        }));
    }
    let closed = s
        .manager
        .end_moved(&source.session_id, session_id, sender, transfer_id)
        .await?;
    if closed {
        s.store().append_transfer_event(
            transfer_id,
            "source_closed",
            Some(session_id),
            Some(&source.session_id),
        )?;
    }
    Ok(json!({ "source_session": source.session_id, "closed": closed }))
}

/// Commands other nodes forward to this one run exactly as local requests do.
#[async_trait::async_trait]
impl crate::mesh::forward::CommandExecutor for AppState {
    async fn push_reviews(&self, ids: &[String]) {
        push_watched_reviews(self, ids).await;
    }

    async fn transfer_staged(&self, sender: &str, transfer_id: &str) {
        match start_staged_fork(self, sender, transfer_id).await {
            Ok(Some(started)) => tracing::info!(
                from = %sender,
                transfer = %transfer_id,
                session = %started["session"]["id"].as_str().unwrap_or_default(),
                "fork started from a peer's session"
            ),
            Ok(None) => {}
            Err(ApiError(_, error)) => {
                tracing::warn!(
                    from = %sender,
                    transfer = %transfer_id,
                    %error,
                    "fork from a peer's session not started; it stays staged for an import"
                );
                // Its card in the home queue says why.
                let _ = self
                    .store()
                    .kv_put(&format!("{TRANSFER_START_ERROR}{transfer_id}"), &error);
            }
        }
        transfers_changed(self);
    }

    async fn execute(
        &self,
        sender: &str,
        command: proto::frame::Command,
    ) -> Result<serde_json::Value, String> {
        use proto::frame::Command as C;
        let admitted = match authorise_forwarded(self, sender, &command) {
            Ok(admitted) => admitted,
            Err(ApiError(_, refusal)) => {
                tracing::warn!(from = %sender, error = %refusal, "mesh command refused");
                if let Some(mesh) = &self.mesh {
                    mesh.note_refusal(format!("command from {sender}: {refusal}"));
                }
                return Err(refusal);
            }
        };
        if let Some(admitted) = &admitted {
            tracing::info!(from = %sender, actor = %admitted.actor(), summary = %admitted.summary, "admin command from a peer admitted");
        }
        let r: Result<serde_json::Value, ApiError> = match command {
            C::EvidenceCandidate { request } => {
                crate::http::evidence::forwarded_candidate_evidence(self, sender, request)
            }
            C::EvidenceCandidates { query } => {
                crate::http::evidence::forwarded_candidates(self, sender, query)
            }
            C::ReviewWatch { request } => forwarded_review_watch(self, sender, request).await,
            C::ReviewUnwatch { request } => forwarded_review_unwatch(self, sender, request).await,
            C::ReviewRead { request } => forwarded_review_read(self, sender, request).await,
            C::ListingRead { channel } => forwarded_listing_read(self, &channel),
            // Checked there: the sender and this node on the schedule's
            // channel, as for a forwarded session start.
            C::Schedule {
                action,
                schedule_id,
                body,
            } => super::schedules::forwarded(self, sender, &action, schedule_id, body),
            // Scoped by `forwarded_scope`: owned here, the sender on its channel.
            C::ReviewThread { review_id, change } => {
                super::threads::forwarded(self, &review_id, change).await
            }
            C::TransferImported {
                transfer_id,
                session_id,
            } => close_moved_source(self, sender, &transfer_id, &session_id).await,
            C::Create { spec, work_item } => {
                async {
                    let mut spec: NewSession = serde_json::from_value(spec).map_err(|error| {
                        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
                    })?;
                    let members = self.store().nodes_in_channel(&spec.channel)?;
                    if !members.iter().any(|member| member == sender)
                        || !members.contains(&self.node_id)
                        || spec
                            .node_id
                            .as_deref()
                            .is_some_and(|node| node != self.node_id)
                    {
                        return Err(ApiError::new(
                            StatusCode::FORBIDDEN,
                            "sender and destination must belong to the task channel",
                        ));
                    }
                    // The repository is resolved here, on this node's disk:
                    // a forge identity is this node's managed clone of it,
                    // which the start makes with this node's own forge
                    // credential when there is none yet. A sender older than
                    // identity forwarding sends its own clone's path, which
                    // names the repository it meant. Anything this node would
                    // refuse is refused before the item is written, in words
                    // that say which node refused it: relayed, "this node"
                    // reads as the sender.
                    if spec.workspace_id.is_none() {
                        let state_dir = Config::state_dir();
                        let named = spec.repo_path.trim();
                        if let Some(identity) = crate::forge::identity_in_managed_spelling(named)
                            .filter(|_| {
                                let path = std::path::Path::new(named);
                                !path.starts_with(crate::forge::managed_root(&state_dir))
                                    && crate::forge::managed_identity(&state_dir, path).is_none()
                            })
                        {
                            spec.repo_path = identity;
                        }
                        crate::forge::session_repo(&state_dir, spec.repo_path.trim()).map_err(
                            |why| {
                                ApiError::new(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    format!("{}: {why}", self.cfg.node_name),
                                )
                            },
                        )?;
                    }
                    if let Some(change) = work_item {
                        if change.table != "work_item"
                            || change.op != proto::frame::ChangeOp::Upsert
                            || change.site != sender
                            || spec.work_item_id.as_deref() != Some(change.id.as_str())
                            || change.row["channel"].as_str() != Some(spec.channel.as_str())
                        {
                            return Err(ApiError::new(
                                StatusCode::FORBIDDEN,
                                "the task prerequisite must be the sender's matching work item",
                            ));
                        }
                        self.store().apply_changes(
                            sender,
                            &spec.channel,
                            std::slice::from_ref(&change),
                        )?;
                        self.manager
                            .bus()
                            .publish_untapped(crate::stream::Frame::Changes {
                                channel: spec.channel.clone(),
                                changes: vec![change],
                            });
                    }
                    self.manager
                        .create(spec)
                        .await
                        .map(|row| json!(row))
                        .map_err(Into::into)
                }
                .await
            }
            C::Prompt { session_id, text } => self
                .manager
                .prompt(&session_id, text)
                .await
                .map(|prompted| match prompted {
                    Prompted::Sent => json!({ "accepted": true }),
                    Prompted::Queued { message_id } => {
                        json!({ "accepted": true, "queued_message": message_id })
                    }
                    // Unreachable here: a forwarded prompt is for a session
                    // this node owns, never relayed on.
                    Prompted::QueuedForOwner { .. } => json!({ "accepted": true }),
                })
                .map_err(Into::into),
            C::Answer {
                permission_id,
                option_id,
                arguments,
                reason,
                notes,
                arguments_hash,
                preview_hash,
                statement: _,
            } => {
                let answer = crate::session::OperatorAnswer {
                    option_id,
                    arguments,
                    reason,
                    notes,
                    arguments_hash,
                    preview_hash,
                    by: Some({
                        let through = self
                            .store()
                            .get_node(sender)
                            .ok()
                            .flatten()
                            .map(|n| n.name)
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| format!("node {sender}"));
                        match &admitted {
                            // Which of the peer's operator sessions
                            // confirmed it with a passkey.
                            Some(admitted) => {
                                format!("operator (through {through}, {})", admitted.actor())
                            }
                            None => format!("operator (through {through})"),
                        }
                    }),
                    statement: None,
                };
                let answered = match super::mesh_cards::answer(self, &permission_id, &answer).await
                {
                    Some(answered) => answered,
                    None => self.manager.answer(&permission_id, answer).await,
                };
                answered
                    .map(|_| json!({ "answered": true }))
                    .map_err(Into::into)
            }
            C::AnswerQuestion {
                question_id,
                choice,
                text,
            } => {
                answer_question(
                    self,
                    &question_id,
                    OperatorAnswerBody {
                        answer: None,
                        choice,
                        text,
                    },
                )
                .await
            }
            C::Kill { session_id } => self
                .manager
                .stop(&session_id)
                .await
                .map(|_| json!({ "stopped": true }))
                .map_err(Into::into),
            C::Pause { session_id, reason } => self
                .manager
                .pause(&session_id, reason)
                .await
                .map(|_| json!({ "paused": true }))
                .map_err(Into::into),
            C::Resume { session_id, reason } => self
                .manager
                .resume(&session_id, reason)
                .await
                .map(|_| json!({ "resumed": true }))
                .map_err(Into::into),
            C::Verdict {
                review_id,
                verdict,
                reason,
                title,
                body,
                patch,
                head_sha,
                revision_id,
                outputs,
                opener,
            } => {
                async {
                    let review = self
                        .store()
                        .get_review(&review_id)?
                        .ok_or(ApiError(StatusCode::NOT_FOUND, "no such review".into()))?;
                    if !shown_to(self, sender, &review.channel) {
                        Err(ApiError::new(
                            StatusCode::FORBIDDEN,
                            "sender is not a member of this review channel",
                        ))
                    } else {
                        decide_local(
                            self,
                            &review_id,
                            VerdictBody {
                                verdict,
                                reason,
                                title,
                                body,
                                patch,
                                head_sha,
                                revision_id,
                                // A malformed edit from a peer is refused, not
                                // silently replaced by the revision's own.
                                outputs: match outputs.map(serde_json::from_value).transpose() {
                                    Ok(outputs) => outputs,
                                    Err(error) => {
                                        return Err(ApiError(
                                            StatusCode::UNPROCESSABLE_ENTITY,
                                            format!("the edited outputs are not valid: {error}"),
                                        ))
                                    }
                                },
                                opener,
                            },
                        )
                        .await
                    }
                }
                .await
            }
            // The provider commands run exactly what a local request would:
            // the login subprocess, its stdin, and the lifted credential all
            // stay on this node. Only the URL and the ack travel.
            C::ProviderConnect {
                name,
                channels,
                share,
                replace,
                ..
            } => {
                let owner = crate::providers::LoginOwner::Peer(sender.to_string());
                // Signing in again keeps the channels of the sign-in it
                // replaces; only a new sign-in names its own.
                // A new sign-in's channels are refused before any provider
                // is asked.
                let chosen = match &replace {
                    Some(_) => Ok(None),
                    None => chosen_channels(self.store(), channels, false).map(Some),
                };
                let started = match chosen.and_then(|chosen| Ok((providers_of(self)?, chosen))) {
                    Ok((providers, None)) => {
                        let credential = replace.as_deref().unwrap_or_default();
                        Ok((
                            providers.clone(),
                            providers
                                .connect_again(&name, credential, owner.clone(), false)
                                .await,
                        ))
                    }
                    Ok((providers, Some(channels))) => Ok((
                        providers.clone(),
                        providers
                            .connect(&name, channels, share, owner.clone(), false)
                            .await,
                    )),
                    Err(error) => Err(error),
                };
                match started {
                    Ok((providers, result)) => result
                        .inspect(|_| {
                            // The code that finishes this sign-in rides on
                            // this confirmation (`mesh::admin::admit`).
                            if let Some(admitted) = &admitted {
                                providers.confirm_login(&name, &owner, &admitted.actor());
                            }
                        })
                        .and_then(|result| {
                            serde_json::to_value(result).map_err(|error| {
                                crate::providers::ProviderError::Failed(error.to_string())
                            })
                        })
                        .map_err(provider_err),
                    Err(error) => Err(error),
                }
            }
            C::ProviderCode { name, code, .. } => match providers_of(self) {
                Ok(providers) => providers
                    .code(
                        &name,
                        &code,
                        &crate::providers::LoginOwner::Peer(sender.to_string()),
                    )
                    .await
                    .map(|_| json!({ "ok": true }))
                    .map_err(provider_err),
                Err(error) => Err(error),
            },
            // On the operator's word for exactly this removal (`admit`), as
            // this node's own operator would make it.
            C::ProviderDisconnect {
                name,
                sign_in,
                confirm,
                ..
            } => {
                disconnect_as(
                    self,
                    &name,
                    DisconnectBody { confirm, sign_in },
                    &crate::providers::LoginOwner::Peer(sender.to_string()),
                )
                .await
            }
            // As the owner's own operator would start one from the review
            // page, on the statement `authorise_forwarded` spent; a refusal
            // goes back to the sender in this node's words.
            C::StartReviewer {
                review_id,
                revision_id,
                ..
            } => start_reviewer_here(self, &review_id, revision_id.as_deref()).await,
            // `authorise_forwarded` admitted the sender as an admin peer,
            // and for an edit spent the statement it carries.
            C::ConfigRead => Ok(super::config_api::peer_read(self).await),
            C::AdminRequest {
                method, path, body, ..
            } => {
                super::peer_admin::run_for_peer(
                    self,
                    sender,
                    &method,
                    &path,
                    body,
                    admitted.as_ref(),
                )
                .await
            }
            C::ConfigPatch {
                expected_hash, ops, ..
            } => match &admitted {
                Some(admitted) => {
                    Ok(super::config_api::peer_patch(self, &expected_hash, &ops, admitted).await)
                }
                None => Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "an edit from a peer must carry its operator's statement".into(),
                )),
            },
            C::OperatorNotify {
                channel,
                notification_id,
                title,
                body,
                path,
                device_ids,
            } => {
                let members = self
                    .store()
                    .nodes_in_channel(&channel)
                    .map_err(|e| e.to_string())?;
                if !members.contains(&sender.to_string()) || !members.contains(&self.node_id) {
                    Err(ApiError(
                        StatusCode::FORBIDDEN,
                        "sender is not a member of this notification channel".into(),
                    ))
                } else if !valid_operator_notification(&title, &body, &path, &device_ids) {
                    Err(ApiError(
                        StatusCode::BAD_REQUEST,
                        "invalid operator notification".into(),
                    ))
                } else {
                    let bindings = self
                        .store()
                        .channel_get(&channel)
                        .map_err(|e| e.to_string())?
                        .and_then(|row| {
                            serde_json::from_str::<serde_json::Value>(&row.bindings_json).ok()
                        })
                        .unwrap_or_else(|| json!({}));
                    if !crate::notify::enabled(&bindings) {
                        Err(ApiError(
                            StatusCode::CONFLICT,
                            "notifications are disabled for this channel".into(),
                        ))
                    } else if !self
                        .store()
                        .claim_operator_notification(
                            &format!("remote:{sender}:{notification_id}"),
                            &notification_id,
                            60_000,
                        )
                        .map_err(|e| e.to_string())?
                    {
                        Ok(json!({ "deduplicated": true }))
                    } else if !self
                        .store()
                        .claim_operator_notification_rate(&channel, sender, 10, 60_000)
                        .map_err(|e| e.to_string())?
                    {
                        let _ = self.store().release_operator_notification(&notification_id);
                        Err(ApiError(
                            StatusCode::TOO_MANY_REQUESTS,
                            "operator notification rate limit exceeded".into(),
                        ))
                    } else {
                        let attempts = crate::notify::send_operator(
                            self.store(),
                            &self.cfg,
                            &notification_id,
                            title,
                            body,
                            path,
                            &device_ids,
                        )
                        .await;
                        Ok(json!({ "deduplicated": false, "attempts": attempts }))
                    }
                }
            }
        };
        r.map_err(|e| e.1)
    }
}

// ---------------------------------------------------------------------------
// Settings: standing a node up without a shell on it.
// ---------------------------------------------------------------------------

/// What `POST /api/boundary/check` may ask: `deep` also probes egress from
/// inside the boundary, as `tracon check-boundary --deep` does.
#[derive(Debug, Default, Deserialize)]
pub struct BoundaryCheckBody {
    #[serde(default)]
    pub deep: bool,
}

/// Re-run the boundary checks and record the verdict.
///
/// The refusal is a snapshot taken at startup, and an operator who has just
/// started the runtime or run setup should not have to restart the node to be
/// believed. Publishing the node frame is what clears the banner live. It is
/// also how `tracon check-boundary` reaches a serving node whose runtime it
/// cannot share (a Kubernetes node holds the sandbox port).
pub async fn recheck_boundary(
    State(s): State<AppState>,
    body: Option<Json<BoundaryCheckBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let deep = body.map(|Json(b)| b.deep).unwrap_or(false);
    recheck_boundary_with(s, deep).await
}

/// [`recheck_boundary`], `deep` or not.
pub(crate) async fn recheck_boundary_with(
    s: AppState,
    deep: bool,
) -> ApiResult<Json<serde_json::Value>> {
    // Each of the node's runtimes, in its order; a node that declares none
    // has none to check. On a node with several, each check names the
    // runtime it checked.
    let backends = s.manager.backends().clone();
    let several = backends.several();
    let mut checks = Vec::new();
    let mut providers = Vec::new();
    for backend in backends.in_order() {
        let mut report = backend.check_all(&s.cfg, deep).await;
        crate::boundary::reconcile::hold_unpinned(
            &mut report,
            super::self_reconciles(&s.cfg),
            &s.cfg,
        );
        // The runtime, shown beside its checks.
        if let Some(mut provider) =
            crate::provider::backend_report(backend.describe(), &s.cfg, &report)
        {
            // A cluster's room for a session, which placement counts beside
            // the session count; a machine's sessions and checks against
            // their limits.
            provider.room = backend.room(None).await.map(|read| match read {
                Ok(fit) => crate::provider::Room::Read(fit),
                Err(unread) => crate::provider::Room::Unread { unread },
            });
            provider.load = s.manager.local_load(backend.kind()).await;
            providers.push(provider);
        }
        let report = match several {
            true => report.of_runtime(backend.kind()),
            false => report,
        };
        checks.extend(report.checks);
    }
    let report = crate::boundary::BoundaryReport { checks };
    let row = reverify(&s)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        json!({ "state": row.state, "checks": report, "providers": providers }),
    ))
}

/// Verify the boundary, record the verdict, and tell every client.
pub(crate) async fn reverify(s: &AppState) -> anyhow::Result<crate::store::NodeRow> {
    let backends = s.manager.backends().clone();
    let row = super::verify_node(
        s.store(),
        &s.cfg,
        s.adapter.as_ref(),
        &backends,
        &s.node_id,
        None,
    )
    .await?;
    if let Ok(v) = node_json(s) {
        s.manager.bus().publish(crate::stream::Frame::Node(v));
    }
    // The startup probe runs before the gateway is up and is refused, which
    // leaves whatever list the node last held — after a harness switch, the
    // previous harness's. A boundary that now passes is when the probe can
    // answer, so it asks then.
    if row.state == "ready" {
        let probe = s.clone();
        tokio::spawn(async move {
            let backend = probe.manager.backend().clone();
            let _ = probe_models_into_store(&probe, backend.as_ref()).await;
        });
    }
    Ok(row)
}

#[derive(Deserialize)]
pub struct SetupBody {
    #[serde(default)]
    pub rebuild: bool,
}

/// Build the network, gateway and images this node's boundary needs, then
/// re-check: `tracon setup` through the node, which is how the CLI sets up a
/// node that is running (a setup in its own process would leave this one's
/// sandbox base unpinned). A node sets its boundary up by itself as it
/// starts and retries a failed setup for a while; this is the operator's
/// way to try again at once, from the CLI or Settings › Nodes. Blocking:
/// image builds are minutes, not seconds, and there is nothing useful to
/// show mid-flight that the verdict does not say better. One the node is
/// already running is waited for, inside the same ten minutes.
pub async fn run_setup(
    State(s): State<AppState>,
    super::auth::AdminAction(body): super::auth::AdminAction<Option<Json<SetupBody>>>,
) -> ApiResult<Json<serde_json::Value>> {
    let rebuild = body.map(|b| b.rebuild).unwrap_or(false);
    if s.cfg.runtime.is_empty() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("nothing to set up: {}", crate::config::NO_RUNTIME),
        ));
    }
    let backends = s.manager.backends().clone();
    let each = backends.each();
    tokio::time::timeout(
        std::time::Duration::from_secs(600),
        crate::boundary::reconcile::operator_setup_each(&each, &s.cfg, rebuild),
    )
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::GATEWAY_TIMEOUT,
            "setup is still running after ten minutes; check the node's log".into(),
        )
    })?
    .map_err(|e| ApiError(StatusCode::CONFLICT, e.to_string()))?;
    recheck_boundary_with(s, false).await
}

#[derive(Deserialize)]
pub struct ChannelBody {
    pub name: String,
}

/// Create a channel: mint its key here and record that this node holds it.
pub async fn create_channel(
    State(s): State<AppState>,
    Json(body): Json<ChannelBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let identity = crate::mesh::identity::load_or_generate()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .0;
    let (created, note) =
        crate::mesh::channels::create_and_sync(s.store(), &identity, &body.name, &s.cfg)
            .await
            .map_err(|e| match e {
                crate::mesh::channels::ChannelError::Name => {
                    ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string())
                }
                other => ApiError(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
            })?;
    Ok(Json(
        json!({ "name": body.name, "created": created.minted, "note": note }),
    ))
}

#[derive(Deserialize)]
pub struct ImportBody {
    pub toml: String,
}

/// Seal credentials handed over as text. The paste is the same secret the
/// file would have held, and it is never written to disk in the clear.
pub async fn import_credentials(
    State(s): State<AppState>,
    super::auth::AdminAction(Json(body)): super::auth::AdminAction<Json<ImportBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let parsed = crate::broker::Broker::parse_text(&body.toml)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    if parsed.is_empty() {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "no credentials in that; expected [credentials.<name>] tables".into(),
        ));
    }
    let identity = crate::mesh::identity::load_or_generate()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .0;
    let (names, shared) = {
        let mut broker = s.tools.broker.write().unwrap();
        let mut staged = broker.clone();
        let mut names = Vec::new();
        let mut shared = serde_json::Map::new();
        for (name, cred) in parsed.iter() {
            let carried = staged.import(name, cred.clone(), &s.node_id);
            if !carried.is_empty() {
                shared.insert(name.to_string(), json!(carried));
            }
            names.push(name.to_string());
        }
        staged
            .save(&identity.credential_store_key())
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        *broker = staged;
        (names, shared)
    };
    for (name, nodes) in &shared {
        tracing::warn!(
            credential = %name,
            holders = %nodes,
            "import replaced a shared credential; its holders keep the old value until it is shared again, and a later rm still revokes their copies"
        );
    }
    // Names only: a value that went in never comes back out. `shared` names
    // the nodes still holding a copy of what each import replaced.
    Ok(Json(json!({ "imported": names, "shared": shared })))
}

/// Remove one sealed credential from the running broker and its store. An
/// admin action, as importing one is: revoking a credential at the node is
/// the only removal that takes effect at once, since a node brokers the copy
/// it holds, not the file.
pub async fn delete_credential(
    State(s): State<AppState>,
    Path(name): Path<String>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    remove_credential(&s, &name).map(Json)
}

/// `DELETE /api/credentials/import`: the import route is a static one, and
/// would otherwise answer a credential named `import` with a 405.
pub async fn delete_credential_named_import(
    State(s): State<AppState>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    remove_credential(&s, "import").map(Json)
}

/// `DELETE /api/credentials/revokes`, for the same reason.
pub async fn delete_credential_named_revokes(
    State(s): State<AppState>,
    super::auth::AdminAction(()): super::auth::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    remove_credential(&s, "revokes").map(Json)
}

/// Staged, saved, then swapped in, as a forge token's removal is. The store
/// keeps a tombstone, so a peer handing the credential back does not restore
/// it. When this node is the origin of the credential's sign-in, every other
/// node it lists is owed a revoke, recorded before the store loses the
/// credential (a removal saved without it would never be sent), queued at
/// the hub, and redelivered until it is answered; the answer names those
/// peers, all pending, and `GET /api/credentials/revokes` follows them. A
/// copy another node signed in or shared is this node's to drop and no
/// more: nothing is sent, and the answer names that origin.
fn remove_credential(s: &AppState, name: &str) -> ApiResult<serde_json::Value> {
    let key = crate::mesh::identity::load_or_generate()
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .0
        .credential_store_key();
    let (removed, revoke_id) = {
        let mut broker = s.tools.broker.write().unwrap();
        let mut staged = broker.clone();
        let Some(removed) = staged.revoke(name) else {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                format!("no credential named {name}"),
            ));
        };
        let peers = removed.revoke_targets(&s.node_id);
        let revoke_id = match peers.is_empty() {
            true => None,
            false => Some(s.store().create_credential_revoke(
                name,
                removed.grant_id.as_deref(),
                removed.grant_version,
                &peers,
            )?),
        };
        if let Err(error) = staged.save(&key) {
            // Still held here, so owed to no one.
            if let Some(id) = &revoke_id {
                let _ = s.store().cancel_credential_revoke(id);
            }
            return Err(ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                error.to_string(),
            ));
        }
        *broker = staged;
        (removed, revoke_id)
    };
    // A provider's credential goes the way a disconnect takes it, so the
    // providers frame and what peers are told catch up now rather than at
    // the next publish. Not a refusal: revoking a leaked token stays one
    // command.
    if let (Some(provider), Some(providers)) = (&removed.provider, s.manager.providers()) {
        providers.credential_removed(provider, name);
    }
    let Some(revoke_id) = revoke_id else {
        let origin = (!removed.originates_at(&s.node_id)).then(|| removed.origin());
        return Ok(json!({ "removed": name, "revoke": null, "origin": origin.flatten() }));
    };
    // Without a hub the record waits: the node delivers it once one is
    // configured and reached.
    if let Some(mesh) = &s.mesh {
        if let Err(error) = mesh.dispatch_credential_revoke(&revoke_id) {
            tracing::warn!(%error, credential = %name, "credential revoke not queued; reconciled later");
        }
    }
    let targets = s.store().credential_revoke_targets(&revoke_id)?;
    Ok(json!({ "removed": name, "revoke": revoke_json(&revoke_id, name, &targets) }))
}

/// One revoke as the CLI and the interface read it: the peers that dropped
/// their copy or held none, those that answered they kept theirs, those
/// still pending, and those given up on, each with what was last recorded.
fn revoke_json(
    revoke_id: &str,
    name: &str,
    targets: &[crate::store::CredentialRevokeTargetRow],
) -> serde_json::Value {
    let ids = |keep: fn(&crate::store::CredentialRevokeTargetRow) -> bool| -> Vec<String> {
        targets
            .iter()
            .filter(|t| keep(t))
            .map(|t| t.node_id.clone())
            .collect()
    };
    json!({
        "id": revoke_id,
        "name": name,
        "confirmed": ids(|t| t.confirmed() && !t.kept()),
        "kept": ids(|t| t.kept()),
        "pending": ids(|t| !t.confirmed() && !t.abandoned()),
        "abandoned": ids(|t| t.abandoned()),
        "targets": targets,
    })
}

/// `GET /api/credentials/revokes`: every revoke this node owes, newest first,
/// with which peers have confirmed it.
pub async fn list_credential_revokes(
    State(s): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let rows = s.store().credential_revokes()?;
    let mut out: Vec<serde_json::Value> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let id = rows[i].revoke_id.clone();
        let end = rows[i..]
            .iter()
            .position(|t| t.revoke_id != id)
            .map_or(rows.len(), |n| i + n);
        out.push(revoke_json(&id, &rows[i].name, &rows[i..end]));
        i = end;
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
pub struct CreateProviderBody {
    pub name: String,
    pub upstream: String,
    pub shape: String,
    /// The already-sealed credential this provider injects — seal it first
    /// through `/api/credentials/import`, then create the provider naming it.
    pub credential: String,
    #[serde(default)]
    pub login: Option<String>,
}

/// The shapes the gateway knows how to inject a credential for. Kept in sync
/// with `Config::Provider::shape`'s doc comment, not derived from it: there
/// is no enum to match on, just the three strings the gateway understands.
const KNOWN_SHAPES: &[&str] = &[
    crate::config::SHAPE_ANTHROPIC,
    crate::config::SHAPE_OPENAI,
    crate::config::SHAPE_OPENAI_CODEX,
];

/// Register a new provider naming an already-sealed credential. An admin
/// action (a passkey off this machine), like every `node.toml` write: this
/// decides which upstream the gateway forwards the credential to and, on a
/// new host, adds to the allowlist it dials. The write is decided against
/// the file as it is now and its prompt made as every `node.toml` edit's is
/// (`config_prompt`): the full upstream, the credential, the allowlist entry
/// it adds, and that it replaces a built-in provider when it does.
pub async fn create_provider(
    State(s): State<AppState>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    let raw: serde_json::Value = req.json()?;
    super::config_api::refuse_hidden(&raw)?;
    let mut body: CreateProviderBody = serde_json::from_value(raw).map_err(|e| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("the request body does not read: {e}"),
        )
    })?;
    // The gateway adds `/v1` to these two shapes' paths itself.
    if body.shape != crate::config::SHAPE_OPENAI_CODEX {
        body.upstream = crate::local_server::normalize(&body.upstream);
    }
    let host = check_new_provider(&body)?;
    let (text, hash, cfg) = super::config_api::read_now()?;
    let ops = provider_ops(&cfg, &body, &host)?;
    let (_, summary) = super::config_api::prompt(&text, &ops)?;
    req.confirm(&s, &summary).await?;
    let outcome = crate::config::edit::edit_live(
        &s.cfg,
        s.store(),
        &ops,
        Some(&hash),
        "Connections (add a provider)",
    )
    .map_err(super::config_api::edit_refusal)?;
    let (restart_required, pending) = super::config_api::restart_owed(&s, &outcome).await;
    Ok(Json(json!({
        "created": body.name,
        "restart_required": restart_required || outcome.restart_required,
        "pending_restart": pending,
        "hash": outcome.new_hash,
    })))
}

/// A provider's or a credential's name: short, and plain enough to read in
/// a prompt as what it is.
fn plain_name(value: &str, what: &str, max: usize, upper: bool) -> ApiResult<()> {
    let ok = !value.is_empty()
        && value.chars().count() <= max
        && value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && value.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || c == '-'
                || c == '_'
                || (upper && (c.is_ascii_uppercase() || c == '.'))
        });
    match ok {
        true => Ok(()),
        false => Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "{what} must be 1 to {max} characters of {}, starting with a letter or digit",
                if upper {
                    "letters, digits, `.`, `-` and `_`"
                } else {
                    "lowercase letters, digits, `-` and `_`"
                }
            ),
        )),
    }
}

/// What a new provider's upstream host is, or why the body cannot be one.
fn check_new_provider(body: &CreateProviderBody) -> ApiResult<String> {
    plain_name(&body.name, "name", 32, false)?;
    plain_name(&body.credential, "credential", 64, true)?;
    if let Some(login) = &body.login {
        plain_name(login, "login", 32, false)?;
    }
    if !KNOWN_SHAPES.contains(&body.shape.as_str()) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "unknown shape {:?}; expected one of {KNOWN_SHAPES:?}",
                body.shape
            ),
        ));
    }
    let url = reqwest::Url::parse(&body.upstream).map_err(|e| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("upstream is not a valid URL: {e}"),
        )
    })?;
    let host = url
        .host_str()
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "upstream has no host".into(),
            )
        })?
        .to_string();
    Ok(host)
}

/// The edit that adds the provider `body` names to `cfg` (the file as it
/// loads now), with its upstream's `host` on the allowlist.
fn provider_ops(
    cfg: &Config,
    body: &CreateProviderBody,
    host: &str,
) -> ApiResult<Vec<crate::config::Op>> {
    let name = body.name.as_str();
    // A built-in the file does not name is the operator's to take over:
    // `openai` is always present, and this is how it gets its upstream and key.
    if cfg.declared_providers.contains(name) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("providers.{name} already exists"),
        ));
    }
    if cfg.providers.get(name).is_some_and(|p| p.login.is_some()) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("{name} is the subscription sign-in; give the API-key provider another name"),
        ));
    }
    let mut ops = Vec::new();
    // The upstream must also pass the egress allowlist, same as every other
    // gateway call — but here the operator is *adding* the provider, so a
    // host that isn't allowed yet is added rather than refused.
    let allowed = crate::gateway::proxy::Allowlist::new(&cfg.gateway.allow_hosts)
        .map(|a| a.allows(host))
        .unwrap_or(false);
    if !allowed {
        let mut hosts = cfg.gateway.allow_hosts.clone();
        hosts.push(crate::gateway::proxy::anchor_literal_host(host));
        ops.push(crate::config::Op::set(
            crate::config::KeyPath::keys(&["gateway", "allow_hosts"]),
            hosts,
        ));
    }
    let provider = Provider {
        credential: body.credential.clone(),
        upstream: body.upstream.clone(),
        shape: body.shape.clone(),
        login: body.login.clone(),
        price: None,
        // None written: the node lists the provider's own (`catalogue`), and
        // a built-in provider never listed falls back on `default_models`.
        models: Vec::new(),
        ..Default::default()
    };
    ops.push(crate::config::Op::set_serialized(
        crate::config::KeyPath::keys(&["providers", name]),
        &provider,
    )?);
    Ok(ops)
}

/// Write the settings the Settings pane names (`settings::apply`). An admin
/// action, like every `node.toml` write: these keys decide which binaries
/// the node executes, so off this machine a passkey confirms it, and the
/// prompt lists what the patch changes. Decided against the version the
/// pane read (`expected_hash`, or `If-Match`), and written only over that
/// version, so what is written is what was confirmed. `PATCH /api/config`
/// is the whole-file form of the same thing.
pub async fn put_config(
    State(s): State<AppState>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::config_api::Refused> {
    let mut patch: serde_json::Value = req.json()?;
    super::config_api::refuse_hidden(&patch)?;
    let given = match patch
        .as_object_mut()
        .and_then(|o| o.remove("expected_hash"))
    {
        None => None,
        Some(serde_json::Value::String(hash)) => Some(hash),
        Some(_) => {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "expected_hash is the hash GET /api/config gave".into(),
            )
            .into())
        }
    };
    let expected = super::config_api::expected_version(given.as_deref(), &req)?;
    let (text, now) = super::config_api::read_expected(&expected)?;
    let planned = super::settings::apply(&now, &patch)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let (changes, summary) = super::config_api::prompt(&text, &planned.ops)?;
    if changes.is_empty() {
        return Ok(Json(json!({
            "changed": [],
            "restart_required": false,
            "hash": expected,
        })));
    }
    req.confirm(&s, &summary).await?;
    let outcome = crate::config::edit::edit_live(
        &s.cfg,
        s.store(),
        &planned.ops,
        Some(&expected),
        "Settings",
    )
    .map_err(super::config_api::edit_refusal)?;
    // The live keys apply now; the others wait for a restart, which the
    // node's restart status names (`GET /api/restart`).
    let (restart_required, pending) = super::config_api::restart_owed(&s, &outcome).await;
    super::config_api::reprobe_after(&s, &outcome);
    Ok(Json(json!({
        "changed": planned.changed,
        "restart_required": restart_required,
        "pending_restart": pending,
        "hash": outcome.new_hash,
    })))
}

/// The launch manifest an operator customizes a channel with, and what the
/// next launch would build from it.
///
/// Two things are shown rather than one: the *effective selection* — what is
/// in the store right now, with every warning the import recorded — and the
/// manifest it builds into, with its revision and digest. When those cannot
/// be reconciled the build error is shown in place of the manifest, because a
/// manifest that will not build is a launch that will fail, and an operator
/// should see that here rather than when a session refuses to start.
pub async fn get_manifest(
    State(s): State<AppState>,
    Query(q): Query<ChannelQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let channel = q.channel();
    let items = s.store().manifest_items(&channel)?;
    let recorded = s.store().manifest_latest(&channel)?;
    let built = build_manifest(&s, &channel);
    Ok(Json(json!({
        "channel": channel,
        "items": items,
        "recorded": recorded,
        "next": built.as_ref().ok(),
        "error": built.as_ref().err(),
    })))
}

/// Build a channel's manifest the way a launch would, without launching. The
/// provider set is the node's whole declaration rather than one session's
/// wiring: a session narrows it to what its channel can spend on, and this
/// pane is about the customization, not about one session's bindings.
///
/// The configuration read here is the *running* node's, not node.toml on disk.
/// A launch builds its manifest from the Arc this node took at startup, so
/// showing the file would show a manifest no session would get.
fn build_manifest(s: &AppState, channel: &str) -> Result<crate::manifest::LaunchManifest, String> {
    let (skills, instructions, agents) = s
        .store()
        .manifest_contents(channel)
        .map_err(|e| e.to_string())?;
    let cfg = &s.cfg;
    crate::manifest::build(crate::manifest::Inputs {
        channel,
        skills: crate::manifest::with_builtins(skills),
        instructions,
        agents,
        providers: cfg.providers.keys().cloned().collect(),
        policy_revision: s.manager.policy_version().to_string(),
    })
    .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
pub struct ChannelQuery {
    pub channel: Option<String>,
}

impl ChannelQuery {
    fn channel(&self) -> String {
        self.channel
            .clone()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_CHANNELS[0].to_string())
    }
}

#[derive(Deserialize)]
pub struct SkillImportBody {
    /// A directory on the node's own machine, or `<directory>#<git-rev>`.
    pub source: String,
    pub channel: Option<String>,
}

/// Import a skill package. Done at the node: this reads a directory (or a
/// revision of a repository) on the node's own machine, at a path the caller
/// names, and puts its contents where a harness will read and run them. A
/// caller elsewhere, passkey or not, does not get to have the node read a
/// host path of its choosing into a session; nothing it holds is uploaded
/// here.
pub async fn post_skill(
    _: super::auth::Loopback,
    State(s): State<AppState>,
    Json(body): Json<SkillImportBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let channel = body
        .channel
        .clone()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CHANNELS[0].to_string());
    let source = crate::manifest::parse_source(&body.source)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    let entry = crate::manifest::read_package(&source)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    // Refuse a name that already belongs to a *different* package before
    // writing. Re-importing the same source is an operator updating a package
    // they changed, and that is the only case where a name may be reused.
    for existing in s.store().manifest_items(&channel)? {
        if existing.kind == crate::store::KIND_SKILL
            && existing.name == entry.name
            && existing.source != entry.source
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "`{}` is already imported on `{channel}` from {}. A channel keeps one \
                     skill of a name: remove it first, or rename this package.",
                    entry.name, existing.source
                ),
            ));
        }
    }
    crate::channel_settings::writer(&s.cfg, s.store(), &channel)
        .map_err(|why| ApiError(StatusCode::CONFLICT, why))?;
    s.store().manifest_put_skill(&channel, &entry)?;
    publish_or_warn(
        crate::channel_settings::publish_manifest(
            &s.cfg,
            s.store(),
            &channel,
            crate::store::KIND_SKILL,
            &entry.name,
        ),
        &s,
    );
    Ok(Json(json!({
        "channel": channel,
        "name": entry.name,
        "digest": entry.digest,
        "source": entry.source,
        "files": entry.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        "warnings": entry.warnings,
        // Nothing running changes: the next launch on this channel builds a
        // new revision, and the sessions already up keep the one they staged.
        "applies_at": "next launch",
    })))
}

#[derive(Deserialize)]
pub struct ManifestTextBody {
    pub kind: String,
    pub name: String,
    pub body: String,
    pub channel: Option<String>,
}

/// Add or replace a standing instruction or an agent definition. An admin
/// action: what it writes is put where a harness will run it.
pub async fn put_manifest_text(
    State(s): State<AppState>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::passkey::Refusal> {
    let body: ManifestTextBody = req.json()?;
    let channel = body
        .channel
        .clone()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CHANNELS[0].to_string());
    manifest_item_names(
        &body.kind,
        &body.name,
        &channel,
        &[crate::store::KIND_INSTRUCTION, crate::store::KIND_AGENT],
        manifest_item_exists(&s, &channel, &body.kind, &body.name),
    )?;
    // What a harness will be told is shown, not only named: newlines and
    // tabs are written as escapes, and anything else a prompt could not show
    // is refused.
    if let Some(c) = super::config_api::hidden_char(&body.body, &['\n', '\t']) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "body holds U+{:04X}, a control, format or separator character a confirmation could not show",
                c as u32
            ),
        )
        .into());
    }
    let digest = crate::config::edit::hash(body.body.as_bytes());
    let head: String = body.body.chars().take(200).collect();
    let more = if body.body.chars().count() > 200 {
        "..."
    } else {
        ""
    };
    req.confirm(
        &s,
        &format!(
            "Set the {} {} on {}: {} bytes, sha256 {}, reading {}{more}",
            body.kind,
            super::config_prompt::quote(&body.name),
            super::config_prompt::quote(&channel),
            body.body.len(),
            &digest[..16],
            super::config_prompt::quote(&head),
        ),
    )
    .await?;
    crate::channel_settings::writer(&s.cfg, s.store(), &channel)
        .map_err(|why| ApiError(StatusCode::CONFLICT, why))?;
    s.store()
        .manifest_put_text(&channel, &body.kind, &body.name, &body.body)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    publish_or_warn(
        crate::channel_settings::publish_manifest(
            &s.cfg,
            s.store(),
            &channel,
            &body.kind,
            &body.name,
        ),
        &s,
    );
    Ok(Json(json!({ "channel": channel, "name": body.name })))
}

/// A name a new manifest item may take: 1 to 64 letters, digits, `.`, `-`
/// and `_`, starting with a letter or digit.
pub(crate) fn plain_item_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Whether the channel holds this item already: an item written under older
/// naming rules may still be replaced or removed by its name.
fn manifest_item_exists(s: &AppState, channel: &str, kind: &str, name: &str) -> bool {
    s.store()
        .manifest_item(channel, kind, name)
        .is_ok_and(|item| item.is_some())
}

/// A manifest item's kind, name and channel, as plain as a prompt needs
/// them: checked before anything is confirmed. A new name takes the strict
/// rule; the name of an item the channel `existing`ly holds passes if a
/// prompt can show every character of it, so items written under older
/// rules (run notes once were `Running <repo>`) can still be changed.
fn manifest_item_names(
    kind: &str,
    name: &str,
    channel: &str,
    kinds: &[&str],
    existing: bool,
) -> ApiResult<()> {
    if !kinds.contains(&kind) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("`{kind}` is not one of {}", kinds.join(", ")),
        ));
    }
    let plain = plain_item_name(name);
    let shown =
        existing && !name.trim().is_empty() && super::config_api::hidden_char(name, &[]).is_none();
    if !plain && !shown {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a name is 1 to 64 letters, digits, `.`, `-` and `_`, starting with a letter or digit"
                .into(),
        ));
    }
    if !proto::frame::valid_channel(channel) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "{} is not a channel name",
                super::config_prompt::quote(channel)
            ),
        ));
    }
    Ok(())
}

/// Remove one item from a channel's manifest. An admin action, as adding
/// one is; the prompt names the channel.
pub async fn delete_manifest_item(
    State(s): State<AppState>,
    Path((kind, name)): Path<(String, String)>,
    Query(q): Query<ChannelQuery>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::passkey::Refusal> {
    let channel = q.channel();
    manifest_item_names(
        &kind,
        &name,
        &channel,
        &[
            crate::store::KIND_SKILL,
            crate::store::KIND_INSTRUCTION,
            crate::store::KIND_AGENT,
        ],
        manifest_item_exists(&s, &channel, &kind, &name),
    )?;
    req.confirm(
        &s,
        &format!(
            "Remove the {kind} {} from {}",
            super::config_prompt::quote(&name),
            super::config_prompt::quote(&channel)
        ),
    )
    .await?;
    crate::channel_settings::writer(&s.cfg, s.store(), &channel)
        .map_err(|why| ApiError(StatusCode::CONFLICT, why))?;
    if !s.store().manifest_remove(&channel, &kind, &name)? {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("`{name}` is not a {kind} on `{channel}`"),
        )
        .into());
    }
    publish_or_warn(
        crate::channel_settings::publish_manifest(&s.cfg, s.store(), &channel, &kind, &name),
        &s,
    );
    Ok(Json(json!({ "channel": channel, "removed": name })))
}

#[derive(Deserialize)]
pub struct HubBody {
    pub hub_url: String,
}

fn validate_hub_base(value: &str) -> ApiResult<String> {
    let trimmed = value.trim();
    let url = reqwest::Url::parse(trimmed).map_err(|_| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hub URL must be a valid HTTPS URL".into(),
        )
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hub URL must have a host and no userinfo, query, or fragment".into(),
        ));
    }
    let literal_loopback = trimmed
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|authority| {
            ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
                authority == *host
                    || authority
                        .strip_prefix(host)
                        .is_some_and(|suffix| suffix.starts_with(':'))
            })
        });
    if url.scheme() != "https" && !(url.scheme() == "http" && literal_loopback) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "hub URL must use HTTPS; HTTP is allowed only on loopback".into(),
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// The first node: mint the mesh channel here and point this node at a hub.
/// An admin action, named in the prompt by the hub: this decides which hub
/// the node trusts, as `mesh.hub_url` does.
pub async fn mesh_init(
    State(s): State<AppState>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::passkey::Refusal> {
    let body: HubBody = req.json()?;
    let hub = validate_hub_base(&body.hub_url)?;
    req.confirm(
        &s,
        &format!(
            "Start a mesh with the hub at {}",
            super::config_prompt::quote(&hub)
        ),
    )
    .await?;
    let identity = crate::mesh::identity::load_or_generate()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .0;
    crate::mesh::channels::create(s.store(), &identity, proto::frame::MESH_CHANNEL)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    crate::config::edit(
        s.store(),
        &[crate::config::Op::set(
            crate::config::KeyPath::keys(&["mesh", "hub_url"]),
            hub.as_str(),
        )],
        None,
        "Settings (start a mesh)",
    )?;
    Ok(Json(json!({
        "hub_url": hub,
        "node_id": identity.node_id(),
        // The hub only talks to a node it has been told to admit, and this
        // node only dials out once it restarts with the new config.
        "admit_with": format!("TRACON_HUB_ADMIT={}", identity.node_id()),
        "restart_required": true,
    })))
}

/// `POST /api/mesh/unpair`: forget the hub. The mesh channel and this node's
/// keys stay, so pairing again is the join it was the first time; the hub
/// still lists this node until `tracon mesh remove` is run there. Takes
/// effect on restart, like every `node.toml` change. An admin action.
pub async fn mesh_unpair(
    State(s): State<AppState>,
    super::passkey::AdminAction(()): super::passkey::AdminAction,
) -> ApiResult<Json<serde_json::Value>> {
    let mut was = None;
    crate::config::update(s.store(), "Settings (leave the mesh)", |cfg| {
        was = cfg.mesh.hub_url.clone();
        Ok::<_, ApiError>(match was {
            Some(_) => vec![crate::config::Op::remove(crate::config::KeyPath::keys(&[
                "mesh", "hub_url",
            ]))],
            None => Vec::new(),
        })
    })?;
    Ok(Json(json!({
        "unpaired": was,
        "restart_required": was.is_some(),
    })))
}

#[derive(Deserialize)]
pub struct QrBody {
    pub text: String,
}

/// Render a QR for text the client already holds. The operator token is minted
/// in the browser and never sent here; this draws the login URL that carries
/// it in a fragment, which is the same thing the CLI prints.
pub async fn qr(Json(body): Json<QrBody>) -> ApiResult<Json<serde_json::Value>> {
    if body.text.len() > 2048 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "too long to encode as a QR".into(),
        ));
    }
    Ok(Json(
        json!({ "svg": crate::mesh::enroll::qr_svg(&body.text) }),
    ))
}

/// An enrolment in flight, so the interface can watch one it started.
///
/// Joining a mesh waits on a human at the other end confirming a fingerprint,
/// which is minutes, not seconds. One slot: a node joins one mesh.
#[derive(Default)]
pub struct EnrollJob {
    pub lines: Vec<String>,
    pub done: bool,
    pub error: Option<String>,
    pub channels: Vec<String>,
}

/// Collects `enroll::accept`'s progress for the interface to poll.
struct BufProgress(Arc<std::sync::Mutex<EnrollJob>>);

impl crate::mesh::enroll::Progress for BufProgress {
    fn say(&self, line: &str) {
        if let Ok(mut job) = self.0.lock() {
            job.lines.push(line.to_string());
        }
    }
}

#[derive(Deserialize)]
pub struct EnrollBody {
    pub invitation: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// Join a mesh from an invitation. An admin action, named in the prompt by
/// the hub: this sets the trust root.
pub async fn start_enroll(
    State(s): State<AppState>,
    req: super::passkey::AdminRequest,
) -> Result<Json<serde_json::Value>, super::passkey::Refusal> {
    let body: EnrollBody = req.json()?;
    let (hub_from_url, code) = proto::enroll::parse_invite(&body.invitation).ok_or(ApiError(
        StatusCode::UNPROCESSABLE_ENTITY,
        "that is not an invitation URL or code".into(),
    ))?;
    let hub = hub_from_url.ok_or(ApiError(
        StatusCode::UNPROCESSABLE_ENTITY,
        "paste the full invitation URL: a bare code does not say which hub".into(),
    ))?;
    let hub = validate_hub_base(&hub)?;
    req.confirm(
        &s,
        &format!("Join the mesh at {}", super::config_prompt::quote(&hub)),
    )
    .await?;
    {
        let job = s.enroll.lock().unwrap();
        if !job.lines.is_empty() && !job.done {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "an enrolment is already running".into(),
            )
            .into());
        }
    }
    let identity = crate::mesh::identity::load_or_generate()
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .0;
    let name = body.name.unwrap_or_else(|| s.cfg.node_name.clone());
    *s.enroll.lock().unwrap() = EnrollJob {
        lines: vec![format!("joining {hub}")],
        ..Default::default()
    };

    let slot = s.enroll.clone();
    let store = s.store().clone();
    let audit_store = store.clone();
    tokio::spawn(async move {
        let facts = format!("{} {}", std::env::consts::ARCH, std::env::consts::OS);
        let progress = BufProgress(slot.clone());
        let outcome = crate::mesh::enroll::accept(
            store,
            &identity,
            &hub,
            &code,
            &name,
            &facts,
            std::time::Duration::from_secs(600),
            &progress,
        )
        .await;
        let mut job = slot.lock().unwrap();
        match outcome {
            Ok(channels) => {
                // The hub is written only once the mesh has actually taken
                // this node: a config pointing at a hub that refused it is
                // worse than no config at all.
                let written = crate::config::edit(
                    &audit_store,
                    &[crate::config::Op::set(
                        crate::config::KeyPath::keys(&["mesh", "hub_url"]),
                        hub.as_str(),
                    )],
                    None,
                    "Settings (join a mesh)",
                );
                if let Err(e) = written {
                    job.error = Some(format!("enrolled, but node.toml was not written: {e}"));
                }
                job.lines
                    .push("enrolled; restart the node to dial the hub".into());
                job.channels = channels;
            }
            Err(e) => job.error = Some(e.to_string()),
        }
        job.done = true;
    });
    Ok(Json(json!({ "started": true })))
}

/// Where an enrolment has got to: an ordinary operator read, so the
/// browser that started one can watch it.
pub async fn enroll_status(State(s): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let job = s.enroll.lock().unwrap();
    Ok(Json(json!({
        "lines": job.lines,
        "done": job.done,
        "error": job.error,
        "channels": job.channels,
        "restart_required": job.done && job.error.is_none(),
    })))
}

#[cfg(test)]
mod moved_budget_tests {
    use super::moved_budget;

    /// A move takes what its source had left; none stays none; a spent
    /// source needs a budget named.
    #[test]
    fn a_move_takes_the_remainder_of_its_sources_budget() {
        let source = |budget_tokens: i64, tokens_used: i64| crate::transfers::TransferSource {
            intent: crate::transfers::TransferIntent::Move,
            session_id: "s1".into(),
            phase: "execute".into(),
            state: "running".into(),
            model: "m".into(),
            harness: "claude".into(),
            budget_tokens,
            tokens_used,
            work_item_id: None,
            project: None,
            open_reviews: Vec::new(),
            last_check: None,
            waiting_on: Vec::new(),
        };
        assert_eq!(moved_budget(&source(1000, 400)).ok(), Some(600));
        assert_eq!(moved_budget(&source(0, 400)).ok(), Some(0));
        let Err(super::ApiError(status, why)) = moved_budget(&source(1000, 1000)) else {
            panic!("a spent source is refused");
        };
        assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
        assert!(why.contains("name a budget"), "{why}");
    }
}

#[cfg(test)]
mod hub_url_tests {
    use super::validate_hub_base;

    #[test]
    fn allows_https_and_literal_http_loopback_with_base_paths() {
        for (input, normalized) in [
            (
                "https://hub.example.com/team/",
                "https://hub.example.com/team",
            ),
            ("http://localhost:7443/team/", "http://localhost:7443/team"),
            ("http://127.0.0.1:7443", "http://127.0.0.1:7443"),
            ("http://[::1]:7443/team", "http://[::1]:7443/team"),
        ] {
            let Ok(actual) = validate_hub_base(input) else {
                panic!("rejected {input}");
            };
            assert_eq!(actual, normalized);
        }
    }

    #[test]
    fn rejects_nonliteral_or_nonloopback_http_hosts() {
        for input in [
            "http://hub.example.com",
            "http://2130706433",
            "http://127.1",
            "http://LOCALHOST",
        ] {
            assert!(validate_hub_base(input).is_err(), "accepted {input}");
        }
    }
}

#[cfg(test)]
mod zip_tests {
    /// A snapshot may now hold links that stay inside it; a download archives
    /// them as links and keeps scripts executable.
    #[cfg(unix)]
    #[test]
    fn a_download_archives_links_as_links_and_keeps_executable_bits() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("snapshot");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/run"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(root.join("bin/run"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::os::unix::fs::symlink("bin/run", root.join("run")).unwrap();

        let bytes = super::zip_workspace(&root).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mode = |archive: &mut zip::ZipArchive<_>, name: &str| {
            archive.by_name(name).unwrap().unix_mode().unwrap()
        };
        assert_eq!(mode(&mut archive, "bin/run") & 0o777, 0o755);
        let link = mode(&mut archive, "run");
        assert_eq!(link & 0o170000, 0o120000, "{link:o}");
        let mut target = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("run").unwrap(), &mut target).unwrap();
        assert_eq!(target, "bin/run");

        std::os::unix::fs::symlink("/etc/passwd", root.join("escape")).unwrap();
        assert!(super::zip_workspace(&root).is_err());
    }
}

#[cfg(test)]
mod usage_csv_tests {
    #[test]
    fn a_csv_field_with_commas_quotes_or_a_formula_cannot_break_the_row() {
        let row = crate::store::UsageTotal {
            channel: "work".into(),
            provider: "openai-codex".into(),
            model: Some("gpt-5".into()),
            requests: 1,
            input_tokens: 2,
            output_tokens: 3,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            sessions: 1,
            cost_usd: Some(0.5),
            day: None,
            session_id: Some("s1".into()),
            title: Some("Fix \"it\", then =SUM(A1)".into()),
            work_item_id: None,
            review: None,
        };
        let mut title_formula = row.clone();
        title_formula.title = Some("=HYPERLINK(\"x\")".into());
        let mut after_tab = row.clone();
        after_tab.title = Some("\t=1+1".into());
        let mut after_cr = row.clone();
        after_cr.title = Some("\r=1+1".into());
        let csv = super::usage_csv_text(&[row, title_formula, after_tab, after_cr]);
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(
            lines[1],
            "work,openai-codex,gpt-5,,s1,\"Fix \"\"it\"\", then =SUM(A1)\",,,1,2,3,0,0,1,0.500000"
        );
        assert_eq!(
            lines[2],
            "work,openai-codex,gpt-5,,s1,\"'=HYPERLINK(\"\"x\"\")\",,,1,2,3,0,0,1,0.500000"
        );
        // A leading tab or CR is guarded too; the CR also forces quotes.
        assert_eq!(
            lines[3],
            "work,openai-codex,gpt-5,,s1,'\t=1+1,,,1,2,3,0,0,1,0.500000"
        );
        assert_eq!(
            lines[4],
            "work,openai-codex,gpt-5,,s1,\"'\r=1+1\",,,1,2,3,0,0,1,0.500000"
        );
        assert_eq!(lines[5], "", "every line ends in CRLF");
    }
}

#[cfg(test)]
mod answer_refused_tests {
    use crate::session::SessionError;
    use axum::http::StatusCode;

    async fn body(e: SessionError) -> (StatusCode, serde_json::Value) {
        let response = super::answer_refused(e);
        let code = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (code, serde_json::from_slice(&bytes).unwrap())
    }

    /// A card that moved under the operator is a 409 the page can tell from
    /// any other conflict: it reloads with the fresh preview and says why.
    #[tokio::test]
    async fn a_stale_allow_is_a_409_that_says_stale() {
        let (code, json) = body(SessionError::Stale("moved; nothing was decided".into())).await;
        assert_eq!(code, StatusCode::CONFLICT);
        assert_eq!(json["stale"], true);
        assert_eq!(json["error"]["kind"], "stale");
        assert_eq!(json["error"]["message"], "moved; nothing was decided");
        let (code, json) = body(SessionError::Rejected("no longer waiting".into())).await;
        assert_eq!(code, StatusCode::CONFLICT);
        assert!(json.get("stale").is_none(), "{json}");
        assert!(json["error"].get("kind").is_none(), "{json}");
    }
}

#[cfg(test)]
mod reprobe_tests {
    use super::touches_providers;

    #[test]
    fn an_edit_of_a_provider_is_one_the_model_probe_follows() {
        assert!(touches_providers(&["providers.openai-codex.models[0].id"]));
        assert!(touches_providers(&["providers.acme.credential"]));
        assert!(touches_providers(&["review.max_files", "providers"]));
        assert!(!touches_providers(&["review.max_files"]));
        assert!(!touches_providers(&["providersx.y"]));
        assert!(!touches_providers::<&str>(&[]));
    }
}

#[derive(Deserialize)]
pub struct FollowUpChange {
    /// `true` stops the node following up failed checks on this change;
    /// `false` lets it again.
    stop: bool,
}

/// `POST /api/reviews/{id}/follow-up`: stop (or resume) following up the
/// failed checks of the change this review opened.
pub async fn review_follow_up(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(change): Json<FollowUpChange>,
) -> ApiResult<Json<serde_json::Value>> {
    let review = s.store().get_review(&id)?.ok_or(ApiError(
        StatusCode::NOT_FOUND,
        format!("no review {id} on this node"),
    ))?;
    s.store().stop_follow_up(&review.id, change.stop)?;
    Ok(Json(crate::follow::follow_up_view(
        s.store(),
        &s.manager.bindings(&review.channel),
        &review,
    )))
}
