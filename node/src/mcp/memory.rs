//! Memory as the node owns it: `recall` searches it,
//! `retain` writes what the agent learned. Directives are human-only; a
//! lesson, or a fact the agent is not sure of, enters as `proposed` and waits
//! for the nightly batch rather than becoming context on its own. So does a
//! correction: a memory retained with `supersedes` replaces the one it names
//! only when the operator promotes it. A small wording fix to a memory that
//! stands is `memory_amend`, which rewrites it in place and so is always put
//! to the operator first.

use serde_json::{json, Value};
use tracon_sync::ChangeOp;

use crate::{
    config::Config,
    corpus,
    mcp::{CallContext, SessionAccess},
    store::{
        now_ms, MemoryRow, Store, StoreError, KIND_DIRECTIVE, KIND_EPISODE, KIND_FACT, KIND_LESSON,
    },
};

pub const RECALL: &str = "recall";
pub const RETAIN: &str = "retain";
pub const AMEND: &str = "memory_amend";

/// The `instructions` a harness outside the node is given at the start, when
/// it is offered either memory tool: what the channel's memory holds, as the
/// index a session's orientation gives it, and when to write it. Only the
/// channel-wide memories are indexed: a harness names its project per call,
/// so at the start there is none. `worktree` for a harness on the node's own
/// host, which names its project that way.
pub fn instructions(
    store: &Store,
    channel: &str,
    recall: bool,
    retain: bool,
    worktree: bool,
) -> Option<String> {
    if !(recall || retain) {
        return None;
    }
    let mut text = String::from(
        "This tracon node keeps memory that sessions and agents share: the operator's \
         directives, facts, and lessons learned.",
    );
    if recall {
        text.push_str(&format!(
            " `{RECALL}` searches it, a project's memories too, and returns a memory whole."
        ));
    }
    if retain {
        text.push_str(&format!(
            " Before you finish, `{RETAIN}` what a later agent would otherwise have to find out \
             again: a gotcha, a convention nothing writes down, where something lives, why an \
             approach failed. Leave out what a repository already records."
        ));
    }
    if worktree {
        text.push_str(
            " Pass `worktree`, the absolute path of the repository's worktree you are in, so \
             what you recall and retain is that project's.",
        );
    }
    let known = match recall {
        true => store.memory_index(channel, None).unwrap_or_default(),
        false => Vec::new(),
    };
    if !known.is_empty() {
        text.push_str(
            "\n\nWhat the whole channel holds, one line each (cut where marked …). Follow the \
             directives.\n\n",
        );
        let mut used = 0;
        let mut left = 0;
        for m in &known {
            // A directive whole or not at all, as in the orientation.
            let line = match m.kind.as_str() {
                KIND_DIRECTIVE => {
                    crate::corpus::orientation::memory_line("directive", m.body.trim())
                }
                _ => crate::corpus::orientation::index_line(m),
            };
            if used + line.len() > INSTRUCTIONS_INDEX_CHARS {
                left += 1;
                continue;
            }
            used += line.len();
            text.push_str(&line);
        }
        if left > 0 {
            text.push_str(&format!("- {left} more; `{RECALL}` finds them.\n"));
        }
    }
    Some(text)
}

/// How much of `instructions` the index may take.
const INSTRUCTIONS_INDEX_CHARS: usize = 4_000;

/// How a harness outside the boundary says which project it means: it has no
/// session to have been launched on one.
const WORKTREE: &str = "Only for a harness you run yourself: the absolute path of a worktree of \
                        the repository you mean, which gives you its project scope. Its \
                        repository must be under [external] repo_roots.";

pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": RECALL,
            "description": "Search what is known: the operator's directives first, then facts about \
                            this project, and promoted lessons. Scope narrows to this session, its \
                            project, the client, and the channel. Episodes only when asked for.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "kinds": { "type": "array", "items": { "type": "string", "enum": ["directive", "fact", "lesson", "episode"] } },
                    "limit": { "type": "integer", "default": 8 },
                    "worktree": { "type": "string", "description": WORKTREE },
                },
                "required": ["query"],
            },
        }),
        json!({
            "name": RETAIN,
            "description": "Remember something for later sessions. A fact is a durable truth about \
                            the code (say how sure you are); a lesson is a generalised gotcha and is \
                            proposed to the operator before it is ever injected; an episode records \
                            what happened and is only ever searched. A fact is indexed, one line, at \
                            the start of every later session on its project, or on the whole \
                            channel when global: put what matters in the first line. Directives \
                            are the operator's. \
                            When a recalled memory is wrong or stale, pass its id as supersedes: the \
                            correction waits for the operator and, once promoted, replaces it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["fact", "lesson", "episode"] },
                    "scope": { "type": "string", "enum": ["project", "session", "global"], "default": "project" },
                    "body": { "type": "string" },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1, "default": 0.8 },
                    "supersedes": { "type": "string", "description": "The id of a memory (from recall) this one corrects. Without a scope, the correction takes that memory's." },
                    "worktree": { "type": "string", "description": WORKTREE },
                },
                "required": ["kind", "body"],
            },
        }),
        json!({
            "name": AMEND,
            "description": "Fix the wording of a recalled memory in place: a typo, a stale name, a \
                            sentence that misleads. The operator is always asked, and sees your body \
                            as a diff against the memory as it stands; nothing changes until they \
                            allow it. Only the body changes: kind and scope stay. When the memory is \
                            wrong rather than badly worded, retain a correction with supersedes \
                            instead. Directives are the operator's. An asked call returns \
                            `awaiting_operator` with an `approval_id` at once, and approval_status \
                            reports the outcome.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The id of the memory (from recall) to amend." },
                    "body": { "type": "string", "description": "The whole amended body, not just the changed words." },
                    "reason": { "type": "string", "description": "Why the wording should change, for the operator." },
                },
                "required": ["id", "body", "reason"],
            },
        }),
    ]
}

/// Whether `m` is a memory an agent on `channel` may point at: one recall
/// returns there, live and not deleted.
fn live_on(m: &MemoryRow, channel: &str) -> bool {
    m.deleted == 0 && m.channel == channel && matches!(m.state.as_str(), "active" | "promoted")
}

/// The memory a `memory_amend` rewrites, or why it cannot: the same rules as a
/// correction's target (a live memory on this channel, never a directive),
/// plus a body and a reason that say something. Checked before the call is
/// held, so the operator is never asked about one that cannot run, and again
/// when it runs, since the memory may have changed in between.
pub fn amend_target(store: &Store, channel: &str, args: &Value) -> Result<MemoryRow, String> {
    let id = args["id"].as_str().unwrap_or("").trim();
    if id.is_empty() {
        return Err("memory_amend needs the id of the memory to amend".into());
    }
    let body = args["body"].as_str().unwrap_or("").trim();
    if body.is_empty() {
        return Err("memory_amend needs the amended body".into());
    }
    if args["reason"].as_str().unwrap_or("").trim().is_empty() {
        return Err("memory_amend needs a reason the operator can weigh".into());
    }
    let m = store
        .memory_get(id)
        .map_err(|e| e.to_string())?
        .filter(|m| live_on(m, channel))
        .ok_or_else(|| format!("no live memory {id:?} on this channel to amend"))?;
    if m.kind == KIND_DIRECTIVE {
        return Err("directives are the operator's; an agent cannot amend one".into());
    }
    if m.body.trim() == body {
        return Err("the amended body is the memory as it stands; nothing to change".into());
    }
    Ok(m)
}

/// What the approval page shows a held `memory_amend` against: the memory as
/// it stands now, or `null` when it is no longer one the call could amend.
pub fn approval_context(store: &Store, channel: &str, args: &Value) -> Result<Value, StoreError> {
    let id = args["id"].as_str().unwrap_or("").trim();
    let m = store.memory_get(id)?.filter(|m| live_on(m, channel));
    Ok(json!({
        "memory": m.map(|m| json!({
            "id": m.id,
            "kind": m.kind,
            "scope": m.scope,
            "scope_ref": m.scope_ref,
            "body": m.body,
            "state": m.state,
            "updated_ms": m.updated_ms,
        })),
    }))
}

/// Run an amendment the operator allowed: the body is replaced in place, as
/// the operator's own edit (`PATCH /api/memories/{id}`) replaces it, and
/// nothing else about the memory changes.
pub fn amend(access: &SessionAccess, ctx: &CallContext, args: &Value) -> Result<Value, String> {
    let m = amend_target(&access.store, &ctx.channel, args)?;
    let body = args["body"].as_str().unwrap_or("").trim();
    corpus::write(
        &access.store,
        access.manager.bus(),
        access.manager.node_id(),
        &m.channel,
        "memory",
        ChangeOp::Upsert,
        &m.id,
        m.with_body(body, now_ms()),
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "id": m.id,
        "state": m.state,
        "note": "amended: later sessions recall the new wording",
    }))
}

