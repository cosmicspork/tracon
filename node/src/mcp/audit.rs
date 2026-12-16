//! What a session's brokered calls were, and who decided each: the policy,
//! a grant, the node's own rules, or the operator (and from where).
//!
//! Every call a session makes to the node's tools records one `tool_decided`
//! event as it returns ([`record`]). A call held for the operator names its
//! approval. The events are part of the session's ledger and its exported
//! package; the transcript's "Every call" view reads them.

use serde_json::{json, Value};

/// How a call was decided, as the audit names it.
pub const POLICY_ALLOWED: &str = "policy_allowed";
/// Run without the policy: the node's own tools that ask nothing of a
/// credential (asking the operator, reading an approval) and the phase's own
/// artifact.
pub const NODE_ALLOWED: &str = "node_allowed";
pub const DENIED: &str = "denied";
/// Refused by the node before any policy or operator saw it.
pub const REFUSED: &str = "refused";
/// Held for the operator; the approval says what became of it.
pub const ASKED: &str = "asked";
pub const PENDING: &str = "pending";
pub const APPROVED: &str = "approved";
/// Allowed with the operator's rewrite of the arguments.
pub const EDITED: &str = "edited";
pub const REJECTED: &str = "rejected";
pub const CHANGES_REQUESTED: &str = "changes_requested";
pub const EXPIRED: &str = "expired";
/// Taken back by the plugin that raised it, before anyone decided it.
pub const WITHDRAWN: &str = "withdrawn";

/// Longest text an audit record keeps of one argument.
const MAX_TEXT: usize = 2_000;

/// Argument names whose values are credentials, whatever they hold.
const SECRET_NAMES: &[&str] = &[
    "token",
    "password",
    "passwd",
    "secret",
    "api_key",
    "apikey",
    "authorization",
    "cookie",
    "credential",
    "private_key",
];

fn secret_name(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    SECRET_NAMES.iter().any(|name| key.contains(name))
}

/// `arguments` as the audit keeps and shows them: a value under a
/// credential's name replaced, every line that looks like a secret replaced
/// as a drafted report's are, and long text cut short.
pub fn redacted(arguments: &Value) -> Value {
    match arguments {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let shown = if secret_name(k) && !v.is_null() {
                        Value::from(crate::config::edit::REDACTED)
                    } else {
                        redacted(v)
                    };
                    (k.clone(), shown)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(redacted).collect()),
        Value::String(text) => Value::String(bounded(&super::operator::scrub(text))),
        other => other.clone(),
    }
}

fn bounded(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_TEXT {
        return text.to_string();
    }
    let kept: String = text.chars().take(MAX_TEXT).collect();
    format!("{kept}… ({} more characters)", count - MAX_TEXT)
}

/// How one call through [`super::Tools::call`] was decided. Filled in as the
/// call is gated; whatever is left at its default is the node refusing it.
#[derive(Debug, Clone)]
pub struct Gate {
    pub decision: &'static str,
    /// `policy`, `grant` or `node`. The operator decides only approvals,
    /// which name themselves.
    pub decided_by: &'static str,
    pub rule: Option<String>,
    pub reason: Option<String>,
    pub approval_id: Option<String>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            decision: REFUSED,
            decided_by: "node",
            rule: None,
            reason: None,
            approval_id: None,
        }
    }
}

impl Gate {
    pub fn node(rule: &str) -> Self {
        Self {
            decision: NODE_ALLOWED,
            rule: Some(rule.to_string()),
            ..Default::default()
        }
    }

    pub fn asked(result: &Result<Value, String>, by: &'static str, rule: Option<String>) -> Self {
        Self {
            decision: ASKED,
            decided_by: by,
            rule,
            approval_id: approval_of(result),
            ..Default::default()
        }
    }
}

/// The approval a held call's answer names.
pub fn approval_of(result: &Result<Value, String>) -> Option<String> {
    result
        .as_ref()
        .ok()
        .and_then(|v| v.get("approval_id"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The `tool_decided` payload for one call.
pub fn record(name: &str, args: &Value, gate: &Gate, result: &Result<Value, String>) -> Value {
    let (outcome, error) = match result {
        Ok(_) if gate.decision == ASKED => ("held", None),
        Ok(_) => ("ok", None),
        Err(e) => ("error", Some(bounded(e))),
    };
    let mut title = super::summarize(name, &redacted(args));
    if title.chars().count() > 200 {
        title = title.chars().take(200).collect::<String>() + "…";
    }
    json!({
        "tool": name,
        "title": title,
        "arguments": redacted(args),
        "decision": gate.decision,
        "decided_by": gate.decided_by,
        "rule": gate.rule,
        "reason": gate.reason,
        "approval_id": gate.approval_id,
        "outcome": outcome,
        "error": error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_by_name_or_by_look_is_not_kept() {
        let shown = redacted(&json!({
            "slug": "note-x",
            "api_token": "abc",
            "headers": { "Authorization": "Bearer zzz" },
            "body": "line one\npassword=hunter2\nline three",
            "items": ["ghp_0123456789abcdef", "fine"],
            "count": 3,
        }));
        assert_eq!(shown["slug"], "note-x");
        assert_eq!(shown["api_token"], "[redacted]");
        assert_eq!(shown["headers"]["Authorization"], "[redacted]");
        assert_eq!(
            shown["body"],
            "line one\n[redacted secret-looking content]\nline three"
        );
        assert_eq!(shown["items"][0], "[redacted secret-looking content]");
        assert_eq!(shown["items"][1], "fine");
        assert_eq!(shown["count"], 3);
    }

    #[test]
    fn long_text_is_cut_short_and_says_by_how_much() {
        let shown = redacted(&json!({ "body": "x".repeat(MAX_TEXT + 5) }));
        let body = shown["body"].as_str().unwrap();
        assert!(body.ends_with("… (5 more characters)"), "{body}");
    }
}
