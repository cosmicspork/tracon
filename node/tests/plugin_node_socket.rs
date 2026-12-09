//! A plugin calling the node back on the socket the node serves its instance
//! (`tracon::plugin::host`), driven through the fake plugin
//! (`tests/support/fake_plugin.rs`), whose `node` tool forwards one call: it
//! raises a card for the agent whose call it is serving and waits on it, is
//! refused with another token or a method its manifest does not name, pushes
//! a notification, calls another plugin's tool as itself, decided by
//! policy, and withdraws a card it raised once it is moot.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};
use tracon::{
    broker::SharedBroker,
    config::{Config, PluginEntry},
    mcp::{CallContext, SessionAccess, Tools},
    plugin::install,
    policy::Policy,
    session::{Manager, OperatorAnswer, SessionError},
    store::{approvals, Store},
    stream::Bus,
};

/// The plugin that calls the node: it declares no credential, so every
/// channel is offered it.
const CALLER: &str = r#"name = "caller"
version = "1.0.0"
contract = 1
exec = ["bin/caller"]
node_methods = ["approval/request", "approval/status", "approval/withdraw", "notify", "tools/call", "work/create", "work/show", "work/list", "events/subscribe"]

[[tool]]
name = "node"
hint = "write"
"#;

/// The same, naming only the approval methods.
const MODEST: &str = r#"name = "modest"
version = "1.0.0"
contract = 1
exec = ["bin/modest"]
node_methods = ["approval/request"]

[[tool]]
name = "node"
hint = "write"
"#;

/// One that calls the node for nothing, and is given no socket for it.
const OPEN: &str = r#"name = "open"
version = "1.0.0"
contract = 1
exec = ["bin/open"]

[[tool]]
name = "query"
hint = "read"

[[tool]]
name = "transition"
hint = "write"
consequential = true

# Answers as an error: what a callee's failing looks like (`-32000`).
[[tool]]
name = "fail"
hint = "read"
"#;

/// One that declares a credential, so it is offered only on a channel that
/// binds one; no channel here does.
const GUARDED: &str = r#"name = "guarded"
version = "1.0.0"
contract = 1
exec = ["bin/guarded"]

[[credential]]
name = "guarded-read"
pattern = "guarded-read-*"

[[tool]]
name = "query"
hint = "read"
"#;

struct Rig {
    store: Arc<Store>,
    tools: Arc<Tools>,
    manager: Manager,
    state: PathBuf,
    channel: String,
    /// An agent's session on the channel.
    ctx: CallContext,
}

fn allowing(names: &[&str]) -> Policy {
    let names: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
    let mut policy: Policy = toml::from_str(&format!(
        r#"
        version = 9
        [[rule]]
        id = "test-allow"
        verdict = "allow"
        reason = "Under test."
        kinds = ["tool"]
        matches = [{}]
        "#,
        names.join(", ")
    ))
    .unwrap();
    policy.trusted = true;
    policy
}

fn rig(channel: &str, entries: Vec<PluginEntry>, policy: Policy) -> Rig {
    support::state::isolate();
    let identity = proto::keys::Identity::from_seed(&[7; 32]);
    let node = identity.node_id();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.ensure_peer_node(&node).unwrap();
    store.channel_put(channel, &[], "{}").unwrap();
    store
        .insert_session(&support::rows::session_row(channel, &node, channel))
        .unwrap();
    let state = Config::state_dir();
    for manifest in [CALLER, MODEST, OPEN, GUARDED] {
        support::plugin::install(&store, &state, manifest);
    }
    for plugin in ["caller", "modest"] {
        let data = install::data_dir(&state, plugin).join(channel);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("tools"), "node\n").unwrap();
    }
    let data = install::data_dir(&state, "open").join(channel);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("tools"), "query\ntransition\nfail\n").unwrap();
    let cfg = Arc::new(Config {
        plugin: entries,
        ..Default::default()
    });
    let broker: SharedBroker = Arc::new(toml::from_str("").unwrap());
    let policy = Arc::new(parking_lot::RwLock::new(policy));
    let tools = Arc::new(Tools {
        broker,
        cfg: cfg.clone(),
        policy: policy.clone(),
        http: reqwest::Client::new(),
        session: Default::default(),
        upstream: Default::default(),
    });
    let manager = Manager::new(
        store.clone(),
        Bus::new(),
        cfg,
        node.clone(),
        tools.clone(),
        policy,
        Arc::new(tracon::runner::local::LocalBackend),
    );
    manager.plugins().set_signer(identity);
    let _ = tools.session.set(SessionAccess {
        store: store.clone(),
        manager: manager.clone(),
    });
    Rig {
        store,
        tools,
        manager,
        state,
        channel: channel.into(),
        ctx: CallContext::session(channel, channel, &node),
    }
}

