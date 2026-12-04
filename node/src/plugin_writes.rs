//! Writes to a replicated plugin made off its owner (#1303): sent to the
//! node that owns the plugin's data on the channel, which applies them.
//!
//! A write tool called on a node that holds only a read copy is sent to the
//! owner, direct and sealed to it (`Payload::PluginWrite`), with an
//! operation id, who called it here and when. With the owner online, the
//! caller waits up to [`WAIT`] for what became of it. Otherwise a tool
//! declared `replica = "queue"` is answered `queued` with the operation id:
//! the hub keeps the write for the owner, which applies it when it is back,
//! and this node notifies the operator of the outcome. A tool declared
//! `replica = "owner"` is refused while the owner is away, and nothing is
//! sent.
//!
//! The owner applies a write as an external harness's call, under its own
//! policy, cards and plugin gates, logged under `peer:<node>` and carrying
//! the original caller and time in the plugin's caller context. It answers
//! with `Payload::PluginWriteOutcome`: done, refused, or held for the
//! operator there. A write it has applied already is answered again with
//! the outcome it had.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use proto::frame::Payload;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::store::Store;

/// How long a caller waits for an online owner's answer.
pub const WAIT: Duration = Duration::from_secs(25);

/// What this node knows of one write it sent an owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    pub op_id: String,
    pub plugin: String,
    pub tool: String,
    pub channel: String,
    pub owner: String,
    pub called_ms: i64,
    /// Whether the caller was told it waits for the owner.
    pub queued: bool,
    /// `sent`, `done`, `refused` or `held`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    pub updated_ms: i64,
}

/// What an owner answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

impl Outcome {
    fn payload(&self, op_id: &str) -> Payload {
        Payload::PluginWriteOutcome {
            op_id: op_id.to_string(),
            state: self.state.clone(),
            result: self.result.clone(),
            reason: self.reason.clone(),
            approval_id: self.approval_id.clone(),
        }
    }

    fn refused(reason: impl Into<String>) -> Self {
        Self {
            state: "refused".into(),
            result: None,
            reason: Some(reason.into()),
            approval_id: None,
        }
    }
}

fn op_key(op_id: &str) -> String {
    format!("plugin_op:{op_id}")
}

fn applied_key(sender: &str, op_id: &str) -> String {
    format!("plugin_op_applied:{sender}\u{1f}{op_id}")
}

/// A write this node sent an owner.
pub fn op_of(store: &Store, op_id: &str) -> Option<Op> {
    let text = store.kv_get(&op_key(op_id)).ok()??;
    serde_json::from_str(&text).ok()
}

fn put_op(store: &Store, op: &Op) -> Result<(), String> {
    store
        .kv_put(
            &op_key(&op.op_id),
            &serde_json::to_string(op).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
}

static WAITERS: Mutex<Option<HashMap<String, oneshot::Sender<Outcome>>>> = Mutex::new(None);

fn waiters() -> std::sync::MutexGuard<'static, Option<HashMap<String, oneshot::Sender<Outcome>>>> {
    WAITERS.lock().unwrap_or_else(|p| p.into_inner())
}

/// A write to make on the owner.
pub struct Write<'a> {
    pub plugin: &'a str,
    pub tool: &'a str,
    pub channel: &'a str,
    pub arguments: &'a Value,
    pub session: Option<String>,
    pub harness: Option<String>,
    pub owner: &'a str,
    pub owner_name: &'a str,
    /// Whether the tool may wait for an owner that is away.
    pub queueable: bool,
}

