//! What both MCP doors (`/mcp/{session_id}` and `/mcp/external/{channel}`)
//! read off a POST before any tool is involved: which MCP revision the
//! client speaks, and what kind of JSON-RPC message it sent.
//!
//! The node is dual-era. A **legacy** client ([`LEGACY`]) opens with
//! `initialize` and is answered as the Streamable HTTP transport of its
//! revision says: a notification or a response it sends is `202` with no
//! body, a version header the node does not serve is `400`, a batch is
//! answered only under the revisions that had batches. A **modern** client
//! ([`MODERN`]) sends no handshake: every request carries its revision and
//! capabilities in `params._meta`, mirrored into headers the node checks
//! against the body ([`validate_modern`]).

use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use serde_json::{json, Value};

/// The revisions this server serves, newest first. Their whole surface here
/// is `initialize`, `tools/list`, `tools/call` and `ping`, which is the same
/// across them, so a client is answered in the revision it asked for.
///
/// `2025-11-25` is what Claude Code 2.1.247, 2.1.295 and 2.1.335 announce
/// (observed against the CLI).
pub const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The revisions served without a handshake, newest first.
pub const MODERN: [&str; 1] = ["2026-07-28"];

/// Every revision served, as `server/discover` and an
/// `UnsupportedProtocolVersion` error list them: modern first.
pub fn supported() -> Vec<&'static str> {
    MODERN.iter().chain(LEGACY.iter()).copied().collect()
}

/// The `_meta` keys a modern request carries.
pub const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
/// The `_meta` key a modern result names the server under.
pub const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
/// The `_meta` key that ties a listen stream's messages to its request.
pub const META_SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

/// The headers a modern request mirrors its body into.
pub const METHOD_HEADER: &str = "mcp-method";
pub const NAME_HEADER: &str = "mcp-name";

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
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// MCP's own (2026-07-28): headers missing, malformed or not the body's.
pub const HEADER_MISMATCH: i64 = -32020;
/// MCP's own (2026-07-28): a revision the server does not serve.
pub const UNSUPPORTED_VERSION: i64 = -32022;
/// The node's own transport refusals (no credential, a stopped caller, the
/// door closed). Outside JSON-RPC's reserved `-32768..=-32000`, as MCP asks
/// of codes it does not define.
pub const REFUSED: i64 = -31001;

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
    if LEGACY.contains(&asked) || MODERN.contains(&asked) {
        return Ok(Some(asked.to_string()));
    }
    Err(asked.to_string())
}

/// The refusal of a revision the node does not serve: `400` with MCP's
/// `UnsupportedProtocolVersion`, naming what it does serve so a client can
/// pick one. A legacy client reads the `400`; a modern one, the list.
pub fn unsupported_version(id: Option<&Value>, requested: &str) -> Value {
    let mut e = error(
        id,
        UNSUPPORTED_VERSION,
        &format!(
            "MCP {requested:?} is not served here; this node serves {}",
            supported().join(", ")
        ),
    );
    e["error"]["data"] = json!({ "supported": supported(), "requested": requested });
    e
}

/// Whether a request is a modern one: its `_meta` names a revision, or its
/// version header names a modern one. Anything else is legacy, and an
/// `initialize` always is.
pub fn is_modern(header: Option<&str>, msg: &Value) -> bool {
    meta(msg).is_some_and(|m| m.contains_key(META_VERSION))
        || header.is_some_and(|v| MODERN.contains(&v))
}

fn meta(msg: &Value) -> Option<&serde_json::Map<String, Value>> {
    msg.pointer("/params/_meta").and_then(Value::as_object)
}