impl Rig {
    async fn tool(&self, name: &str, args: Value) -> Value {
        self.tools
            .handle(
                &self.ctx,
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": args },
                }),
            )
            .await
            .unwrap()["result"]
            .clone()
    }

    /// `method` called on the node by `plugin`'s fake, through its `node`
    /// tool: `{status, body}`.
    async fn node_as(&self, plugin: &str, method: &str, params: Value, extra: Value) -> Value {
        let mut args = json!({ "method": method, "params": params });
        if let Value::Object(more) = extra {
            args.as_object_mut().unwrap().extend(more);
        }
        let out = self.tool(&format!("{plugin}__node"), args).await;
        assert_eq!(out["isError"], false, "{out}");
        serde_json::from_str(out["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn node(&self, method: &str, params: Value) -> Value {
        self.node_as("caller", method, params, json!({})).await
    }

    async fn answer(
        &self,
        id: &str,
        option: &str,
        notes: Option<&str>,
        edit: Option<Value>,
    ) -> Result<(), SessionError> {
        self.tools
            .clone()
            .answer_approval(
                id,
                OperatorAnswer {
                    option_id: option.into(),
                    arguments: edit,
                    reason: None,
                    notes: notes.map(str::to_string),
                    arguments_hash: None,
                    preview_hash: None,
                    by: None,
                    statement: None,
                },
            )
            .await
    }

    fn data(&self, plugin: &str) -> PathBuf {
        install::data_dir(&self.state, plugin).join(&self.channel)
    }
}

fn result(out: &Value) -> &Value {
    assert_eq!(out["status"], 200, "{out}");
    assert!(out["body"]["error"].is_null(), "{out}");
    &out["body"]["result"]
}

fn error(out: &Value) -> &Value {
    assert!(!out["body"]["error"].is_null(), "{out}");
    &out["body"]["error"]
}

fn card(title: &str) -> Value {
    json!({
        "title": title,
        "summary": "An agent's edit to a **risk**.",
        "content": [
            { "format": "word_diff", "title": "Description", "before": "the old words", "after": "the new words" },
            { "format": "table", "rows": [{ "key": "Kind", "value": "risk" }] },
            { "format": "diff", "text": "@@ -1 +1 @@\n-a\n+b\n" },
            { "format": "markdown", "text": "Why: *because*." },
            { "format": "source", "language": "json", "text": "{}" },
        ],
    })
}

#[tokio::test]
async fn a_plugin_raises_a_card_for_the_agent_it_serves_and_waits_on_it() {
    let rig = rig("cards", vec![], allowing(&["caller__node"]));

    // Raised while it serves the agent's call, with that call's context.
    let out = rig
        .node_as(
            "caller",
            "approval/request",
            card("Edit risk R1"),
            json!({ "on_behalf": true }),
        )
        .await;
    let raised = result(&out).clone();
    assert_eq!(raised["state"], "pending");
    assert_eq!(raised["new"], true);
    let id = raised["approval_id"].as_str().unwrap().to_string();
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.tool, approvals::PLUGIN_CARD_TOOL);
    assert_eq!(row.title, "caller: Edit risk R1");
    assert_eq!(
        row.session_id.as_deref(),
        Some("cards"),
        "the agent's session waits on it"
    );
    assert_eq!(row.lane.as_deref(), Some("plugin:caller"));
    let args: Value = serde_json::from_str(&row.arguments).unwrap();
    assert_eq!(args["plugin"], "caller");
    assert_eq!(args["version"], "1.0.0");
    assert_eq!(args["requested_for"]["harness"], "fake");
    assert_eq!(args["requested_for"]["session"], "cards");
    assert_eq!(args["content"][0]["format"], "word_diff");
    assert_eq!(args["content"].as_array().unwrap().len(), 5);

    // The same request while it waits is the same card.
    let again = rig
        .node_as(
            "caller",
            "approval/request",
            card("Edit risk R1"),
            json!({ "on_behalf": true }),
        )
        .await;
    assert_eq!(result(&again)["approval_id"], id.as_str());
    assert_eq!(result(&again)["new"], false);

    let status = rig
        .node(
            "approval/status",
            json!({ "approval_id": id, "wait_secs": 0 }),
        )
        .await;
    assert_eq!(result(&status)["state"], "still_waiting");

    // It runs nothing, so it takes no edit.
    let refused = rig
        .answer(&id, "allow_once", None, Some(json!({ "title": "other" })))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("takes no edit"), "{refused}");
    rig.answer(&id, "allow_once", None, None).await.unwrap();
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.state, approvals::SUCCEEDED);
    let status = rig
        .node("approval/status", json!({ "approval_id": id }))
        .await;
    assert_eq!(result(&status)["state"], "approved");
    // The agent reads it too, as a card raised for it.
    let agent = rig
        .tool(
            "approval_status",
            json!({ "approval_id": id, "wait_secs": 0 }),
        )
        .await;
    let agent: Value = serde_json::from_str(agent["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(agent["state"], "succeeded");
    assert!(
        agent["message"].as_str().unwrap().contains("plugin caller"),
        "{agent}"
    );

    // Changes asked for come back with the notes; a raise with no context
    // is the channel's, for no session.
    let out = rig.node("approval/request", card("Edit risk R2")).await;
    let second = result(&out)["approval_id"].as_str().unwrap().to_string();
    assert_eq!(
        rig.store.get_approval(&second).unwrap().unwrap().session_id,
        None
    );
    rig.answer(&second, "request_changes", Some("keep the old words"), None)
        .await
        .unwrap();
    let status = rig
        .node(
            "approval/status",
            json!({ "approval_ids": [second.clone(), id.clone()], "wait_secs": 0 }),
        )
        .await;
    let views = &result(&status)["approvals"];
    assert_eq!(views[0]["state"], "changes_requested");
    assert_eq!(views[0]["notes"], "keep the old words");
    assert_eq!(views[1]["state"], "approved");
    assert_eq!(result(&status)["still_waiting"], false);

    // A card waiting wakes a status call that is waiting on it.
    let out = rig.node("approval/request", card("Edit risk R3")).await;
    let third = result(&out)["approval_id"].as_str().unwrap().to_string();
    let waiting = {
        let tools = rig.tools.clone();
        let ctx = rig.ctx.clone();
        let third = third.clone();
        tokio::spawn(async move {
            tools
                .handle(
                    &ctx,
                    &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                        "name": "caller__node",
                        "arguments": { "method": "approval/status", "params": { "approval_id": third, "wait_secs": 20 } },
                    }}),
                )
                .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    rig.answer(&third, "reject_once", None, None).await.unwrap();
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
        .await
        .expect("the wait ends on the decision")
        .unwrap()
        .unwrap();
    let out: Value =
        serde_json::from_str(out["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result(&out)["state"], "rejected");
    rig.manager.plugins().shutdown().await;
}

#[tokio::test]
async fn the_socket_answers_only_its_instance_and_what_its_manifest_names() {
    let rig = rig(
        "refusals",
        vec![],
        allowing(&["caller__node", "modest__node"]),
    );
    let out = rig
        .node_as(
            "caller",
            "approval/request",
            card("x"),
            json!({ "token": "not-the-token" }),
        )
        .await;
    assert_eq!(out["status"], 401, "{out}");
    assert_eq!(error(&out)["code"], tracon::plugin::host::UNAUTHORIZED);
    assert!(rig
        .store
        .approvals_of_session("refusals")
        .unwrap()
        .is_empty());

    // Named in no manifest: not answered.
    let out = rig
        .node_as(
            "modest",
            "notify",
            json!({ "title": "t", "message": "m" }),
            json!({}),
        )
        .await;
    assert_eq!(error(&out)["code"], -32601);
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("not in modest's node_methods"));
    // A plugin naming none is not given a socket at all.
    rig.manager
        .plugins()
        .ensure("open", "refusals")
        .await
        .unwrap();
    assert!(rig.data("open").join("pid").exists());
    assert!(!rig.data("open").join("node_socket").exists());
    let caller_socket = std::fs::read_to_string(rig.data("caller").join("node_socket")).unwrap();
    assert!(caller_socket.ends_with(".sock"), "{caller_socket}");

    // A card asked badly, and a context that is not the node's.
    let out = rig
        .node(
            "approval/request",
            json!({ "title": "x", "content": [{ "format": "html", "text": "<b>" }] }),
        )
        .await;
    assert_eq!(error(&out)["code"], -32602);
    let forged = {
        let mut ctx = json!({ "v": 1, "plugin": "caller", "caller": { "kind": "agent", "session": "refusals" } });
        ctx["signature"] = json!("00".repeat(64));
        ctx
    };
    let out = rig
        .node("approval/request", json!({ "title": "x", "content": [{ "format": "markdown", "text": "x" }], "on_behalf": forged }))
        .await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("not signed by this node"));

    // Another plugin's card is not this one's to read.
    let out = rig
        .node_as("modest", "approval/request", card("mine"), json!({}))
        .await;
    let theirs = result(&out)["approval_id"].as_str().unwrap().to_string();
    let out = rig
        .node(
            "approval/status",
            json!({ "approval_id": theirs, "wait_secs": 0 }),
        )
        .await;
    assert!(
        error(&out)["message"].as_str().unwrap().contains("no card"),
        "{out}"
    );

    // Notify goes out as the plugin, its title led by its name.
    let out = rig
        .node(
            "notify",
            json!({ "title": "Done", "message": "The export is ready." }),
        )
        .await;
    let sent = result(&out);
    assert_eq!(sent["deduplicated"], false, "{out}");
    assert!(sent["notification_id"].is_string());
    let out = rig.node("notify", json!({ "title": "Done" })).await;
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("message is required"));
    rig.manager.plugins().shutdown().await;
}