/// Send `write` to its owner and answer the caller: the owner's result,
/// its refusal, or, when it is away or slow, that the write waits.
pub async fn forward(
    mesh: &crate::mesh::client::MeshClient,
    store: &Store,
    write: Write<'_>,
) -> Result<Value, String> {
    let online = mesh.peer_reachable(write.owner);
    if !online && !write.queueable {
        return Err(format!(
            "nothing ran: {}__{} needs node {}, which owns plugin {}'s data on {}, and it is away; make the call again once it is back",
            write.plugin, write.tool, write.owner_name, write.plugin, write.channel
        ));
    }
    let op_id = uuid::Uuid::now_v7().to_string();
    let now = crate::store::now_ms();
    let mut op = Op {
        op_id: op_id.clone(),
        plugin: write.plugin.to_string(),
        tool: write.tool.to_string(),
        channel: write.channel.to_string(),
        owner: write.owner.to_string(),
        called_ms: now,
        queued: !online,
        state: "sent".into(),
        result: None,
        reason: None,
        approval_id: None,
        updated_ms: now,
    };
    put_op(store, &op)?;
    let answer = if online {
        let (tx, rx) = oneshot::channel();
        waiters()
            .get_or_insert_with(HashMap::new)
            .insert(op_id.clone(), tx);
        Some(rx)
    } else {
        None
    };
    let payload = Payload::PluginWrite {
        op_id: op_id.clone(),
        plugin: write.plugin.to_string(),
        tool: write.tool.to_string(),
        arguments: write.arguments.clone(),
        session: write.session.clone(),
        harness: write.harness.clone(),
        called_ms: now,
        queued: !online,
    };
    if let Err(error) = mesh.enqueue_direct(write.channel, write.owner, &payload) {
        if let Some(map) = waiters().as_mut() {
            map.remove(&op_id);
        }
        op.state = "refused".into();
        op.reason = Some(format!("not sent: {error}"));
        let _ = put_op(store, &op);
        return Err(format!(
            "nothing ran: the write could not be sent to node {}: {error}",
            write.owner_name
        ));
    }
    if let Some(rx) = answer {
        match tokio::time::timeout(WAIT, rx).await {
            Ok(Ok(outcome)) => return answered(write.owner_name, &op_id, outcome),
            _ => {
                if let Some(map) = waiters().as_mut() {
                    map.remove(&op_id);
                }
                // Too slow to wait for: the outcome still comes, and is told.
                op.queued = true;
                op.updated_ms = crate::store::now_ms();
                let _ = put_op(store, &op);
            }
        }
    }
    Ok(text(json!({
        "state": "queued",
        "operation_id": op_id,
        "owner": write.owner_name,
        "note": format!(
            "Sent to node {}, which owns plugin {}'s data on {}. It applies the write {}; the operator is notified of the outcome, and {} reports it.",
            write.owner_name,
            write.plugin,
            write.channel,
            if online { "when it answers" } else { "when it is back" },
            crate::mcp::plugin_ops::STATUS
        ),
    })))
}

/// The caller's answer for an outcome it waited for.
fn answered(owner_name: &str, op_id: &str, outcome: Outcome) -> Result<Value, String> {
    match outcome.state.as_str() {
        "done" => {
            let mut result = outcome.result.unwrap_or_else(|| json!({ "content": [] }));
            let line = format!("Made on node {owner_name}, which owns this plugin's data.");
            match result.get_mut("content").and_then(Value::as_array_mut) {
                Some(content) => content.push(json!({ "type": "text", "text": line })),
                None => result = text(json!({ "result": result, "note": line })),
            }
            Ok(result)
        }
        "held" => Ok(text(json!({
            "state": "awaiting_operator",
            "operation_id": op_id,
            "owner": owner_name,
            "approval_id": outcome.approval_id,
            "note": format!("Held for the operator on node {owner_name}, which owns this plugin's data."),
        }))),
        _ => Err(format!(
            "refused on node {owner_name}: {}",
            outcome.reason.unwrap_or_else(|| "no reason given".into())
        )),
    }
}

fn text(value: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": value.to_string() }], "isError": false })
}

/// Something that arrived for this module from the mesh.
#[derive(Debug)]
pub enum Inbound {
    /// A write another node sent this one, the owner.
    Write {
        sender: String,
        channel: String,
        payload: Payload,
    },
    /// An outcome of a write nobody waits for any more, to tell the operator.
    Told(Op),
}

static INBOX: OnceLock<mpsc::UnboundedSender<Inbound>> = OnceLock::new();

/// An outcome arrived from `sender` for a write this node sent. The caller
/// waiting for it is answered; otherwise it is kept, and the operator told.
pub fn outcome_arrived(store: &Store, sender: &str, payload: &Payload) -> Result<(), String> {
    let Payload::PluginWriteOutcome {
        op_id,
        state,
        result,
        reason,
        approval_id,
    } = payload
    else {
        return Err("not a write's outcome".into());
    };
    let Some(mut op) = op_of(store, op_id) else {
        return Err(format!("no write {op_id} was sent from this node"));
    };
    if op.owner != sender {
        return Err(format!("write {op_id} was not sent to {sender}"));
    }
    if !matches!(state.as_str(), "done" | "refused" | "held") {
        return Err(format!("{state} is not what becomes of a write"));
    }
    let outcome = Outcome {
        state: state.clone(),
        result: result.clone(),
        reason: reason.clone(),
        approval_id: approval_id.clone(),
    };
    let repeated = op.state == outcome.state;
    op.state = outcome.state.clone();
    op.result = outcome.result.clone();
    op.reason = outcome.reason.clone();
    op.approval_id = outcome.approval_id.clone();
    op.updated_ms = crate::store::now_ms();
    put_op(store, &op)?;
    let waiter = waiters().as_mut().and_then(|map| map.remove(op_id));
    let waited = waiter.is_some_and(|tx| tx.send(outcome).is_ok());
    if !waited && !repeated {
        if let Some(inbox) = INBOX.get() {
            let _ = inbox.send(Inbound::Told(op));
        }
    }
    Ok(())
}

