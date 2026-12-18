//! Asking before egress, rather than refusing it.
//!
//! Inside the boundary a session's writes and commands run unasked; what
//! leaves it is the operator's to decide. A session reaches the hosts its own
//! grant opens (`environment::session_grant`). A CONNECT to any other host is
//! still refused — a connection cannot be held open while a person decides —
//! but the refusal now raises a card naming the session and the host, and the
//! refusal's reason line tells the agent that an ask is pending and to retry
//! once it is answered. `request_egress` asks first, and waits, for a host the
//! agent knows it needs before it tries.
//!
//! An ask is an approval (`store::approvals::EGRESS_TOOL`), so it waits in the
//! operator's one queue and `approval_status` reads it. Allowing it opens the
//! host to the session's own grant — for a few minutes, for the rest of the
//! session, or for the rest of the session and every later one through the
//! repository's `egress` — and runs nothing. Wherever the runtime issues
//! grants, for a Claude Code or a tracon-agent session: on Podman, or on
//! Kubernetes once the policies open the egress port and the node may keep the
//! grant in a Secret.
//!
//! A repository's default-branch warm-up asks too (`PREPARE`), since it is the
//! one preparation that runs merged code and the one whose cache every session
//! and check starts from. Its card offers only saving the host to the
//! repository's egress, because the warm-up is over before anyone answers;
//! saving it warms the cache again.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{
    mcp::{approvals, CallContext, SessionAccess},
    session::Manager,
    store::approvals::{ApprovalRow, EGRESS_TOOL, PENDING, REJECTED},
};

pub const REQUEST: &str = EGRESS_TOOL;

/// The approval a warm-up's refused host puts to the operator.
pub const PREPARE: &str = crate::store::approvals::PREPARE_EGRESS_TOOL;

/// How long "Allow once" keeps a host open: the retry the refusal asked
/// for, with room for a package manager's handful of connections, and no
/// longer.
pub const ONCE: Duration = Duration::from_secs(10 * 60);

const MAX_WHY_CHARS: usize = 500;

pub fn definitions() -> Vec<Value> {
    vec![json!({
        "name": REQUEST,
        "description": format!(
            "Ask the operator to open a host to this session's network, and wait for the \
             answer. Hosts your repository does not open are refused (403), and a refused \
             connection already asks the operator: its reason says so. Call this when you \
             know a host you need before you try it, or to wait for the answer to such a \
             refusal. Returns `reachable` once the host is open, `still_waiting` while the \
             operator has not answered (to wait again, give the same host), or `rejected` with \
             their reason — then do without it, and do not look for another way to fetch \
             it. Only HTTPS on port 443 is ever proxied. {}",
            super::wait::pointer()
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "host": { "type": "string", "description": "The host name, such as `pypi.org`." },
                "why": { "type": "string", "description": "What you need it for, in a sentence the operator will read." },
                "wait_secs": {
                    "type": "integer",
                    "description": format!(
                        "How long to block, up to {}. 0 asks and returns at once.",
                        super::wait::MAX_WAIT_SECS
                    ),
                },
            },
            "required": ["host"],
        },
    })]
}

/// A host as the proxy compares it: lowercase, without a scheme, a path or
/// port 443. Anything that could not be a host name on 443 is refused here
/// rather than turned into a card nobody can usefully allow.
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let mut host = raw.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = host.strip_prefix(scheme) {
            host = rest.to_string();
        }
    }
    if let Some((name, _)) = host.split_once('/') {
        host = name.to_string();
    }
    if let Some((name, port)) = host.rsplit_once(':') {
        if port != "443" {
            return Err(format!(
                "only HTTPS on port 443 is proxied; {raw:?} names port {port}"
            ));
        }
        host = name.to_string();
    }
    let valid = !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if !valid {
        return Err(format!("{raw:?} is not a host name"));
    }
    Ok(host)
}

/// One ask per session and host on a channel, whoever raised it.
fn request_key(session_id: &str, host: &str) -> String {
    crate::corpus::hash_body(&format!("{REQUEST}\u{1f}{session_id}\u{1f}{host}"))
}

/// Where an ask stands.
pub enum Asked {
    /// Waiting on the operator; `true` when this call raised it, so the
    /// caller announces it.
    Pending(ApprovalRow, bool),
    /// The operator already refused this host to this session. A refused
    /// connection does not ask again: a package manager retries, and the
    /// operator answered once.
    Declined(ApprovalRow),
}

