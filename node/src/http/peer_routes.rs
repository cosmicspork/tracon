//! What a peer's `admin_request` is on this node, and how its prompt words it.
//!
//! Another node of the mesh runs one of this node's own routes, as its
//! interface would, through `admin_request` (#1299): a read with nothing
//! more, as any member of the mesh may, and anything else only with the
//! operator's word for exactly that request (`mesh::admin`). There is no
//! list of the routes a peer may reach. The route itself decides, as it
//! does for a browser: a peer with the operator's word stands for the
//! operator (`passkey::PeerAdmin`), one without it for no one, and a route
//! kept for the node's own machine (`auth::Loopback`) refuses both.
//!
//! What no peer sends, because it means nothing over the mesh: another
//! node's routes (`/api/nodes/...`, which would relay the request on under
//! this node's name), and the browser's own sign-in, session and passkey
//! routes (`/api/auth/...`, `/api/passkeys/...`), whose answers are cookies
//! and ceremonies for the window that asked.
//!
//! The known writes are worded for the prompt from their path parameters
//! and body; any other is shown as its method, path and the body's keys.

use serde_json::Value;

type Line = fn(&[String], &Value) -> String;

/// `(method, path under /api/ with {} for a parameter, wording)`.
const WORDED: &[(&str, &str, Line)] = &[
    ("POST", "plugins/{}/update", plugin_update),
    ("POST", "plugins/{}/rollback", plugin_rollback),
    ("POST", "plugins/{}/restart", plugin_restart),
    ("POST", "authority/grants", grant_create),
    ("DELETE", "authority/grants/{}", grant_revoke),
    ("POST", "external/{}/stop", external_stop),
    ("POST", "external/{}/start", external_start),
    ("PUT", "channels/{}/bindings", channel_bindings),
    ("POST", "admin/restart", restart),
    ("DELETE", "admin/restart", restart_withdraw),
];

/// Writes a peer sends with no operator's word, run here as a read is: each
/// grants nothing, and the node they reach may be one that could not check
/// the word. Forgetting a policy pin offered a node that pins no key yet
/// (#1659) is the one.
const UNWORDED: &[(&str, &str)] = &[("POST", "admin/operator-key/reject-pin")];

/// Paths no peer sends, by their first segment under `/api/`.
const NOT_OVER_THE_MESH: &[&str] = &["nodes", "auth", "passkeys"];

/// What a peer's request for `method` `path` with `body` is here: `Ok(None)`
/// for a read, `Ok(Some(line))` for anything else, which the prompt shows
/// as `line`, or why no peer sends it. `path` is the whole path
/// (`/api/...`), with no query.
pub(crate) fn describe(method: &str, path: &str, body: &Value) -> Result<Option<String>, String> {
    let shown = crate::http::passkey::clean_text(path, 120);
    let refused = |why: &str| format!("{method} {shown} is not sent to another node: {why}");
    let rest = path
        .strip_prefix("/api/")
        .ok_or_else(|| refused("only a route under /api/ is"))?;
    let segments: Vec<&str> = rest.split('/').collect();
    if !segments.iter().all(|s| param(s)) {
        return Err(refused("a path segment is empty, encoded or not plain"));
    }
    if NOT_OVER_THE_MESH.contains(&segments[0]) {
        return Err(refused(
            "it is another node's route, or the browser's own sign-in, and means nothing over the mesh",
        ));
    }
    if !matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        return Err(refused("not a method a route here answers"));
    }
    if method == "GET" {
        return match body.is_null() {
            true => Ok(None),
            false => Err(refused("a read carries no body")),
        };
    }
    if UNWORDED.iter().any(|(m, p)| *m == method && *p == rest) {
        return Ok(None);
    }
    for (m, pattern, line) in WORDED {
        let shape: Vec<&str> = pattern.split('/').collect();
        if *m != method || shape.len() != segments.len() {
            continue;
        }
        let mut params = Vec::new();
        let fits = shape.iter().zip(&segments).all(|(want, got)| match *want {
            "{}" => {
                params.push((*got).to_string());
                true
            }
            want => want == *got,
        });
        if fits {
            return Ok(Some(line(&params, body)));
        }
    }
    Ok(Some(generic(method, &shown, body)))
}

/// A write no wording names: its method and path, and the keys its body
/// sets, which the route reads as the operator's.
fn generic(method: &str, path: &str, body: &Value) -> String {
    let mut line = format!("{method} {path}");
    if let Some(keys) = body.as_object().filter(|o| !o.is_empty()) {
        let keys: Vec<String> = keys
            .keys()
            .take(8)
            .map(|k| crate::http::passkey::clean_text(k, 40))
            .collect();
        line.push_str(&format!(" with {}", keys.join(", ")));
        if body.as_object().is_some_and(|o| o.len() > 8) {
            line.push_str(", \u{2026}");
        }
    }
    line
}

/// A path segment as these routes name things (a plugin, a channel, a
/// grant, an id): no separator, no encoding, nothing to read twice.
fn param(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn text<'a>(body: &'a Value, key: &str) -> &'a str {
    body[key].as_str().unwrap_or_default()
}

fn plugin_update(p: &[String], body: &Value) -> String {
    match text(body, "channel") {
        "" => format!("Check plugin {} for an update", p[0]),
        channel => format!("Check plugin {} for an update, its card on {channel}", p[0]),
    }
}

