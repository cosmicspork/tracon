use std::convert::Infallible;

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    Extension, Json,
};
use proto::enroll::{normalize_code, EnrollRequest};
use proto::frame::{valid_channel, Envelope, MAX_FRAME_BYTES, MESH_CHANNEL};
use proto::keys::key32;
use serde::{Deserialize, Serialize};
use serde_json::{json, value::RawValue, Value};
use tokio_stream::{wrappers::BroadcastStream, Stream, StreamExt};

use crate::auth::{now_ms, now_unix, Owner};
use crate::pokes::Poke;
use crate::store::{ClaimOutcome, Fill, Member, RenewedOutcome, Take, PAGE_MAX_BYTES};
use crate::AppState;

type ApiResult = Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)>;

fn err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": msg.into()})))
}

fn io(e: std::io::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(error = %e, "store failure");
    err(StatusCode::INTERNAL_SERVER_ERROR, "store failure")
}

/// The caller as a member record, or 403.
pub(crate) fn member_of(
    state: &AppState,
    owner: &Owner,
) -> Result<Member, (StatusCode, Json<Value>)> {
    let member = state
        .members
        .get(&owner.hex())
        .map_err(io)?
        .ok_or_else(|| err(StatusCode::FORBIDDEN, "not a member of this hub"))?;
    // Last-seen is recorded for members only, so a stranger signing requests
    // with throwaway keys cannot grow it.
    state.pokes.seen(&owner.0, now_ms());
    Ok(member)
}

fn in_channel(m: &Member, channel: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if m.channels.iter().any(|c| c == channel) {
        Ok(())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            format!("not a member of channel {channel}"),
        ))
    }
}

pub async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

pub async fn info(State(s): State<AppState>) -> Json<Value> {
    Json(json!({
        "contract_version": proto::CONTRACT_VERSION,
        "contract_major": proto::contract_major(),
        "retain_days": s.cfg.retain_days,
        "max_channel_bytes": s.cfg.max_channel_bytes,
        "max_frame": MAX_FRAME_BYTES,
        "enroll_ttl_secs": s.cfg.enroll_ttl_secs,
        "replica": s.replica.is_some(),
        "hub_node_id": s.replica.as_ref().map(|r| r.node_id()),
        "hub_x25519_pub": s.replica.as_ref().map(|r| r.x25519_hex()),
        "hub_binding_sig": s.replica.as_ref().map(|r| r.binding_sig()),
        "replica_channels": s.replica.as_ref().map(|r| r.readable_channels()),
        "replica_undecryptable": s.replica.as_ref().map(|r| r.undecryptable()),
        "moved": s.moved.get(),
        "sandbox_relay": s.relay.as_ref().map(|r| json!({
            "domain": r.domain(),
            "connect": proto::relay::CONNECT_PATH,
        })),
    }))
}

// ------------------------------------------------------------------ frames

pub async fn post_frame(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    body: String,
) -> ApiResult {
    if body.len() > MAX_FRAME_BYTES {
        return Err(err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "frame exceeds max_frame",
        ));
    }
    let env: Envelope = serde_json::from_str(&body)
        .map_err(|e| err(StatusCode::BAD_REQUEST, format!("not a frame: {e}")))?;
    let sender = env
        .verify()
        .map_err(|e| err(StatusCode::BAD_REQUEST, e.to_string()))?;
    if sender != owner.0 {
        return Err(err(
            StatusCode::FORBIDDEN,
            "frame sender is not the authenticated key",
        ));
    }
    if !valid_channel(&env.channel) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid channel name"));
    }
    let me = member_of(&s, &owner)?;
    in_channel(&me, &env.channel)?;
    // Store exactly the bytes that were signed, re-serialized canonically by
    // serde so the on-disk form is one object per file.
    let stored = serde_json::to_string(&env).expect("envelope serializes");
    let seq = s
        .frames
        .append(&env.channel, &stored, now_ms())
        .map_err(io)?;
    for m in s.members.members_of(&env.channel).map_err(io)? {
        if let Some(k) = key32(&m.node_id) {
            s.pokes.poke(&k);
        }
    }
    if let Some(r) = &s.replica {
        r.wake.notify_one();
    }
    Ok((StatusCode::CREATED, Json(json!({"seq": seq}))))
}

#[derive(Deserialize)]
pub struct FramesQuery {
    channel: String,
    #[serde(default)]
    after: u64,
    limit: Option<usize>,
}

