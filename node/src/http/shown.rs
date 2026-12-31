//! Opening what an agent showed (`show_work`) on the preview origin, and
//! reading a page a peer's agent showed from that peer.
//!
//! A page is kept by the node it was shown on and does not replicate. The
//! review it belongs to is read from its owner anyway, so its page is too:
//! the first time it is opened here it is fetched over the mesh, checked
//! against the hash its owner gives, and kept under that owner's id.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::{ApiError, ApiResult, AppState};
use super::config_api::{on_peer_answer, peer_outcome, Refused};
use crate::corpus::html::{HtmlFile, MAX_BUNDLE_BYTES, MAX_FILES};
use crate::store::shown_pages::{ShownPage, ShownPageFile};

/// What one answer carries of a page: base64 in a sealed frame, it stays
/// well under the mesh's largest.
const PART_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize, Default)]
pub struct ShownQuery {
    /// The node whose agent showed it; this one when not given.
    pub node: Option<String>,
}

/// A page as its owner describes it to a peer.
#[derive(Debug, Serialize, Deserialize)]
struct Described {
    hash: String,
    entry_path: String,
    files: Vec<ShownPageFile>,
}

fn not_found(channel: &str, slug: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        format!("no shown work {slug} on {channel}"),
    )
}

fn own_page(s: &AppState, channel: &str, slug: &str) -> ApiResult<ShownPage> {
    s.store()
        .shown_page(&s.node_id, channel, slug)?
        .ok_or_else(|| not_found(channel, slug))
}

/// `GET /api/shown/{channel}/{slug}`: a page this node's agent showed: its
/// hash, its entry and its files by path, without their bytes.
pub async fn describe(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let page = own_page(&s, &channel, &slug)?;
    Ok(Json(json!(Described {
        files: s.store().shown_page_files(&page.id)?,
        hash: page.hash,
        entry_path: page.entry_path,
    })))
}

/// `GET /api/shown/{channel}/{slug}/{part}`: the page's bytes, every file in
/// the order `describe` names them one after another, a part of
/// [`PART_BYTES`] at a time from 0. `{bytes_b64}`.
pub async fn part(
    State(s): State<AppState>,
    Path((channel, slug, part)): Path<(String, String, usize)>,
) -> ApiResult<Json<Value>> {
    let page = own_page(&s, &channel, &slug)?;
    let from = part
        .checked_mul(PART_BYTES)
        .filter(|from| *from < MAX_BUNDLE_BYTES)
        .ok_or_else(|| not_found(&channel, &slug))?;
    let to = from + PART_BYTES;
    let mut bytes = Vec::new();
    let mut at = 0;
    for file in s.store().shown_page_files(&page.id)? {
        let end = at + file.size_bytes as usize;
        if end > from && at < to {
            let (_, whole) = s
                .store()
                .shown_page_file(&page.id, &file.path)?
                .ok_or_else(|| not_found(&channel, &slug))?;
            bytes.extend_from_slice(&whole[from.max(at) - at..to.min(end) - at]);
        }
        at = end;
    }
    Ok(Json(json!({ "bytes_b64": STANDARD.encode(bytes) })))
}

/// `POST /api/shown/{channel}/{slug}/preview?node=`: a link to a shown page
/// on the preview origin, `{url, expires_ms}`.
pub async fn preview(
    State(s): State<AppState>,
    Path((channel, slug)): Path<(String, String)>,
    Query(q): Query<ShownQuery>,
    headers: HeaderMap,
) -> Response {
    match link(&s, &channel, &slug, q.node.as_deref(), &headers).await {
        Ok(link) => Json(link).into_response(),
        Err(refused) => refused.into_response(),
    }
}

async fn link(
    s: &AppState,
    channel: &str,
    slug: &str,
    node: Option<&str>,
    headers: &HeaderMap,
) -> Result<Value, Refused> {
    let page = match node.filter(|node| *node != s.node_id) {
        None => own_page(s, channel, slug)?,
        Some(node) => match s
            .store()
            .shown_page(node, channel, slug)
            .map_err(ApiError::from)?
        {
            Some(page) => page,
            None => fetch(s, node, channel, slug).await?,
        },
    };
    if forwarded_https(headers) && s.cfg.preview.url.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "preview.url must name a separate HTTPS preview origin when the operator UI uses HTTPS",
        )
        .into());
    }
    let mut url = url::Url::parse(&s.cfg.preview.origin().expect("validated preview origin"))
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let (token, expires_ms) = s
        .manager
        .previews()
        .mint(super::preview::PreviewBinding { page_id: page.id });
    url.path_segments_mut()
        .expect("HTTP(S) origin")
        .clear()
        .push("p")
        .push(&token)
        .extend(page.entry_path.split('/'));
    Ok(json!({ "url": url.as_str(), "expires_ms": expires_ms }))
}

