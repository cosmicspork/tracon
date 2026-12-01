//! What the node does when a plugin calls it back, on the socket it serves
//! each instance (`crate::plugin::host`): the plugin raises a card for the
//! operator and waits on it, pushes a notification, or calls another
//! plugin's tool, always as itself.
//!
//! - `approval/request` puts a card in the operator's queue with the content
//!   the plugin gives, in formats the node renders: `markdown`, `diff` (a
//!   unified diff), `word_diff` (a text before and after, which the page
//!   diffs by word), `table` (key and value rows) and `source`. The card
//!   names the plugin as who asked. A plugin raising it while it serves an
//!   agent's call passes that call's signed caller context as `on_behalf`;
//!   once the node has checked it is the node's own, for this instance and
//!   channel, and recent, the card is that agent's session's too, so the
//!   session waits on it and hears the decision.
//! - `approval/status` waits for a decision on cards this plugin raised on
//!   this channel, at most 45 seconds a call, as an agent's status call
//!   does. Allowing a card runs nothing on the node: the plugin does what
//!   it asked to once it reads `approved`.
//! - `approval/withdraw` takes back a card this plugin raised on this
//!   channel while it still waits, once it is moot (the person decided the
//!   same thing in the plugin's own page): it leaves the queue as
//!   `withdrawn`, with the plugin's reason and the plugin as who did it,
//!   never the operator. A card no longer waiting is left as it is and its
//!   state returned, so a retry is safe.
//! - `notify` pushes to the operator's devices as `notify_operator` does,
//!   its title led by the plugin's name.
//! - `tools/call` calls another plugin's tool as the plugin itself (caller
//!   kind `plugin`), decided by the signed policy and the callee's
//!   `[[plugin]]` entry and logged on the channel. One that would be asked
//!   is refused, unless the plugin passes `hold`: then it is held for the
//!   operator as an agent's call is, and once allowed the node runs it as
//!   the plugin, with the operator's edit; `approval/status` reads the
//!   outcome and the result, and `approval/withdraw` takes it back. Any
//!   policy-decided method takes `hold`, and `on_behalf` with it.
//! - `work/create`, `work/show` and `work/list` reach the channel's work
//!   ledger: an item the plugin creates names it as its origin, from the
//!   socket the call came in on, with an opaque `origin_ref` the plugin
//!   keeps for it. Each is decided by the signed policy under the node's
//!   tool name (`work_create`, `work_show`, `work_list`), with the plugin's
//!   name in the arguments policy reads, and logged on the channel as
//!   `tools/call` is, and held for the operator as it is with `hold`.
//! - `events/subscribe` waits, at most 45 seconds a call, for changes to the
//!   work items the plugin created on its channel, here or on a peer, past
//!   a cursor from the node's own feed (`store::plugin_events`). Each event
//!   carries the item as `work/show` renders it. Decided by policy as
//!   `events_subscribe`, like the `work/*` methods.

use std::time::Duration;

use serde_json::{json, Map, Value};

use super::{
    audit, wait::MAX_WAIT_SECS, work, CallContext, OperatorCallError, SessionAccess, Tools,
};
use crate::plugin::host::{self, Error, From, FAILED, INVALID_PARAMS, REFUSED};
use crate::policy::Verdict;
use crate::store::approvals::{
    ApprovalRow, CHANGES_REQUESTED, EXPIRED, FAILED as FAILED_STATE, PENDING, PLUGIN_CARD_TOOL,
    REJECTED, RUNNING, SUCCEEDED, UNCERTAIN, WITHDRAWN,
};

/// The formats a card's content is written in, each rendered by the node.
pub const FORMATS: &[&str] = &["markdown", "diff", "word_diff", "table", "source"];

/// The longest card title, in characters, before the plugin's name.
const MAX_TITLE: usize = 200;
/// The longest summary, in characters.
const MAX_SUMMARY: usize = 16_000;
/// The most blocks one card holds.
const MAX_BLOCKS: usize = 64;
/// The most bytes a card's content holds, as JSON.
const MAX_CONTENT: usize = 512 * 1024;
/// The longest `request_key`.
const MAX_REQUEST_KEY: usize = 128;
/// The shortest a plugin may ask its card to wait, in seconds.
const MIN_EXPIRY_SECS: u64 = 60;
/// The longest `origin_ref`, in bytes.
const MAX_ORIGIN_REF: usize = 256;
/// The longest reason a plugin gives for withdrawing a card, in characters.
const MAX_WITHDRAW_REASON: usize = 1_000;
/// How old a caller context may be to say whom a card is for: a card is
/// raised while the call it came from is served, not long after.
const ON_BEHALF_WITHIN_MS: i64 = 10 * 60_000;

#[async_trait::async_trait]
impl host::Host for Tools {
    async fn call(&self, from: &From, method: &str, params: Value) -> Result<Value, Error> {
        let access = self
            .session
            .get()
            .ok_or_else(|| Error::failed("this node holds no sessions, so no plugins"))?;
        match method {
            "approval/request" => request(self, access, from, &params).await,
            "approval/status" => status(access, from, &params).await,
            "approval/withdraw" => withdraw(access, from, &params).await,
            "notify" => notify(self, access, from, &params).await,
            "tools/call" => call_tool(self, access, from, &params).await,
            "work/create" => node_method(self, access, from, work::WORK_CREATE, &params).await,
            "work/show" => node_method(self, access, from, work::WORK_SHOW, &params).await,
            "work/list" => node_method(self, access, from, work::WORK_LIST, &params).await,
            "events/subscribe" => node_method(self, access, from, EVENTS_SUBSCRIBE, &params).await,
            other => Err(Error::new(
                host::METHOD_NOT_FOUND,
                format!("the node has no method {other}"),
            )),
        }
    }
}

