//! What a session that carries another's work on is handed: one bundle,
//! built from the session it continues, and one first prompt.
//!
//! The bundle is written into the new session's scratch volume under
//! `handoff/<old-id>/`, which its sandbox mounts read-only at
//! `{home}/handoff`, so it reaches every runtime the way the rest of the
//! scratch volume does:
//!
//! - `brief.md`: every prompt the old session was given, its messages, the
//!   questions it asked with their answers, and the reviews and reports it
//!   submitted, with how they stand. No tool calls or output.
//! - `conversation.md`: its whole log ([`saved::render_conversation`]).
//! - `transcript/`: the harness's own record of its conversation, while its
//!   scratch volume is still on the node.
//! - `scratchpad/`: a copy of its scratchpad, which is also copied into the
//!   new session's own writable scratchpad.
//! - `handoff.json`: what is there, how big, and what was left out and why.
//!
//! A bundle the old session was itself handed is copied forward beside it,
//! so a chain of continuations stays readable.

use std::path::Path;

use serde_json::{json, Value};

use crate::adapter::HarnessAdapter;
use crate::boundary::Backend;
use crate::session::saved;
use crate::session::state::event_kind as ek;
use crate::store::{SessionRow, Store};

/// The scratch volume's directory the bundle is written under.
pub const DIR: &str = "handoff";
pub const BRIEF: &str = "brief.md";
pub const CONVERSATION: &str = "conversation.md";
pub const TRANSCRIPT: &str = "transcript";
pub const SCRATCHPAD: &str = "scratchpad";
pub const MANIFEST: &str = "handoff.json";

/// The most of the lineage's first prompt the new session's prompt quotes.
pub const ROOT_PROMPT_CHARS: usize = 8_000;
/// The most of each later prompt it quotes.
pub const LATER_PROMPT_CHARS: usize = 2_000;
/// The most later prompts it quotes, the newest kept.
pub const LATER_PROMPTS: usize = 12;
/// The most of a task's body it quotes.
pub const ITEM_BODY_CHARS: usize = 2_000;
/// The largest `brief.md`.
pub const BRIEF_BYTES: usize = 256 * 1024;
/// The most continuations followed back to the lineage's root.
const MAX_HOPS: usize = 64;

/// Where a sandbox finds the bundles it was handed.
pub fn target(home: &str) -> String {
    format!("{home}/{DIR}")
}

/// How the work is carried on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A new session on the same node and workspace.
    Continue,
    /// The work moved to another node: same branch, its task taken over.
    Move,
    /// A fork: a branch of its own, its own task or none, the bundle
    /// read-only context and the scratchpad copied, then its own.
    Fork,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Continue => "continue",
            Kind::Move => "move",
            Kind::Fork => "fork",
        }
    }
}

/// One prompt a session in the lineage was given.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Prompt {
    pub session: String,
    /// Who gave it: `None` for the operator, `agent` for another agent,
    /// `kickoff` for the node's first prompt of a phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub text: String,
}

/// The sessions `old` carries on from, root first, `old` last: each the one
/// its successor's `continued_from` names, on this node's store.
pub fn lineage(store: &Store, old: &SessionRow) -> Vec<SessionRow> {
    let mut chain = vec![old.clone()];
    while chain.len() < MAX_HOPS {
        let Some(prev) = chain
            .last()
            .and_then(|s| s.continued_from.clone())
            .and_then(|id| store.get_session(&id).ok().flatten())
        else {
            break;
        };
        if chain.iter().any(|s| s.id == prev.id) {
            break;
        }
        chain.push(prev);
    }
    chain.reverse();
    chain
}

/// What the lineage was asked: the root's first prompt, and the prompts the
/// operator and other agents gave it after, oldest first. The node's own
/// prompts (wake-ups, follow-ups) are left out, as is the first prompt of
/// every continuation, which is the node's handoff.
pub fn prompts(store: &Store, chain: &[SessionRow]) -> (Option<Prompt>, Vec<Prompt>) {
    let mut root = None;
    let mut later = Vec::new();
    for (i, session) in chain.iter().enumerate() {
        let events = saved::session_events(store, &session.id).unwrap_or_default();
        let mut first = true;
        for e in events.iter().filter(|e| e.kind == ek::USER_PROMPT) {
            let origin = e.payload["origin"].as_str().map(str::to_string);
            let text = e.payload["text"].as_str().unwrap_or("").to_string();
            let prompt = Prompt {
                session: session.id.clone(),
                origin: origin.clone(),
                text,
            };
            if std::mem::take(&mut first) {
                if i == 0 {
                    root = Some(prompt);
                }
                continue;
            }
            if matches!(origin.as_deref(), None | Some("agent") | Some("operator")) {
                later.push(prompt);
            }
        }
    }
    (root, later)
}

/// `text` cut to `max` characters, saying so.
fn capped(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        None => text.to_string(),
        Some((at, _)) => format!(
            "{}\n\n[cut here: {} more characters]",
            &text[..at],
            text[at..].chars().count()
        ),
    }
}

/// The task an older release's session was on, as its successor is told it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub state: String,
    pub body: String,
    /// The plan an older release wrote for it, by its document slug: for a
    /// receiver of that release, which points its session there. The brief
    /// has the plan's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
}

