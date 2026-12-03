//! The hub's role inside a node (`[mesh] home = true` on `tracon serve`):
//! the same routes, stores and sandbox relay as the `tracon-hub` binary,
//! opened under a directory of the node's and served on a listener of their
//! own. No replica: the home node already holds its channels as a member,
//! and nothing here opens a frame.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::{http::StatusCode, response::IntoResponse, Json, Router};

use crate::pokes::PokeHub;
use crate::sandbox_relay::{RelayConfig, SandboxRelay};
use crate::store::{Claims, FrameStore, FsFrames, FsMembers, MemberStore};
use crate::{admit_bootstrap, app_with_state, state_for, sweep, HubConfig};

/// What a home node runs the hub with.
#[derive(Clone, Debug)]
pub struct HomeOptions {
    /// Frames, members and claims, kept as `tracon-hub` keeps them under
    /// `TRACON_HUB_DATA_DIR`.
    pub data_dir: PathBuf,
    pub cfg: HubConfig,
    /// Admitted into `@mesh` if absent: the home node itself, so it can
    /// reach the hub it serves.
    pub admit: Vec<String>,
    /// The sandbox relay's domain; `None` leaves the relay off.
    pub relay_domain: Option<String>,
    pub relay_max_streams: usize,
}

/// The hub as a node serves it.
pub struct Home {
    /// Only the hub's routes, and a refusal for anything else.
    pub router: Router,
    /// The sandbox relay, when it is on, for a raw TLS listener of its own.
    pub relay: Option<Arc<SandboxRelay>>,
    pub members: Arc<dyn MemberStore>,
    pub frames: Arc<dyn FrameStore>,
}

/// The refusal for whatever is not a hub route on the home listener: the
/// interface and `/api` are on the node's own listener, never here.
async fn not_here() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "error": "this listener serves the mesh only; the interface and the API are on the node's own address"
        })),
    )
}

/// Open the stores under `data_dir`, admit `admit`, start the hourly
/// retention sweep, and build the router. Must run inside a Tokio runtime.
pub fn open(opts: HomeOptions) -> std::io::Result<Home> {
    std::fs::create_dir_all(&opts.data_dir)?;
    let frames: Arc<dyn FrameStore> = Arc::new(FsFrames::new(&opts.data_dir)?);
    let members: Arc<dyn MemberStore> = Arc::new(FsMembers::new(&opts.data_dir)?);
    let added = admit_bootstrap(members.as_ref(), &opts.admit, crate::auth::now_ms())?;
    if added > 0 {
        tracing::info!(admitted = added, "home admitted this node into @mesh");
    }
    {
        let frames = frames.clone();
        let cfg = opts.cfg.clone();
        tokio::spawn(async move {
            loop {
                match sweep(frames.as_ref(), &cfg, crate::auth::now_ms()) {
                    Ok(n) if n > 0 => tracing::info!(dropped = n, "home retention sweep"),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "home retention sweep failed"),
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        });
    }
    let mut state = state_for(
        frames.clone(),
        members.clone(),
        opts.cfg,
        Arc::new(PokeHub::new()),
        None,
    );
    state.claims = Arc::new(Claims::open(&opts.data_dir)?);
    state.moved = Arc::new(crate::moved::Moved::open(&opts.data_dir)?);
    let relay = opts.relay_domain.as_deref().map(|domain| {
        let mut relay_cfg = RelayConfig::new(domain);
        relay_cfg.max_streams_per_node = opts.relay_max_streams;
        SandboxRelay::new(relay_cfg, members.clone())
    });
    state.relay = relay.clone();
    let router = app_with_state(state).fallback(not_here);
    Ok(Home {
        router,
        relay,
        members,
        frames,
    })
}