fn object<'a>(params: &'a Value, what: &str) -> Result<&'a Map<String, Value>, Error> {
    params
        .as_object()
        .ok_or_else(|| Error::params(format!("{what} takes an object of params")))
}

/// Refuse a key `map` holds that `known` does not name.
fn only(map: &Map<String, Value>, known: &[&str], what: &str) -> Result<(), Error> {
    match map.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(Error::params(format!(
            "{what}: unknown key {key:?} (it takes {})",
            known.join(", ")
        ))),
        None => Ok(()),
    }
}

fn string<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    what: &str,
    required: bool,
) -> Result<Option<&'a str>, Error> {
    match map.get(key) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        None | Some(Value::Null) => Err(Error::params(format!("{what}: {key} is required"))),
        Some(_) => Err(Error::params(format!("{what}: {key} must be a string"))),
    }
}

/// One block of a card's content, checked and written back with only the
/// keys its format takes.
fn block(index: usize, value: &Value) -> Result<Value, Error> {
    let what = format!("content[{index}]");
    let map = object(value, &what)?;
    let format = string(map, "format", &what, true)?.unwrap_or_default();
    let title = string(map, "title", &what, false)?;
    let mut out = json!({ "format": format });
    if let Some(title) = title {
        out["title"] = json!(title);
    }
    let text = |key: &str| -> Result<Value, Error> {
        Ok(json!(string(map, key, &what, true)?.unwrap_or_default()))
    };
    match format {
        "markdown" | "diff" => {
            only(map, &["format", "title", "text"], &what)?;
            out["text"] = text("text")?;
        }
        "source" => {
            only(map, &["format", "title", "text", "language"], &what)?;
            out["text"] = text("text")?;
            if let Some(language) = string(map, "language", &what, false)? {
                out["language"] = json!(language);
            }
        }
        "word_diff" => {
            only(map, &["format", "title", "before", "after"], &what)?;
            out["before"] = text("before")?;
            out["after"] = text("after")?;
        }
        "table" => {
            only(map, &["format", "title", "rows"], &what)?;
            let rows = map.get("rows").and_then(Value::as_array).ok_or_else(|| {
                Error::params(format!("{what}: rows is a list of {{key, value}}"))
            })?;
            let mut shown = Vec::with_capacity(rows.len());
            for (i, row) in rows.iter().enumerate() {
                let at = format!("{what}.rows[{i}]");
                let row = object(row, &at)?;
                only(row, &["key", "value"], &at)?;
                shown.push(json!({
                    "key": string(row, "key", &at, true)?,
                    "value": string(row, "value", &at, true)?,
                }));
            }
            out["rows"] = Value::Array(shown);
        }
        other => {
            return Err(Error::params(format!(
                "{what}: format {other:?} is not one the node renders ({})",
                FORMATS.join(", ")
            )))
        }
    }
    Ok(out)
}

/// A card's content: one block or more, each in a format the node renders.
pub fn content(value: Option<&Value>) -> Result<Vec<Value>, Error> {
    let blocks = value
        .and_then(Value::as_array)
        .ok_or_else(|| Error::params("content is a list of blocks"))?;
    if blocks.is_empty() || blocks.len() > MAX_BLOCKS {
        return Err(Error::params(format!(
            "content holds 1 to {MAX_BLOCKS} blocks, not {}",
            blocks.len()
        )));
    }
    let out: Vec<Value> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| block(i, b))
        .collect::<Result<_, _>>()?;
    let size = Value::Array(out.clone()).to_string().len();
    if size > MAX_CONTENT {
        return Err(Error::params(format!(
            "content is {size} bytes; a card holds at most {MAX_CONTENT}"
        )));
    }
    Ok(out)
}

/// Whom a card is for, from the caller context of the call the plugin is
/// serving: the session it names, if it is one on this channel, and the
/// caller as the card shows it. Only a context the node signed for this
/// instance and channel, issued in the last few minutes, says anything.
fn on_behalf(
    access: &SessionAccess,
    from: &From,
    context: &Value,
) -> Result<(Option<String>, Value), Error> {
    use crate::plugin::context;
    let refuse = |why: &str| {
        Err(Error::new(
            REFUSED,
            format!("on_behalf is not a caller context the node gave this instance: {why}"),
        ))
    };
    let key = access
        .manager
        .plugins()
        .verifying_key()
        .ok_or_else(|| Error::failed("this node cannot check caller contexts"))?;
    if !context.is_object() || !context::signed_by(context, &key) {
        return refuse("it is not signed by this node");
    }
    if context["plugin"] != from.plugin.as_str()
        || context["instance"] != context::instance_of(&from.token).as_str()
    {
        return refuse("it was sent to another plugin or an earlier start");
    }
    if context["channel"] != from.channel.as_str() {
        return refuse("it is for another channel");
    }
    let issued = context["issued_ms"].as_i64().unwrap_or(0);
    if crate::store::now_ms() - issued > ON_BEHALF_WITHIN_MS {
        return refuse("it is too old to say whom a card is for");
    }
    let caller = &context["caller"];
    if caller["kind"] != "agent" {
        return refuse("only an agent's call is one a card is raised on behalf of");
    }
    let session = caller["session"].as_str().map(str::to_string);
    if let Some(id) = &session {
        let row = access
            .store
            .get_session(id)
            .map_err(|e| Error::failed(e.to_string()))?;
        if row.is_none_or(|s| s.channel != from.channel) {
            return refuse("its session is not one on this channel");
        }
    }
    Ok((
        session,
        json!({
            "kind": "agent",
            "session": caller["session"],
            "harness": caller["harness"],
        }),
    ))
}