pub async fn get_frames(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Query(q): Query<FramesQuery>,
) -> Result<Json<FramesPage>, (StatusCode, Json<Value>)> {
    if !valid_channel(&q.channel) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid channel name"));
    }
    let me = member_of(&s, &owner)?;
    // The member moving the mesh reads every channel, to copy it to home.
    let mover = s.moved.get().is_some_and(|n| n.by == owner.hex());
    if !mover {
        in_channel(&me, &q.channel)?;
    }
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    let page = s
        .frames
        .read(&q.channel, q.after, limit, PAGE_MAX_BYTES)
        .map_err(io)?;
    // Behind retention: the caller's cursor points before the oldest frame we
    // still hold, so frames were lost to it. It must resync from a snapshot.
    if page.oldest > 0 && q.after + 1 < page.oldest {
        return Err((
            StatusCode::GONE,
            Json(
                json!({"error": "cursor behind retention", "oldest": page.oldest, "latest": page.latest}),
            ),
        ));
    }
    // More remain whenever the page stops short of the latest seq, whether
    // the count or the byte budget ended it. Frames are only pruned from the
    // front, so nothing between the last frame and `latest` is missing.
    let next = page
        .frames
        .last()
        .map(|f| f.0)
        .filter(|last| *last < page.latest);
    // Each stored envelope is passed through as written rather than parsed
    // into a `Value` and serialized again, which held every page several
    // times over. One that is not JSON goes out as null, as before.
    let frames = page
        .frames
        .into_iter()
        .map(|(seq, e)| FrameOut {
            seq,
            envelope: RawValue::from_string(e).ok(),
        })
        .collect();
    Ok(Json(FramesPage {
        frames,
        next,
        oldest: page.oldest,
        latest: page.latest,
    }))
}

#[derive(Serialize)]
pub struct FrameOut {
    seq: u64,
    envelope: Option<Box<RawValue>>,
}

#[derive(Serialize)]
pub struct FramesPage {
    frames: Vec<FrameOut>,
    next: Option<u64>,
    oldest: u64,
    latest: u64,
}

/// Payload-free pokes: `frames` (pull), `members` (a member connected or
/// disconnected; read the list again) and `sync` (pokes were lost; do both).
/// Subscribed before the response is built so a poke racing the handshake is
/// not lost. An open stream is what makes its member connected; the guard
/// travels with the stream and lets go when the stream is dropped. Heartbeat
/// comment every 25 s keeps the ingress from timing the stream out, and is
/// how a stream whose node vanished is found closed.
pub async fn events(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, (StatusCode, Json<Value>)> {
    member_of(&s, &owner)?;
    let (rx, guard) = s.pokes.open_stream(&owner.0, now_ms());
    let stream = BroadcastStream::new(rx).map(move |r| {
        let _held = &guard;
        let ev = match r {
            Ok(Poke::Frames) => Event::default().event("frames"),
            Ok(Poke::Members) => Event::default().event("members"),
            Err(_) => Event::default().event("sync"),
        };
        Ok(ev.data("1"))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(25))))
}

/// A member as listed: its record, and its presence as this hub sees it
/// (never stored with the record).
#[derive(Serialize)]
pub struct ListedMember {
    #[serde(flatten)]
    member: Member,
    /// Holds an open `/v0/events` stream.
    connected: bool,
    /// Its last authenticated request as a member since this hub started.
    last_seen_ms: Option<i64>,
}

