//! Cards that are the node's, not a channel's: they wait for the operator on
//! every listed member of the mesh and any of them may answer (#1653, #1657,
//! #1658).
//!
//! Each is an approval row carried on `@mesh`, which every member of the
//! mesh holds: the queue lists it there, so each member mirrors it, counts
//! it and pushes it, and an answer from any member passes the card's channel
//! check. Only the node that raised it decides it. Allowing one is an admin
//! action there (`http::api::admin_answer_of`): its own passkey, Confirm at
//! home, or a peer's operator assertion for exactly that answer, which is
//! never queued for an owner that is away (`Manager::forward_answer`).

use proto::frame::MESH_CHANNEL;

use crate::store::approvals::{ApprovalRow, PENDING};
use crate::store::Store;

/// A hub member the mesh's signed node list does not name (#1658).
pub const UNLISTED_MEMBER_TOOL: &str = "mesh_unlisted_member";

/// A joining node answered one of this node's invitations (#1653).
pub const MESH_ADMIT_TOOL: &str = "mesh_admit";

/// The answers an invitation's card offers.
pub const MESH_ADMIT_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Admit","kind":"allow_once"},{"option_id":"reject_once","name":"Reject","kind":"reject_once"}]"#;

/// Declining an unlisted member and removing it from the hub as well, where
/// this node admitted it there.
pub const OPTION_DECLINE_REMOVE: &str = "decline_remove";

/// The answers an unlisted member's card offers.
pub const UNLISTED_MEMBER_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Add to the node list","kind":"allow_once"},{"option_id":"reject_once","name":"Decline","kind":"reject_once"},{"option_id":"decline_remove","name":"Decline and remove from the hub","kind":"reject_once"}]"#;

/// The node's one card for every window waiting to be signed in by device
/// approval (#1657): it lists each open request, and each is approved (with
/// the code its window shows) or denied on its own.
pub const DEVICE_SIGN_IN_TOOL: &str = "device_sign_in";

/// A signed-in window asks another browser to confirm an admin action for it
/// (#1657): one card per request.
pub const DEVICE_STEP_UP_TOOL: &str = "device_step_up";

/// Denying every open sign-in request at once.
pub const OPTION_DENY_ALL: &str = "deny_all";

/// The answers the sign-in card offers. Approve and Deny name the request
/// they are for in the answer's arguments (`request_id`).
pub const DEVICE_SIGN_IN_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Approve","kind":"allow_once"},{"option_id":"reject_once","name":"Deny","kind":"reject_once"},{"option_id":"deny_all","name":"Deny all","kind":"reject_once"}]"#;

/// The answers a step-up card offers.
pub const DEVICE_STEP_UP_OPTIONS: &str = r#"[{"option_id":"allow_once","name":"Approve","kind":"allow_once"},{"option_id":"reject_once","name":"Deny","kind":"reject_once"}]"#;

/// Whether `tool` names a card of this kind.
pub fn is_mesh_card(tool: &str) -> bool {
    matches!(
        tool,
        UNLISTED_MEMBER_TOOL | MESH_ADMIT_TOOL | DEVICE_SIGN_IN_TOOL | DEVICE_STEP_UP_TOOL
    )
}

/// Whether `tool` names one of the node's device approval cards, whose
/// approval may not itself be confirmed by another device approval
/// (`http::passkey::NOT_DELEGABLE`).
pub fn is_device_card(tool: &str) -> bool {
    matches!(tool, DEVICE_SIGN_IN_TOOL | DEVICE_STEP_UP_TOOL)
}

/// What a card of this kind says, to raise it.
pub struct Raise<'a> {
    pub node_id: &'a str,
    pub tool: &'a str,
    pub request_key: &'a str,
    pub title: String,
    pub arguments: serde_json::Value,
    pub expires_ms: i64,
}

/// Raise the card unless one for the same request already waits. The card
/// raised, or `None` when one was already there.
pub fn raise(store: &Store, card: Raise<'_>) -> anyhow::Result<Option<ApprovalRow>> {
    if store
        .pending_approval(MESH_CHANNEL, card.request_key)?
        .is_some()
    {
        return Ok(None);
    }
    let now = crate::store::now_ms();
    let row = ApprovalRow {
        id: uuid::Uuid::now_v7().to_string(),
        channel: MESH_CHANNEL.to_string(),
        session_id: None,
        node_id: card.node_id.to_string(),
        lane: None,
        tool: card.tool.to_string(),
        arguments: card.arguments.to_string(),
        request_key: card.request_key.to_string(),
        title: card.title,
        state: PENDING.into(),
        answer_option_id: None,
        edited_arguments: None,
        result: None,
        reason: None,
        operator_note: None,
        claimed_ms: None,
        created_ms: now,
        decided_ms: None,
        finished_ms: None,
        expires_ms: card.expires_ms,
    };
    store.insert_approval(&row)?;
    Ok(Some(row))
}

/// This node's waiting cards for `tool`.
pub fn pending(store: &Store, node_id: &str, tool: &str) -> Vec<ApprovalRow> {
    store
        .pending_approvals_of_tool(MESH_CHANNEL, tool)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.node_id == node_id)
        .collect()
}

/// Whether the answer `arguments` says the operator compared what the card
/// asks them to compare (`"compared": true`): required, every time, inside
/// what the passkey or the operator's assertion binds.
pub fn compared(arguments: Option<&serde_json::Value>) -> bool {
    arguments.is_some_and(|a| a["compared"] == serde_json::Value::Bool(true))
}