impl Item {
    /// The task `session`'s work began on, when an older release started it
    /// on one.
    pub fn of(store: &Store, session: &str) -> Option<Self> {
        let task = store.session_task(session).ok().flatten()?;
        let plan = task
            .plan_slug
            .clone()
            .filter(|_| matches!(store.item_plan(&task.id), Ok(None)))
            .filter(|slug| store.doc_get(&task.channel, slug).ok().flatten().is_some());
        Some(Self {
            id: task.id,
            title: task.title,
            state: task.state,
            body: task.body,
            plan,
        })
    }
}

/// Everything the first prompt is built from.
#[derive(Debug, Clone)]
pub struct Context {
    pub kind: Kind,
    pub old: SessionRow,
    /// The lineage's root, when it is not `old`.
    pub root_id: String,
    pub root_prompt: Option<Prompt>,
    pub later: Vec<Prompt>,
    pub item: Option<Item>,
    /// The branch the workspace's HEAD is on, when the node could read it.
    pub head: Option<String>,
}

impl Context {
    /// Read from the store, and from the node's copy of the old session's
    /// workspace for its HEAD.
    pub async fn read(store: &Store, backend: &dyn Backend, kind: Kind, old: &SessionRow) -> Self {
        let chain = lineage(store, old);
        let (root_prompt, later) = prompts(store, &chain);
        let item = Item::of(store, &old.id);
        Self {
            kind,
            old: old.clone(),
            root_id: chain.first().map_or(old.id.clone(), |s| s.id.clone()),
            root_prompt,
            later,
            item,
            head: head_branch(backend, &crate::session::workspace_of(old)),
        }
    }

    /// The branch to name: HEAD's, or the row's when HEAD could not be read.
    pub fn branch(&self) -> &str {
        self.head.as_deref().unwrap_or(&self.old.branch)
    }

    /// The first prompt, in order: `why` (the real reason, its first
    /// sentence), the lineage's root prompt, the later prompts, the work
    /// item, the handoff files, and the branch. Callers add what is theirs
    /// to tell after it: decisions, carried reviews, a setup change.
    pub fn prompt(&self, why: &str) -> String {
        let old = &self.old;
        let mut workspace = format!(
            "You carry its work on in its workspace, exactly as it left it, on branch `{}`.",
            self.branch()
        );
        if self.head.as_deref().is_some_and(|head| head != old.branch) {
            workspace.push_str(&format!(
                " (The session was started on `{}`; HEAD is on `{}` now.)",
                old.branch,
                self.branch()
            ));
        }
        compose(&Compose {
            why,
            workspace: &workspace,
            old_id: &old.id,
            root_prompt: self.root_prompt.as_ref(),
            later: &self.later,
            item: self.item.as_ref(),
            bundle: Bundle::Here,
        })
    }
}

/// Where the bundle of the session carried on is, for its successor's
/// first prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bundle<'a> {
    /// Built here, on the node that ran it: everything it left.
    Here,
    /// Arrived in a transfer package from `node`; `sent_transcript` when the
    /// operator sent its whole log and transcript with it.
    Arrived {
        node: &'a str,
        sent_transcript: bool,
    },
    /// None: the package came from a node that sends no bundle.
    None,
}

/// What [`compose`] writes a first prompt from.
pub struct Compose<'a> {
    /// The real reason, first.
    pub why: &'a str,
    /// Where the work is: its workspace and branch.
    pub workspace: &'a str,
    /// The session carried on, whose bundle it is.
    pub old_id: &'a str,
    pub root_prompt: Option<&'a Prompt>,
    pub later: &'a [Prompt],
    pub item: Option<&'a Item>,
    pub bundle: Bundle<'a>,
}

/// The one first prompt of a session that carries another on, for every
/// kind (continue, move, fork): `why`, the workspace, the lineage's root
/// prompt, the later prompts, the task an older release's session was on, and the handoff files. Callers
/// add what is theirs to tell after it.
pub fn compose(c: &Compose<'_>) -> String {
    let home = "~";
    let mut note = format!("{}\n\n{}", c.why, c.workspace);
    match c.root_prompt {
        Some(root) => {
            let whose = if root.session == c.old_id {
                "it was".to_string()
            } else {
                format!(
                    "the first session of this work ({}) was",
                    crate::names::session(&root.session)
                )
            };
            note.push_str(&format!(
                "\n\nThe task, as {whose} first given it:\n\n{}",
                quote(&capped(&root.text, ROOT_PROMPT_CHARS))
            ));
        }
        None if c.bundle != Bundle::None => {
            note.push_str("\n\nNo first prompt was recorded for this work.")
        }
        None => {}
    }
    if !c.later.is_empty() {
        let skipped = c.later.len().saturating_sub(LATER_PROMPTS);
        note.push_str("\n\nWhat it was told after that, oldest first:");
        if skipped > 0 {
            note.push_str(&format!(
                " ({skipped} earlier ones are in `brief.md` and not repeated here)"
            ));
        }
        for prompt in c.later.iter().skip(skipped) {
            let who = match prompt.origin.as_deref() {
                Some("agent") => "Another agent",
                _ => "The operator",
            };
            note.push_str(&format!(
                "\n\n{who}:\n\n{}",
                quote(&capped(&prompt.text, LATER_PROMPT_CHARS))
            ));
        }
    }
    if let Some(item) = c.item {
        note.push_str(&format!(
            "\n\nIt was working on task {} ({}), {} when tracon last kept tasks.",
            item.id, item.title, item.state
        ));
        if !item.body.trim().is_empty() {
            note.push_str(&format!(
                "\n\n{}",
                quote(&capped(&item.body, ITEM_BODY_CHARS))
            ));
        }
    }
    let id = c.old_id;
    match c.bundle {
        Bundle::Here => note.push_str(&format!(
            "\n\nThe node handed you what that session left, read-only, in \
             `{home}/{DIR}/{id}/`: start with `{BRIEF}` (every prompt, message, question and \
             answer, review and report, without tool output). `{CONVERSATION}` is its whole log, \
             `{TRANSCRIPT}/` its harness's own record and `{SCRATCHPAD}/` its notes, while they \
             were still on the node; `{MANIFEST}` lists what is there and anything left out. Its \
             scratchpad was also copied into yours, `{home}/scratchpad`, to keep using. Read the \
             brief and the workspace (the diff against the branch point) before changing \
             anything.",
        )),
        Bundle::Arrived {
            node,
            sent_transcript,
        } => {
            note.push_str(&format!(
                "\n\nWhat that session left came with the work, read-only, in \
                 `{home}/{DIR}/{id}/`: start with `{BRIEF}` (every prompt, message, question and \
                 answer, review and report, without tool output); `{SCRATCHPAD}/` is its notes, \
                 and `{MANIFEST}` lists what is there and anything left out or cut. Its \
                 scratchpad was also copied into yours, `{home}/scratchpad`, to keep using."
            ));
            if sent_transcript {
                note.push_str(&format!(
                    " The operator sent its whole log (`{CONVERSATION}`) and its harness's own \
                     record (`{TRANSCRIPT}/`) with it, capped and with secret-looking lines \
                     redacted."
                ));
            } else {
                note.push_str(&format!(
                    " Its whole log (`{CONVERSATION}`) and its harness's own record \
                     (`{TRANSCRIPT}/`) stayed on node {}; they were not sent.",
                    crate::names::node(node, None)
                ));
            }
            note.push_str(" Read the brief and the workspace before changing anything.");
        }
        Bundle::None => note.push_str(
            "\n\nIt came from a node that sends none of a session's conversation: you have \
             the work, and what is said here, but not its brief, log or scratchpad.",
        ),
    }
    note
}