async fn request(
    tools: &Tools,
    access: &SessionAccess,
    from: &From,
    params: &Value,
) -> Result<Value, Error> {
    const WHAT: &str = "approval/request";
    let map = object(params, WHAT)?;
    only(
        map,
        &[
            "title",
            "summary",
            "content",
            "request_key",
            "expires_secs",
            "on_behalf",
        ],
        WHAT,
    )?;
    let title = string(map, "title", WHAT, true)?.unwrap_or_default().trim();
    let title_chars = title.chars().count();
    if title_chars == 0 || title_chars > MAX_TITLE || title.contains('\n') {
        return Err(Error::params(format!(
            "title is one line of 1 to {MAX_TITLE} characters"
        )));
    }
    let summary = string(map, "summary", WHAT, false)?;
    if summary.is_some_and(|s| s.chars().count() > MAX_SUMMARY) {
        return Err(Error::params(format!(
            "summary holds at most {MAX_SUMMARY} characters"
        )));
    }
    let blocks = content(map.get("content"))?;
    let request_key = string(map, "request_key", WHAT, false)?;
    check_request_key(request_key)?;
    let longest = tools.cfg.live().session.approval_expiry_secs.max(1);
    let expires_secs = match map.get("expires_secs") {
        None | Some(Value::Null) => longest,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| Error::params("expires_secs is a whole number of seconds"))?
            .clamp(MIN_EXPIRY_SECS.min(longest), longest),
    };
    let (session_id, requested_for) = match map.get("on_behalf") {
        None | Some(Value::Null) => (None, Value::Null),
        Some(context) => on_behalf(access, from, context)?,
    };
    let arguments = json!({
        "plugin": from.plugin,
        "version": from.version,
        "title": title,
        "summary": summary,
        "content": blocks,
        "requested_for": requested_for,
    });
    // The same request while its card waits is that card: by the key the
    // plugin gives, or else by everything it asked.
    let asked = match request_key {
        Some(key) => key.to_string(),
        None => crate::corpus::hash_body(&arguments.to_string()),
    };
    let request_key = crate::corpus::hash_body(&format!(
        "{PLUGIN_CARD_TOOL}\u{1f}{}\u{1f}{asked}",
        from.plugin
    ));
    let store = &access.store;
    if let Some(card) = store
        .pending_approval(&from.channel, &request_key)
        .map_err(|e| Error::failed(e.to_string()))?
    {
        return Ok(json!({ "approval_id": card.id, "state": "pending", "new": false }));
    }
    let now = crate::store::now_ms();
    let lane = CallContext::plugin(&from.plugin, &from.channel, "")
        .lane()
        .map(str::to_string);
    let row = ApprovalRow {
        id: uuid::Uuid::now_v7().to_string(),
        channel: from.channel.clone(),
        session_id,
        node_id: access.manager.node_id().to_string(),
        lane,
        tool: PLUGIN_CARD_TOOL.to_string(),
        arguments: arguments.to_string(),
        request_key,
        title: format!("{}: {title}", from.plugin),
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
        expires_ms: now + (expires_secs as i64) * 1000,
    };
    store
        .insert_approval(&row)
        .map_err(|e| Error::failed(e.to_string()))?;
    access.manager.approval_requested(&row).await;
    Ok(json!({ "approval_id": row.id, "state": "pending", "new": true }))
}

/// Whether `row` is a card `from`'s plugin raised on its channel.
fn raised_by(row: &ApprovalRow, from: &From) -> bool {
    row.tool == PLUGIN_CARD_TOOL
        && row.channel == from.channel
        && serde_json::from_str::<Value>(&row.arguments)
            .is_ok_and(|args| args["plugin"] == from.plugin.as_str())
}

/// What `approval/status` says of a card, or of a call held for the
/// operator (`held`): one allowed is `approved` either way, and a held
/// call's carries what running it returned, or the error it failed with.
pub fn view_of(row: &ApprovalRow, held: bool) -> Value {
    let mut out = view(row);
    if held && matches!(row.state.as_str(), SUCCEEDED | FAILED_STATE | UNCERTAIN) {
        out["state"] = json!("approved");
        out["result"] = match row.state.as_str() {
            SUCCEEDED => row
                .result
                .as_deref()
                .and_then(|r| serde_json::from_str(r).ok())
                .unwrap_or(Value::Null),
            _ => json!({ "error": row.reason }),
        };
    }
    out
}

/// What `approval/status` says of one card.
pub fn view(row: &ApprovalRow) -> Value {
    let state = match row.state.as_str() {
        PENDING | RUNNING => "still_waiting",
        SUCCEEDED => "approved",
        REJECTED => "rejected",
        CHANGES_REQUESTED => "changes_requested",
        EXPIRED => "expired",
        WITHDRAWN => "withdrawn",
        other => other,
    };
    json!({
        "approval_id": row.id,
        "state": state,
        "reason": row.reason,
        "notes": row.operator_note,
        "decided_ms": row.decided_ms,
        "finished_ms": row.finished_ms,
    })
}

/// The card `id`, if `from`'s plugin raised it on its channel, or a call of
/// its held there for the operator (then `true`).
fn own_card(access: &SessionAccess, from: &From, id: &str) -> Result<(ApprovalRow, bool), Error> {
    let failed = |e: crate::store::StoreError| Error::failed(e.to_string());
    let row = access.store.get_approval(id).map_err(failed)?;
    let held = |row: &ApprovalRow| -> Result<bool, Error> {
        Ok(row.channel == from.channel
            && access
                .store
                .approval_held_for(&row.id)
                .map_err(failed)?
                .as_deref()
                == Some(from.plugin.as_str()))
    };
    match row {
        Some(row) if raised_by(&row, from) => Ok((row, false)),
        Some(row) if held(&row)? => Ok((row, true)),
        _ => Err(Error::params(format!(
            "no card {id} raised by plugin {} on {}",
            from.plugin, from.channel
        ))),
    }
}