pub async fn list_members(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<Vec<ListedMember>>, (StatusCode, Json<Value>)> {
    member_of(&s, &owner)?;
    let members = s.members.list().map_err(io)?;
    Ok(Json(
        members
            .into_iter()
            .map(|member| {
                let presence = key32(&member.node_id)
                    .map(|k| s.pokes.presence_of(&k))
                    .unwrap_or_default();
                ListedMember {
                    connected: presence.connected(),
                    last_seen_ms: presence.last_seen_ms,
                    member,
                }
            })
            .collect(),
    ))
}

// --------------------------------------------------------------- rollups

#[derive(Deserialize)]
pub struct RollupQuery {
    channel: String,
}

/// Aggregate node state for one channel whose members deliberately handed the
/// hub a channel key. A hub without that key remains a ciphertext relay and
/// cannot even say whether a channel has summaries.
pub async fn get_rollups(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Query(q): Query<RollupQuery>,
) -> ApiResult {
    if !valid_channel(&q.channel) || q.channel == MESH_CHANNEL {
        return Err(err(StatusCode::BAD_REQUEST, "invalid rollup channel"));
    }
    let me = member_of(&s, &owner)?;
    in_channel(&me, &q.channel)?;
    let replica = s
        .replica
        .as_ref()
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "this hub has no rollup replica"))?;
    if !replica.reads_channel(&q.channel) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "this channel has not explicitly shared a key with the hub",
        ));
    }

    let expected: Vec<String> = s
        .members
        .members_of(&q.channel)
        .map_err(io)?
        .into_iter()
        .filter(|member| member.role == crate::store::MemberRole::Node)
        .map(|member| member.node_id)
        .collect();
    let rows = replica.rollups_for(&q.channel);
    let now = now_ms();
    // Nodes send these periodically; a longer window avoids a healthy node
    // flickering stale while a hub reconnects, while still making old state
    // visibly historical instead of presenting it as current.
    const STALE_AFTER_MS: i64 = 10 * 60 * 1000;
    let mut seen = std::collections::HashSet::new();
    let mut stale = Vec::new();
    let mut partial = Vec::new();
    let summaries: Vec<Value> = rows
        .into_iter()
        .filter(|row| expected.iter().any(|node| node == &row.node_id))
        .map(|row| {
            let is_stale = row.rollup.captured_ms < now.saturating_sub(STALE_AFTER_MS);
            if is_stale {
                stale.push(row.node_id.clone());
            }
            if !row.rollup.complete {
                partial.push(row.node_id.clone());
            }
            seen.insert(row.node_id.clone());
            json!({
                "node_id": row.node_id,
                "seq": row.rollup.seq,
                "captured_ms": row.rollup.captured_ms,
                "received_ms": row.received_ms,
                "complete": row.rollup.complete,
                "freshness": if is_stale { "stale" } else { "current" },
                "session_counts": row.rollup.session_counts,
                "queued_permissions": row.rollup.queued_permissions,
                "queued_reviews": row.rollup.queued_reviews,
                "work_items": row.rollup.work_items,
                "documents": row.rollup.documents,
                "memories": row.rollup.memories,
            })
        })
        .collect();
    let missing: Vec<String> = expected
        .iter()
        .filter(|node| !seen.contains(*node))
        .cloned()
        .collect();
    let current_complete =
        !expected.is_empty() && missing.is_empty() && stale.is_empty() && partial.is_empty();
    let state = if current_complete {
        "current_complete"
    } else if !stale.is_empty() {
        "stale"
    } else {
        "partial"
    };
    Ok((
        StatusCode::OK,
        Json(json!({
            "channel": q.channel,
            "state": state,
            "summaries": summaries,
            "coverage": {
                "expected_nodes": expected,
                "missing_nodes": missing,
                "stale_nodes": stale,
                "partial_nodes": partial,
                "current_complete": current_complete,
            },
        })),
    ))
}

// ---------------------------------------------------------------- enrollment

#[derive(Deserialize, Default)]
pub struct OpenEnroll {
    ttl_secs: Option<u64>,
}

fn code_of(raw: &str) -> Result<String, (StatusCode, Json<Value>)> {
    normalize_code(raw).ok_or_else(|| err(StatusCode::BAD_REQUEST, "malformed enrollment code"))
}

pub async fn open_enroll(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(code): Path<String>,
    body: Option<Json<OpenEnroll>>,
) -> ApiResult {
    member_of(&s, &owner)?;
    let code = code_of(&code)?;
    let ttl = body
        .and_then(|b| b.ttl_secs)
        .unwrap_or(s.cfg.enroll_ttl_secs)
        .min(s.cfg.enroll_ttl_secs);
    let now = now_unix();
    let expires_at = now + ttl;
    if !s.enroll.open(&code, owner.0, expires_at, now) {
        return Err(err(
            StatusCode::CONFLICT,
            "a live slot already exists under that code",
        ));
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"code": code, "expires_at": expires_at})),
    ))
}