/// A write arrived from `sender` for this node to apply as the owner.
pub fn write_arrived(sender: &str, channel: &str, payload: Payload) -> Result<(), String> {
    let inbox = INBOX
        .get()
        .ok_or("this node does not apply plugin writes yet")?;
    inbox
        .send(Inbound::Write {
            sender: sender.to_string(),
            channel: channel.to_string(),
            payload,
        })
        .map_err(|_| "this node stopped applying plugin writes".to_string())
}

/// Apply writes sent to this node and tell the operator of outcomes nobody
/// waited for, for as long as the node runs.
pub async fn run(
    tools: Arc<crate::mcp::Tools>,
    manager: crate::session::Manager,
    cfg: Arc<crate::config::Config>,
) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    if INBOX.set(tx).is_err() {
        return;
    }
    while let Some(inbound) = rx.recv().await {
        match inbound {
            Inbound::Write {
                sender,
                channel,
                payload,
            } => {
                let Payload::PluginWrite { op_id, .. } = &payload else {
                    continue;
                };
                let op_id = op_id.clone();
                let self_id = manager.mesh().map(|m| m.node_id()).unwrap_or_default();
                let outcome = apply(
                    &tools,
                    manager.store(),
                    &self_id,
                    &sender,
                    &channel,
                    &payload,
                )
                .await;
                if let Some(mesh) = manager.mesh() {
                    if let Err(error) =
                        mesh.enqueue_direct(&channel, &sender, &outcome.payload(&op_id))
                    {
                        tracing::warn!(%sender, %channel, %error, "a plugin write's outcome was not sent");
                    }
                }
            }
            Inbound::Told(op) => tell(manager.store(), &cfg, &op).await,
        }
    }
}

/// The operator hears what became of a write that waited for its owner.
async fn tell(store: &Arc<Store>, cfg: &crate::config::Config, op: &Op) {
    let owner = node_name(store, &op.owner);
    let what = match op.state.as_str() {
        "done" => format!("made on {owner}"),
        "held" => format!("held for you on {owner}"),
        _ => format!(
            "refused on {owner}: {}",
            op.reason.as_deref().unwrap_or("no reason given")
        ),
    };
    let _ = crate::notify::send_operator(
        store,
        cfg,
        &format!("plugin-write-{}", op.op_id),
        format!("{}: a queued write", op.plugin),
        format!("{}__{} on {} was {what}.", op.plugin, op.tool, op.channel),
        "/settings#channels".into(),
        &[],
    )
    .await;
}

fn node_name(store: &Store, id: &str) -> String {
    store
        .get_node(id)
        .ok()
        .flatten()
        .map(|n| n.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| id.chars().take(12).collect())
}

/// Apply one write as the owner, or say why not. Applied once: a write
/// sent again is answered with the outcome it had.
pub async fn apply(
    tools: &crate::mcp::Tools,
    store: &Store,
    self_id: &str,
    sender: &str,
    channel: &str,
    payload: &Payload,
) -> Outcome {
    let Payload::PluginWrite {
        op_id,
        plugin,
        tool,
        arguments,
        session,
        harness,
        called_ms,
        ..
    } = payload
    else {
        return Outcome::refused("not a write");
    };
    let applied = applied_key(sender, op_id);
    if let Some(had) = store
        .kv_get(&applied)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Outcome>(&text).ok())
    {
        return had;
    }
    if self_id.is_empty()
        || crate::plugin_owner::owner_of(store, channel, plugin).as_deref() != Some(self_id)
    {
        return Outcome::refused(format!(
            "this node does not own plugin {plugin}'s data on {channel}"
        ));
    }
    if !store
        .nodes_in_channel(channel)
        .unwrap_or_default()
        .iter()
        .any(|n| n == sender)
    {
        return Outcome::refused(format!("node {sender} does not hold channel {channel}"));
    }
    let writes = store
        .plugin_get(plugin)
        .ok()
        .flatten()
        .and_then(|row| row.active)
        .and_then(|build| build.manifest.tools.into_iter().find(|t| &t.name == tool))
        .is_some_and(|t| {
            t.replica
                .is_some_and(|r| r != crate::plugin::manifest::ToolReplica::Read)
        });
    if !writes {
        return Outcome::refused(format!(
            "{plugin}__{tool} is not a write this node takes from another"
        ));
    }
    let ctx = crate::mcp::CallContext::forwarded(
        format!("peer:{}", node_name(store, sender)),
        channel,
        self_id,
        crate::mcp::Forwarded {
            node: sender.to_string(),
            session: session.clone(),
            harness: harness.clone(),
            called_ms: *called_ms,
        },
    );
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": format!("{plugin}__{tool}"), "arguments": arguments },
    });
    let response = tools.handle(&ctx, &request).await.unwrap_or(Value::Null);
    let outcome = outcome_of(&response);
    if let Ok(text) = serde_json::to_string(&outcome) {
        let _ = store.kv_put(&applied, &text);
    }
    if outcome.state == "done" {
        crate::plugin_snapshot::changed(plugin, channel);
    }
    outcome
}