/// Take back a card this plugin raised, while it waits: it settles as
/// `withdrawn`, by the plugin. A card already decided, expired or withdrawn
/// is returned as it stands, unchanged.
async fn withdraw(access: &SessionAccess, from: &From, params: &Value) -> Result<Value, Error> {
    const WHAT: &str = "approval/withdraw";
    let map = object(params, WHAT)?;
    only(map, &["approval_id", "reason"], WHAT)?;
    let id = string(map, "approval_id", WHAT, true)?.unwrap_or_default();
    let reason = string(map, "reason", WHAT, true)?
        .unwrap_or_default()
        .trim();
    if reason.is_empty() || reason.chars().count() > MAX_WITHDRAW_REASON {
        return Err(Error::params(format!(
            "reason is 1 to {MAX_WITHDRAW_REASON} characters"
        )));
    }
    // A card past its time expires first: that is what became of it.
    access.manager.expire_approvals().await;
    own_card(access, from, id)?;
    let withdrew = access
        .store
        .withdraw_approval(id, reason)
        .map_err(|e| Error::failed(e.to_string()))?;
    let (row, held) = own_card(access, from, id)?;
    if withdrew {
        let by = format!("plugin:{}", from.plugin);
        access
            .manager
            .approval_answered(&row, WITHDRAWN, Some(&by))
            .await;
    }
    let mut out = view_of(&row, held);
    out["withdrew"] = json!(withdrew);
    Ok(out)
}

async fn status(access: &SessionAccess, from: &From, params: &Value) -> Result<Value, Error> {
    const WHAT: &str = "approval/status";
    let map = object(params, WHAT)?;
    only(map, &["approval_id", "approval_ids", "wait_secs"], WHAT)?;
    let many = map.contains_key("approval_ids");
    let ids: Vec<String> = if many {
        map["approval_ids"]
            .as_array()
            .ok_or_else(|| Error::params("approval_ids is a list of approval ids"))?
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| Error::params("approval_ids is a list of approval ids"))?
    } else {
        vec![string(map, "approval_id", WHAT, true)?
            .unwrap_or_default()
            .to_string()]
    };
    if ids.is_empty() {
        return Err(Error::params("approval_ids names no approval"));
    }
    let wait = match map.get("wait_secs") {
        None | Some(Value::Null) => MAX_WAIT_SECS,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| Error::params("wait_secs is a whole number of seconds"))?
            .min(MAX_WAIT_SECS),
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    loop {
        access.manager.expire_approvals().await;
        let mut rows = Vec::with_capacity(ids.len());
        for id in &ids {
            rows.push(own_card(access, from, id)?);
        }
        let decided = rows
            .iter()
            .any(|(a, _)| a.state != PENDING && a.state != RUNNING);
        if decided || tokio::time::Instant::now() >= deadline {
            let views: Vec<Value> = rows.iter().map(|(a, held)| view_of(a, *held)).collect();
            return Ok(if many {
                json!({ "approvals": views, "still_waiting": !decided })
            } else {
                views.into_iter().next().unwrap_or(Value::Null)
            });
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn notify(
    tools: &Tools,
    access: &SessionAccess,
    from: &From,
    params: &Value,
) -> Result<Value, Error> {
    const WHAT: &str = "notify";
    let map = object(params, WHAT)?;
    only(map, &["title", "message", "path"], WHAT)?;
    let title = string(map, "title", WHAT, true)?.unwrap_or_default();
    let message = string(map, "message", WHAT, true)?.unwrap_or_default();
    let mut args = json!({
        "title": format!("{}: {title}", from.plugin),
        "message": message,
    });
    if let Some(path) = string(map, "path", WHAT, false)? {
        args["path"] = json!(path);
    }
    let ctx = CallContext::plugin(&from.plugin, &from.channel, access.manager.node_id());
    access
        .manager
        .channel_usable(&ctx.channel)
        .map_err(|e| Error::new(REFUSED, e.to_string()))?;
    super::operator::call(
        &access.store,
        &access.manager,
        &tools.cfg,
        &ctx,
        super::operator::NOTIFY,
        &args,
    )
    .await
    .map_err(Error::failed)
}

async fn call_tool(
    tools: &Tools,
    access: &SessionAccess,
    from: &From,
    params: &Value,
) -> Result<Value, Error> {
    const WHAT: &str = "tools/call";
    let map = object(params, WHAT)?;
    only(map, &["name", "arguments", "hold", "on_behalf"], WHAT)?;
    let hold = hold_of(access, from, map, WHAT)?;
    let name = string(map, "name", WHAT, true)?.unwrap_or_default();
    let Some((callee, _)) = name.split_once(super::upstream::SEPARATOR) else {
        return Err(Error::params(format!(
            "{name} is not a plugin's tool: name it <plugin>__<tool>"
        )));
    };
    if callee == from.plugin {
        return Err(Error::new(
            REFUSED,
            format!("{name} is {}'s own tool: call it in-process", from.plugin),
        ));
    }
    let arguments = match map.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(args @ Value::Object(_)) => args.clone(),
        Some(_) => return Err(Error::params("arguments is an object")),
    };
    let ctx = CallContext::plugin(&from.plugin, &from.channel, access.manager.node_id());
    tools
        .call_for_plugin(&ctx, name, &arguments, hold.as_ref())
        .await
        .map_err(|e| {
            let (code, decision) = match &e {
                OperatorCallError::Denied(_) => (REFUSED, Some("denied")),
                OperatorCallError::Asked(_) => (REFUSED, Some("asked")),
                OperatorCallError::Request(_)
                | OperatorCallError::NotOffered(_)
                | OperatorCallError::NotInstalled { .. } => (REFUSED, None),
                OperatorCallError::Unavailable
                | OperatorCallError::Unreachable(_)
                | OperatorCallError::Tool(_) => (FAILED, None),
            };
            let mut error = Error::new(code, e.to_string());
            if let Some(decision) = decision {
                error.data = Some(json!({ "decision": decision }));
            }
            if matches!(e, OperatorCallError::Tool(_)) {
                error.data = Some(json!({ "tool_error": true }));
            }
            if matches!(e, OperatorCallError::NotInstalled { .. }) {
                error.code = INVALID_PARAMS;
            }
            error
        })
}

/// A `request_key` as a plugin may write one.
fn check_request_key(key: Option<&str>) -> Result<(), Error> {
    if key.is_some_and(|k| {
        k.is_empty()
            || k.len() > MAX_REQUEST_KEY
            || !k
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    }) {
        return Err(Error::params(format!(
            "request_key is up to {MAX_REQUEST_KEY} letters, digits, '.', '-' or '_'"
        )));
    }
    Ok(())
}

/// What a policy-decided node method's `hold` (and `on_behalf`) ask: `None`
/// when the plugin did not opt in, so an asked call is refused as before.
fn hold_of(
    access: &SessionAccess,
    from: &From,
    map: &Map<String, Value>,
    what: &str,
) -> Result<Option<super::Hold>, Error> {
    let on = map.get("on_behalf").filter(|v| !v.is_null());
    let hold = match map.get("hold") {
        None | Some(Value::Null) => {
            if on.is_some() {
                return Err(Error::params(format!(
                    "{what}: on_behalf says whose a held call's card is; pass it with hold"
                )));
            }
            return Ok(None);
        }
        Some(Value::Object(hold)) => hold,
        Some(_) => return Err(Error::params(format!("{what}: hold is an object"))),
    };
    let at = format!("{what}: hold");
    only(hold, &["request_key", "expires_secs"], &at)?;
    let request_key = string(hold, "request_key", &at, false)?;
    check_request_key(request_key)?;
    let expires_secs = match hold.get("expires_secs") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| Error::params("expires_secs is a whole number of seconds"))?,
        ),
    };
    let session_id = match on {
        None => None,
        Some(context) => on_behalf(access, from, context)?.0,
    };
    Ok(Some(super::Hold {
        session_id,
        request_key: request_key.map(str::to_string),
        expires_secs,
    }))
}