fn forwarded_https(headers: &HeaderMap) -> bool {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    header("x-forwarded-proto").is_some_and(|value| value.eq_ignore_ascii_case("https"))
        || header("forwarded").is_some_and(|value| {
            value
                .split(';')
                .any(|part| part.trim().eq_ignore_ascii_case("proto=https"))
        })
}

/// Read a page `node`'s agent showed from that node, and keep it.
async fn fetch(s: &AppState, node: &str, channel: &str, slug: &str) -> Result<ShownPage, Refused> {
    let unreadable = || {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the page that node sent does not read as the one it showed",
        )
    };
    let base = format!("/api/shown/{channel}/{slug}");
    let described: Described =
        serde_json::from_value(read(s, node, base.clone()).await?).map_err(|_| unreadable())?;
    let total = described
        .files
        .iter()
        .try_fold(0usize, |sum, file| {
            sum.checked_add(usize::try_from(file.size_bytes).ok()?)
        })
        .filter(|total| *total <= MAX_BUNDLE_BYTES && described.files.len() <= MAX_FILES)
        .ok_or_else(unreadable)?;
    let mut bytes = Vec::with_capacity(total);
    while bytes.len() < total {
        let part = bytes.len() / PART_BYTES;
        let answer = read(s, node, format!("{base}/{part}")).await?;
        let got = answer["bytes_b64"]
            .as_str()
            .and_then(|encoded| STANDARD.decode(encoded).ok())
            .filter(|got| got.len() == PART_BYTES.min(total - bytes.len()))
            .ok_or_else(unreadable)?;
        bytes.extend(got);
    }
    let mut rest = bytes.as_slice();
    let files = described
        .files
        .into_iter()
        .map(|file| {
            let (own, after) = rest.split_at(file.size_bytes as usize);
            rest = after;
            HtmlFile {
                path: file.path,
                bytes: own.to_vec(),
            }
        })
        .collect();
    let bundle = crate::corpus::html::validate_bundle(slug, &described.entry_path, files)
        .ok()
        .filter(|bundle| bundle.hash == described.hash)
        .ok_or_else(unreadable)?;
    match s
        .store()
        .insert_shown_page(node, channel, slug, &bundle.entry_path, bundle.files)
    {
        Ok(page) => Ok(page),
        // Opened twice at once: the other one kept it.
        Err(error) => match s.store().shown_page(node, channel, slug) {
            Ok(Some(page)) => Ok(page),
            _ => Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into()),
        },
    }
}

/// One read of `node`'s own route, as any member of the mesh may ask it.
async fn read(s: &AppState, node: &str, path: String) -> Result<Value, Refused> {
    let command = proto::frame::Command::AdminRequest {
        method: "GET".into(),
        path,
        body: None,
        statement: None,
    };
    let (status, answer) = on_peer_answer(s, node, command).await?;
    Ok(peer_outcome(s, node, status, answer)?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part is sent as a peer's answer: sealed, it must fit one frame.
    #[test]
    fn a_part_of_a_page_fits_one_frame() {
        use proto::frame::{Envelope, Payload, MAX_FRAME_BYTES, MESH_CHANNEL};
        let identity = proto::keys::Identity::from_seed(&[7u8; 32]);
        let bytes = STANDARD.encode(vec![0xff; PART_BYTES]);
        let ack = Payload::Ack {
            cmd_id: uuid::Uuid::now_v7().to_string(),
            ok: Some(json!({ "status": 200, "body": { "bytes_b64": bytes } })),
            err: None,
        };
        let envelope = Envelope::seal_direct(
            &identity,
            MESH_CHANNEL,
            &identity.node_id(),
            &identity.x25519_public(),
            &ack,
            1,
        )
        .unwrap();
        let size = serde_json::to_vec(&envelope).unwrap().len();
        assert!(size < MAX_FRAME_BYTES, "{size} >= {MAX_FRAME_BYTES}");
    }
}