pub async fn call(
    tools: &super::Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let worktree = args["worktree"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // A session's project is the one it was launched on; a harness outside
    // the boundary names one by a worktree of it.
    let project_id = match (ctx.is_external(), worktree) {
        (false, Some(_)) if ctx.is_remote() => {
            return Err(
                "worktree is for a harness on the node's own host; a remote agent \
                        has none, and its memories belong to the whole channel"
                    .into(),
            )
        }
        (false, Some(_)) => {
            return Err("worktree is for a harness you run yourself; \
                        this session's project is the one it was launched on"
                .into())
        }
        (true, Some(path)) => {
            Some(external_project(&tools.cfg, &access.store, &ctx.channel, path).await?)
        }
        (true, None) => None,
        (false, None) => ctx
            .session_id()
            .and_then(|id| access.store.get_session(id).ok().flatten())
            .and_then(|s| s.project_id),
    };
    match name {
        RECALL => {
            let query = args["query"].as_str().unwrap_or("").trim();
            if query.is_empty() {
                return Err("recall needs a query".into());
            }
            let kinds: Option<Vec<String>> = args["kinds"].as_array().map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            });
            let limit = args["limit"].as_u64().unwrap_or(8).clamp(1, 50) as usize;
            let near = access
                .manager
                .embedder()
                .neighbours(Some(&ctx.channel), query, limit)
                .await;
            let hits = access
                .store
                .recall_hybrid(
                    &ctx.channel,
                    query,
                    project_id.as_deref(),
                    ctx.session_id(),
                    kinds.as_deref(),
                    limit,
                    &near.hits,
                )
                .map_err(|e| e.to_string())?;
            let mut found = json!({ "hits": hits });
            if near.degraded {
                found["text_only"] = json!(true);
            }
            Ok(found)
        }
        RETAIN => {
            let kind = args["kind"].as_str().unwrap_or("");
            if kind == KIND_DIRECTIVE {
                return Err(
                    "directives are the operator's; retain a fact or a lesson instead".into(),
                );
            }
            if ![KIND_FACT, KIND_LESSON, KIND_EPISODE].contains(&kind) {
                return Err(format!("unknown memory kind {kind:?}"));
            }
            let body = args["body"].as_str().unwrap_or("").trim();
            if body.is_empty() {
                return Err("retain needs a body".into());
            }
            // A correction names a live memory this channel holds (what recall
            // returns), and never one of the operator's directives: refused
            // here, before anything is written.
            let target =
                match args["supersedes"].as_str().map(str::trim) {
                    None | Some("") => None,
                    Some(old) => {
                        let row = access
                            .store
                            .memory_get(old)
                            .map_err(|e| e.to_string())?
                            .filter(|m| {
                                m.deleted == 0
                                    && m.channel == ctx.channel
                                    && matches!(m.state.as_str(), "active" | "promoted")
                            });
                        match row {
                            None => {
                                return Err(format!(
                                    "no live memory {old:?} on this channel to supersede"
                                ))
                            }
                            Some(m) if m.kind == KIND_DIRECTIVE => return Err(
                                "directives are the operator's; a correction cannot replace one"
                                    .into(),
                            ),
                            Some(m) => Some(m),
                        }
                    }
                };
            let supersedes = target.as_ref().map(|m| m.id.clone());
            // A correction reaches as far as what it replaces unless told
            // otherwise, so promoting it never quietly narrows a fact.
            let inherited = match (args["scope"].as_str(), &target) {
                (None, Some(m)) => Some((m.scope.clone(), m.scope_ref.clone())),
                _ => None,
            };
            let scope = match &inherited {
                Some((scope, _)) => scope.as_str(),
                // A remote agent has no project to default to: what it keeps
                // is the channel's.
                None if ctx.is_remote() => args["scope"].as_str().unwrap_or("global"),
                None => args["scope"].as_str().unwrap_or("project"),
            };
            let scope_ref = match scope {
                _ if inherited.is_some() => inherited.as_ref().and_then(|(_, r)| r.clone()),
                "project" => match &project_id {
                    Some(p) => Some(p.clone()),
                    None if ctx.is_external() => {
                        return Err(
                            "a harness you run yourself names its project with worktree; \
                             without one, use scope global"
                                .into(),
                        )
                    }
                    None if ctx.is_remote() => {
                        return Err(
                            "a remote agent has no project here; use scope global (this channel)"
                                .into(),
                        )
                    }
                    None => {
                        return Err(
                            "this session has no project identity; use scope session or global"
                                .into(),
                        )
                    }
                },
                "session" => match ctx.session_id() {
                    Some(id) => Some(id.to_string()),
                    None if ctx.is_remote() => {
                        return Err(
                            "a remote agent has no session scope; use global (this channel)".into(),
                        )
                    }
                    None => {
                        return Err(
                            "a harness you run yourself has no session scope; use global (this channel) or project"
                                .into(),
                        )
                    }
                },
                "global" => None,
                other => return Err(format!("unknown scope {other:?}")),
            };
            let confidence = args["confidence"].as_f64().unwrap_or(0.8).clamp(0.0, 1.0);
            // What becomes context on its own is bounded: a lesson always waits
            // for the operator, a fact only when the agent is sure of it, and a
            // correction always, since promoting it retires what it replaces.
            let state = match kind {
                _ if supersedes.is_some() => "candidate",
                KIND_LESSON => "candidate",
                KIND_FACT if confidence < crate::store::CONFIDENT => "candidate",
                _ => "active",
            };
            let id = corpus::new_id();
            let now = now_ms();
            let node_id = access.manager.node_id().to_string();
            corpus::write(
                &access.store,
                access.manager.bus(),
                &node_id,
                &ctx.channel,
                "memory",
                ChangeOp::Upsert,
                &id,
                json!({
                    "channel": ctx.channel, "scope": scope, "scope_ref": scope_ref, "kind": kind, "body": body,
                    "source_session": ctx.session_id(), "source_node": node_id, "confidence": confidence,
                    "state": state, "supersedes": supersedes, "created_ms": now, "updated_ms": now,
                }),
            )
            .map_err(|e| e.to_string())?;
            let note = match (&supersedes, state) {
                (Some(_), _) => "held for the operator's nightly batch; promoting it retires the memory it supersedes, which recall marks as having a correction pending until then",
                (None, "candidate") => "held for the operator's nightly batch; it is not context until promoted",
                _ => "active: recalled by later sessions on this channel",
            };
            let mut out = json!({ "id": id, "state": state, "note": note });
            if let Some(old) = supersedes {
                out["supersedes"] = json!(old);
            }
            Ok(out)
        }
        other => Err(format!("no tool named {other}")),
    }
}