/// The arguments policy reads for a plugin's node method: its params, and
/// the plugin's name as `plugin`, so a rule can scope to one plugin.
pub(super) fn policy_arguments(plugin: &str, args: &Value) -> Value {
    let mut out = args.clone();
    if let Some(map) = out.as_object_mut() {
        map.insert("plugin".into(), json!(plugin));
    }
    out
}

/// The policy name of `events/subscribe`.
pub const EVENTS_SUBSCRIBE: &str = "events_subscribe";

/// The node methods decided by policy, by the tool name policy reads, with
/// the method a plugin calls.
const NODE_METHOD_TOOLS: &[(&str, &str)] = &[
    (work::WORK_CREATE, "work/create"),
    (work::WORK_SHOW, "work/show"),
    (work::WORK_LIST, "work/list"),
    (EVENTS_SUBSCRIBE, "events/subscribe"),
];

/// Whether an approval's tool is one of a plugin's node methods, which the
/// node runs itself once allowed, rather than a tool it dispatches.
pub(super) fn is_node_method_tool(name: &str) -> bool {
    NODE_METHOD_TOOLS.iter().any(|(tool, _)| *tool == name)
}

fn method_of(tool: &str) -> &str {
    NODE_METHOD_TOOLS
        .iter()
        .find(|(t, _)| *t == tool)
        .map_or(tool, |(_, method)| method)
}

/// A node method's params, checked: what runs once policy allows it, now or
/// when the operator allows a held call (with their edit).
enum NodeCall {
    Create {
        title: String,
        body: String,
        priority: Option<i64>,
        project: Option<String>,
        origin_ref: Option<String>,
    },
    Show(Value),
    List(Value),
    Subscribe {
        cursor: Option<String>,
        wait: u64,
    },
}