/// What a `tools/call` response comes to for the node that sent it.
pub fn outcome_of(response: &Value) -> Outcome {
    if let Some(error) = response.get("error") {
        return Outcome::refused(
            error["message"]
                .as_str()
                .unwrap_or("the call failed")
                .to_string(),
        );
    }
    let result = &response["result"];
    let first = result["content"][0]["text"].as_str().unwrap_or_default();
    if result["isError"] == true {
        return Outcome::refused(if first.is_empty() {
            "the call failed".to_string()
        } else {
            first.to_string()
        });
    }
    if let Ok(held) = serde_json::from_str::<Value>(first) {
        if held["state"] == "awaiting_operator" {
            return Outcome {
                state: "held".into(),
                result: None,
                reason: None,
                approval_id: held["approval_id"].as_str().map(str::to_string),
            };
        }
    }
    Outcome {
        state: "done".into(),
        result: Some(result.clone()),
        reason: None,
        approval_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_comes_to_done_refused_or_held() {
        let done =
            outcome_of(&json!({ "result": { "content": [{ "type": "text", "text": "ok" }] } }));
        assert_eq!(done.state, "done");
        let refused = outcome_of(
            &json!({ "result": { "isError": true, "content": [{ "type": "text", "text": "denied by rule" }] } }),
        );
        assert_eq!(
            (refused.state.as_str(), refused.reason.as_deref()),
            ("refused", Some("denied by rule"))
        );
        let held = outcome_of(
            &json!({ "result": { "content": [{ "type": "text", "text": "{\"state\":\"awaiting_operator\",\"approval_id\":\"ap-1\"}" }] } }),
        );
        assert_eq!(
            (held.state.as_str(), held.approval_id.as_deref()),
            ("held", Some("ap-1"))
        );
    }

    #[test]
    fn an_outcome_is_kept_only_from_the_owner_the_write_went_to() {
        let store = Store::open_in_memory().unwrap();
        let owner = "b".repeat(64);
        let op = Op {
            op_id: "op-1".into(),
            plugin: "hours".into(),
            tool: "log".into(),
            channel: "personal".into(),
            owner: owner.clone(),
            called_ms: 1,
            queued: true,
            state: "sent".into(),
            result: None,
            reason: None,
            approval_id: None,
            updated_ms: 1,
        };
        put_op(&store, &op).unwrap();
        let outcome = Outcome::refused("denied by rule").payload("op-1");
        assert!(outcome_arrived(&store, &"c".repeat(64), &outcome).is_err());
        assert!(outcome_arrived(&store, &owner, &Outcome::refused("x").payload("op-9")).is_err());
        outcome_arrived(&store, &owner, &outcome).unwrap();
        let kept = op_of(&store, "op-1").unwrap();
        assert_eq!(kept.state, "refused");
        assert_eq!(kept.reason.as_deref(), Some("denied by rule"));
    }

    #[test]
    fn an_answer_says_where_the_write_was_made() {
        let out = answered(
            "home",
            "op",
            Outcome {
                state: "done".into(),
                result: Some(json!({ "content": [{ "type": "text", "text": "logged" }] })),
                reason: None,
                approval_id: None,
            },
        )
        .unwrap();
        assert_eq!(
            out["content"][1]["text"],
            "Made on node home, which owns this plugin's data."
        );
        let refused = answered("home", "op", Outcome::refused("denied")).unwrap_err();
        assert_eq!(refused, "refused on node home: denied");
    }
}