/// A modern request held to 2026-07-28's rules before it is dispatched:
/// `_meta` names a served revision and the client's capabilities, and the
/// `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name` headers are present
/// and say what the body says. The refusal is `400` with the error the
/// spec gives each case; the revision is returned otherwise.
pub fn validate_modern(headers: &HeaderMap, msg: &Value) -> Result<String, Value> {
    let id = msg.get("id");
    let meta = meta(msg);
    let Some(version) = meta.and_then(|m| m.get(META_VERSION)) else {
        return Err(error(
            id,
            INVALID_PARAMS,
            &format!("params._meta[\"{META_VERSION}\"] is required"),
        ));
    };
    let Some(version) = version.as_str() else {
        return Err(error(
            id,
            INVALID_PARAMS,
            &format!("params._meta[\"{META_VERSION}\"] must be a string"),
        ));
    };
    if !MODERN.contains(&version) {
        return Err(unsupported_version(id, version));
    }
    if !meta
        .and_then(|m| m.get(META_CAPABILITIES))
        .is_some_and(Value::is_object)
    {
        return Err(error(
            id,
            INVALID_PARAMS,
            &format!("params._meta[\"{META_CAPABILITIES}\"] is required, an object"),
        ));
    }
    let header = |name: &str| -> Result<String, Value> {
        let Some(value) = headers.get(name) else {
            return Err(error(
                id,
                HEADER_MISMATCH,
                &format!("the {name} header is required"),
            ));
        };
        value
            .to_str()
            .ok()
            .and_then(decode_header_value)
            .ok_or_else(|| {
                error(
                    id,
                    HEADER_MISMATCH,
                    &format!("the {name} header is malformed"),
                )
            })
    };
    let mismatch = |name: &str, header: &str, body: &str| {
        error(
            id,
            HEADER_MISMATCH,
            &format!("Header mismatch: {name} header value {header:?} does not match body value {body:?}"),
        )
    };
    let sent = header(VERSION_HEADER)?;
    if sent != version {
        return Err(mismatch("MCP-Protocol-Version", &sent, version));
    }
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let sent = header(METHOD_HEADER)?;
    if sent != method {
        return Err(mismatch("Mcp-Method", &sent, method));
    }
    let named = match method {
        "tools/call" | "prompts/get" => msg.pointer("/params/name"),
        "resources/read" => msg.pointer("/params/uri"),
        _ => None,
    };
    if let Some(named) = named {
        let named = named.as_str().unwrap_or("");
        let sent = header(NAME_HEADER)?;
        if sent != named {
            return Err(mismatch("Mcp-Name", &sent, named));
        }
    }
    Ok(version.to_string())
}

/// A header value as the client meant it: plain visible ASCII as it is, or
/// the `=?base64?…?=` form decoded from UTF-8. `None` for anything else.
fn decode_header_value(raw: &str) -> Option<String> {
    if let Some(inner) = raw
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(inner)
            .ok()?;
        return String::from_utf8(bytes).ok();
    }
    raw.bytes()
        .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
        .then(|| raw.to_string())
}

/// The HTTP status a modern error goes back with: `404` for a method the
/// node does not serve, `400` for the rest, as 2026-07-28's transport says.
pub fn modern_status(code: i64) -> StatusCode {
    match code {
        METHOD_NOT_FOUND => StatusCode::NOT_FOUND,
        _ => StatusCode::BAD_REQUEST,
    }
}

/// The fields every modern result carries: `resultType`, and the server in
/// `_meta` (beside whatever `_meta` the result already has).
pub fn complete(mut result: Value) -> Value {
    if !result.is_object() {
        result = json!({});
    }
    result["resultType"] = json!("complete");
    let server = json!({ "name": "tracon", "version": env!("CARGO_PKG_VERSION") });
    match result.get_mut("_meta").and_then(Value::as_object_mut) {
        Some(meta) => {
            meta.insert(META_SERVER.into(), server);
        }
        None => result["_meta"] = json!({ META_SERVER: server }),
    }
    result
}

