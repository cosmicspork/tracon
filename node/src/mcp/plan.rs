//! `plan_write` and `plan_read`: the plan a plan session ends by writing, and
//! the execute session after it works from (`crate::plans`).
//!
//! Dispatched before the policy, like `show_work`: a plan reaches the
//! operator and the sessions that carry this one on, and nothing outside
//! tracon.

use serde_json::{json, Value};

use crate::mcp::{CallContext, SessionAccess};
use crate::plans;

pub const WRITE: &str = "plan_write";
pub const READ: &str = "plan_read";

pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": WRITE,
            "description": "Write this plan session's plan, whole, as Markdown: what will \
                change, where, how it is verified, and what you are unsure of. It is kept with \
                this session, and the execute session that follows is given it. Writing it ends \
                the plan phase once your turn is over; written again, it replaces the one \
                before.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "body": { "type": "string", "maxLength": plans::MAX_BYTES },
                },
                "required": ["body"],
            },
        }),
        json!({
            "name": READ,
            "description": "Read the plan this session works from, whole: the one it wrote, or \
                the one written by the session it carries on, or for its work item. Pass \
                `session` to read the plan of another session on this channel.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "A session's id. Absent: this session." },
                },
            },
        }),
    ]
}

pub async fn call(
    access: &SessionAccess,
    ctx: &CallContext,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let own = ctx
        .session_id()
        .and_then(|id| access.store.get_session(id).ok().flatten())
        .ok_or_else(|| format!("{name} is for a session this node runs"))?;
    if name == WRITE {
        let body = args["body"].as_str().unwrap_or_default();
        let plan = plans::write(&access.manager, &own, body).await?;
        return Ok(json!({ "session": plan.session, "hash": plan.hash }));
    }
    let session = match args["session"].as_str().map(str::trim) {
        None | Some("") => own,
        Some(id) => access
            .store
            .get_session(id)
            .map_err(|e| e.to_string())?
            .filter(|s| s.channel == ctx.channel)
            .ok_or_else(|| format!("no session {id} on channel {}", ctx.channel))?,
    };
    let plan = plans::find(
        &access.store,
        Some(&session.id),
        session.work_item_id.as_deref(),
    )
    .map_err(|e| e.to_string())?
    .ok_or_else(|| {
        format!(
            "no plan was written by session {}, by one it continues, or for its work item",
            session.id
        )
    })?;
    let mut out = json!(plan);
    out["body"] = json!(plan.body);
    Ok(out)
}