#[tokio::test]
async fn a_plugin_calls_another_plugins_tool_as_itself_decided_by_policy() {
    // Allowed by the signed policy: run, with the caller named in the
    // context the callee is sent.
    let rig = rig("p2p", vec![], allowing(&["caller__node", "open__query"]));
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": { "sql": "SELECT 1" } }),
        )
        .await;
    let text = result(&out)["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let echo: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(echo["tool"], "query");
    assert_eq!(
        echo["meta"]["caller"],
        json!({ "kind": "plugin", "session": null, "harness": null, "plugin": "caller" })
    );
    assert_eq!(echo["meta"]["channel"], "p2p");
    assert_eq!(echo["meta"]["approval_id"], Value::Null);
    // Logged on the channel under the plugin's lane.
    let events = rig.store.external_events_after("p2p", 0, 100).unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.lane.as_deref() == Some("plugin:caller") && e.kind == "tool_decided"),
        "{events:?}"
    );
    // Its own tools it calls in-process.
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "caller__node", "arguments": {} }),
        )
        .await;
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("own tool"));
    rig.manager.plugins().shutdown().await;

    // Not allowed: it would be asked, and a plugin's call is never held.
    let rig = rig_with("p2p-asked", vec![], allowing(&["caller__node"]));
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": {} }),
        )
        .await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    assert_eq!(error(&out)["data"]["decision"], "asked");
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("from plugin caller is not held without `hold`"));
    assert!(rig
        .store
        .approvals_of_session("p2p-asked")
        .unwrap()
        .is_empty());
    rig.manager.plugins().shutdown().await;

    // The operator's entry for the callee denies it, over the policy's allow.
    let deny = PluginEntry {
        name: "open".into(),
        deny: vec!["query".into()],
        ..Default::default()
    };
    let rig = rig_with(
        "p2p-denied",
        vec![deny],
        allowing(&["caller__node", "open__query"]),
    );
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": {} }),
        )
        .await;
    assert_eq!(error(&out)["data"]["decision"], "denied", "{out}");
    rig.manager.plugins().shutdown().await;
}