/// The one public write. Rate-limited per source; stores public keys and a
/// name in the clear because none of it is secret. Answers with the
/// inviter's node id.
pub async fn fill_enroll(
    State(s): State<AppState>,
    Path(code): Path<String>,
    headers: HeaderMap,
    Json(req): Json<EnrollRequest>,
) -> ApiResult {
    let source = headers
        .get("x-forwarded-for")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    if !s
        .limiter
        .allow(&source, s.cfg.enroll_rate_per_min, 60, now_unix())
    {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, "slow down"));
    }
    let code = code_of(&code)?;
    if key32(&req.node_id).is_none() || key32(&req.x25519_pub).is_none() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "node_id and x25519_pub must be 32-byte hex",
        ));
    }
    if req.name.is_empty() || req.name.len() > 64 || req.facts.len() > 256 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "name must be 1–64 chars; facts at most 256",
        ));
    }
    if req.contract != proto::CONTRACT_VERSION {
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!(
                "contract {} is not this hub's {}",
                req.contract,
                proto::CONTRACT_VERSION
            ),
        ));
    }
    // The slot is public, so the only thing tying the two keys together is the
    // filler's own signature over them. Refuse here and the inviter never sees
    // a pair whose sealing key the node id never claimed.
    if !req.binding_ok() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "x25519_pub is not signed by node_id: binding_sig must prove the pair",
        ));
    }
    let body = serde_json::to_string(&req).expect("serializes");
    match s.enroll.fill(&code, body, now_unix()) {
        // The inviter's id goes back to the filler, which shows its
        // fingerprint for the operator to compare with what the inviter
        // printed and takes its first key handoff from that node alone.
        Fill::Filled { inviter } => Ok((
            StatusCode::OK,
            Json(json!({ "inviter": hex::encode(inviter) })),
        )),
        Fill::Unknown => Err(err(
            StatusCode::NOT_FOUND,
            "no such invitation, or it expired",
        )),
        Fill::AlreadyFilled => Err(err(StatusCode::CONFLICT, "invitation already used")),
    }
}

pub async fn take_enroll(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(code): Path<String>,
) -> ApiResult {
    member_of(&s, &owner)?;
    let code = code_of(&code)?;
    match s.enroll.take(&code, &owner.0, now_unix()) {
        Take::NotYet => Ok((StatusCode::NO_CONTENT, Json(Value::Null))),
        Take::Ready(body) => Ok((
            StatusCode::OK,
            Json(serde_json::from_str(&body).unwrap_or(Value::Null)),
        )),
        Take::Unknown => Err(err(
            StatusCode::NOT_FOUND,
            "no such invitation, or it expired",
        )),
        Take::NotYours => Err(err(
            StatusCode::FORBIDDEN,
            "another node opened that invitation",
        )),
    }
}

pub async fn cancel_enroll(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(code): Path<String>,
) -> ApiResult {
    member_of(&s, &owner)?;
    let code = code_of(&code)?;
    if s.enroll.cancel(&code, &owner.0) {
        Ok((StatusCode::NO_CONTENT, Json(Value::Null)))
    } else {
        Err(err(StatusCode::NOT_FOUND, "no such invitation"))
    }
}

// ------------------------------------------------------------------- claims

/// The longest a claim may be held before another member may take it.
pub const MAX_CLAIM_SECS: u64 = 600;

#[derive(Deserialize)]
pub struct ClaimBody {
    /// Opaque to the hub: a node derives it from what it is claiming, so the
    /// hub never learns what that is.
    key: String,
    version: u64,
    ttl_secs: Option<u64>,
}

/// Win the right to act on one version of something every member holds a
/// copy of — a credential's refresh, which revokes the copy every other
/// holder has. `201` to the first member to ask; `409` with the holder to
/// anyone else until that claim lapses; and `409` with `reason: "stale"` to a
/// member asking about a version a newer one has been claimed past, or one
/// already renewed, naming the member that renewed it (`renewed_by`) when
/// the hub was told.
pub async fn claim(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(body): Json<ClaimBody>,
) -> ApiResult {
    member_of(&s, &owner)?;
    let key = claim_key(&body.key)?;
    let ttl = body.ttl_secs.unwrap_or(120).clamp(1, MAX_CLAIM_SECS);
    let now = now_unix();
    let outcome = s
        .claims
        .claim(&key, body.version, owner.0, now + ttl, now)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match outcome {
        ClaimOutcome::Granted { expires_at } => Ok((
            StatusCode::CREATED,
            Json(json!({"granted": true, "version": body.version, "expires_at": expires_at})),
        )),
        ClaimOutcome::Held { holder, version } => Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "another member holds this claim",
                "reason": "held",
                "holder": hex::encode(holder),
                "version": version,
            })),
        )),
        ClaimOutcome::Stale {
            version,
            renewed_by,
        } => Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "a newer version has been claimed",
                "reason": "stale",
                "version": version,
                "renewed_by": renewed_by.map(hex::encode),
            })),
        )),
    }
}

