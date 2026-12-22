//! Settings › Everywhere › Labs (`crate::labs`): each feature behind a flag,
//! whether it is on, and its toggle. Reading is an ordinary operator read;
//! turning a feature on or off changes what every node does, so it is an
//! admin action, confirmed with a passkey off the node's machine.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::Value;

use super::api::{ApiError, ApiResult, AppState};
use super::auth::AdminAction;

/// `GET /api/labs`: every flag this release lists, and whether it is on.
pub async fn get(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(crate::labs::view(&s.cfg, s.store())))
}

#[derive(Deserialize)]
pub struct Toggle {
    on: bool,
}

/// `PUT /api/labs/{id}` with `{"on": bool}`: turn one feature on or off.
/// What Settings shows afterwards is the answer.
pub async fn put(
    State(s): State<AppState>,
    Path(id): Path<String>,
    AdminAction(Json(body)): AdminAction<Json<Toggle>>,
) -> ApiResult<Json<Value>> {
    if crate::labs::flag(&id).is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            format!("{id:?} is not in Labs on this node's release"),
        ));
    }
    crate::labs::set(&s.cfg, s.store(), &id, body.on)
        .map_err(|error| ApiError::new(StatusCode::CONFLICT, error))?;
    Ok(Json(crate::labs::view(&s.cfg, s.store())))
}
