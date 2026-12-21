//! The node's device approvals as cards on `@mesh` (#1657): a window waiting
//! to be signed in, or to have an admin action confirmed, waits for the
//! operator on every listed member's home page and is pushed to their
//! devices, instead of only behind the link the asking window shows.
//!
//! - **Sign-ins: one card per node.** It lists every open sign-in request
//!   (the window's cleaned agent string and address, its age, expiry and
//!   tries left) and is said again in place as requests open and close, so a
//!   burst of requests is one card whose count rises. It expires with the
//!   last open request and is closed once none is left.
//! - **Step-ups: one card each,** for the request's life: the action and
//!   summary the node recorded, and the asking session's short id and how it
//!   was made.
//!
//! A card never approves by itself: approving one checks the code the asking
//! window shows exactly as the approve page does (`http::mesh_cards`). The
//! requests stay in `device_approval`; the cards follow them ([`sync`]) after
//! every change there and on the node's 15-second tick, so a decision on
//! either side closes the other.

use serde_json::{json, Value};

use crate::mesh_cards::{self, Raise, DEVICE_SIGN_IN_TOOL, DEVICE_STEP_UP_TOOL};
use crate::store::{DeviceApprovalRow, Store, MAX_CODE_MISSES};

/// The sign-in card's request key: one per node.
pub fn sign_in_key(node_id: &str) -> String {
    format!("device-sign-in:{node_id}")
}

/// A step-up card's request key: one per request.
pub fn step_up_key(request: &str) -> String {
    format!("device-step-up:{request}")
}

/// Text the asking window chose, cleaned as the approve page shows it.
fn clean(text: Option<&str>, max: usize) -> Option<String> {
    text.map(|t| crate::http::passkey::clean_text(t, max))
        .filter(|t| !t.is_empty())
}

/// One open sign-in request as the card lists it: never its code.
fn sign_in_entry(row: &DeviceApprovalRow) -> Value {
    json!({
        "id": row.id,
        "agent": clean(row.requester_agent.as_deref(), 160),
        "addr": row.requester_addr,
        "created_ms": row.created_ms,
        "expires_ms": row.expires_ms,
        "tries_left": (MAX_CODE_MISSES - row.code_misses).max(0),
    })
}

/// What the sign-in card says for `open`, the open sign-in requests.
fn sign_in_card(node_id: &str, open: &[&DeviceApprovalRow]) -> (String, Value, i64) {
    let title = format!("Windows ask to sign in ({})", open.len());
    let arguments = json!({
        "node_id": node_id,
        "requests": open.iter().map(|r| sign_in_entry(r)).collect::<Vec<_>>(),
    });
    let expires_ms = open.iter().map(|r| r.expires_ms).max().unwrap_or_default();
    (title, arguments, expires_ms)
}

/// What a step-up's card says. `asker_delegated_from` is how the asking
/// session was made, where it was approved from elsewhere.
fn step_up_card(
    node_id: &str,
    row: &DeviceApprovalRow,
    asker_delegated_from: Option<String>,
) -> (String, Value) {
    let action = clean(row.action.as_deref(), 160);
    let summary = row
        .summary
        .as_deref()
        .map(|s| crate::http::passkey::fit_text(s, crate::http::passkey::MAX_SUMMARY));
    let what = summary
        .clone()
        .or_else(|| action.clone())
        .unwrap_or_else(|| "an admin action".into());
    let title =
        crate::http::passkey::fit_text(&format!("A window asks you to confirm: {what}"), 160);
    let arguments = json!({
        "node_id": node_id,
        "request_id": row.id,
        "action": action,
        "summary": summary,
        "requester_session": row
            .requester_session
            .as_deref()
            .map(|h| h[..12.min(h.len())].to_string()),
        "requester_delegated_from": asker_delegated_from,
        "agent": clean(row.requester_agent.as_deref(), 160),
        "addr": row.requester_addr,
        "created_ms": row.created_ms,
        "expires_ms": row.expires_ms,
        "tries_left": (MAX_CODE_MISSES - row.code_misses).max(0),
    });
    (title, arguments)
}