/// A name the channel is not offered is refused before any rule is read, on
/// a plugin's `tools/call` as on an agent's: the tool of no installed
/// plugin, one its plugin does not declare, and one of a plugin installed
/// but not offered on the channel, which says why. Nothing is asked.
#[tokio::test]
async fn a_tool_the_channel_is_not_offered_is_refused_before_anything_is_asked() {
    let rig = rig(
        "p2p-unknown",
        vec![],
        allowing(&["caller__node", "open__query"]),
    );
    for name in ["absent__query", "open__nope"] {
        let out = rig
            .node("tools/call", json!({ "name": name, "arguments": {} }))
            .await;
        assert_eq!(
            error(&out)["message"],
            format!("no tool named {name} on channel p2p-unknown; nothing was asked or run"),
            "{out}"
        );
    }
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "guarded__query", "arguments": {} }),
        )
        .await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    let message = error(&out)["message"].as_str().unwrap();
    assert!(
        message.contains("plugin guarded is not offered on channel p2p-unknown"),
        "{out}"
    );

    // The agent's own door: the same refusal, before policy.
    for name in ["no_such_tool", "absent__query", "guarded__query"] {
        let out = rig.tool(name, json!({})).await;
        assert_eq!(out["isError"], true, "{out}");
        let text = out["content"][0]["text"].as_str().unwrap();
        if name == "guarded__query" {
            assert!(
                text.contains("not offered on channel p2p-unknown"),
                "{text}"
            );
        } else {
            assert_eq!(
                text,
                format!("no tool named {name} on channel p2p-unknown; nothing was asked or run")
            );
        }
    }
    assert!(rig
        .store
        .approvals_of_session("p2p-unknown")
        .unwrap()
        .is_empty());

    // A tool it is offered that no rule names is still asked.
    let out = rig
        .tool("doc_write", json!({ "slug": "notes", "body": "hello" }))
        .await;
    assert_eq!(out["isError"], false, "{out}");
    let held: Value = serde_json::from_str(out["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(held["state"], "awaiting_operator", "{out}");
    assert_eq!(
        rig.store.approvals_of_session("p2p-unknown").unwrap().len(),
        1
    );
    rig.manager.plugins().shutdown().await;
}

/// [`rig`], for a second rig in one test.
fn rig_with(channel: &str, entries: Vec<PluginEntry>, policy: Policy) -> Rig {
    rig(channel, entries, policy)
}

#[tokio::test]
async fn a_plugin_withdraws_a_card_it_raised_and_nobody_is_said_to_have_decided_it() {
    let rig = rig(
        "withdraw",
        vec![],
        allowing(&["caller__node", "modest__node"]),
    );
    let out = rig
        .node_as(
            "caller",
            "approval/request",
            card("Edit risk R1"),
            json!({ "on_behalf": true }),
        )
        .await;
    let id = result(&out)["approval_id"].as_str().unwrap().to_string();
    assert_eq!(
        rig.store
            .get_approval(&id)
            .unwrap()
            .unwrap()
            .session_id
            .as_deref(),
        Some("withdraw")
    );

    // A status call waiting on it ends on the withdrawal, not as approved.
    let waiting = {
        let tools = rig.tools.clone();
        let ctx = rig.ctx.clone();
        let id = id.clone();
        tokio::spawn(async move {
            tools
                .handle(
                    &ctx,
                    &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                        "name": "approval_status",
                        "arguments": { "approval_id": id, "wait_secs": 20 },
                    }}),
                )
                .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let out = rig
        .node(
            "approval/withdraw",
            json!({ "approval_id": id, "reason": "accepted in the plugin's page" }),
        )
        .await;
    let withdrawn = result(&out);
    assert_eq!(withdrawn["state"], "withdrawn", "{out}");
    assert_eq!(withdrawn["withdrew"], true);
    assert_eq!(withdrawn["reason"], "accepted in the plugin's page");
    assert_eq!(withdrawn["decided_ms"], Value::Null);

    let out = tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
        .await
        .expect("the wait ends on the withdrawal")
        .unwrap()
        .unwrap();
    let agent: Value =
        serde_json::from_str(out["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(agent["state"], "withdrawn", "{agent}");
    assert!(
        agent["message"]
            .as_str()
            .unwrap()
            .contains("Plugin caller withdrew"),
        "{agent}"
    );

    // It left the queue, and status reads it as withdrawn with the reason.
    let queue = rig.store.open_approval_cards("[]").unwrap();
    assert!(queue.iter().all(|c| c.request.id != id), "{queue:?}");
    let status = rig
        .node(
            "approval/status",
            json!({ "approval_id": id, "wait_secs": 0 }),
        )
        .await;
    assert_eq!(result(&status)["state"], "withdrawn");
    assert_eq!(result(&status)["reason"], "accepted in the plugin's page");
    // The session's wait on it is over, told as withdrawn.
    let wait = rig
        .manager
        .waits()
        .of("withdraw")
        .into_iter()
        .find(|w| w.id == id)
        .expect("the session waited on it");
    assert_eq!(wait.decided.as_ref().unwrap()["state"], "withdrawn");

    // The audit names the plugin as who ended it, never the operator.
    let audit = tracon::mcp::audit::session_audit(&rig.store, "withdraw").unwrap();
    let entry = audit
        .iter()
        .find(|e| e["approval_id"] == id.as_str())
        .unwrap_or_else(|| panic!("{audit:?}"));
    assert_eq!(entry["decision"], "withdrawn", "{entry}");
    assert_eq!(entry["decided_by"], "plugin:caller", "{entry}");
    assert_eq!(entry["reason"], "accepted in the plugin's page");
    let events = rig
        .store
        .session_events_of_kinds("withdraw", &["approval_settled"])
        .unwrap();
    let settled = events
        .iter()
        .find(|e| e.payload["approval_id"] == id.as_str())
        .expect("its settling is in the session's log");
    assert_eq!(settled.payload["state"], "withdrawn");
    assert_eq!(settled.payload["withdrawn_by"], "plugin:caller");
    assert!(settled.payload.get("decided_by").is_none(), "{settled:?}");

    // Twice is nothing the second time, and keeps the first reason.
    let out = rig
        .node(
            "approval/withdraw",
            json!({ "approval_id": id, "reason": "again" }),
        )
        .await;
    assert_eq!(result(&out)["state"], "withdrawn");
    assert_eq!(result(&out)["withdrew"], false);
    assert_eq!(result(&out)["reason"], "accepted in the plugin's page");

    // One the operator decided stays decided, and is returned as it is.
    let out = rig.node("approval/request", card("Edit risk R2")).await;
    let decided = result(&out)["approval_id"].as_str().unwrap().to_string();
    rig.answer(&decided, "reject_once", None, None)
        .await
        .unwrap();
    let out = rig
        .node(
            "approval/withdraw",
            json!({ "approval_id": decided, "reason": "moot" }),
        )
        .await;
    assert_eq!(result(&out)["state"], "rejected", "{out}");
    assert_eq!(result(&out)["withdrew"], false);
    let row = rig.store.get_approval(&decided).unwrap().unwrap();
    assert_eq!(row.state, approvals::REJECTED);
    assert_ne!(row.reason.as_deref(), Some("moot"));

    // Another plugin's card, an unknown one, and a reason left out are
    // params it does not take.
    let out = rig
        .node_as("modest", "approval/request", card("mine"), json!({}))
        .await;
    let theirs = result(&out)["approval_id"].as_str().unwrap().to_string();
    for params in [
        json!({ "approval_id": theirs, "reason": "moot" }),
        json!({ "approval_id": "no-such-card", "reason": "moot" }),
        json!({ "approval_id": decided }),
        json!({ "approval_id": decided, "reason": " " }),
    ] {
        let out = rig.node("approval/withdraw", params.clone()).await;
        assert_eq!(error(&out)["code"], -32602, "{params}: {out}");
    }
    assert_eq!(
        rig.store.get_approval(&theirs).unwrap().unwrap().state,
        approvals::PENDING
    );

    // A manifest that does not name the method is not answered.
    let out = rig
        .node_as(
            "modest",
            "approval/withdraw",
            json!({ "approval_id": theirs, "reason": "moot" }),
            json!({}),
        )
        .await;
    assert_eq!(error(&out)["code"], -32601, "{out}");
    assert_eq!(
        rig.store.get_approval(&theirs).unwrap().unwrap().state,
        approvals::PENDING
    );
    rig.manager.plugins().shutdown().await;
}

/// The shipped working agreements, with the fake's own `node` tool allowed
/// so the agent's call that drives it runs.
fn shipped_with(extra: &str) -> Policy {
    let mut policy: Policy = toml::from_str(&format!(
        "{}\n[[rule]]\nid = \"test-allow\"\nverdict = \"allow\"\nreason = \"Under test.\"\nkinds = [\"tool\"]\nmatches = [\"caller__node\", \"modest__node\"]\n{extra}",
        tracon::policy::WORKING_AGREEMENTS
    ))
    .unwrap();
    policy.trusted = true;
    policy
}

#[tokio::test]
async fn a_plugin_creates_shows_and_lists_work_items_stamped_with_its_origin() {
    let rig = rig("ledger", vec![], shipped_with(""));
    let out = rig
        .node(
            "work/create",
            json!({
                "title": "DEV-1234: Rotate the SIS feed credentials",
                "body": "Rotate them.",
                "priority": "Urgent",
                "project": "https://gitlab.example.edu/group/repo.git",
                "origin_ref": "task:0190c1",
            }),
        )
        .await;
    let item = result(&out).clone();
    let id = item["id"].as_str().unwrap().to_string();
    assert_eq!(item["title"], "DEV-1234: Rotate the SIS feed credentials");
    assert_eq!(item["body"], "Rotate them.");
    assert_eq!(item["priority"], 4);
    assert_eq!(
        item["origin"],
        json!({ "plugin": "caller", "ref": "task:0190c1" })
    );
    // The project a session on a checkout of that repository would use.
    let project = tracon::corpus::project::project_id("ledger", "gitlab.example.edu/group/repo");
    assert_eq!(item["project"]["id"], project.as_str(), "{item}");
    assert_eq!(item["project"]["name"], "repo");
    let row = rig.store.work_get(&id).unwrap().unwrap();
    assert_eq!(row.origin_plugin.as_deref(), Some("caller"));
    assert_eq!(row.origin_ref.as_deref(), Some("task:0190c1"));
    assert_eq!(row.channel, "ledger");

    // The default priority, no project, and a different spelling of the
    // same remote naming the same project.
    let out = rig
        .node(
            "work/create",
            json!({ "title": "Second", "project": "git@gitlab.example.edu:group/repo" }),
        )
        .await;
    assert_eq!(result(&out)["priority"], 2);
    assert_eq!(result(&out)["project"]["id"], project.as_str());
    let out = rig.node("work/create", json!({ "title": "Third" })).await;
    assert_eq!(result(&out)["project"], Value::Null);
    assert_eq!(result(&out)["origin"]["ref"], Value::Null);

    // An item the operator made has no origin, and `origin: self` leaves it
    // out.
    let theirs = tracon::corpus::work::create(
        &rig.store,
        rig.manager.bus(),
        rig.manager.node_id(),
        tracon::corpus::work::NewWork {
            channel: "ledger".into(),
            project_id: None,
            title: "The operator's".into(),
            body: String::new(),
            deps: vec![],
            priority: 2,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    let out = rig.node("work/list", json!({})).await;
    assert_eq!(result(&out)["total"], 4, "{out}");
    let out = rig.node("work/list", json!({ "origin": "self" })).await;
    let listed: Vec<&str> = result(&out)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(listed.len(), 3, "{out}");
    assert!(!listed.contains(&"The operator's"));
    let out = rig
        .node("work/list", json!({ "origin": "self", "query": "SIS" }))
        .await;
    assert_eq!(result(&out)["total"], 1);

    let out = rig.node("work/show", json!({ "id": id })).await;
    assert_eq!(result(&out)["origin"]["plugin"], "caller");
    assert_eq!(result(&out)["body"], "Rotate them.");
    let out = rig.node("work/show", json!({ "id": theirs.id })).await;
    assert!(result(&out).get("origin").is_none(), "{out}");

    // Logged on the channel under the plugin's lane.
    let events = rig.store.external_events_after("ledger", 0, 100).unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.lane.as_deref() == Some("plugin:caller")
                && e.kind == "tool_decided"
                && e.payload["tool"] == "work_create"
                && e.payload["decision"] == "policy_allowed"),
        "{events:?}"
    );
    rig.manager.plugins().shutdown().await;
}

#[tokio::test]
async fn a_plugins_work_calls_are_refused_as_their_params_and_policy_say() {
    let rig = rig("ledger-refused", vec![], shipped_with(""));
    // The origin is the node's to say, and bad params are params.
    for params in [
        json!({ "title": "x", "origin_plugin": "someone-else" }),
        json!({ "title": " " }),
        json!({ "body": "no title" }),
        json!({ "title": "x", "colour": "red" }),
        json!({ "title": "x", "origin_ref": "r".repeat(257) }),
        json!({ "title": "x", "priority": "Whenever" }),
        json!({ "title": "x", "priority": true }),
        json!({ "title": "x", "project": "no-such-project" }),
    ] {
        let out = rig.node("work/create", params.clone()).await;
        assert_eq!(error(&out)["code"], -32602, "{params}: {out}");
    }
    let out = rig.node("work/list", json!({ "origin": "everyone" })).await;
    assert_eq!(error(&out)["code"], -32602, "{out}");
    let out = rig.node("work/show", json!({ "id": "nothing" })).await;
    assert_eq!(error(&out)["code"], -32602, "{out}");
    assert!(rig
        .store
        .work_status("ledger-refused", None)
        .unwrap()
        .is_empty());

    // A manifest that does not name the method is not answered.
    let out = rig
        .node_as("modest", "work/create", json!({ "title": "x" }), json!({}))
        .await;
    assert_eq!(error(&out)["code"], -32601, "{out}");
    rig.manager.plugins().shutdown().await;

    // A bundle rule denying it for this plugin refuses it.
    let rig = rig_with(
        "ledger-denied",
        vec![],
        shipped_with(
            "[[rule]]\nid = \"no-caller-work\"\nverdict = \"deny\"\nreason = \"Not this one.\"\nkinds = [\"tool\"]\nmatches = [\"work_create\"]\n",
        ),
    );
    let out = rig.node("work/create", json!({ "title": "x" })).await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    assert_eq!(error(&out)["data"]["decision"], "denied", "{out}");
    assert!(error(&out)["message"]
        .as_str()
        .unwrap()
        .contains("no-caller-work"));
    assert!(rig
        .store
        .work_status("ledger-denied", None)
        .unwrap()
        .is_empty());
    rig.manager.plugins().shutdown().await;

    // One no rule allows is asked, and a plugin's call is never held.
    let rig = rig_with("ledger-asked", vec![], allowing(&["caller__node"]));
    let out = rig.node("work/create", json!({ "title": "x" })).await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    assert_eq!(error(&out)["data"]["decision"], "asked", "{out}");
    assert!(rig
        .store
        .work_status("ledger-asked", None)
        .unwrap()
        .is_empty());
    assert!(rig
        .store
        .approvals_of_session("ledger-asked")
        .unwrap()
        .is_empty());
    rig.manager.plugins().shutdown().await;

    // An allow scoped to another plugin by the `plugin` argument does not
    // allow this one.
    let rig = rig_with("ledger-scoped", vec![], {
        let mut p: Policy = toml::from_str(
            r#"
                version = 9
                [[rule]]
                id = "test-allow"
                verdict = "allow"
                reason = "Under test."
                kinds = ["tool"]
                matches = ["caller__node"]
                [[rule]]
                id = "workboard-ledger"
                verdict = "allow"
                reason = "Only workboard."
                kinds = ["tool"]
                matches = ["work_create"]
                args = { plugin = ["workboard"] }
                "#,
        )
        .unwrap();
        p.trusted = true;
        p
    });
    let out = rig.node("work/create", json!({ "title": "x" })).await;
    assert_eq!(error(&out)["data"]["decision"], "asked", "{out}");
    rig.manager.plugins().shutdown().await;
}

/// One `events/subscribe` call by `plugin`'s fake: its result.
async fn events_as(rig: &Rig, plugin: &str, cursor: Value, wait: u64) -> Value {
    let out = rig
        .node_as(
            plugin,
            "events/subscribe",
            json!({ "topics": ["work"], "cursor": cursor, "wait_secs": wait }),
            json!({}),
        )
        .await;
    result(&out).clone()
}

#[tokio::test]
async fn a_plugin_follows_the_work_items_it_created_through_their_life() {
    let rig = rig("follow", vec![], shipped_with(""));
    let start = events_as(&rig, "caller", Value::Null, 0).await;
    assert_eq!(start["still_waiting"], true, "{start}");
    assert_eq!(start["events"], json!([]));
    let cursor = start["cursor"].clone();

    let out = rig
        .node(
            "work/create",
            json!({ "title": "Follow me", "origin_ref": "task:1" }),
        )
        .await;
    let id = result(&out)["id"].as_str().unwrap().to_string();
    let got = events_as(&rig, "caller", cursor.clone(), 5).await;
    assert_eq!(got["still_waiting"], false, "{got}");
    let events = got["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{got}");
    assert_eq!(events[0]["topic"], "work");
    assert_eq!(events[0]["kind"], "created");
    assert_eq!(events[0]["id"], id.as_str());
    assert_eq!(events[0]["item"]["title"], "Follow me");
    assert_eq!(events[0]["item"]["origin"]["ref"], "task:1");
    let cursor = got["cursor"].clone();
    // Read up to date: nothing more, and the same cursor back.
    let idle = events_as(&rig, "caller", cursor.clone(), 0).await;
    assert_eq!(idle["still_waiting"], true);
    assert_eq!(idle["cursor"], cursor);

    // A session claims it: a waiting call wakes on it.
    let waiting = {
        let tools = rig.tools.clone();
        let ctx = rig.ctx.clone();
        let cursor = cursor.clone();
        tokio::spawn(async move {
            tools
                .handle(
                    &ctx,
                    &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                        "name": "caller__node",
                        "arguments": { "method": "events/subscribe", "params": {
                            "topics": ["work"], "cursor": cursor, "wait_secs": 20,
                        } },
                    }}),
                )
                .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let mut session = support::rows::session_row("follow-s1", rig.manager.node_id(), "follow");
    session.work_item_id = Some(id.clone());
    rig.store.insert_session(&session).unwrap();
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
        .await
        .expect("the wait ends on the claim")
        .unwrap()
        .unwrap();
    let out: Value =
        serde_json::from_str(out["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let got = result(&out).clone();
    assert_eq!(got["events"][0]["kind"], "updated", "{got}");
    assert_eq!(got["events"][0]["item"]["holder"], "follow-s1");
    let cursor = got["cursor"].clone();

    // Published, then the merge closes it: changes since the cursor
    // collapse into one event for the item, as it stands now.
    let site = rig.manager.node_id().to_string();
    tracon::corpus::work::record_published(
        &rig.store,
        rig.manager.bus(),
        &site,
        &id,
        "https://forge.example/pr/1",
        "c1",
    )
    .unwrap();
    let got = events_as(&rig, "caller", cursor.clone(), 5).await;
    assert_eq!(got["events"][0]["kind"], "updated");
    assert_eq!(got["events"][0]["item"]["change"]["state"], "published");
    let cursor = got["cursor"].clone();
    tracon::corpus::work::record_change_state(
        &rig.store,
        rig.manager.bus(),
        &site,
        &id,
        "c1",
        "merged",
    )
    .unwrap();
    tracon::corpus::work::close(&rig.store, rig.manager.bus(), &site, &id, None).unwrap();
    let got = events_as(&rig, "caller", cursor.clone(), 5).await;
    let events = got["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{got}");
    assert_eq!(events[0]["kind"], "updated");
    assert_eq!(events[0]["item"]["state"], "closed");
    assert_eq!(events[0]["item"]["change"]["state"], "merged");
    let cursor = got["cursor"].clone();

    // A peer's change is delivered too: an item another site created for
    // this plugin, applied here.
    let peer = Store::open_in_memory().unwrap();
    let peer_bus = Bus::new();
    let theirs = tracon::corpus::work::create(
        &peer,
        &peer_bus,
        "peer-site",
        tracon::corpus::work::NewWork {
            channel: "follow".into(),
            project_id: None,
            title: "From the peer".into(),
            body: String::new(),
            deps: vec![],
            priority: 2,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: Some("caller".into()),
            origin_ref: None,
        },
    )
    .unwrap();
    let changes = peer
        .changes_of_site_after("peer-site", "follow", 0, 100)
        .unwrap();
    rig.store
        .apply_changes("peer-site", "follow", &changes)
        .unwrap();
    let got = events_as(&rig, "caller", cursor.clone(), 5).await;
    assert_eq!(got["events"][0]["id"], theirs.id.as_str(), "{got}");
    assert_eq!(got["events"][0]["kind"], "created");
    let cursor = got["cursor"].clone();

    // Deleted: an event with no item.
    tracon::corpus::work::remove(&rig.store, rig.manager.bus(), &site, &theirs.id).unwrap();
    let got = events_as(&rig, "caller", cursor.clone(), 5).await;
    assert_eq!(got["events"][0]["kind"], "deleted", "{got}");
    assert_eq!(got["events"][0]["item"], Value::Null);

    // A saved cursor resumes without gaps, as a restarted plugin would.
    let replay = events_as(&rig, "caller", start["cursor"].clone(), 0).await;
    let ids: Vec<&str> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![id.as_str(), theirs.id.as_str()], "{replay}");
    rig.manager.plugins().shutdown().await;
}

#[tokio::test]
async fn a_plugin_hears_only_of_its_own_items_and_a_lost_cursor_is_expired() {
    let rig = rig("follow-own", vec![], shipped_with(""));
    let start = events_as(&rig, "caller", Value::Null, 0).await;
    // Another plugin's item, another channel's, and the operator's.
    let site = rig.manager.node_id().to_string();
    for (channel, origin) in [
        ("follow-own", Some("modest")),
        ("elsewhere", Some("caller")),
        ("follow-own", None),
    ] {
        tracon::corpus::work::create(
            &rig.store,
            rig.manager.bus(),
            &site,
            tracon::corpus::work::NewWork {
                channel: channel.into(),
                project_id: None,
                title: "Not yours".into(),
                body: String::new(),
                deps: vec![],
                priority: 2,
                discovered_from: None,
                discovered_by_session: None,
                discovered_by_lane: None,
                origin_plugin: origin.map(str::to_string),
                origin_ref: None,
            },
        )
        .unwrap();
    }
    let got = events_as(&rig, "caller", start["cursor"].clone(), 1).await;
    assert_eq!(got["events"], json!([]), "{got}");
    assert_eq!(got["still_waiting"], true);

    // A cursor from another node, one past the feed, and a pruned one.
    for cursor in ["someone-else.1", "nonsense"] {
        let out = rig
            .node(
                "events/subscribe",
                json!({ "topics": ["work"], "cursor": cursor }),
            )
            .await;
        assert_eq!(error(&out)["code"], -32602, "{out}");
        assert_eq!(error(&out)["data"]["reason"], "cursor_expired", "{out}");
    }
    let tag = start["cursor"]
        .as_str()
        .unwrap()
        .split_once('.')
        .unwrap()
        .0
        .to_string();
    let out = rig
        .node(
            "events/subscribe",
            json!({ "topics": ["work"], "cursor": format!("{tag}.999999") }),
        )
        .await;
    assert_eq!(error(&out)["data"]["reason"], "cursor_expired", "{out}");
    let out = rig.node("work/create", json!({ "title": "Mine" })).await;
    result(&out);
    rig.store
        .prune_plugin_work_events(tracon::store::now_ms() + 1)
        .unwrap();
    let out = rig
        .node(
            "events/subscribe",
            json!({ "topics": ["work"], "cursor": start["cursor"] }),
        )
        .await;
    assert_eq!(error(&out)["data"]["reason"], "cursor_expired", "{out}");
    // Subscribing afresh works.
    let fresh = events_as(&rig, "caller", Value::Null, 0).await;
    assert_eq!(fresh["still_waiting"], true);

    // Unknown topics are params; the manifest must name the method.
    let out = rig
        .node("events/subscribe", json!({ "topics": ["reviews"] }))
        .await;
    assert_eq!(error(&out)["code"], -32602, "{out}");
    let out = rig
        .node_as(
            "modest",
            "events/subscribe",
            json!({ "topics": ["work"] }),
            json!({}),
        )
        .await;
    assert_eq!(error(&out)["code"], -32601, "{out}");
    rig.manager.plugins().shutdown().await;

    // A bundle rule denying it refuses it.
    let rig = rig_with(
        "follow-denied",
        vec![],
        shipped_with(
            "[[rule]]\nid = \"no-events\"\nverdict = \"deny\"\nreason = \"Not this one.\"\nkinds = [\"tool\"]\nmatches = [\"events_subscribe\"]\n",
        ),
    );
    let out = rig
        .node("events/subscribe", json!({ "topics": ["work"] }))
        .await;
    assert_eq!(error(&out)["code"], tracon::plugin::host::REFUSED);
    assert_eq!(error(&out)["data"]["decision"], "denied", "{out}");
    rig.manager.plugins().shutdown().await;
}

/// The status of held call `id`, waiting up to 10 seconds for it to settle.
async fn settled(rig: &Rig, id: &str) -> Value {
    for _ in 0..40 {
        let out = rig
            .node(
                "approval/status",
                json!({ "approval_id": id, "wait_secs": 0 }),
            )
            .await;
        let view = result(&out).clone();
        if view["state"] != "still_waiting" {
            return view;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    panic!("{id} never settled");
}

#[tokio::test]
async fn a_plugins_asked_call_is_held_for_the_operator_when_it_asks_and_runs_once_allowed() {
    let rig = rig("held", vec![], allowing(&["caller__node"]));
    std::fs::create_dir_all(rig.data("open")).unwrap();
    std::fs::write(rig.data("open").join("preview"), "on").unwrap();

    // Held: an approval at once, nothing run.
    let call = json!({
        "name": "open__query",
        "arguments": { "sql": "SELECT 1" },
        "hold": { "request_key": "q-1", "expires_secs": 120 },
    });
    let out = rig.node("tools/call", call.clone()).await;
    let held = result(&out).clone();
    assert_eq!(held["state"], "pending", "{out}");
    assert_eq!(held["new"], true);
    let id = held["approval_id"].as_str().unwrap().to_string();
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.tool, "open__query");
    assert_eq!(row.lane.as_deref(), Some("plugin:caller"));
    assert_eq!(row.session_id, None);
    assert!(row.expires_ms - row.created_ms <= 120_000);
    assert_eq!(
        rig.store.approval_held_for(&id).unwrap().as_deref(),
        Some("caller")
    );
    assert!(
        !rig.data("open").join("calls.jsonl").exists(),
        "nothing ran"
    );
    // The same key while it waits is the same card.
    let again = rig.node("tools/call", call).await;
    assert_eq!(result(&again)["approval_id"], id.as_str());
    assert_eq!(result(&again)["new"], false);
    let waiting = settled_now(&rig, &id).await;
    assert_eq!(waiting["state"], "still_waiting");

    // The card shows the callee's preview, asked as the plugin, of the call
    // as the operator edits it.
    let preview = rig
        .tools
        .approval_preview(&row, &json!({ "sql": "SELECT 2" }))
        .await;
    assert!(preview.is_some());
    let asked = std::fs::read_to_string(rig.data("open").join("previews.jsonl")).unwrap();
    let asked: Value = serde_json::from_str(asked.lines().last().unwrap()).unwrap();
    assert_eq!(asked["caller"]["kind"], "plugin", "{asked}");
    assert_eq!(asked["caller"]["plugin"], "caller");

    // Allowed with an edit: the node runs it as the plugin, with the edit,
    // and the plugin reads the tool's result.
    rig.answer(&id, "allow_once", None, Some(json!({ "sql": "SELECT 2" })))
        .await
        .unwrap();
    let done = settled(&rig, &id).await;
    assert_eq!(done["state"], "approved", "{done}");
    let echo: Value =
        serde_json::from_str(done["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(echo["tool"], "query");
    assert_eq!(echo["arguments"]["sql"], "SELECT 2");
    assert_eq!(echo["meta"]["caller"]["kind"], "plugin");
    assert_eq!(echo["meta"]["caller"]["plugin"], "caller");
    assert_eq!(echo["meta"]["approval_id"], id.as_str());

    // After the plugin restarts, its saved id still reads the outcome.
    rig.manager.plugins().stop_plugin("caller").await;
    let after = settled(&rig, &id).await;
    assert_eq!(after["state"], "approved");
    assert_eq!(after["result"], done["result"]);

    // Rejected, or withdrawn while it waits: nothing runs.
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": { "sql": "SELECT 3" }, "hold": {} }),
        )
        .await;
    let rejected = result(&out)["approval_id"].as_str().unwrap().to_string();
    rig.answer(&rejected, "reject_once", None, None)
        .await
        .unwrap();
    assert_eq!(settled(&rig, &rejected).await["state"], "rejected");
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": { "sql": "SELECT 4" }, "hold": {} }),
        )
        .await;
    let withdrawn = result(&out)["approval_id"].as_str().unwrap().to_string();
    let out = rig
        .node(
            "approval/withdraw",
            json!({ "approval_id": withdrawn, "reason": "moot" }),
        )
        .await;
    assert_eq!(result(&out)["state"], "withdrawn", "{out}");
    assert_eq!(result(&out)["withdrew"], true);
    let calls = std::fs::read_to_string(rig.data("open").join("calls.jsonl")).unwrap();
    assert_eq!(
        calls.lines().count(),
        1,
        "only the allowed call ran: {calls}"
    );

    // Another plugin does not read this one's held call.
    let out = rig
        .node_as(
            "caller",
            "approval/status",
            json!({ "approval_id": "not-a-card", "wait_secs": 0 }),
            json!({}),
        )
        .await;
    assert_eq!(error(&out)["code"], -32602);
    let others = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(others.channel, "held");
    rig.manager.plugins().shutdown().await;
}

/// `approval/status` at once, without waiting.
async fn settled_now(rig: &Rig, id: &str) -> Value {
    let out = rig
        .node(
            "approval/status",
            json!({ "approval_id": id, "wait_secs": 0 }),
        )
        .await;
    result(&out).clone()
}

#[tokio::test]
async fn a_held_node_method_runs_once_allowed_and_hold_never_turns_a_denial_into_a_card() {
    // No rule allows work_create here, so it is asked.
    let rig = rig("held-work", vec![], allowing(&["caller__node"]));
    let out = rig
        .node_as(
            "caller",
            "work/create",
            json!({ "title": "Held item", "origin_ref": "t-9", "hold": {} }),
            json!({ "on_behalf": true }),
        )
        .await;
    // `on_behalf` from the fake rides in params as the call's own context.
    let id = result(&out)["approval_id"].as_str().unwrap().to_string();
    let row = rig.store.get_approval(&id).unwrap().unwrap();
    assert_eq!(row.tool, "work_create");
    assert_eq!(
        row.session_id.as_deref(),
        Some("held-work"),
        "the agent's session the plugin was serving waits on it too"
    );
    let args: Value = serde_json::from_str(&row.arguments).unwrap();
    assert!(
        args.get("hold").is_none() && args.get("on_behalf").is_none(),
        "{args}"
    );
    assert!(rig.store.work_status("held-work", None).unwrap().is_empty());
    rig.answer(&id, "allow_once", None, None).await.unwrap();
    let done = settled(&rig, &id).await;
    assert_eq!(done["state"], "approved", "{done}");
    assert_eq!(done["result"]["title"], "Held item");
    assert_eq!(done["result"]["origin"]["plugin"], "caller");
    let items = rig.store.work_status("held-work", None).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].item.origin_ref.as_deref(), Some("t-9"));

    // Without hold, the same call is refused as before.
    let out = rig.node("work/create", json!({ "title": "x" })).await;
    assert_eq!(error(&out)["data"]["decision"], "asked", "{out}");
    // on_behalf says whose a held call's card is, so only with hold.
    let out = rig
        .node_as(
            "caller",
            "work/create",
            json!({ "title": "x" }),
            json!({ "on_behalf": true }),
        )
        .await;
    assert_eq!(error(&out)["code"], -32602, "{out}");
    let out = rig
        .node(
            "work/create",
            json!({ "title": "x", "hold": { "colour": 1 } }),
        )
        .await;
    assert_eq!(error(&out)["code"], -32602, "{out}");
    rig.manager.plugins().shutdown().await;

    // Denied, with hold: refused, never carded.
    let rig = rig_with(
        "held-denied",
        vec![PluginEntry {
            name: "open".into(),
            deny: vec!["query".into()],
            ..Default::default()
        }],
        shipped_with(
            "[[rule]]\nid = \"no-work\"\nverdict = \"deny\"\nreason = \"No.\"\nkinds = [\"tool\"]\nmatches = [\"work_create\"]\n",
        ),
    );
    let out = rig
        .node("work/create", json!({ "title": "x", "hold": {} }))
        .await;
    assert_eq!(error(&out)["data"]["decision"], "denied", "{out}");
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": {}, "hold": {} }),
        )
        .await;
    assert_eq!(error(&out)["data"]["decision"], "denied", "{out}");
    assert!(rig.store.open_approval_cards("[]").unwrap().is_empty());
    rig.manager.plugins().shutdown().await;
}

#[tokio::test]
async fn a_grant_naming_a_held_consequential_call_runs_it_without_a_card() {
    let rig = rig("held-granted", vec![], allowing(&["caller__node"]));
    let granted = json!({ "key": "WRK-2", "to": "Done" });
    rig.store
        .authority_grant_insert(&tracon::store::AuthorityGrantRow {
            id: "g-held".into(),
            action: tracon::authority::PLUGIN_CALL.into(),
            verdict: "allow".into(),
            target: format!(
                "plugin:open__transition:{}",
                tracon::corpus::hash_body(&granted.to_string())
            ),
            channel: "held-granted".into(),
            session_id: None,
            revision: None,
            expires_ms: None,
            revoked_ms: None,
            reason: "under test".into(),
            created_ms: tracon::store::now_ms(),
        })
        .unwrap();
    let mut with_id = granted.clone();
    with_id["operation_id"] = json!("wrk-2-done");
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__transition", "arguments": with_id, "hold": {} }),
        )
        .await;
    let ran = result(&out);
    assert!(ran.get("approval_id").is_none(), "{out}");
    let echo: Value = serde_json::from_str(ran["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(echo["tool"], "transition");
    assert!(rig.store.open_approval_cards("[]").unwrap().is_empty());

    // Another call of it is held: the grant names that one call only.
    let mut other = json!({ "key": "WRK-3", "to": "Done" });
    other["operation_id"] = json!("wrk-3-done");
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__transition", "arguments": other, "hold": {} }),
        )
        .await;
    assert_eq!(result(&out)["state"], "pending", "{out}");
    rig.manager.plugins().shutdown().await;
}

/// Plugin contract v1's node-socket calls (`docs/reference/plugins.md`,
/// "Calling the node back"), held as a contract: the list of methods a
/// plugin may declare, each sent only the params the guide documents as
/// required and answering with the documented result fields and their JSON
/// types, and the guide's error codes by number. A method removed or
/// renamed, a param made required, or a result field dropped or retyped
/// fails here; an added method, optional param or result field passes.
#[tokio::test]
async fn the_node_socket_methods_keep_their_params_results_and_error_codes() {
    const METHODS: &[&str] = &[
        "approval/request",
        "approval/status",
        "approval/withdraw",
        "notify",
        "tools/call",
        "work/create",
        "work/show",
        "work/list",
        "events/subscribe",
    ];
    let offered: Vec<&str> = tracon::plugin::manifest::NODE_METHODS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    for method in METHODS {
        assert!(
            offered.contains(method),
            "{method} is no longer a node method a plugin may declare"
        );
    }

    fn type_of(value: &Value) -> &'static str {
        match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }
    fn has(method: &str, result: &Value, fields: &[(&str, &[&str])]) {
        for (field, types) in fields {
            let Some(value) = result.get(*field) else {
                panic!("{method}: `{field}` is missing from the result: {result}");
            };
            assert!(
                types.contains(&type_of(value)),
                "{method}: `{field}` is {} where the guide says {types:?}: {result}",
                type_of(value)
            );
        }
    }

    let rig = rig(
        "contract",
        vec![],
        shipped_with(
            "[[rule]]\nid = \"test-callee\"\nverdict = \"allow\"\nreason = \"Under test.\"\nkinds = [\"tool\"]\nmatches = [\"open__query\", \"open__fail\"]\n",
        ),
    );

    // approval/request: title and content.
    let out = rig
        .node(
            "approval/request",
            json!({ "title": "t", "content": [{ "format": "markdown", "text": "x" }] }),
        )
        .await;
    let raised = result(&out).clone();
    has(
        "approval/request",
        &raised,
        &[
            ("approval_id", &["string"]),
            ("state", &["string"]),
            ("new", &["boolean"]),
        ],
    );
    let id = raised["approval_id"].as_str().unwrap().to_string();

    // approval/status: an id.
    let out = rig
        .node(
            "approval/status",
            json!({ "approval_id": id, "wait_secs": 0 }),
        )
        .await;
    has(
        "approval/status",
        result(&out),
        &[
            ("approval_id", &["string"]),
            ("state", &["string"]),
            ("notes", &["string", "null"]),
            ("reason", &["string", "null"]),
            ("decided_ms", &["number", "null"]),
        ],
    );

    // approval/withdraw: an id and a reason.
    let out = rig
        .node(
            "approval/withdraw",
            json!({ "approval_id": id, "reason": "moot" }),
        )
        .await;
    has(
        "approval/withdraw",
        result(&out),
        &[
            ("approval_id", &["string"]),
            ("state", &["string"]),
            ("withdrew", &["boolean"]),
        ],
    );

    // notify: a title and a message.
    let out = rig
        .node("notify", json!({ "title": "t", "message": "m" }))
        .await;
    assert!(result(&out).is_object(), "{out}");

    // tools/call: a name and arguments.
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__query", "arguments": {} }),
        )
        .await;
    has("tools/call", result(&out), &[("content", &["array"])]);

    // work/create: a title.
    let out = rig.node("work/create", json!({ "title": "t" })).await;
    let item = result(&out).clone();
    has(
        "work/create",
        &item,
        &[
            ("id", &["string"]),
            ("title", &["string"]),
            ("origin", &["object"]),
        ],
    );
    // work/show: an id.
    let out = rig.node("work/show", json!({ "id": item["id"] })).await;
    has(
        "work/show",
        result(&out),
        &[("id", &["string"]), ("title", &["string"])],
    );
    // work/list: nothing required.
    let out = rig.node("work/list", json!({})).await;
    has(
        "work/list",
        result(&out),
        &[("items", &["array"]), ("total", &["number"])],
    );
    // events/subscribe: topics.
    let out = rig
        .node(
            "events/subscribe",
            json!({ "topics": ["work"], "cursor": null, "wait_secs": 0 }),
        )
        .await;
    has(
        "events/subscribe",
        result(&out),
        &[
            ("events", &["array"]),
            ("cursor", &["string"]),
            ("still_waiting", &["boolean"]),
        ],
    );

    // The guide's error codes, one case each.
    let out = rig
        .node_as(
            "caller",
            "notify",
            json!({ "title": "t", "message": "m" }),
            json!({ "token": "not-the-token" }),
        )
        .await;
    assert_eq!(out["status"], 401, "{out}");
    assert_eq!(error(&out)["code"], -32001, "wrong token: {out}");
    let out = rig
        .node_as(
            "modest",
            "notify",
            json!({ "title": "t", "message": "m" }),
            json!({}),
        )
        .await;
    assert_eq!(error(&out)["code"], -32601, "a method not named: {out}");
    let out = rig
        .node(
            "work/create",
            json!({ "title": "t", "origin_plugin": "other" }),
        )
        .await;
    assert_eq!(
        error(&out)["code"],
        -32602,
        "params it does not take: {out}"
    );
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__transition", "arguments": {} }),
        )
        .await;
    assert_eq!(error(&out)["code"], -32003, "refused: {out}");
    assert_eq!(error(&out)["data"]["decision"], "asked", "{out}");
    let out = rig
        .node(
            "tools/call",
            json!({ "name": "open__fail", "arguments": {} }),
        )
        .await;
    assert_eq!(
        error(&out)["code"],
        -32000,
        "the called tool errored: {out}"
    );
    assert_eq!(error(&out)["data"]["tool_error"], true, "{out}");
    rig.manager.plugins().shutdown().await;
}