/// Check `args` (a node method's params, without `hold` and `on_behalf`)
/// for the method policy names `tool`.
fn parse(tools: &Tools, tool: &str, args: &Value) -> Result<NodeCall, Error> {
    let what = method_of(tool);
    let map = object(args, what)?;
    match tool {
        work::WORK_CREATE => {
            if map.contains_key("origin_plugin") {
                return Err(Error::params(
                    "work/create: origin_plugin is set by the node, from the socket the call \
                     came in on",
                ));
            }
            only(
                map,
                &["title", "body", "priority", "project", "origin_ref"],
                what,
            )?;
            let title = string(map, "title", what, true)?
                .unwrap_or_default()
                .trim()
                .to_string();
            if title.is_empty() {
                return Err(Error::params("work/create: title is required"));
            }
            let body = string(map, "body", what, false)?
                .unwrap_or_default()
                .to_string();
            let origin_ref = string(map, "origin_ref", what, false)?.map(str::to_string);
            if origin_ref
                .as_ref()
                .is_some_and(|r| r.len() > MAX_ORIGIN_REF)
            {
                return Err(Error::params(format!(
                    "work/create: origin_ref is at most {MAX_ORIGIN_REF} bytes"
                )));
            }
            let project = string(map, "project", what, false)?
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string);
            let priority = match map.get("priority") {
                None | Some(Value::Null) => None,
                Some(v @ (Value::String(_) | Value::Number(_))) => {
                    work::plugin_priority(&tools.cfg, v)
                        .map_err(|e| Error::params(format!("work/create: {e}")))?
                }
                Some(_) => {
                    return Err(Error::params(
                        "work/create: priority is a level's name or a number",
                    ))
                }
            };
            Ok(NodeCall::Create {
                title,
                body,
                priority,
                project,
                origin_ref,
            })
        }
        work::WORK_SHOW => {
            only(map, &["id"], what)?;
            let id = string(map, "id", what, true)?.unwrap_or_default().trim();
            if id.is_empty() {
                return Err(Error::params("work/show: id is required"));
            }
            Ok(NodeCall::Show(json!({ "id": id })))
        }
        work::WORK_LIST => {
            only(map, &["project", "state", "query", "limit", "origin"], what)?;
            for key in ["project", "state", "query", "origin"] {
                string(map, key, what, false)?;
            }
            if map
                .get("limit")
                .is_some_and(|v| !v.is_null() && v.as_u64().is_none())
            {
                return Err(Error::params("work/list: limit is a whole number"));
            }
            if let Some(origin) = string(map, "origin", what, false)? {
                if origin != "self" {
                    return Err(Error::params(format!(
                        "work/list: origin {origin:?} is not \"self\""
                    )));
                }
            }
            Ok(NodeCall::List(args.clone()))
        }
        EVENTS_SUBSCRIBE => {
            only(map, &["topics", "cursor", "wait_secs"], what)?;
            let topics: Vec<&str> = map
                .get("topics")
                .and_then(Value::as_array)
                .and_then(|t| t.iter().map(Value::as_str).collect::<Option<_>>())
                .ok_or_else(|| Error::params("events/subscribe: topics is a list of topics"))?;
            if topics.is_empty() {
                return Err(Error::params("events/subscribe: topics names none"));
            }
            if let Some(other) = topics.iter().find(|t| !TOPICS.contains(t)) {
                return Err(Error::params(format!(
                    "events/subscribe: no topic {other:?} (the node serves {})",
                    TOPICS.join(", ")
                )));
            }
            let cursor = string(map, "cursor", what, false)?.map(str::to_string);
            let wait = match map.get("wait_secs") {
                None | Some(Value::Null) => MAX_WAIT_SECS,
                Some(v) => v
                    .as_u64()
                    .ok_or_else(|| Error::params("wait_secs is a whole number of seconds"))?
                    .min(MAX_WAIT_SECS),
            };
            Ok(NodeCall::Subscribe { cursor, wait })
        }
        other => Err(Error::new(
            host::METHOD_NOT_FOUND,
            format!("the node has no method {other}"),
        )),
    }
}

/// Run a node method policy allowed, as `plugin` on `ctx`'s channel.
async fn run(
    tools: &Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    plugin: &str,
    call: NodeCall,
) -> Result<Value, Error> {
    match call {
        NodeCall::Create {
            title,
            body,
            priority,
            project,
            origin_ref,
        } => {
            let project_id = match project {
                Some(p) => Some(
                    work::plugin_project(&access.store, &ctx.channel, &p)
                        .map_err(|e| Error::params(format!("work/create: project: {e}")))?,
                ),
                None => None,
            };
            work::create_for_plugin(
                &tools.cfg,
                access,
                ctx,
                plugin,
                work::PluginWork {
                    title,
                    body,
                    priority,
                    project_id,
                    origin_ref,
                },
            )
            .await
            .map_err(Error::failed)
        }
        NodeCall::Show(args) => work::call(&tools.cfg, access, ctx, work::WORK_SHOW, &args)
            .await
            .map_err(|e| Error::params(format!("work/show: {e}"))),
        NodeCall::List(args) => work::call(&tools.cfg, access, ctx, work::WORK_LIST, &args)
            .await
            .map_err(|e| Error::params(format!("work/list: {e}"))),
        NodeCall::Subscribe { cursor, wait } => {
            subscribe(tools, access, ctx, plugin, cursor.as_deref(), wait).await
        }
    }
}

/// Run a plugin's node method the operator allowed after it was held, with
/// the arguments as they allowed them.
pub(super) async fn run_held(
    tools: &Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    plugin: &str,
    tool: &str,
    args: &Value,
) -> Result<Value, String> {
    let call = parse(tools, tool, args).map_err(|e| e.message)?;
    run(tools, access, ctx, plugin, call)
        .await
        .map_err(|e| e.message)
}

/// A policy-decided node method `from` calls as the tool `tool`.
async fn node_method(
    tools: &Tools,
    access: &SessionAccess,
    from: &From,
    tool: &str,
    params: &Value,
) -> Result<Value, Error> {
    let what = method_of(tool);
    let map = object(params, what)?;
    let hold = hold_of(access, from, map, what)?;
    let mut args = params.clone();
    if let Some(map) = args.as_object_mut() {
        map.remove("hold");
        map.remove("on_behalf");
    }
    let call = parse(tools, tool, &args)?;
    gated(tools, access, from, tool, &args, hold, |ctx| async move {
        run(tools, access, &ctx, &from.plugin, call).await
    })
    .await
}