/// Bring this node's device cards in line with its open requests: raise,
/// say again or close each. Whether any card changed, for the caller to
/// publish the queue.
pub fn sync(store: &Store, node_id: &str) -> bool {
    let now = crate::store::now_ms();
    let Ok(open) = store.device_approvals_open(now) else {
        return false;
    };
    let mut changed = false;

    // Sign-ins: one card for all of them.
    let sign_ins: Vec<&DeviceApprovalRow> = open.iter().filter(|r| r.kind == "sign-in").collect();
    let cards = mesh_cards::pending(store, node_id, DEVICE_SIGN_IN_TOOL);
    let (keep, extra) = match cards.split_first() {
        Some((first, rest)) => (Some(first), rest),
        None => (None, &[][..]),
    };
    for stale in extra {
        changed |= store
            .withdraw_approval(&stale.id, "another card stands for these requests")
            .unwrap_or(false);
    }
    match (keep, sign_ins.is_empty()) {
        (Some(card), true) => {
            changed |= store
                .withdraw_approval(&card.id, "no window is waiting to sign in now")
                .unwrap_or(false);
        }
        (Some(card), false) => {
            let (title, arguments, expires_ms) = sign_in_card(node_id, &sign_ins);
            changed |= store
                .refresh_approval(&card.id, &title, &arguments.to_string(), expires_ms)
                .unwrap_or(false);
        }
        (None, false) => {
            let (title, arguments, expires_ms) = sign_in_card(node_id, &sign_ins);
            let key = sign_in_key(node_id);
            changed |= mesh_cards::raise(
                store,
                Raise {
                    node_id,
                    tool: DEVICE_SIGN_IN_TOOL,
                    request_key: &key,
                    title,
                    arguments,
                    expires_ms,
                },
            )
            .ok()
            .flatten()
            .is_some();
        }
        (None, true) => {}
    }

    // Step-ups: one card each.
    let cards = mesh_cards::pending(store, node_id, DEVICE_STEP_UP_TOOL);
    for row in open.iter().filter(|r| r.kind == "step-up") {
        let key = step_up_key(&row.id);
        let asker = row
            .requester_session
            .as_deref()
            .and_then(|h| store.auth_session_live(h, now).ok().flatten())
            .and_then(|s| s.delegated_from);
        let (title, arguments) = step_up_card(node_id, row, asker);
        match cards.iter().find(|c| c.request_key == key) {
            Some(card) => {
                changed |= store
                    .refresh_approval(&card.id, &title, &arguments.to_string(), row.expires_ms)
                    .unwrap_or(false);
            }
            None => {
                changed |= mesh_cards::raise(
                    store,
                    Raise {
                        node_id,
                        tool: DEVICE_STEP_UP_TOOL,
                        request_key: &key,
                        title,
                        arguments,
                        expires_ms: row.expires_ms,
                    },
                )
                .ok()
                .flatten()
                .is_some();
            }
        }
    }
    for card in &cards {
        let still = open
            .iter()
            .any(|r| r.kind == "step-up" && step_up_key(&r.id) == card.request_key);
        if !still {
            changed |= store
                .withdraw_approval(&card.id, "the request was decided, collected or expired")
                .unwrap_or(false);
        }
    }
    changed
}

/// How many open requests a sign-in card's `arguments` list.
pub fn sign_in_count(arguments: &Value) -> usize {
    arguments["requests"].as_array().map_or(0, Vec::len)
}

/// Whether request `id` is one the card's `arguments` list: an answer may
/// only decide a request its card shows.
pub fn lists(arguments: &Value, id: &str) -> bool {
    arguments["request_id"].as_str() == Some(id)
        || arguments["requests"]
            .as_array()
            .is_some_and(|r| r.iter().any(|e| e["id"].as_str() == Some(id)))
}