/// Caching hints for `server/discover` and `tools/list`. Never fresh: the
/// tools offered follow plugins, upstream servers and credentials, which
/// change on their own clock, and never shared, since they differ by
/// channel and caller.
pub fn uncached(mut result: Value) -> Value {
    result["ttlMs"] = json!(0);
    result["cacheScope"] = json!("private");
    result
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
        h.insert(VERSION_HEADER, "2026-07-28".parse().unwrap());
        assert_eq!(header_version(&h), Ok(Some("2026-07-28".into())));
        assert!(!batches_allowed(Some("2026-07-28")));
        h.insert(VERSION_HEADER, "1999-01-01".parse().unwrap());
        assert_eq!(header_version(&h), Err("1999-01-01".into()));
        let refused = unsupported_version(Some(&json!(3)), "1999-01-01");
        assert_eq!(refused["id"], 3);
        assert_eq!(refused["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(refused["error"]["data"]["requested"], "1999-01-01");
        assert_eq!(refused["error"]["data"]["supported"][0], MODERN[0]);
    }

    #[test]
    fn an_unknown_revision_is_answered_with_the_newest() {
        assert_eq!(negotiate(&json!({"protocolVersion":"2099-01-01"})), LATEST);
        assert_eq!(negotiate(&json!({})), DEFAULT);
        for v in LEGACY {
            assert_eq!(negotiate(&json!({ "protocolVersion": v })), v);
        }
    }

    fn modern(method: &str, params: Value) -> Value {
        let mut params = params;
        params["_meta"] = json!({
            META_VERSION: "2026-07-28",
            META_CAPABILITIES: {},
        });
        json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params })
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn a_modern_request_is_told_by_its_meta_or_its_header() {
        let m = modern("tools/list", json!({}));
        assert!(is_modern(None, &m));
        assert!(is_modern(
            Some("2026-07-28"),
            &json!({"id":1,"method":"tools/list"})
        ));
        assert!(!is_modern(
            Some("2025-11-25"),
            &json!({"id":1,"method":"initialize"})
        ));
    }

    #[test]
    fn a_modern_request_says_the_same_in_its_headers_and_its_body() {
        let call = modern(
            "tools/call",
            json!({ "name": "pr_status", "arguments": {} }),
        );
        let ok = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/call"),
            (NAME_HEADER, "pr_status"),
        ]);
        assert_eq!(validate_modern(&ok, &call), Ok("2026-07-28".into()));

        // The name in Base64, as a client sends one that is not plain ASCII.
        let encoded = format!(
            "=?base64?{}?=",
            base64::engine::general_purpose::STANDARD.encode("pr_status")
        );
        let b64 = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/call"),
            (NAME_HEADER, &encoded),
        ]);
        assert!(validate_modern(&b64, &call).is_ok());

        let code =
            |h: &HeaderMap, m: &Value| validate_modern(h, m).unwrap_err()["error"]["code"].clone();
        // A missing Mcp-Name, a different one, a different method.
        let no_name = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/call"),
        ]);
        assert_eq!(code(&no_name, &call), HEADER_MISMATCH);
        let other = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/call"),
            (NAME_HEADER, "pr_merge"),
        ]);
        assert_eq!(code(&other, &call), HEADER_MISMATCH);
        let list = modern("tools/list", json!({}));
        let wrong_method = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/call"),
        ]);
        assert_eq!(code(&wrong_method, &list), HEADER_MISMATCH);

        // No capabilities: invalid params. An unknown revision: named.
        let mut bare = list.clone();
        bare["params"]["_meta"] = json!({ META_VERSION: "2026-07-28" });
        let list_headers = headers(&[
            (VERSION_HEADER, "2026-07-28"),
            (METHOD_HEADER, "tools/list"),
        ]);
        assert_eq!(code(&list_headers, &bare), INVALID_PARAMS);
        let mut future = list.clone();
        future["params"]["_meta"][META_VERSION] = json!("2099-01-01");
        assert_eq!(code(&list_headers, &future), UNSUPPORTED_VERSION);
    }

    #[test]
    fn a_modern_result_names_its_type_and_its_server() {
        let r = uncached(complete(json!({ "tools": [], "_meta": { "x": 1 } })));
        assert_eq!(r["resultType"], "complete");
        assert_eq!(r["_meta"]["x"], 1);
        assert_eq!(r["_meta"][META_SERVER]["name"], "tracon");
        assert_eq!(r["ttlMs"], 0);
        assert_eq!(r["cacheScope"], "private");
        assert_eq!(modern_status(METHOD_NOT_FOUND), StatusCode::NOT_FOUND);
        assert_eq!(modern_status(HEADER_MISMATCH), StatusCode::BAD_REQUEST);
    }
}
