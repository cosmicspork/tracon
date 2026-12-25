//! Settings › Nodes › Providers › Add › Local server (`crate::local_server`):
//! what the form asks before it saves a provider through
//! `POST /api/providers`. Each makes this node send a request, so each is an
//! admin action, as adding a provider is.

use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{ApiError, ApiResult, AppState};
use super::auth::AdminAction;
use crate::local_server;

fn enabled(s: &AppState) -> ApiResult<()> {
    match crate::labs::on(s.store(), local_server::FLAG) {
        true => Ok(()),
        false => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "Local server is in Labs, and off: turn it on in Settings, Everywhere, Labs",
        )),
    }
}

/// The provider in `node.toml` already at `upstream`, if one is.
fn provider_at(cfg: &crate::config::Config, upstream: &str) -> Option<String> {
    cfg.providers
        .iter()
        .find(|(_, p)| local_server::normalize(&p.upstream) == upstream)
        .map(|(name, _)| name.clone())
}

/// `server` with the provider that already has it, and with a name no
/// provider in the file has taken.
fn shown(cfg: &crate::config::Config, mut server: local_server::Server) -> Value {
    let base = std::mem::take(&mut server.name);
    let taken = |name: &str| cfg.providers.contains_key(name);
    server.name = (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base}-{n}"),
        })
        .find(|name| !taken(name))
        .unwrap_or(base);
    let provider = provider_at(cfg, &server.upstream);
    let mut out = json!(server);
    out["provider"] = json!(provider);
    out
}

/// `POST /api/local-server/find`: the model servers on this node's own
/// machine. A node in a pod has the machine to itself, so it looks nowhere
/// and says so.
pub async fn find(
    State(s): State<AppState>,
    AdminAction(()): AdminAction,
) -> Result<Json<Value>, super::config_api::Refused> {
    enabled(&s)?;
    if crate::config::runtimes::Host::here().pod {
        return Ok(Json(json!({ "pod": true, "servers": [] })));
    }
    let (_, _, cfg) = super::config_api::read_now()?;
    let own = crate::config::listening_ports(&s.cfg);
    let servers: Vec<Value> = local_server::look(&own)
        .await
        .into_iter()
        .map(|server| shown(&cfg, server))
        .collect();
    Ok(Json(json!({ "pod": false, "servers": servers })))
}

#[derive(Deserialize)]
pub struct Check {
    upstream: String,
    #[serde(default)]
    key: Option<String>,
}

/// `POST /api/local-server/check`: list the models at a URL the operator
/// typed. A server that refused or did not answer is an answer, with its
/// `error`; a URL that cannot be one is a 422.
pub async fn check(
    State(s): State<AppState>,
    AdminAction(Json(body)): AdminAction<Json<Check>>,
) -> Result<Json<Value>, super::config_api::Refused> {
    enabled(&s)?;
    let key = body.key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let server = local_server::check(&body.upstream, key)
        .await
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let (_, _, cfg) = super::config_api::read_now()?;
    Ok(Json(shown(&cfg, server)))
}

#[derive(Deserialize)]
pub struct Embeds {
    upstream: String,
    #[serde(default)]
    key: Option<String>,
    model: String,
}

/// `POST /api/local-server/embeds`: whether `model` on a server just saved
/// embeds, before a channel is searched with it. `{ "error": null }` when it
/// does, else why not.
pub async fn embeds(
    State(s): State<AppState>,
    AdminAction(Json(body)): AdminAction<Json<Embeds>>,
) -> Result<Json<Value>, super::config_api::Refused> {
    enabled(&s)?;
    let key = body.key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let tried = local_server::embeds(&body.upstream, key, body.model.trim()).await;
    Ok(Json(json!({ "error": tried.err() })))
}