/// The listed entry for request `id` on a card, sign-in or step-up.
pub fn entry<'a>(arguments: &'a Value, id: &str) -> Option<&'a Value> {
    if arguments["request_id"].as_str() == Some(id) {
        return Some(arguments);
    }
    arguments["requests"]
        .as_array()?
        .iter()
        .find(|e| e["id"].as_str() == Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, kind: &str, created_ms: i64) -> DeviceApprovalRow {
        DeviceApprovalRow {
            id: id.into(),
            kind: kind.into(),
            device_code_hash: format!("hash-{id}"),
            user_code: "BCDFGHJK".into(),
            requester_session: (kind == "step-up").then(|| "s".repeat(64)),
            requester_agent: Some("Mozilla/5.0\u{202e} (X11)".into()),
            requester_addr: Some("192.0.2.7".into()),
            op_hash: (kind == "step-up").then(|| "a".repeat(64)),
            action: (kind == "step-up").then(|| "PUT /api/config".into()),
            summary: (kind == "step-up").then(|| "Change node.toml".into()),
            status: "pending".into(),
            approver: None,
            issued: None,
            code_misses: 0,
            created_ms,
            expires_ms: created_ms + 600_000,
            interval_ms: 5_000,
            last_poll_ms: None,
            decided_ms: None,
            consumed_ms: None,
        }
    }

    #[test]
    fn sign_ins_share_one_card_and_step_ups_have_one_each() {
        let store = Store::open_in_memory().unwrap();
        let now = crate::store::now_ms();
        for i in 0..3 {
            store
                .device_approval_insert(&row(&format!("s{i}"), "sign-in", now + i), None, now)
                .unwrap();
        }
        store
            .device_approval_insert(&row("u1", "step-up", now), None, now)
            .unwrap();
        assert!(sync(&store, "n1"));
        let sign_in = mesh_cards::pending(&store, "n1", DEVICE_SIGN_IN_TOOL);
        assert_eq!(sign_in.len(), 1);
        assert_eq!(sign_in[0].title, "Windows ask to sign in (3)");
        let args: Value = serde_json::from_str(&sign_in[0].arguments).unwrap();
        assert_eq!(sign_in_count(&args), 3);
        // Cleaned as the approve page shows it, and never the code.
        assert_eq!(args["requests"][0]["agent"], "Mozilla/5.0 (X11)");
        assert!(!sign_in[0].arguments.contains("BCDF"));
        assert!(lists(&args, "s2") && !lists(&args, "u1"));
        let step_ups = mesh_cards::pending(&store, "n1", DEVICE_STEP_UP_TOOL);
        assert_eq!(step_ups.len(), 1);
        assert!(step_ups[0].title.contains("Change node.toml"));
        // Nothing moved: nothing to publish.
        assert!(!sync(&store, "n1"));

        // A decided request leaves the list; the card stays for the rest.
        store
            .device_approval_decide("s0", false, "local", now)
            .unwrap();
        store
            .device_approval_decide("u1", true, "local", now)
            .unwrap();
        assert!(sync(&store, "n1"));
        let again = mesh_cards::pending(&store, "n1", DEVICE_SIGN_IN_TOOL);
        assert_eq!(again[0].id, sign_in[0].id, "said again in place");
        assert_eq!(again[0].title, "Windows ask to sign in (2)");
        assert!(mesh_cards::pending(&store, "n1", DEVICE_STEP_UP_TOOL).is_empty());

        // The last one closes the card.
        store
            .device_approval_decide("s1", false, "local", now)
            .unwrap();
        store
            .device_approval_decide("s2", false, "local", now)
            .unwrap();
        assert!(sync(&store, "n1"));
        assert!(mesh_cards::pending(&store, "n1", DEVICE_SIGN_IN_TOOL).is_empty());
    }

    #[test]
    fn the_sign_in_card_expires_with_its_last_request() {
        let open = [row("a", "sign-in", 1_000), row("b", "sign-in", 5_000)];
        let refs: Vec<&DeviceApprovalRow> = open.iter().collect();
        let (_, _, expires_ms) = sign_in_card("n1", &refs);
        assert_eq!(expires_ms, 605_000);
    }
}
