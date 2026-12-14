//! The `[remote]` listener: a door for agents off the node's host, reaching
//! a channel's tools through agentgateway. It serves `/mcp/remote/{channel}`
//! and `/health` and nothing else: no `/api` route, no interface, no
//! external door, so a token that admits an agent here admits it to one
//! channel's tools and to nothing of the operator's.
//!
//! [`guard`] answers before any handler: a browser's request (an `Origin` or
//! a `Cookie`) is refused, and every other one must carry a token one of
//! `[[remote.gateway]]` signed (`crate::remote`). Where the request came from
//! is never consulted, so a gateway on the node's own host proxying to
//! loopback is still only the agents it names.

use axum::{
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::json;

use super::api::AppState;
use super::mcp;
use crate::mcp::protocol;

/// The remote listener's routes, behind [`guard`].
pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/mcp/remote/{channel}",
            post(mcp::handle_remote)
                .get(mcp::external_get)
                .delete(mcp::external_delete),
        )
        .route_layer(middleware::from_fn_with_state(state.clone(), guard))
        .route("/health", get(health))
        .with_state(state)
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true }))
}

fn refuse(status: StatusCode, why: &str) -> Response {
    (status, Json(protocol::error(None, protocol::REFUSED, why))).into_response()
}

/// Admit a request only on a gateway's signed token for the path's channel.
pub async fn guard(
    State(s): State<AppState>,
    Path(channel): Path<String>,
    mut req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    if headers.contains_key("origin") || headers.contains_key("cookie") {
        return refuse(
            StatusCode::FORBIDDEN,
            "no browser reaches this door: it is for agents through a gateway",
        );
    }
    let Some(token) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "unauthorized: a gateway's token is required",
        );
    };
    let now = crate::store::now_ms() / 1000;
    match crate::remote::verify(&s.cfg.remote, token, &channel, now) {
        Ok(identity) => {
            req.extensions_mut().insert(identity);
            next.run(req).await
        }
        // The same answer for every token not believed, so a caller learns
        // nothing about which part failed; the node's log says.
        Err(crate::remote::Refusal::Unauthenticated(why)) => {
            tracing::info!(%channel, %why, "remote token refused");
            refuse(StatusCode::UNAUTHORIZED, "unauthorized")
        }
        Err(crate::remote::Refusal::Forbidden(why)) => refuse(StatusCode::FORBIDDEN, &why),
    }
}
