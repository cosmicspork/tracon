//! What both MCP doors (`/mcp/{session_id}` and `/mcp/external/{channel}`)
//! read off a POST before any tool is involved: which MCP revision the
//! client speaks, and what kind of JSON-RPC message it sent.
//!
//! The rules come from the Streamable HTTP transport of the revisions in
//! [`LEGACY`]. A notification or a response the client sends is accepted
//! with `202` and no body; a version header the node does not serve is a
//! `400`; a batch is answered only under the revisions that had batches.

use axum::http::HeaderMap;
use serde_json::{json, Value};

/// The revisions this server serves, newest first. Their whole surface here
/// is `initialize`, `tools/list`, `tools/call` and `ping`, which is the same
/// across them, so a client is answered in the revision it asked for.
///
/// `2025-11-25` is what Claude Code 2.1.247, 2.1.295 and 2.1.335 announce
/// (observed against the CLI).
pub const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The revision offered back to an `initialize` that asks for one the node
/// does not serve: its newest, as the lifecycle's version negotiation says.
/// The client decides whether it can speak it.
pub const LATEST: &str = LEGACY[0];

/// The revision announced to an `initialize` that names none.
pub const DEFAULT: &str = "2025-06-18";

/// The header a client sends on every request after `initialize`, from
/// 2025-06-18 on.
pub const VERSION_HEADER: &str = "mcp-protocol-version";

/// What a POST without [`VERSION_HEADER`] is taken to speak: the transport
/// says to assume 2025-03-26, the last revision before the header existed.
pub const ASSUMED: &str = "2025-03-26";

/// JSON-RPC's own error codes.
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;

/// One POST body, by what the transport does with it.
#[derive(Debug, PartialEq)]
pub enum Kind {
    /// A method with an id: answered with one response.
    Request,
    /// A method without an id: accepted, nothing to answer.
    Notification,
    /// A result or error the client sends back: accepted, nothing to answer.
    Response,
    /// An array of messages (2025-03-26 and before).
    Batch(Vec<Value>),
    /// None of the above: answered with `-32600`.
    Invalid,
}

/// What kind of message `msg` is. Only the shape is read: a method the node
/// does not know is still a [`Kind::Request`], and is answered as unknown.
pub fn classify(msg: &Value) -> Kind {
    match msg {
        Value::Array(items) => Kind::Batch(items.clone()),
        Value::Object(o) => {
            let has_id = o.get("id").is_some_and(valid_id);
            match o.get("method") {
                Some(Value::String(_)) if o.contains_key("id") => {
                    if has_id {
                        Kind::Request
                    } else {
                        Kind::Invalid
                    }
                }
                Some(Value::String(_)) => Kind::Notification,
                Some(_) => Kind::Invalid,
                None if has_id && (o.contains_key("result") || o.contains_key("error")) => {
                    Kind::Response
                }
                None => Kind::Invalid,
            }
        }
        _ => Kind::Invalid,
    }
}

/// `server/discover`, which a client may send before it knows the revision.
pub fn is_discover(msg: &Value) -> bool {
    msg.get("method").and_then(Value::as_str) == Some("server/discover")
}

/// A JSON-RPC id is a string or a number. MCP also rules out `null`.
fn valid_id(id: &Value) -> bool {
    matches!(id, Value::String(_) | Value::Number(_))
}

/// The revision the request's [`VERSION_HEADER`] names, `None` when it names
/// none. One the node does not serve is refused: the transport says a server
/// answers it with `400 Bad Request`.
pub fn header_version(headers: &HeaderMap) -> Result<Option<String>, String> {
    let Some(value) = headers.get(VERSION_HEADER) else {
        return Ok(None);
    };
    let asked = value.to_str().map(str::trim).unwrap_or("");
    if LEGACY.contains(&asked) {
        return Ok(Some(asked.to_string()));
    }
    Err(format!(
        "MCP-Protocol-Version {asked:?} is not served here; this node serves {}",
        LEGACY.join(", ")
    ))
}

/// Whether a batch is part of the revision the client speaks. Batches were
/// added in 2025-03-26 and removed in 2025-06-18; a POST with no version
/// header is 2025-03-26.
pub fn batches_allowed(version: Option<&str>) -> bool {
    matches!(version.unwrap_or(ASSUMED), "2025-03-26" | "2024-11-05")
}

/// The revision an `initialize` asks for, when the node serves it. Otherwise
/// the node's newest, which the client may accept or disconnect over: the
/// lifecycle says to counter-offer rather than refuse. A client that names
/// none gets [`DEFAULT`].
pub fn negotiate(params: &Value) -> &'static str {
    match params.get("protocolVersion").and_then(Value::as_str) {
        None => DEFAULT,
        Some(asked) => LEGACY
            .iter()
            .find(|v| **v == asked)
            .copied()
            .unwrap_or(LATEST),
    }
}

/// A JSON-RPC error response. `id` is `null` when the message had none the
/// node could read.
pub fn error(id: Option<&Value>, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.filter(|id| valid_id(id)).cloned().unwrap_or(Value::Null),
        "error": { "code": code, "message": message },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_told_apart_by_shape() {
        let k = |v: Value| classify(&v);
        assert_eq!(
            k(json!({"jsonrpc":"2.0","id":1,"method":"ping"})),
            Kind::Request
        );
        assert_eq!(
            k(json!({"jsonrpc":"2.0","id":"a","method":"x"})),
            Kind::Request
        );
        assert_eq!(
            k(json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
            Kind::Notification
        );
        assert_eq!(
            k(json!({"jsonrpc":"2.0","id":"s1","result":{}})),
            Kind::Response
        );
        assert_eq!(
            k(json!({"jsonrpc":"2.0","id":2,"error":{"code":1,"message":"no"}})),
            Kind::Response
        );
        assert_eq!(k(json!({"jsonrpc":"2.0","id":10})), Kind::Invalid);
        assert_eq!(
            k(json!({"jsonrpc":"2.0","id":null,"method":"ping"})),
            Kind::Invalid
        );
        assert_eq!(k(json!({"jsonrpc":"2.0","id":1,"method":7})), Kind::Invalid);
        assert_eq!(k(json!("ping")), Kind::Invalid);
        assert!(matches!(k(json!([{"id":1,"method":"ping"}])), Kind::Batch(v) if v.len() == 1));
    }

    #[test]
    fn a_missing_header_is_2025_03_26_and_an_unknown_one_is_refused() {
        let mut h = HeaderMap::new();
        assert_eq!(header_version(&h), Ok(None));
        assert!(batches_allowed(None));
        h.insert(VERSION_HEADER, "2025-06-18".parse().unwrap());
        assert_eq!(header_version(&h), Ok(Some("2025-06-18".into())));
        assert!(!batches_allowed(Some("2025-06-18")));
        h.insert(VERSION_HEADER, "1999-01-01".parse().unwrap());
        let refused = header_version(&h).unwrap_err();
        assert!(
            refused.contains("1999-01-01") && refused.contains(LATEST),
            "{refused}"
        );
    }

    #[test]
    fn an_unknown_revision_is_answered_with_the_newest() {
        assert_eq!(negotiate(&json!({"protocolVersion":"2099-01-01"})), LATEST);
        assert_eq!(negotiate(&json!({})), DEFAULT);
        for v in LEGACY {
            assert_eq!(negotiate(&json!({ "protocolVersion": v })), v);
        }
    }
}