/// Find or raise the operator's ask for `host` on behalf of `session_id`.
/// `again` asks anew after a refusal: an agent's explicit request may say
/// something the first did not, where a retried connection says nothing new.
pub fn ask(
    manager: &Manager,
    session_id: &str,
    host: &str,
    why: Option<&str>,
    again: bool,
) -> Result<Asked, String> {
    // Package managers open connections in parallel, so refusals for one host
    // arrive together: finding the ask and raising it is one step, or each
    // would raise its own card.
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _asking = ASKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let store = manager.store();
    let session = store
        .get_session(session_id)
        .map_err(|e| e.to_string())?
        .ok_or("this session is gone")?;
    let key = request_key(session_id, host);
    let now = crate::store::now_ms();
    match store
        .latest_approval(&session.channel, &key)
        .map_err(|e| e.to_string())?
    {
        Some(open) if open.state == PENDING && open.expires_ms > now => {
            return Ok(Asked::Pending(open, false))
        }
        Some(refused) if refused.state == REJECTED && !again => {
            return Ok(Asked::Declined(refused))
        }
        _ => {}
    }
    let why = why
        .map(str::trim)
        .filter(|why| !why.is_empty())
        .map(|why| why.chars().take(MAX_WHY_CHARS).collect::<String>());
    let named = crate::names::session(session_id);
    let title = match &why {
        Some(why) => format!("reach {host} from {named} · {why}"),
        None => format!("reach {host} from {named}"),
    };
    let mut arguments = json!({ "host": host });
    if let Some(why) = &why {
        arguments["why"] = json!(why);
    }
    let row = ApprovalRow {
        id: uuid::Uuid::now_v7().to_string(),
        channel: session.channel.clone(),
        session_id: Some(session_id.to_string()),
        node_id: manager.node_id().to_string(),
        lane: None,
        tool: REQUEST.to_string(),
        arguments: arguments.to_string(),
        request_key: key,
        title,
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
        expires_ms: now + (manager.cfg().live().session.approval_expiry_secs.max(1) as i64) * 1000,
    };
    store.insert_approval(&row).map_err(|e| e.to_string())?;
    Ok(Asked::Pending(row, true))
}

/// One ask per repository and host, however many warm-ups hit it.
fn warming_key(repo: &std::path::Path, host: &str) -> String {
    crate::corpus::hash_body(&format!("{PREPARE}\u{1f}{}\u{1f}{host}", repo.display()))
}

/// Find or raise the operator's ask to save `host` to the egress of `repo`,
/// whose warm-up it refused. The card goes on the channel of the repository's
/// newest session, else `[session] default_channel`; with neither there is
/// nobody to ask, and the warm-up's failure names the host instead.
pub fn ask_warming(
    manager: &Manager,
    repo: &std::path::Path,
    host: &str,
) -> Result<Option<Asked>, String> {
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _asking = ASKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let store = manager.store();
    let shown = repo.display().to_string();
    let channel = match store
        .newest_session_channel(&shown)
        .map_err(|e| e.to_string())?
    {
        Some(channel) => channel,
        None => manager.cfg().live().session.default_channel.clone(),
    };
    if channel.trim().is_empty() {
        return Ok(None);
    }
    let key = warming_key(repo, host);
    let now = crate::store::now_ms();
    match store
        .latest_approval(&channel, &key)
        .map_err(|e| e.to_string())?
    {
        Some(open) if open.state == PENDING && open.expires_ms > now => {
            return Ok(Some(Asked::Pending(open, false)))
        }
        Some(refused) if refused.state == REJECTED => return Ok(Some(Asked::Declined(refused))),
        _ => {}
    }
    let named = crate::forge::entry_path(&crate::config::Config::state_dir(), repo)
        .display()
        .to_string();
    let row = ApprovalRow {
        id: uuid::Uuid::now_v7().to_string(),
        channel,
        session_id: None,
        node_id: manager.node_id().to_string(),
        lane: None,
        tool: PREPARE.to_string(),
        arguments: json!({ "host": host, "repo": shown }).to_string(),
        request_key: key,
        title: format!("reach {host} from {named}'s warm-up"),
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
        expires_ms: now + (manager.cfg().live().session.approval_expiry_secs.max(1) as i64) * 1000,
    };
    store.insert_approval(&row).map_err(|e| e.to_string())?;
    Ok(Some(Asked::Pending(row, true)))
}

/// What a warm-up's refused CONNECT is told once the operator was asked.
pub fn warming_refusal(host: &str, asked: &Asked) -> String {
    match asked {
        Asked::Pending(row, _) => format!(
            "{host} is not in this repository's egress; the operator has been asked to save it \
             (approval {}), and saving it warms the cache again",
            row.id
        ),
        Asked::Declined(_) => {
            format!("{host} is not in this repository's egress; the operator declined it")
        }
    }
}

/// The repository a warm-up's ask names.
pub fn repo_of(approval: &ApprovalRow) -> Result<std::path::PathBuf, String> {
    let arguments: Value = serde_json::from_str(&approval.arguments).map_err(|e| e.to_string())?;
    arguments["repo"]
        .as_str()
        .filter(|repo| !repo.trim().is_empty())
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "this ask names no repository".into())
}

