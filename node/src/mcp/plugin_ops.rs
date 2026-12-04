//! What became of a write to a replicated plugin that this node sent the
//! plugin's owner (#1303): `plugin_write_status`, for a caller told its
//! write was `queued`.

use serde_json::{json, Value};

use super::CallContext;
use crate::store::Store;

pub const STATUS: &str = "plugin_write_status";

pub fn definitions() -> Vec<Value> {
    vec![json!({
        "name": STATUS,
        "description": "What became of a write to a plugin whose data another node owns, sent from this channel: `sent` (the owner has not answered; it may be away), `done` with the tool's result, `refused` with the owner's reason, or `held` for the operator on the owner with its approval id. Name the operation_id a queued write answered with.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "operation_id": {
                    "type": "string",
                    "description": "The operation_id a write answered `queued` with."
                }
            },
            "required": ["operation_id"],
            "additionalProperties": false
        }
    })]
}

/// Whether any plugin active on this node keeps one owner's data, so the
/// tool has anything to report.
pub fn offered(store: &Store) -> bool {
    store.plugins_list().unwrap_or_default().iter().any(|row| {
        row.active
            .as_ref()
            .is_some_and(|build| build.manifest.replica.is_some())
    })
}

pub fn call(store: &Store, ctx: &CallContext, args: &Value) -> Result<Value, String> {
    let id = args
        .get("operation_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or("operation_id: name the operation_id a queued write answered with")?;
    let op = crate::plugin_writes::op_of(store, id)
        .filter(|op| op.channel == ctx.channel)
        .ok_or_else(|| {
            format!(
                "no write {id} was sent from channel {} on this node",
                ctx.channel
            )
        })?;
    let owner = store
        .get_node(&op.owner)
        .ok()
        .flatten()
        .map(|n| n.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| op.owner.clone());
    let mut out = json!({
        "operation_id": op.op_id,
        "tool": format!("{}__{}", op.plugin, op.tool),
        "owner": owner,
        "state": op.state,
        "queued": op.queued,
        "called_ms": op.called_ms,
        "updated_ms": op.updated_ms,
    });
    for (key, value) in [
        ("result", op.result),
        ("reason", op.reason.map(Value::String)),
        ("approval_id", op.approval_id.map(Value::String)),
    ] {
        if let Some(value) = value {
            out[key] = value;
        }
    }
    Ok(out)
}