fn claim_key(key: &str) -> Result<String, (StatusCode, Json<Value>)> {
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err(StatusCode::BAD_REQUEST, "key must be 32-byte hex"));
    }
    Ok(key.to_ascii_lowercase())
}

#[derive(Deserialize)]
pub struct RenewedBody {
    version: u64,
}

/// `POST /v0/claims/{key}/renewed`: the holder of the claim on `version`
/// renewed it. Every later claim for that version, or one before it, is
/// answered stale with this member as `renewed_by`. `204`, or `409` from a
/// member that does not hold that claim.
pub async fn claim_renewed(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(key): Path<String>,
    Json(body): Json<RenewedBody>,
) -> ApiResult {
    member_of(&s, &owner)?;
    let key = claim_key(&key)?;
    match s
        .claims
        .renewed(&key, body.version, owner.0, now_unix())
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    {
        RenewedOutcome::Recorded => Ok((StatusCode::NO_CONTENT, Json(Value::Null))),
        RenewedOutcome::NotHolder => Err(err(
            StatusCode::CONFLICT,
            "this member does not hold the claim on that version",
        )),
    }
}

// ---------------------------------------------------------------- membership

#[derive(Deserialize, Serialize)]
pub struct AdmitBody {
    pub node_id: String,
    pub x25519_pub: String,
    pub name: String,
    /// The target's own signature over `(node_id, x25519_pub)`. Required
    /// whenever this request would write the sealing key — the directory is
    /// where other nodes read the key they wrap keyrings to, so an unproven
    /// pair must never reach it.
    #[serde(default)]
    pub binding_sig: String,
    #[serde(default)]
    pub channels: Vec<String>,
    /// `hub` when a node shares channels with the replica. Only the hub's own
    /// id may be admitted as a hub.
    #[serde(default)]
    pub role: Option<String>,
}

/// Admit or extend a member. The admitter must itself be in every channel it
/// grants, except that a member may always extend its own record: the hub is
/// not the authority on channel keys, only routing, so self-extension leaks
/// nothing.
pub async fn admit(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(body): Json<AdmitBody>,
) -> ApiResult {
    let me = member_of(&s, &owner)?;
    let node_id = body.node_id.to_ascii_lowercase();
    if key32(&node_id).is_none() || key32(&body.x25519_pub).is_none() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "node_id and x25519_pub must be 32-byte hex",
        ));
    }
    if body.name.len() > 64 {
        return Err(err(StatusCode::BAD_REQUEST, "name at most 64 chars"));
    }
    let is_self = node_id == me.node_id;
    let role = match body.role.as_deref() {
        Some("hub") => {
            let hub_id = s.replica.as_ref().map(|r| r.node_id());
            if hub_id.as_deref() != Some(node_id.as_str()) {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "only this hub's own id may be admitted as a hub",
                ));
            }
            crate::store::MemberRole::Hub
        }
        Some(other) => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!("unknown role {other}"),
            ))
        }
        None => crate::store::MemberRole::Node,
    };
    let mut channels: Vec<String> = vec![MESH_CHANNEL.to_string()];
    for c in &body.channels {
        if !valid_channel(c) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!("invalid channel name {c}"),
            ));
        }
        if !is_self {
            in_channel(&me, c)?;
        }
        if !channels.contains(c) {
            channels.push(c.clone());
        }
    }
    let existing = s.members.get(&node_id).map_err(io)?;
    if let Some(e) = &existing {
        for c in &e.channels {
            if !channels.contains(c) {
                channels.push(c.clone());
            }
        }
    }
    // A channel grant for an existing peer must not also be a directory-key
    // mutation. The target's authenticated request is the proof for its own
    // name/key rotation; third-party grants preserve both fields.
    let (x25519_pub, name, binding_sig) = match (&existing, is_self) {
        (Some(e), false) => (e.x25519_pub.clone(), e.name.clone(), e.binding_sig.clone()),
        _ => {
            // Writing the key at all requires the target's proof that it holds
            // it: an admitter relays what the enrollment slot carried, and a
            // node rotating its own key signs the new pair.
            if !proto::enroll::verify_binding(&node_id, &body.x25519_pub, &body.binding_sig) {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "x25519_pub is not signed by node_id: binding_sig must prove the pair",
                ));
            }
            (
                body.x25519_pub.to_ascii_lowercase(),
                body.name,
                body.binding_sig.to_ascii_lowercase(),
            )
        }
    };
    let member = Member {
        node_id: node_id.clone(),
        x25519_pub,
        binding_sig,
        name,
        channels,
        admitted_ms: existing
            .as_ref()
            .map(|e| e.admitted_ms)
            .unwrap_or_else(now_ms),
        admitted_by: existing
            .as_ref()
            .map(|e| e.admitted_by.clone())
            .unwrap_or_else(|| me.node_id.clone()),
        role: existing
            .as_ref()
            .map(|e| e.role)
            .filter(|r| *r == crate::store::MemberRole::Hub)
            .unwrap_or(role),
    };
    s.members.put(&member).map_err(io)?;
    if member.role == crate::store::MemberRole::Hub {
        if let Some(r) = &s.replica {
            r.wake.notify_one();
        }
    }
    if let Some(k) = key32(&node_id) {
        s.pokes.poke(&k);
    }
    Ok((StatusCode::OK, Json(serde_json::to_value(member).unwrap())))
}