/// The project a harness outside the boundary means by `path`: the
/// repository of that worktree, found as `submit_review` finds it and named as
/// a session launched on it would name it, so its memories sit with theirs.
async fn external_project(
    cfg: &Config,
    store: &crate::store::Store,
    channel: &str,
    path: &str,
) -> Result<String, String> {
    let roots: Vec<_> = cfg
        .external
        .repo_roots
        .iter()
        .map(|r| crate::config::expand_home(r))
        .collect();
    let (_, repo) = crate::review::locate_repo(path, &roots)
        .await
        .map_err(|e| e.to_string())?;
    let (id, name, remote) = corpus::project::identify(
        channel,
        std::path::Path::new(&repo),
        &cfg.live().publish.git,
    )
    .await;
    store
        .project_put(&crate::store::ProjectRow {
            id: id.clone(),
            channel: channel.to_string(),
            name,
            remote_url: remote,
            created_ms: crate::store::now_ms(),
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remember(store: &Store, id: &str, scope: &str, kind: &str, body: &str) {
        store
            .write_change(
                "n",
                "personal",
                "memory",
                ChangeOp::Upsert,
                id,
                json!({
                "channel": "personal", "scope": scope,
                "scope_ref": if scope == "project" { json!("p1") } else { Value::Null },
                "kind": kind, "body": body, "source_session": null, "source_node": null,
                "confidence": 0.9, "state": "active", "created_ms": 1, "updated_ms": 1}),
            )
            .unwrap();
    }

    /// A harness outside the node is told when to read and write memory, and
    /// given the channel's own memories as the index a session starts with:
    /// directives whole, no project's, since it has named none yet.
    #[test]
    fn instructions_index_the_channels_memory() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(instructions(&store, "personal", false, false, true), None);
        remember(&store, "d", "global", KIND_DIRECTIVE, "Rule one\nRule two");
        remember(&store, "g", "global", KIND_FACT, "Channel fact");
        remember(&store, "p", "project", KIND_FACT, "Project fact");
        let text = instructions(&store, "personal", true, true, true).unwrap();
        assert!(text.contains("`retain` what a later agent"), "{text}");
        assert!(text.contains("Pass `worktree`"), "{text}");
        assert!(
            text.contains("- (directive) Rule one\n  Rule two\n"),
            "{text}"
        );
        assert!(
            text.contains("- (fact, channel) Channel fact `g`\n"),
            "{text}"
        );
        assert!(!text.contains("Project fact"), "{text}");
        // A remote agent names no worktree; one not offered recall gets no index.
        let text = instructions(&store, "personal", false, true, false).unwrap();
        assert!(
            !text.contains("worktree") && !text.contains("Channel fact"),
            "{text}"
        );
    }
}