/// A node method `from` calls, decided by the signed policy as the node's
/// tool `name` with `args` (and the plugin's name, under `plugin`, so a rule
/// can scope to one plugin) and logged on the channel under the plugin's
/// lane, as its `tools/call` is: run when allowed, refused with
/// `data.decision` when denied, and when asked refused too, or held for the
/// operator when the plugin passed `hold`.
async fn gated<F, Fut>(
    tools: &Tools,
    access: &SessionAccess,
    from: &From,
    name: &str,
    args: &Value,
    hold: Option<super::Hold>,
    run: F,
) -> Result<Value, Error>
where
    F: FnOnce(CallContext) -> Fut,
    Fut: std::future::Future<Output = Result<Value, Error>>,
{
    let ctx = CallContext::plugin(&from.plugin, &from.channel, access.manager.node_id());
    access
        .manager
        .channel_usable(&ctx.channel)
        .map_err(|e| Error::new(REFUSED, e.to_string()))?;
    access.manager.record_for(
        &ctx,
        crate::session::state::event_kind::TOOL_CALL,
        None,
        json!({ "title": super::summarize(name, args), "kind": super::TOOL_KIND }),
    );
    let decision = tools.decide(&ctx, name, &policy_arguments(&from.plugin, args));
    let decided_by = tools.decided_by(&decision);
    let refused = |decision: &str, message: String| {
        let mut error = Error::new(REFUSED, message);
        error.data = Some(json!({ "decision": decision }));
        error
    };
    let (gate, result) = match decision.verdict {
        Verdict::Allow => {
            let gate = audit::Gate {
                decision: audit::POLICY_ALLOWED,
                decided_by,
                rule: decision.rule_id.clone(),
                reason: decision.reason.clone(),
                approval_id: None,
            };
            (gate, run(ctx.clone()).await)
        }
        Verdict::Deny => {
            let gate = audit::Gate {
                decision: audit::DENIED,
                decided_by,
                rule: decision.rule_id.clone(),
                reason: decision.reason.clone(),
                approval_id: None,
            };
            (gate, Err(refused("denied", super::refusal(decision))))
        }
        Verdict::Ask => match hold {
            Some(hold) => match tools
                .request_approval_as(&ctx, name, args, Some(&hold))
                .await
            {
                Ok((row, new)) => {
                    let gate = audit::Gate {
                        decision: audit::ASKED,
                        decided_by,
                        rule: decision.rule_id.clone(),
                        reason: decision.reason.clone(),
                        approval_id: Some(row.id.clone()),
                    };
                    (
                        gate,
                        Ok(json!({ "approval_id": row.id, "state": "pending", "new": new })),
                    )
                }
                Err(e) => (audit::Gate::default(), Err(Error::failed(e))),
            },
            None => {
                let why = decision
                    .reason
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                let message = format!(
                    "{name} would be put to the operator{why}, and a call from plugin {} is \
                     not held without `hold`: pass hold to have it held for the operator, or \
                     allow it with a policy bundle rule",
                    from.plugin
                );
                let gate = audit::Gate {
                    decided_by,
                    rule: decision.rule_id.clone(),
                    reason: Some(message.clone()),
                    ..Default::default()
                };
                (gate, Err(refused("asked", message)))
            }
        },
    };
    let outcome = result
        .as_ref()
        .map(|_| Value::Null)
        .map_err(|e| e.message.clone());
    access.manager.record_for(
        &ctx,
        crate::session::state::event_kind::TOOL_DECIDED,
        None,
        audit::record(name, args, &gate, &outcome),
    );
    result
}

/// The topics `events/subscribe` serves.
const TOPICS: &[&str] = &["work"];
/// The most feed rows one `events/subscribe` reads.
const MAX_EVENTS: usize = 200;

/// What a cursor names it the node's by: the start of its id, so a cursor
/// from another node's database is not read as this one's.
fn cursor_tag(node_id: &str) -> &str {
    &node_id[..node_id.len().min(16)]
}

fn cursor_expired(why: &str) -> Error {
    let mut error = Error::params(format!(
        "events/subscribe: {why}; resync with work/list {{ origin: \"self\" }} and subscribe \
         from a null cursor"
    ));
    error.data = Some(json!({ "reason": "cursor_expired" }));
    error
}

/// The feed position a cursor names, if this node's feed still has it.
fn read_cursor(access: &SessionAccess, cursor: Option<&str>) -> Result<i64, Error> {
    let (pruned, last) = access
        .store
        .plugin_work_feed_bounds()
        .map_err(|e| Error::failed(e.to_string()))?;
    let Some(cursor) = cursor else {
        return Ok(last);
    };
    let tag = cursor_tag(access.manager.node_id());
    let seq = cursor
        .split_once('.')
        .filter(|(t, _)| *t == tag)
        .and_then(|(_, seq)| seq.parse::<i64>().ok())
        .ok_or_else(|| cursor_expired("the cursor is not one this node gave"))?;
    if seq < pruned || seq > last {
        return Err(cursor_expired("the node no longer has that cursor"));
    }
    Ok(seq)
}

/// `events/subscribe`, once policy allowed it: wait up to `wait` seconds
/// for changes to `plugin`'s items on the channel after `cursor`.
async fn subscribe(
    tools: &Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    plugin: &str,
    cursor: Option<&str>,
    wait: u64,
) -> Result<Value, Error> {
    // Listening before the first read, so a change between the read and
    // the wait still wakes it.
    let mut changes = access.manager.bus().subscribe();
    let mut after = read_cursor(access, cursor)?;
    let tag = cursor_tag(access.manager.node_id()).to_string();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    loop {
        let rows = access
            .store
            .plugin_work_events_after(&ctx.channel, plugin, after, MAX_EVENTS)
            .map_err(|e| Error::failed(e.to_string()))?;
        if let Some(last) = rows.last() {
            after = last.seq;
            let events = work_events(tools, access, ctx, &rows).await;
            return Ok(json!({
                "events": events,
                "cursor": format!("{tag}.{after}"),
                "still_waiting": false,
            }));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(json!({
                "events": [],
                "cursor": format!("{tag}.{after}"),
                "still_waiting": true,
            }));
        }
        // Woken by a change on the channel, or after a second at most: a
        // session taking an item publishes no change.
        let tick = (now + Duration::from_secs(1)).min(deadline);
        tokio::select! {
            _ = tokio::time::sleep_until(tick) => {}
            _ = async {
                loop {
                    match changes.recv().await {
                        Ok(crate::stream::Frame::Changes { channel, .. })
                            if channel == ctx.channel => break,
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            std::future::pending::<()>().await
                        }
                    }
                }
            } => {}
        }
    }
}