/// `text` as a Markdown quotation.
fn quote(text: &str) -> String {
    text.lines()
        .map(|line| match line.is_empty() {
            true => ">".to_string(),
            false => format!("> {line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The branch the node's copy of `workspace`'s HEAD names, where the node
/// keeps the workspace's tree itself. None when it is detached, or kept
/// only in the runtime.
pub fn head_branch(backend: &dyn Backend, workspace: &str) -> Option<String> {
    let volume = crate::workspace::volume_name(workspace);
    let tree = backend
        .files_for(&volume)
        .and_then(|store| store.tree(&volume))?;
    let head = std::fs::read_to_string(tree.join(".git/HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
        .filter(|branch| !branch.is_empty())
}

/// The words of the plan an older release wrote for `old`'s item as a
/// document, which no session here is recorded to have written.
fn older_plan(store: &Store, old: &SessionRow) -> Option<String> {
    let task = store.session_task(&old.id).ok()??;
    let plan = crate::plans::of_task(store, &task).ok()??;
    plan.slug.is_some().then_some(plan.body)
}

/// `brief.md`: what `old` was asked and said, without tool output.
pub fn brief(store: &Store, old: &SessionRow) -> String {
    let events = saved::session_events(store, &old.id).unwrap_or_default();
    let mut out = format!(
        "# Brief of session {}\n\nWhat {} was asked and said, oldest first, without tool calls \
         or their output: those are in `{CONVERSATION}`.\n",
        old.id,
        crate::names::session(&old.id)
    );
    for e in &events {
        let p = &e.payload;
        let at = saved::utc(e.at_ms);
        let text = p["text"].as_str().unwrap_or("");
        match e.kind.as_str() {
            ek::USER_PROMPT => {
                let who = match p["origin"].as_str() {
                    Some("kickoff") => "The node's kickoff",
                    Some("node") => "The node",
                    Some("agent") => "Another agent",
                    _ => "Operator",
                };
                out.push_str(&format!("\n## {who} · {at}\n\n{text}\n"));
            }
            ek::PROMPT_QUEUED => {
                out.push_str(&format!(
                    "\n## Operator, while a turn ran · {at}\n\n{text}\n"
                ));
            }
            ek::MESSAGE => out.push_str(&format!("\n## Agent · {at}\n\n{text}\n")),
            _ => {}
        }
    }
    let questions = store
        .operator_questions_of_session(&old.id)
        .unwrap_or_default();
    if !questions.is_empty() {
        out.push_str("\n## Questions it asked the operator\n");
        for q in questions {
            let answer = q
                .answer_json
                .as_deref()
                .and_then(|a| serde_json::from_str::<Value>(a).ok())
                .map(|a| match a {
                    Value::String(s) => s,
                    other => other.to_string(),
                })
                .unwrap_or_else(|| format!("({})", q.state));
            out.push_str(&format!(
                "\n- `{}` · {}\n\n  Asked: {}\n\n  Answer: {answer}\n",
                q.id,
                saved::utc(q.created_ms),
                q.prompt.replace('\n', "\n  ")
            ));
        }
    }
    if let Ok(Some(plan)) = store.session_plan(&old.id) {
        out.push_str(&format!(
            "\n## The plan it wrote · {}\n\n{}\n",
            saved::utc(plan.written_ms),
            plan.body
        ));
    }
    if let Some(plan) = older_plan(store, old) {
        out.push_str(&format!("\n## The plan of its task\n\n{plan}\n"));
    }
    let reviews = store.reviews_of_session(&old.id).unwrap_or_default();
    if !reviews.is_empty() {
        out.push_str("\n## Reviews and reports it submitted\n");
        for r in reviews {
            let what = match r.kind == crate::store::reports::KIND {
                true => "report",
                false => "review",
            };
            out.push_str(&format!(
                "\n- {what} `{}` · {} · {}\n",
                r.id, r.title, r.state
            ));
            if let Some(url) = r.publish_result.as_deref().filter(|u| !u.is_empty()) {
                out.push_str(&format!("  published: {url}\n"));
            }
        }
    }
    if out.len() > BRIEF_BYTES {
        let mut at = BRIEF_BYTES;
        while !out.is_char_boundary(at) {
            at -= 1;
        }
        out.truncate(at);
        out.push_str("\n\n[cut here: the brief is capped; the rest is in `conversation.md`]\n");
    }
    out
}

/// Write the bundle of `old` into the staging of the new session's scratch
/// volume (`scratch`), under `handoff/<old-id>/`, and copy its scratchpad
/// into the new one's. `adapter` is the old session's harness, which says
/// where its transcript is. What could not be read is left out and said in
/// the manifest; nothing here fails the new session.
pub async fn deliver(
    store: &Store,
    backend: &dyn Backend,
    adapter: Option<&dyn HarnessAdapter>,
    kind: Kind,
    old: &SessionRow,
    scratch: &Path,
) -> std::io::Result<Value> {
    let chain = lineage(store, old);
    let dir = scratch.join(DIR).join(&old.id);
    std::fs::create_dir_all(&dir)?;
    let mut missing: Vec<Value> = Vec::new();

    std::fs::write(dir.join(BRIEF), brief(store, old))?;
    let events = saved::session_events(store, &old.id).unwrap_or_default();
    let through_seq = events.last().map_or(0, |e| e.seq);
    let moment = saved::Moment {
        before: saved::BEFORE_HANDOFF,
        trigger: None,
        harness_session_id: old.harness_session_id.clone().unwrap_or_default(),
        container: String::new(),
    };
    std::fs::write(
        dir.join(CONVERSATION),
        saved::render_conversation(&old.id, &events, &moment),
    )?;

    let volume = crate::workspace::scratch_volume_name(&old.id);
    match saved::NodeCopy::existing(backend, &volume).await {
        Ok(Some(copy)) => {
            let root = copy.root();
            match (adapter, old.harness_session_id.as_deref()) {
                (Some(adapter), Some(hsid)) => {
                    let found = adapter.transcripts(&root, hsid);
                    if found.is_empty() {
                        missing.push(json!({"what": TRANSCRIPT, "why": "the harness kept no record of its conversation there"}));
                    }
                    for relative in found {
                        let dest = dir.join(TRANSCRIPT).join(&relative);
                        if let Err(error) = saved::copy_entry(&root.join(&relative), &dest) {
                            missing.push(json!({"what": format!("{TRANSCRIPT}/{relative}"), "why": error.to_string()}));
                        }
                    }
                }
                _ => missing.push(json!({"what": TRANSCRIPT, "why": "its harness never started a conversation, or this node no longer has it"})),
            }
            let pad = root.join(saved::SCRATCHPAD);
            if pad.is_dir() {
                for dest in [dir.join(SCRATCHPAD), scratch.join(saved::SCRATCHPAD)] {
                    if let Err(error) = crate::workspace::copy_tree(&pad, &dest, false) {
                        missing.push(json!({"what": SCRATCHPAD, "why": error.to_string()}));
                    }
                }
            }
            // What it was handed in turn, so the chain stays readable.
            if let Ok(entries) = std::fs::read_dir(root.join(DIR)) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let dest = scratch.join(DIR).join(&name);
                    if name == old.id.as_str() || dest.exists() {
                        continue;
                    }
                    let _ = saved::copy_entry(&entry.path(), &dest);
                }
            }
        }
        Ok(None) => missing.push(json!({
            "what": format!("{TRANSCRIPT}/, {SCRATCHPAD}/"),
            "why": "its scratch volume was reclaimed (`tracon gc`)",
        })),
        Err(error) => missing.push(json!({
            "what": format!("{TRANSCRIPT}/, {SCRATCHPAD}/"),
            "why": format!("its scratch volume could not be read: {error}"),
        })),
    }

    let mut files = Vec::new();
    saved::list_files(&dir, &dir, &mut files);
    let manifest = json!({
        "old_id": old.id,
        "root_id": chain.first().map_or(old.id.as_str(), |s| s.id.as_str()),
        "kind": kind.as_str(),
        "harness": old.harness_id,
        "through_seq": through_seq,
        "files": files,
        "missing": missing,
    });
    std::fs::write(
        dir.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    )?;
    Ok(manifest)
}

/// The most of a scratchpad a transfer package carries, in bytes and files.
pub const SCRATCHPAD_BYTES: usize = 4 * 1024 * 1024;
pub const SCRATCHPAD_FILES: usize = 1_000;
/// The most a bundle in a transfer package carries in all, before encoding.
pub const BUNDLE_BYTES: usize = 8 * 1024 * 1024;
/// The most files a bundle in a transfer package carries in all.
pub const BUNDLE_FILES: usize = 2_000;
/// The most later prompts a package carries, the newest kept.
pub const PACKAGE_LATER_PROMPTS: usize = 64;

/// Redact secret-looking lines, as report drafts are.
fn redacted(text: &str) -> String {
    crate::mcp::operator::scrub(text)
}

/// A prompt as a package carries it: capped and redacted.
fn leaving(prompt: &Prompt, max: usize) -> Prompt {
    Prompt {
        session: prompt.session.clone(),
        origin: prompt.origin.clone(),
        text: redacted(&capped(&prompt.text, max)),
    }
}

/// The bundle of `old` as it leaves this node in a transfer package for a
/// move or a fork (`kind`): `brief.md`, the scratchpad, the prompts and the
/// task it was on always; `conversation.md` and `transcript/` only when the
/// operator ticked `send_transcript`. Text is redacted of secret-looking
/// lines; a file that is not text is left on the source, as is anything over
/// the caps, and the manifest says what and why.
pub async fn for_transfer(
    store: &Store,
    backend: &dyn Backend,
    adapter: Option<&dyn HarnessAdapter>,
    kind: Kind,
    old: &SessionRow,
    send_transcript: bool,
) -> std::io::Result<crate::transfers::TransferHandoff> {
    use base64::Engine;
    let staged = tempfile::tempdir()?;
    let built = deliver(store, backend, adapter, kind, old, staged.path()).await?;
    let dir = staged.path().join(DIR).join(&old.id);
    let mut listed = Vec::new();
    saved::list_files(&dir, &dir, &mut listed);
    // The brief first, then the scratchpad, then what is sent on request:
    // the caps keep what matters most.
    let rank = |path: &str| match path {
        BRIEF => 0,
        p if p.starts_with(&format!("{SCRATCHPAD}/")) => 1,
        CONVERSATION => 2,
        _ => 3,
    };
    listed.sort_by_key(|f| (rank(&f.path), f.path.clone()));
    let mut files = Vec::new();
    let mut sent: Vec<Value> = Vec::new();
    let mut left: Vec<Value> = Vec::new();
    let mut total = 0usize;
    let mut pad_bytes = 0usize;
    let mut pad_files = 0usize;
    let mut redactions = 0usize;
    for file in listed {
        let path = file.path;
        if path == MANIFEST {
            continue;
        }
        let on_request = path == CONVERSATION || path.starts_with(&format!("{TRANSCRIPT}/"));
        if on_request && !send_transcript {
            continue;
        }
        if !crate::transfers::path_travels(&path) {
            left.push(json!({"path": path, "why": "its name cannot travel in a package"}));
            continue;
        }
        let Ok(bytes) = std::fs::read(dir.join(&path)) else {
            left.push(json!({"path": path, "why": "it could not be read"}));
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            left.push(json!({"path": path, "why": "it is not text, so it could not be checked for secrets"}));
            continue;
        };
        let clean = redacted(&text);
        redactions += clean
            .lines()
            .filter(|l| *l == "[redacted secret-looking content]")
            .count()
            .saturating_sub(
                text.lines()
                    .filter(|l| *l == "[redacted secret-looking content]")
                    .count(),
            );
        let size = clean.len();
        let in_pad = path.starts_with(&format!("{SCRATCHPAD}/"));
        let over = if in_pad
            && (pad_files + 1 > SCRATCHPAD_FILES || pad_bytes + size > SCRATCHPAD_BYTES)
        {
            Some("the scratchpad is over its cap (4 MiB, 1,000 files)")
        } else if files.len() + 1 > BUNDLE_FILES || total + size > BUNDLE_BYTES {
            Some("the bundle is over its cap (8 MiB, 2,000 files)")
        } else {
            None
        };
        if let Some(why) = over {
            left.push(json!({"path": path, "bytes": size, "why": why}));
            continue;
        }
        if in_pad {
            pad_files += 1;
            pad_bytes += size;
        }
        total += size;
        sent.push(json!({"path": path, "bytes": size}));
        files.push(crate::transfers::TransferFile {
            path,
            mode: 0o100644,
            content_b64: base64::engine::general_purpose::STANDARD.encode(clean.as_bytes()),
        });
    }
    if !send_transcript {
        left.push(json!({
            "path": format!("{CONVERSATION}, {TRANSCRIPT}/"),
            "why": "a session's whole log stays on its node unless the operator sends it with the move or fork",
        }));
    }
    // Bundles it was handed in turn stay where they are.
    if staged
        .path()
        .join(DIR)
        .read_dir()
        .is_ok_and(|mut d| d.nth(1).is_some())
    {
        left.push(json!({"path": "earlier handoffs", "why": "the bundles it was handed stay on its node"}));
    }
    let chain = lineage(store, old);
    let (root_prompt, later) = prompts(store, &chain);
    let later: Vec<Prompt> = later
        .iter()
        .skip(later.len().saturating_sub(PACKAGE_LATER_PROMPTS))
        .map(|p| leaving(p, LATER_PROMPT_CHARS))
        .collect();
    let item = Item::of(store, &old.id).map(|item| Item {
        body: redacted(&capped(&item.body, ITEM_BODY_CHARS)),
        title: capped(&item.title, 512),
        ..item
    });
    let root_id = chain.first().map_or(old.id.clone(), |s| s.id.clone());
    let manifest = json!({
        "old_id": old.id,
        "root_id": root_id,
        "kind": kind.as_str(),
        "harness": old.harness_id,
        "through_seq": built["through_seq"],
        "files": sent,
        "missing": built["missing"],
        "left_on_source": left,
        "sent_transcript": send_transcript,
        "sent_on_request": send_transcript,
        "redacted_lines": redactions,
    });
    Ok(crate::transfers::TransferHandoff {
        kind: kind.as_str().to_string(),
        root_session_id: root_id,
        continued_from: old.continued_from.clone(),
        forked_from: old.forked_from.clone(),
        tokens_used: old.tokens_used,
        started_by: old.started_by.clone(),
        root_prompt: root_prompt.map(|p| leaving(&p, ROOT_PROMPT_CHARS)),
        later,
        item,
        files,
        manifest,
        sent_transcript: send_transcript,
    })
}

/// Where a bundle that arrived in a transfer package waits for the session
/// it is for, by that session's workspace.
fn inbound_dir(workspace_id: &str) -> std::path::PathBuf {
    crate::config::Config::state_dir()
        .join("handoff-inbound")
        .join(workspace_id)
}

/// Keep a bundle that arrived from `source_id`'s node for the session that
/// will start on `workspace_id`: [`take_inbound`] writes it into that
/// session's scratch volume as a bundle built here would be.
pub fn stage_inbound(
    workspace_id: &str,
    source_id: &str,
    handoff: &crate::transfers::TransferHandoff,
) -> std::io::Result<()> {
    use base64::Engine;
    let dir = inbound_dir(workspace_id).join(source_id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    for file in &handoff.files {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&file.content_b64)
            .map_err(std::io::Error::other)?;
        let dest = dir.join(&file.path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(dest, bytes)?;
    }
    std::fs::write(
        dir.join(MANIFEST),
        serde_json::to_vec_pretty(&handoff.manifest).unwrap_or_default(),
    )
}

/// Write the bundles waiting for `workspace_id` into the new session's
/// scratch staging (`scratch`), under `handoff/<source-id>/`, and copy each
/// one's scratchpad into its own. Whether there were any.
pub fn take_inbound(workspace_id: &str, scratch: &Path) -> bool {
    let dir = inbound_dir(workspace_id);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return false;
    };
    let mut handed = false;
    for entry in entries.flatten() {
        let from = entry.path();
        if !from.is_dir() {
            continue;
        }
        let dest = scratch.join(DIR).join(entry.file_name());
        if let Err(error) = saved::copy_entry(&from, &dest) {
            tracing::warn!(%error, "an arrived handoff bundle was not written");
            continue;
        }
        let pad = from.join(SCRATCHPAD);
        if pad.is_dir() {
            if let Err(error) =
                crate::workspace::copy_tree(&pad, &scratch.join(saved::SCRATCHPAD), false)
            {
                tracing::warn!(%error, "an arrived scratchpad was not copied");
            }
        }
        handed = true;
    }
    let _ = std::fs::remove_dir_all(&dir);
    handed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewEvent;

    fn row(id: &str, from: Option<&str>) -> SessionRow {
        let mut s = crate::review::checks::tests::session_row(id, "/src/r");
        s.node_id = "n1".into();
        s.continued_from = from.map(str::to_string);
        s
    }

    #[test]
    fn a_continuation_takes_what_was_left_and_a_spent_session_needs_a_budget_named() {
        use crate::session::successor_budget;
        let mut old = row("a", None);
        old.budget_tokens = 0;
        assert_eq!(
            successor_budget(&old, None).unwrap(),
            0,
            "no budget stays none"
        );
        old.budget_tokens = 1000;
        old.tokens_used = 400;
        assert_eq!(successor_budget(&old, None).unwrap(), 600);
        assert_eq!(successor_budget(&old, Some(5000)).unwrap(), 5000);
        old.tokens_used = 1000;
        let err = successor_budget(&old, None).unwrap_err().to_string();
        assert!(err.contains("name a budget"), "{err}");
        assert_eq!(successor_budget(&old, Some(2000)).unwrap(), 2000);
    }

    fn prompted(store: &Store, session: &str, text: &str, origin: Option<&str>) {
        let mut payload = json!({ "text": text });
        if let Some(origin) = origin {
            payload["origin"] = json!(origin);
        }
        store
            .append_event(&NewEvent {
                session_id: session.into(),
                work_item_id: None,
                kind: ek::USER_PROMPT.into(),
                ref_id: None,
                payload,
                at_ms: crate::store::now_ms(),
                mono_ms: 0,
            })
            .unwrap();
    }

    fn two_hops() -> (Store, SessionRow) {
        let store = Store::open_in_memory().unwrap();
        store.ensure_peer_node("n1").unwrap();
        for (id, from) in [("a", None), ("b", Some("a")), ("c", Some("b"))] {
            store.insert_session(&row(id, from)).unwrap();
        }
        prompted(&store, "a", &"the task. ".repeat(1_000), None);
        prompted(&store, "a", "also: keep the API stable", None);
        prompted(&store, "a", "wake up: a check finished", Some("node"));
        prompted(&store, "b", "This session continues session a…", None);
        prompted(&store, "b", "use the v2 schema", Some("agent"));
        let old = store.get_session("c").unwrap().unwrap();
        (store, old)
    }

    #[test]
    fn a_two_hop_chain_quotes_the_roots_prompt_capped_and_the_later_ones() {
        let (store, old) = two_hops();
        let chain = lineage(&store, &old);
        assert_eq!(
            chain.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        let (root, later) = prompts(&store, &chain);
        let root = root.unwrap();
        assert_eq!(root.session, "a");
        let texts: Vec<_> = later.iter().map(|p| p.text.as_str()).collect();
        // The node's wake-up and the continuation's own handoff are left out.
        assert_eq!(texts, ["also: keep the API stable", "use the v2 schema"]);

        let ctx = Context {
            kind: Kind::Continue,
            old: old.clone(),
            root_id: "a".into(),
            root_prompt: Some(root),
            later,
            item: None,
            head: Some("fix/real".into()),
        };
        let prompt = ctx.prompt("This session continues session c, which was suspended.");
        assert!(prompt.starts_with("This session continues session c"));
        assert!(
            prompt.contains("[cut here: 2000 more characters]"),
            "{prompt}"
        );
        assert!(prompt.contains("> also: keep the API stable"));
        assert!(prompt.contains("Another agent:\n\n> use the v2 schema"));
        assert!(!prompt.contains("wake up"));
        assert!(prompt.contains("on branch `fix/real`"));
        assert!(prompt.contains("HEAD is on `fix/real` now"));
        assert!(prompt.contains("~/handoff/c/"));
        assert!(prompt.contains("brief.md"));
        assert!(!prompt.contains("inherit none"));
        assert!(!prompt.contains("working on task"));
    }

    #[test]
    fn a_linked_item_is_told_with_its_body() {
        let (_, old) = two_hops();
        let ctx = Context {
            kind: Kind::Continue,
            old: old.clone(),
            root_id: "a".into(),
            root_prompt: None,
            later: Vec::new(),
            item: Some(Item {
                id: "it-1".into(),
                title: "Fix the invoices".into(),
                state: "open".into(),
                body: "Totals are off by a cent.".into(),
                plan: Some("plan-invoices".into()),
            }),
            head: None,
        };
        let prompt = ctx.prompt("Why.");
        assert!(prompt
            .contains("working on task it-1 (Fix the invoices), open when tracon last kept tasks"));
        assert!(prompt.contains("> Totals are off by a cent."));
        // Its plan is in the brief and the orientation, not behind a tool.
        assert!(!prompt.contains("plan-invoices"));
        assert!(prompt.contains(&format!("on branch `{}`", old.branch)));
        assert!(!prompt.contains("HEAD is on"));
    }

    #[test]
    fn the_brief_has_prompts_and_messages_but_no_tool_output() {
        let (store, _) = two_hops();
        store
            .append_event(&NewEvent {
                session_id: "a".into(),
                work_item_id: None,
                kind: ek::MESSAGE.into(),
                ref_id: None,
                payload: json!({"text": "I will start with the schema."}),
                at_ms: crate::store::now_ms(),
                mono_ms: 0,
            })
            .unwrap();
        store
            .append_event(&NewEvent {
                session_id: "a".into(),
                work_item_id: None,
                kind: ek::TOOL_RESULT.into(),
                ref_id: Some("t1".into()),
                payload: json!({"output": "SECRET TOOL OUTPUT"}),
                at_ms: crate::store::now_ms(),
                mono_ms: 0,
            })
            .unwrap();
        let a = store.get_session("a").unwrap().unwrap();
        let brief = brief(&store, &a);
        assert!(brief.starts_with("# Brief of session a"));
        assert!(brief.contains("## Agent"));
        assert!(brief.contains("I will start with the schema."));
        assert!(brief.contains("also: keep the API stable"));
        assert!(!brief.contains("SECRET TOOL OUTPUT"));
    }

    /// A plan an older release kept as a document has no tool to read it by,
    /// so the brief carries its words.
    #[test]
    fn the_brief_has_the_plan_an_older_release_kept_as_a_document() {
        let (store, mut old) = two_hops();
        old.work_item_id = Some("it-1".into());
        store
            .conn()
            .execute(
                "UPDATE session SET work_item_id = 'it-1' WHERE id = ?1",
                [&old.id],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO work_item (id, channel, title, body, state, deps_json,
                                        phase_plan_slug, site, site_seq, hlc_ms, created_ms,
                                        updated_ms)
                 VALUES ('it-1', ?1, 'Invoices', '', 'open', '[]', 'plan-it-1', 'n1', 1, 1, 1, 1)",
                [&old.channel],
            )
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO document (id, channel, slug, kind, title, body, hash, site, site_seq,
                                       hlc_ms, created_ms, updated_ms)
                 VALUES ('d1', ?1, 'plan-it-1', 'plan', 'Plan', 'Round once, at the end.', 'h',
                         'n1', 1, 1, 1, 1)",
                [&old.channel],
            )
            .unwrap();
        let brief = brief(&store, &old);
        assert!(brief.contains("## The plan of its task"), "{brief}");
        assert!(brief.contains("Round once, at the end."), "{brief}");
    }

    #[tokio::test]
    async fn a_reclaimed_volume_still_hands_over_the_brief_and_says_what_is_missing() {
        let (store, old) = two_hops();
        let staged = tempfile::tempdir().unwrap();
        let backend = crate::runner::local::LocalBackend;
        let manifest = deliver(&store, &backend, None, Kind::Continue, &old, staged.path())
            .await
            .unwrap();
        let dir = staged.path().join(DIR).join("c");
        assert!(dir.join(BRIEF).is_file());
        assert!(dir.join(CONVERSATION).is_file());
        assert!(dir.join(MANIFEST).is_file());
        assert_eq!(manifest["root_id"], "a");
        assert_eq!(manifest["kind"], "continue");
        assert!(!manifest["missing"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_scratchpad_and_transcript_are_handed_over_and_the_pad_copied_forward() {
        let (store, mut old) = two_hops();
        old.id = format!("handoff-test-{}", uuid::Uuid::now_v7().simple());
        old.harness_session_id = Some("h-1".into());
        store.insert_session(&old).unwrap();
        let root = crate::config::Config::state_dir()
            .join("local-runtime")
            .join(crate::workspace::scratch_volume_name(&old.id));
        std::fs::create_dir_all(root.join("harness/run/sessions")).unwrap();
        std::fs::write(root.join("harness/run/sessions/h-1.jsonl"), "journal").unwrap();
        std::fs::create_dir_all(root.join("scratchpad")).unwrap();
        std::fs::write(root.join("scratchpad/notes.md"), "notes").unwrap();
        std::fs::create_dir_all(root.join("handoff/earlier")).unwrap();
        std::fs::write(root.join("handoff/earlier/brief.md"), "older").unwrap();

        let staged = tempfile::tempdir().unwrap();
        let backend = crate::runner::local::LocalBackend;
        let native = crate::adapter::native::NativeAdapter::new("1.0.0");
        deliver(
            &store,
            &backend,
            Some(&native),
            Kind::Continue,
            &old,
            staged.path(),
        )
        .await
        .unwrap();
        let dir = staged.path().join(DIR).join(&old.id);
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        assert_eq!(
            read(&dir.join("transcript/harness/run/sessions/h-1.jsonl")),
            "journal"
        );
        assert_eq!(read(&dir.join("scratchpad/notes.md")), "notes");
        assert_eq!(read(&staged.path().join("scratchpad/notes.md")), "notes");
        assert_eq!(
            read(&staged.path().join("handoff/earlier/brief.md")),
            "older"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// What leaves the node for a move: the brief and the scratchpad,
    /// redacted, with the whole log and transcript left on the source unless
    /// sent on request, and anything over the scratchpad's cap left too, each
    /// named in the manifest.
    #[tokio::test]
    async fn a_transfer_bundle_keeps_to_the_policy_and_says_what_it_left() {
        use base64::Engine;
        let (store, mut old) = two_hops();
        old.id = format!("transfer-test-{}", uuid::Uuid::now_v7().simple());
        old.harness_session_id = Some("h-1".into());
        store.insert_session(&old).unwrap();
        let root = crate::config::Config::state_dir()
            .join("local-runtime")
            .join(crate::workspace::scratch_volume_name(&old.id));
        std::fs::create_dir_all(root.join("harness/run/sessions")).unwrap();
        std::fs::write(root.join("harness/run/sessions/h-1.jsonl"), "journal").unwrap();
        std::fs::create_dir_all(root.join("scratchpad")).unwrap();
        std::fs::write(
            root.join("scratchpad/notes.md"),
            "tried the parser\napi_key=abc123\n",
        )
        .unwrap();
        std::fs::write(root.join("scratchpad/blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(
            root.join("scratchpad/huge.md"),
            "x".repeat(SCRATCHPAD_BYTES + 1),
        )
        .unwrap();
        let backend = crate::runner::local::LocalBackend;
        let native = crate::adapter::native::NativeAdapter::new("1.0.0");
        let decoded = |b: &crate::transfers::TransferHandoff, path: &str| {
            b.files.iter().find(|f| f.path == path).map(|f| {
                String::from_utf8(
                    base64::engine::general_purpose::STANDARD
                        .decode(&f.content_b64)
                        .unwrap(),
                )
                .unwrap()
            })
        };

        let kept = for_transfer(&store, &backend, Some(&native), Kind::Move, &old, false)
            .await
            .unwrap();
        assert_eq!(kept.kind, "move");
        assert_eq!(kept.root_session_id, "a");
        assert!(decoded(&kept, BRIEF).is_some());
        let notes = decoded(&kept, "scratchpad/notes.md").unwrap();
        assert!(notes.contains("tried the parser"), "{notes}");
        assert!(!notes.contains("abc123"), "{notes}");
        assert!(decoded(&kept, CONVERSATION).is_none());
        assert!(kept
            .files
            .iter()
            .all(|f| !f.path.starts_with("transcript/")));
        assert!(decoded(&kept, "scratchpad/huge.md").is_none());
        assert!(decoded(&kept, "scratchpad/blob.bin").is_none());
        let left = kept.manifest["left_on_source"].to_string();
        for named in ["conversation.md", "huge.md", "blob.bin"] {
            assert!(left.contains(named), "{named} not in {left}");
        }
        assert_eq!(kept.manifest["sent_transcript"], false);
        assert!(kept.manifest["redacted_lines"].as_u64().unwrap() >= 1);
        assert!(kept.root_prompt.as_ref().unwrap().text.chars().count() <= ROOT_PROMPT_CHARS + 64);

        let sent = for_transfer(&store, &backend, Some(&native), Kind::Fork, &old, true)
            .await
            .unwrap();
        assert!(decoded(&sent, CONVERSATION).is_some());
        assert_eq!(
            decoded(&sent, "transcript/harness/run/sessions/h-1.jsonl").as_deref(),
            Some("journal")
        );
        assert_eq!(sent.manifest["sent_transcript"], true);

        // Arrived on a receiver, it is written as a bundle built there
        // would be, its scratchpad copied forward.
        let workspace = format!("ws-{}", uuid::Uuid::now_v7().simple());
        stage_inbound(&workspace, &old.id, &kept).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        assert!(take_inbound(&workspace, scratch.path()));
        let dir = scratch.path().join(DIR).join(&old.id);
        assert!(dir.join(BRIEF).is_file());
        assert!(dir.join(MANIFEST).is_file());
        assert!(scratch.path().join("scratchpad/notes.md").is_file());
        assert!(!take_inbound(&workspace, scratch.path()), "taken once");
        let _ = std::fs::remove_dir_all(root);
    }
}