/// What a refused CONNECT is told, once the operator has been asked: the
/// status line's reason, so it is the line a package manager prints. Plain
/// ASCII, as a reason phrase must be.
pub fn refusal(host: &str, asked: &Asked) -> String {
    match asked {
        Asked::Pending(row, _) => format!(
            "{host} is not open to this session; the operator has been asked (approval {}). \
             Retry once it is answered: request_egress waits for the answer. To read a web \
             page, call web_fetch instead",
            row.id
        ),
        Asked::Declined(_) => format!(
            "{host} is not open to this session; the operator declined it. Do without it, or \
             read a web page with web_fetch"
        ),
    }
}

/// `request_egress`, for a session the node runs.
pub async fn call(
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
) -> Result<Value, String> {
    let manager = &access.manager;
    let Some(session_id) = ctx.session_id() else {
        return Err(
            "a harness you run yourself is not behind the node's proxy; nothing here opens its \
             network"
                .into(),
        );
    };
    let host = normalize_host(args.get("host").and_then(Value::as_str).unwrap_or(""))?;
    // A host no grant could ever reach here is not put to the operator.
    if let Some(why) = manager.backends().egress_refusal().name(&host) {
        return Err(format!("{host} {why}"));
    }
    let grants = manager
        .egress_grants()
        .filter(|grants| grants.holds_session(session_id))
        .ok_or(
            "this session holds no egress grant of its own to open: a session holds one \
             where the runtime issues them (Podman, or Kubernetes once its policies open the \
             egress port and the node may manage Secrets)",
        )?;
    if grants.session_allows(session_id, &host) {
        return Ok(json!({ "host": host, "state": "reachable" }));
    }
    let why = args.get("why").and_then(Value::as_str);
    let approval = match ask(manager, session_id, &host, why, true)? {
        Asked::Pending(row, created) => {
            if created {
                manager.approval_requested(&row).await;
            }
            row
        }
        Asked::Declined(row) => row,
    };
    // Asked for by the agent, unlike an ask a refusal raised on its own: the
    // answer comes back to it if it ends its turn waiting.
    manager.waits().asked(session_id, &approval.id);
    let mut status = approvals::status(
        access,
        ctx,
        &json!({ "approval_id": approval.id, "wait_secs": args.get("wait_secs") }),
    )
    .await?;
    status["host"] = json!(host);
    if grants.session_allows(session_id, &host) {
        status["state"] = json!("reachable");
    }
    Ok(status)
}

/// What the operator's answer opens: the scope it was given, and until when.
pub struct Opened {
    pub scope: &'static str,
    pub until: Option<Instant>,
}

/// The scope an egress answer opens, for an option the operator picked;
/// `None` for an answer that opens nothing.
pub fn scope_of(option_id: &str) -> Option<Opened> {
    use crate::store::approvals::{OPTION_ALLOW_REPO, OPTION_ALLOW_SESSION};
    match option_id {
        crate::adapter::types::OPTION_ALLOW_ONCE => Some(Opened {
            scope: "once",
            until: Some(Instant::now() + ONCE),
        }),
        OPTION_ALLOW_SESSION => Some(Opened {
            scope: "session",
            until: None,
        }),
        OPTION_ALLOW_REPO => Some(Opened {
            scope: "repository",
            until: None,
        }),
        _ => None,
    }
}

/// The host an egress approval asks for.
pub fn host_of(approval: &ApprovalRow) -> Result<String, String> {
    let arguments: Value = serde_json::from_str(&approval.arguments).map_err(|e| e.to_string())?;
    normalize_host(arguments["host"].as_str().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_named_the_way_the_proxy_compares_it() {
        for (raw, host) in [
            ("pypi.org", "pypi.org"),
            ("  PyPI.org ", "pypi.org"),
            (
                "https://files.pythonhosted.org/packages/x",
                "files.pythonhosted.org",
            ),
            ("registry.npmjs.org:443", "registry.npmjs.org"),
        ] {
            assert_eq!(normalize_host(raw).unwrap(), host, "{raw}");
        }
        for bad in [
            "",
            "localhost",
            "pypi.org:80",
            "evil.com\r\nx",
            "a..b",
            "-x.com",
            "*.github.com",
            "pypi.org:8443",
        ] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_refusal_reads_as_a_reason_phrase() {
        let row = ApprovalRow {
            id: "a1".into(),
            channel: "work".into(),
            session_id: Some("s1".into()),
            node_id: "n1".into(),
            lane: None,
            tool: REQUEST.into(),
            arguments: r#"{"host":"pypi.org"}"#.into(),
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
            expires_ms: 0,
        };
        let said = refusal("pypi.org", &Asked::Pending(row, true));
        assert!(said.contains("approval a1"), "{said}");
        assert!(said.contains("web_fetch"), "{said}");
        assert!(hyper::ext::ReasonPhrase::try_from(said.as_bytes()).is_ok());
    }
}