/// The feed's rows as events: one per item, in the order of its last
/// change, carrying the item as it stands now. An item created and changed
/// since the cursor is `created`; one deleted is `deleted`, with no item.
async fn work_events(
    tools: &Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    rows: &[crate::store::plugin_events::WorkEvent],
) -> Vec<Value> {
    use crate::store::plugin_events::{CREATED, DELETED, UPDATED};
    let mut order: Vec<&str> = Vec::new();
    let mut kinds: std::collections::HashMap<&str, (&str, &str)> = Default::default();
    for row in rows {
        let id = row.item_id.as_str();
        let first = kinds.get(id).map_or(row.kind.as_str(), |(first, _)| first);
        kinds.insert(id, (first, row.kind.as_str()));
        order.retain(|o| *o != id);
        order.push(id);
    }
    let mut events = Vec::with_capacity(order.len());
    for id in order {
        let (first, last) = kinds[id];
        let item = if last == DELETED {
            None
        } else {
            work::call(
                &tools.cfg,
                access,
                ctx,
                work::WORK_SHOW,
                &json!({ "id": id }),
            )
            .await
            .ok()
        };
        let kind = match (&item, first) {
            (None, _) => DELETED,
            (Some(_), CREATED) => CREATED,
            (Some(_), _) => UPDATED,
        };
        events.push(json!({
            "topic": "work",
            "kind": kind,
            "id": id,
            "item": item,
        }));
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_blocks_keep_only_what_their_format_takes() {
        let blocks = content(Some(&json!([
            { "format": "markdown", "title": "Why", "text": "**b**" },
            { "format": "diff", "text": "@@ -1 +1 @@\n-a\n+b\n" },
            { "format": "word_diff", "title": "Summary", "before": "the old words", "after": "the new words" },
            { "format": "table", "rows": [{ "key": "Owner", "value": "Josh" }] },
            { "format": "source", "language": "json", "text": "{}" },
        ])))
        .unwrap();
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[2]["before"], "the old words");
        assert_eq!(blocks[3]["rows"][0]["value"], "Josh");
        assert_eq!(blocks[4]["language"], "json");

        for (bad, says) in [
            (json!([]), "1 to 64 blocks"),
            (json!("x"), "list of blocks"),
            (
                json!([{ "format": "html", "text": "<b>" }]),
                "not one the node renders",
            ),
            (
                json!([{ "format": "word_diff", "before": "a" }]),
                "after is required",
            ),
            (
                json!([{ "format": "markdown", "text": "a", "html": "x" }]),
                "unknown key \"html\"",
            ),
            (
                json!([{ "format": "table", "rows": [{ "key": "a", "value": 1 }] }]),
                "value must be a string",
            ),
            (
                json!([{ "format": "markdown", "text": "x".repeat(MAX_CONTENT) }]),
                "at most",
            ),
        ] {
            let error = content(Some(&bad)).unwrap_err();
            assert_eq!(error.code, INVALID_PARAMS);
            assert!(error.message.contains(says), "{says}: {}", error.message);
        }
    }

    #[test]
    fn a_card_reads_as_approved_or_not() {
        let mut row = ApprovalRow {
            id: "a1".into(),
            channel: "c".into(),
            session_id: None,
            node_id: "n".into(),
            lane: Some("plugin:hoja".into()),
            tool: PLUGIN_CARD_TOOL.into(),
            arguments: json!({ "plugin": "hoja" }).to_string(),
            request_key: "k".into(),
            title: "t".into(),
            state: PENDING.into(),
            answer_option_id: None,
            edited_arguments: None,
            result: None,
            reason: None,
            operator_note: None,
            claimed_ms: None,
            created_ms: 0,
            decided_ms: None,
            finished_ms: None,
            expires_ms: 1,
        };
        for (state, says) in [
            (PENDING, "still_waiting"),
            (RUNNING, "still_waiting"),
            (SUCCEEDED, "approved"),
            (REJECTED, "rejected"),
            (CHANGES_REQUESTED, "changes_requested"),
            (EXPIRED, "expired"),
            (WITHDRAWN, "withdrawn"),
        ] {
            row.state = state.into();
            assert_eq!(view(&row)["state"], says);
        }
        let from = From {
            plugin: "hoja".into(),
            channel: "c".into(),
            token: "t".into(),
            version: "1.0.0".into(),
            manifest: std::sync::Arc::new(
                crate::plugin::manifest::Manifest::parse(
                    "name = \"hoja\"\nversion = \"1.0.0\"\ncontract = 1\nexec = [\"bin/hoja\"]\n",
                )
                .unwrap(),
            ),
        };
        assert!(raised_by(&row, &from));
        let other = From {
            plugin: "sql-review".into(),
            ..from.clone()
        };
        assert!(!raised_by(&row, &other));
        let elsewhere = From {
            channel: "d".into(),
            ..from
        };
        assert!(!raised_by(&row, &elsewhere));
    }
}