fn plugin_rollback(p: &[String], _: &Value) -> String {
    format!("Roll plugin {} back to its previous version", p[0])
}

fn plugin_restart(p: &[String], body: &Value) -> String {
    format!("Restart plugin {} on {}", p[0], text(body, "channel"))
}

fn grant_create(_: &[String], body: &Value) -> String {
    let mut line = format!(
        "Grant {} {} on {} in {}",
        text(body, "verdict"),
        text(body, "action"),
        text(body, "target"),
        text(body, "channel"),
    );
    if let Some(revision) = body["revision"].as_str().filter(|r| !r.is_empty()) {
        line.push_str(&format!(" at {revision}"));
    }
    if body["expires_ms"].is_number() {
        line.push_str(", until it expires");
    }
    line
}

fn grant_revoke(p: &[String], _: &Value) -> String {
    format!("Revoke authority grant {}", p[0])
}

fn external_stop(p: &[String], _: &Value) -> String {
    format!("Stop external harnesses on {}", p[0])
}

fn external_start(p: &[String], _: &Value) -> String {
    format!("Reopen {} to external harnesses", p[0])
}

/// A channel's bindings on this node, named by the keys the change sets.
fn channel_bindings(p: &[String], body: &Value) -> String {
    let keys: Vec<String> = body
        .as_object()
        .map(|o| {
            o.keys()
                .take(8)
                .map(|k| crate::http::passkey::clean_text(k, 40))
                .collect()
        })
        .unwrap_or_default();
    match keys.as_slice() {
        [only] if only == "notify" || only.starts_with("notify.") => {
            format!("Change {}'s notifications", p[0])
        }
        [] => format!("Change {}'s bindings", p[0]),
        keys => format!("Change {}'s bindings: {}", p[0], keys.join(", ")),
    }
}

fn restart(_: &[String], body: &Value) -> String {
    match text(body, "mode") {
        "now" => "Restart the node now, ending its sessions".into(),
        _ => "Restart the node once its sessions finish".into(),
    }
}

fn restart_withdraw(_: &[String], _: &Value) -> String {
    "Withdraw the node's waiting restart".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn any_route_is_a_read_or_a_write_and_only_a_few_never_travel() {
        assert_eq!(describe("GET", "/api/plugins", &Value::Null), Ok(None));
        assert_eq!(describe("GET", "/api/sessions", &Value::Null), Ok(None));
        assert_eq!(
            describe("POST", "/api/plugins/hora/rollback", &Value::Null),
            Ok(Some("Roll plugin hora back to its previous version".into()))
        );
        // No list: a route no wording names is a write like any other.
        assert_eq!(
            describe(
                "POST",
                "/api/credentials/import",
                &json!({ "name": "x", "token": "y" })
            ),
            Ok(Some("POST /api/credentials/import with name, token".into()))
        );
        assert_eq!(
            describe("DELETE", "/api/plugins/hora", &Value::Null),
            Ok(Some("DELETE /api/plugins/hora".into()))
        );
        for (method, path) in [
            // Another node's routes, and the browser's own sign-in.
            ("GET", "/api/nodes/abc/config"),
            ("POST", "/api/nodes/abc/admin/plugins/hora/rollback"),
            ("PUT", "/api/auth/token"),
            ("POST", "/api/auth/mesh/confirm"),
            ("POST", "/api/passkeys/register/options"),
            // A stretched path, or no route at all.
            ("POST", "/api/plugins/../auth/rollback"),
            ("POST", "/api/plugins/a%2Fb/rollback"),
            ("POST", "/api/plugins//rollback"),
            ("POST", "api/plugins/hora/rollback"),
            ("POST", "/api/plugins/hora/rollback?x=1"),
            ("TRACE", "/api/plugins"),
        ] {
            let e = describe(method, path, &Value::Null).unwrap_err();
            assert!(
                e.contains("is not sent to another node"),
                "{method} {path}: {e}"
            );
        }
        assert!(describe("GET", "/api/plugins", &json!({})).is_err());
    }

    #[test]
    fn a_channels_bindings_are_named_by_what_changes() {
        let path = "/api/channels/personal/bindings";
        assert_eq!(
            describe("PUT", path, &json!({ "notify": { "approvals": false } })),
            Ok(Some("Change personal's notifications".into()))
        );
        assert_eq!(
            describe("PUT", path, &json!({ "notify": {}, "repos": ["x"] })),
            Ok(Some("Change personal's bindings: notify, repos".into()))
        );
    }

    #[test]
    fn each_known_write_says_what_it_does() {
        let line =
            |method: &str, path: &str, body: Value| describe(method, path, &body).unwrap().unwrap();
        assert_eq!(
            line(
                "POST",
                "/api/plugins/hora/restart",
                json!({ "channel": "personal" })
            ),
            "Restart plugin hora on personal"
        );
        assert_eq!(
            line(
                "POST",
                "/api/authority/grants",
                json!({ "verdict": "allow", "action": "merge", "target": "cosmicspork/tracon", "channel": "personal", "revision": "abc" })
            ),
            "Grant allow merge on cosmicspork/tracon in personal at abc"
        );
        assert_eq!(
            line(
                "POST",
                "/api/admin/restart",
                json!({ "mode": "now", "expected_hash": "h", "confirm": true })
            ),
            "Restart the node now, ending its sessions"
        );
        assert_eq!(
            line("POST", "/api/external/personal/start", Value::Null),
            "Reopen personal to external harnesses"
        );
    }
}
