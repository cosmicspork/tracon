//! The node's side of the mesh: its identity, the hub client, the mirror of
//! peer state, and (later) command forwarding.

pub mod admin;
pub mod channels;
pub mod client;
pub mod credentials;
pub mod enroll;
pub mod forward;
pub mod frames;
pub mod hub_headers;
pub mod identity;
pub mod mirror;
pub mod move_home;
pub mod recipe;
pub mod review_events;
pub mod sandbox_relay;

use serde::Serialize;

/// Hub reachability and counters, as the interface shows them.
#[derive(Clone, Debug, Serialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct MeshState {
    pub hub: HubState,
    pub hub_url: Option<String>,
    pub node_id: String,
    pub fingerprint: Option<String>,
    pub last_ok_ms: Option<i64>,
    /// Frames waiting in the outbox.
    pub queued: usize,
    /// Frames delivered since the hub last became reachable.
    pub delivered_since_reconnect: usize,
    /// Frames that arrived but could not be opened (unknown channel or epoch).
    pub undecryptable: u64,
    /// Of those, the ones still parked, waiting for the key that opens them.
    pub held: usize,
    pub last_error: Option<String>,
    pub last_refusal: Option<String>,
}

#[derive(Clone, Debug, Serialize, Default, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HubState {
    #[default]
    Disabled,
    Connected,
    Unreachable {
        since_ms: i64,
    },
}
