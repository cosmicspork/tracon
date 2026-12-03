//! A hub whose mesh has moved to a home node (`tracon mesh move-home`).
//!
//! The node moving the mesh records a notice here, signed by the operator
//! key. From then on the hub takes no writes, so nothing is ordered here
//! that home never sees, while reads go on: the mover copies every channel's
//! frames, and a member that was away drains what it missed. Every response
//! carries the notice (`x-tracon-moved`), so a member learns the new address
//! on its next contact. The hub cannot check the operator signature (it pins
//! no key); members do, and follow only a notice their pinned key signed.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use axum::{
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::AppState;

/// The response header that carries the notice, as JSON.
pub const HEADER: &str = "x-tracon-moved";

/// Where the mesh went, signed by the operator key over
/// [`proto::moved::message`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notice {
    pub to: String,
    pub issued_ms: i64,
    pub sig_hex: String,
    /// The member that recorded it here, and may read every channel to
    /// copy it.
    #[serde(default)]
    pub by: String,
}

/// The notice, kept in memory and, with a data directory, in `moved.json`.
#[derive(Default)]
pub struct Moved {
    path: Option<PathBuf>,
    notice: RwLock<Option<Notice>>,
}

impl Moved {
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The notice recorded under `data_dir`, if any.
    pub fn open(data_dir: &Path) -> std::io::Result<Self> {
        let path = data_dir.join("moved.json");
        let notice = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            path: Some(path),
            notice: RwLock::new(notice),
        })
    }

    pub fn get(&self) -> Option<Notice> {
        self.notice.read().ok().and_then(|n| n.clone())
    }

    /// Record `notice`. A later notice replaces an earlier one (the operator
    /// moved the mesh again); an older or equal one is refused.
    pub fn record(&self, notice: Notice) -> Result<(), String> {
        let mut held = self.notice.write().map_err(|_| "poisoned".to_string())?;
        if let Some(current) = held.as_ref() {
            if current.to == notice.to && current.issued_ms == notice.issued_ms {
                return Ok(());
            }
            if notice.issued_ms <= current.issued_ms {
                return Err(format!(
                    "the mesh already moved to {} by a later notice",
                    current.to
                ));
            }
        }
        if let Some(path) = &self.path {
            let text = serde_json::to_string_pretty(&notice).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        }
        *held = Some(notice);
        Ok(())
    }
}

/// Once moved: every response carries the notice, and a write other than
/// recording a later move is refused with `410 Gone`.
pub async fn layer(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let Some(notice) = state.moved.get() else {
        return next.run(request).await;
    };
    let header = serde_json::to_string(&notice)
        .ok()
        .and_then(|text| HeaderValue::from_str(&text).ok());
    let write = !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let mut response = if write && request.uri().path() != "/v0/move" {
        (
            StatusCode::GONE,
            Json(serde_json::json!({
                "error": format!("this hub's mesh moved to {}; it takes no more writes", notice.to),
                "moved": notice,
            })),
        )
            .into_response()
    } else {
        next.run(request).await
    };
    if let Some(header) = header {
        response.headers_mut().insert(HEADER, header);
    }
    response
}
