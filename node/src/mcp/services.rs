//! `service_start` and `service_status`: a catalogue service in the
//! session's sandbox, asked for by name.
//!
//! Unlike `show_work`, these go through the policy bundle like any other
//! tool, with the service's name as the argument a rule can scope: the
//! shipped bundle runs a browser unattended and asks about anything else.

use std::time::Duration;

use serde_json::{json, Value};

use crate::{
    config::Config,
    mcp::{wait::wait_secs, CallContext, SessionAccess},
    session::state::event_kind as ek,
    sidecars,
};

pub const START: &str = "service_start";
pub const STATUS: &str = "service_status";
/// The catalogue name a reviewer is pointed at to drive the candidate: only
/// said where the operator's catalogue holds a service by this name.
pub const BROWSER: &str = "browser";

pub fn definitions(cfg: &Config) -> Vec<Value> {
    let names: Vec<&str> = cfg.service.iter().map(|s| s.name.as_str()).collect();
    definitions_for(&names, &sidecars::describe(cfg), browser_port(cfg))
}

/// The port of the catalogue's `browser`, when it holds one.
pub fn browser_port(cfg: &Config) -> Option<u16> {
    cfg.service
        .iter()
        .find(|s| s.name == BROWSER)
        .map(|s| s.port)
}

/// How a session drives the catalogue's browser listening on `port`: with
/// `rodney`, which the stock sandbox base carries (#1586).
pub fn browser_howto(port: u16) -> String {
    format!(
        "A browser exposes the Chrome DevTools Protocol on 127.0.0.1 at its port. `rodney` is \
         installed to drive it: `rodney connect 127.0.0.1:{port}`, then `rodney open <url>`, \
         `rodney click <selector>`, `rodney screenshot <file.png>`; `rodney --help` lists the \
         rest. Show the screenshots with show_work."
    )
}

/// The tools for a catalogue of `names`. With none, `name` is any text: that
/// is the schema an operator's edit of a held call is checked against, since
/// the catalogue it was asked from may have changed since. `browser` is the
/// port of a `browser` among them.
pub fn definitions_for(names: &[&str], offered: &str, browser: Option<u16>) -> Vec<Value> {
    let mut name = json!({
        "type": "string",
        "description": "The service's name in the node's catalogue.",
    });
    if !names.is_empty() {
        name["enum"] = json!(names);
    }
    let wait = json!({
        "type": "integer",
        "minimum": 0,
        "description": "Seconds to wait for it to become ready (capped). Default 30.",
    });
    let browser = browser
        .map(|port| format!(" {}", browser_howto(port)))
        .unwrap_or_default();
    vec![
        json!({
            "name": START,
            "description": format!(
                "Start a service from the node's catalogue in this session's sandbox, by name, and \
                 wait for it to answer. It shares this session's network: reach it on \
                 127.0.0.1 at its port, and it reaches what this session can and nothing \
                 more. It runs until the session ends; starting it again is harmless.{browser} \
                 A database (postgres, redis) starts empty unless \
                 this repository keeps its data between sessions, which the operator \
                 decides: the result's `data` says which. Offered here: {offered}."
            ),
            "inputSchema": {
                "type": "object",
                "properties": { "name": name, "wait_secs": wait },
                "required": ["name"],
            },
        }),
        json!({
            "name": STATUS,
            "description": "Whether a service started with service_start is ready, waiting \
                            for it if it is still starting: not_started, starting, ready or \
                            failed (with why).",
            "inputSchema": {
                "type": "object",
                "properties": { "name": name, "wait_secs": wait },
                "required": ["name"],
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
    let session_id = ctx
        .session_id()
        .ok_or("services run in a session this node started")?;
    let service = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or("name is required")?;
    let session = access
        .store
        .get_session(session_id)
        .map_err(|e| e.to_string())?
        .ok_or("no such session")?;
    let manager = &access.manager;
    let runner = manager
        .backend_of(session_id)
        .runner_for(&session.harness_id, Vec::new());
    let record = |payload: Value| manager.record_event(session_id, ek::SERVICE, payload);
    let cx = sidecars::Context {
        cfg: manager.cfg(),
        store: &access.store,
        runner: runner.as_ref(),
        session: &session,
        record: &record,
    };
    let wait = Duration::from_secs(if args.get("wait_secs").is_some() {
        wait_secs(ctx, args)
    } else {
        30
    });
    match name {
        START => sidecars::start(&cx, service, wait).await,
        _ => sidecars::status(&cx, service, wait).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn description(tools: &[Value], name: &str) -> String {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        tool["description"].as_str().unwrap().to_string()
    }

    /// The catalogue's browser is driven with the `rodney` the stock base
    /// carries, at the catalogue entry's own port; a catalogue without one
    /// says nothing of it (#1586).
    #[test]
    fn a_browser_in_the_catalogue_is_driven_with_rodney_at_its_own_port() {
        let with = definitions_for(&["browser", "postgres"], "browser, postgres", Some(9333));
        let start = description(&with, START);
        assert!(start.contains("`rodney connect 127.0.0.1:9333`"), "{start}");
        assert!(start.contains("rodney screenshot"), "{start}");
        assert!(!start.contains("9222"), "{start}");

        let without = definitions_for(&["postgres"], "postgres", None);
        assert!(!description(&without, START).contains("rodney"));
        let show = |browser| {
            description(
                &crate::mcp::show::definitions(browser),
                crate::mcp::show::SHOW,
            )
        };
        assert!(show(true).contains("capture it with `rodney`"));
        assert!(!show(false).contains("rodney"));
    }
}