pub async fn remove_member(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(node_id): Path<String>,
) -> ApiResult {
    let me = member_of(&s, &owner)?;
    let node_id = node_id.to_ascii_lowercase();
    if let Some(target) = s.members.get(&node_id).map_err(io)? {
        may_remove(&me, &target)?;
    }
    if s.members.remove(&node_id).map_err(io)? {
        Ok((StatusCode::NO_CONTENT, Json(Value::Null)))
    } else {
        Err(err(StatusCode::NOT_FOUND, "no such member"))
    }
}

/// Take one channel off a member's record, for the callers that may remove
/// the member outright. Admission only ever adds channels, so without this a
/// channel a node no longer holds is routed to it, and it to the channel, for
/// good. Idempotent: a member already out of the channel is left as it is.
pub async fn remove_member_channel(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path((node_id, channel)): Path<(String, String)>,
) -> ApiResult {
    let me = member_of(&s, &owner)?;
    let node_id = node_id.to_ascii_lowercase();
    if channel == MESH_CHANNEL {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "@mesh is membership itself: remove the member instead",
        ));
    }
    let mut target = s
        .members
        .get(&node_id)
        .map_err(io)?
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such member"))?;
    may_remove(&me, &target)?;
    if target.channels.contains(&channel) {
        target.channels.retain(|c| *c != channel);
        s.members.put(&target).map_err(io)?;
    }
    Ok((StatusCode::NO_CONTENT, Json(Value::Null)))
}

/// Removal is self, the sponsor recorded at admission, or the hub. A peer
/// that is neither cannot evict the rest of the mesh.
fn may_remove(me: &Member, target: &Member) -> Result<(), (StatusCode, Json<Value>)> {
    if target.node_id == me.node_id
        || me.role == crate::store::MemberRole::Hub
        || target.admitted_by == me.node_id
    {
        Ok(())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            "only the member itself or the node that admitted it may remove it",
        ))
    }
}

// ------------------------------------------------------------------ move

#[derive(Deserialize)]
pub struct MoveRequest {
    to: String,
    issued_ms: i64,
    sig_hex: String,
}

/// `POST /v0/move`: a member of `@mesh` records that the mesh moved to
/// `to`, with the operator's signature, which members check. From then on
/// this hub takes no writes, and the mover may read every channel. Answers
/// with the members and each channel's frame range, for the copy.
pub async fn move_mesh(
    State(s): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(req): Json<MoveRequest>,
) -> ApiResult {
    let me = member_of(&s, &owner)?;
    in_channel(&me, MESH_CHANNEL)?;
    if !(req.to.starts_with("https://") || req.to.starts_with("http://")) {
        return Err(err(StatusCode::BAD_REQUEST, "to is not an http(s) address"));
    }
    s.moved
        .record(crate::moved::Notice {
            to: req.to.trim_end_matches('/').to_string(),
            issued_ms: req.issued_ms,
            sig_hex: req.sig_hex,
            by: owner.hex(),
        })
        .map_err(|e| err(StatusCode::CONFLICT, e))?;
    tracing::warn!(to = %req.to, by = %owner.hex(), "the mesh moved; this hub takes no more writes");
    let mut channels = Vec::new();
    for channel in s.frames.channels().map_err(io)? {
        let page = s.frames.read(&channel, 0, 1, 0).map_err(io)?;
        channels.push(json!({
            "channel": channel,
            "oldest": page.oldest,
            "latest": page.latest,
        }));
    }
    Ok((
        StatusCode::OK,
        Json(json!({
            "members": s.members.list().map_err(io)?,
            "channels": channels,
        })),
    ))
}
