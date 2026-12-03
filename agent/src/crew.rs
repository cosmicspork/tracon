//! A session's sub-agents that outlive one call: started in a batch, working
//! in the background, kept as idle once they return, parked after a while,
//! and started again by a message.
//!
//! The crew holds each sub-agent's conversation between its runs and the
//! messages waiting for every agent, the session's own included. It runs
//! nothing itself: a [`Launcher`] (the ACP server) starts each run on its own
//! task and reports each change of standing to the node. Each run asks the
//! node before every call, as the session does; nothing is allowed because
//! the caller is a child.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::conversation::{Block, Conversation, Message, Role};
use crate::wire::Usage;

/// The session's own agent, by name.
pub const ROOT: &str = "";
/// What a sub-agent calls the agent that started it.
pub const PARENT: &str = "parent";
/// The person at the node, as a sender.
pub const OPERATOR: &str = "operator";

/// How far sub-agents may go. Each is a setting of the agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How deep sub-agents may nest: 1 lets the session start them, and
    /// them none of their own.
    pub depth: u32,
    /// Sub-agents working at once; the rest wait for a free place.
    pub parallel: usize,
    /// Model requests one run may make before it is told to wrap up. At one
    /// and a half times this it is stopped, and what it has is returned.
    pub requests: u32,
    /// How long a sub-agent may sit idle before it is parked.
    pub park_after: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 1,
            parallel: 4,
            requests: 200,
            park_after: Duration::from_secs(7 * 60),
        }
    }
}

impl Limits {
    /// Past this a run is stopped.
    pub fn hard_requests(&self) -> u32 {
        self.requests + self.requests / 2
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting for a free place to work.
    Queued,
    Working,
    /// Returned, and kept with its conversation for a follow-up.
    Idle,
    /// Idle long enough to be set aside; a message starts it again.
    Parked,
    Failed,
    Stopped,
}

impl Status {
    /// As the node is told it: one waiting for a place is working, as far
    /// as anyone watching is concerned.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Queued | Status::Working => "working",
            Status::Idle => "idle",
            Status::Parked => "parked",
            Status::Failed => "failed",
            Status::Stopped => "stopped",
        }
    }

    fn running(self) -> bool {
        matches!(self, Status::Queued | Status::Working)
    }
}

/// A message waiting for an agent: from another agent, from the operator,
/// or a sub-agent's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Mail {
    pub from: String,
    pub text: String,
    /// A run's end: its result, or why there is none.
    pub result: Option<Ended>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    Returned(String),
    /// Stopped at its request budget: what it last said.
    Budget(String),
    Failed(String),
    Stopped,
}

impl Ended {
    pub fn is_error(&self) -> bool {
        !matches!(self, Ended::Returned(_))
    }

    pub fn text(&self) -> String {
        match self {
            Ended::Returned(v) => v.clone(),
            Ended::Budget(said) => format!(
                "stopped at one and a half times its request budget without returning; it last \
                 said: {said}"
            ),
            Ended::Failed(why) => why.clone(),
            Ended::Stopped => "stopped before it returned".into(),
        }
    }
}

impl Mail {
    /// As the recipient's model reads it.
    pub fn block(&self) -> Block {
        let from = if self.from == ROOT {
            "the agent that started you".to_string()
        } else if self.from == OPERATOR {
            "the operator".to_string()
        } else {
            format!("`{}`", self.from)
        };
        Block::Text(match &self.result {
            Some(Ended::Returned(v)) => format!("[result from {from}] {v}"),
            Some(e) => format!("[{from} ended without a result] {}", e.text()),
            None => format!("[message from {from}] {}", self.text),
        })
    }
}

/// One sub-agent.
#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub agent_type: String,
    pub model: String,
    /// Its model's context window, when known.
    pub window: Option<u64>,
    /// The call that started it.
    pub call: String,
    /// What its calls are made under: `<call>/<name>`.
    pub key: String,
    /// The agent that started it: [`ROOT`] or another member's name.
    pub parent: String,
    pub depth: u32,
    pub schema: Value,
    pub status: Status,
    /// Its conversation, held here between runs and taken while it works.
    pub conv: Option<Conversation>,
    pub requests: u32,
    pub usage: Usage,
    pub last_activity: Option<String>,
    pub cancel: CancellationToken,
    pub idle_since: Option<Instant>,
}

/// A sub-agent as the node is told of it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Standing {
    pub id: String,
    pub name: String,
    pub agent_type: String,
    pub model: String,
    /// The call that started it.
    pub parent_call: String,
    pub status: &'static str,
    pub last_activity: Option<String>,
    pub usage: Usage,
    pub requests: u32,
}

impl Member {
    pub fn standing(&self) -> Standing {
        Standing {
            id: self.key.clone(),
            name: self.name.clone(),
            agent_type: self.agent_type.clone(),
            model: self.model.clone(),
            parent_call: self.call.clone(),
            status: self.status.as_str(),
            last_activity: self.last_activity.clone(),
            usage: self.usage.clone(),
            requests: self.requests,
        }
    }
}

/// A member kept in the journal when it goes idle, so a reloaded session
/// still has it, parked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Saved {
    pub name: String,
    pub agent_type: String,
    pub model: String,
    #[serde(default)]
    pub window: Option<u64>,
    pub call: String,
    pub parent: String,
    pub depth: u32,
    pub schema: Value,
    pub system: String,
    pub messages: Vec<Message>,
}

/// What a run starts from.
pub struct Run {
    pub name: String,
    pub key: String,
    pub model: String,
    pub window: Option<u64>,
    pub depth: u32,
    pub schema: Value,
    pub conv: Conversation,
    pub cancel: CancellationToken,
}

/// Starts runs and tells the node how the crew stands; the ACP server.
pub trait Launcher: Send + Sync {
    /// Runs `name` on a task of its own: [`Crew::take_run`], the loop, then
    /// [`Crew::finish_run`].
    fn launch(&self, name: String);
    fn report(&self, standing: &Standing);
    /// A message between agents, or from the operator.
    fn message(&self, from: &str, to: &str, text: &str);
}

/// A new member's particulars.
pub struct NewMember {
    pub name: String,
    pub agent_type: String,
    pub model: String,
    pub window: Option<u64>,
    pub call: String,
    pub parent: String,
    pub depth: u32,
    pub schema: Value,
    pub conv: Conversation,
}

#[derive(Default)]
struct Inner {
    members: Vec<Member>,
    inboxes: HashMap<String, Vec<Mail>>,
    /// Usage of runs that ended, not yet counted in a turn of the session's.
    usage: Usage,
}

pub struct Crew {
    pub limits: Limits,
    inner: Mutex<Inner>,
    changed: Notify,
    launcher: OnceLock<Box<dyn Launcher>>,
}

impl Crew {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            inner: Mutex::new(Inner::default()),
            changed: Notify::new(),
            launcher: OnceLock::new(),
        }
    }

    pub fn set_launcher(&self, launcher: Box<dyn Launcher>) {
        let _ = self.launcher.set(launcher);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn report(&self, standing: Standing) {
        if let Some(l) = self.launcher.get() {
            l.report(&standing);
        }
        self.changed.notify_waiters();
    }

    /// Adds a member under a name of its own: `name`, or `name-2` and on
    /// when that is taken. Returns the name it got.
    pub fn add(&self, new: NewMember) -> String {
        let mut inner = self.lock();
        let base = slug(&new.name);
        let mut name = base.clone();
        let mut n = 2;
        while name == PARENT || name == OPERATOR || inner.members.iter().any(|m| m.name == name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        let key = format!("{}/{name}", new.call);
        inner.members.push(Member {
            name: name.clone(),
            agent_type: new.agent_type,
            model: new.model,
            window: new.window,
            call: new.call,
            key,
            parent: new.parent,
            depth: new.depth,
            schema: new.schema,
            status: Status::Queued,
            conv: Some(new.conv),
            requests: 0,
            usage: Usage::default(),
            last_activity: None,
            cancel: CancellationToken::new(),
            idle_since: None,
        });
        name
    }

    /// Starts `name` if a place is free, or leaves it queued for the next.
    pub fn start(&self, name: &str) {
        let launch = {
            let mut inner = self.lock();
            let working = inner
                .members
                .iter()
                .filter(|m| m.status == Status::Working)
                .count();
            let Some(m) = inner.members.iter_mut().find(|m| m.name == name) else {
                return;
            };
            if m.status == Status::Working {
                return;
            }
            if m.cancel.is_cancelled() {
                m.cancel = CancellationToken::new();
            }
            m.idle_since = None;
            if working < self.limits.parallel {
                m.status = Status::Working;
                m.last_activity = None;
                Some(m.standing())
            } else {
                m.status = Status::Queued;
                m.last_activity = Some("waiting for a free place".into());
                self.report(m.standing());
                None
            }
        };
        if let Some(standing) = launch {
            self.report(standing);
            if let Some(l) = self.launcher.get() {
                l.launch(name.to_string());
            }
        }
    }

    /// The run `name` is to make: its conversation, with what is waiting
    /// for it added. `None` when it is not to work.
    pub fn take_run(&self, name: &str) -> Option<Run> {
        let mut inner = self.lock();
        let mail = inner.inboxes.remove(name).unwrap_or_default();
        let m = inner.members.iter_mut().find(|m| m.name == name)?;
        if m.status != Status::Working {
            return None;
        }
        let mut conv = m.conv.take()?;
        if !mail.is_empty() {
            conv.push(Role::User, mail.iter().map(Mail::block).collect());
        }
        Some(Run {
            name: m.name.clone(),
            key: m.key.clone(),
            model: m.model.clone(),
            window: m.window,
            depth: m.depth,
            schema: m.schema.clone(),
            conv,
            cancel: m.cancel.clone(),
        })
    }

    /// A run is over: its conversation is kept, its parent is told how it
    /// ended, and the next waiting member gets its place. Returns what the
    /// journal keeps of it, when it is idle.
    pub fn finish_run(&self, name: &str, conv: Conversation, ended: Ended) -> Option<Saved> {
        let (standing, saved, again, next) = {
            let mut inner = self.lock();
            let i = inner.members.iter().position(|m| m.name == name)?;
            let m = &mut inner.members[i];
            m.status = match &ended {
                Ended::Returned(_) => Status::Idle,
                Ended::Failed(_) => Status::Failed,
                Ended::Budget(_) | Ended::Stopped => Status::Stopped,
            };
            m.idle_since = Some(Instant::now());
            let saved = (m.status == Status::Idle).then(|| Saved {
                name: m.name.clone(),
                agent_type: m.agent_type.clone(),
                model: m.model.clone(),
                window: m.window,
                call: m.call.clone(),
                parent: m.parent.clone(),
                depth: m.depth,
                schema: m.schema.clone(),
                system: conv.system.clone(),
                messages: conv.messages.clone(),
            });
            m.conv = Some(conv);
            let parent = m.parent.clone();
            let standing = m.standing();
            inner.inboxes.entry(parent).or_default().push(Mail {
                from: name.to_string(),
                text: String::new(),
                result: Some(ended),
            });
            // A message that came as it ended starts it again.
            let again = inner.inboxes.get(name).is_some_and(|b| !b.is_empty())
                && inner.members[i].status == Status::Idle;
            let next = inner
                .members
                .iter()
                .find(|m| m.status == Status::Queued)
                .map(|m| m.name.clone());
            (standing, saved, again, next)
        };
        self.report(standing);
        if again {
            self.start(name);
        }
        if let Some(next) = next {
            self.start(&next);
        }
        saved
    }

    /// Who `to` is, from `from`'s side: `parent`, or a member's name.
    fn resolve(&self, from: &str, to: &str) -> Result<String, String> {
        let inner = self.lock();
        let to = to.trim();
        if to == PARENT || to.is_empty() {
            if from == ROOT {
                return Err("the session's own agent has no parent to message".into());
            }
            return Ok(inner
                .members
                .iter()
                .find(|m| m.name == from)
                .map(|m| m.parent.clone())
                .unwrap_or_default());
        }
        if inner.members.iter().any(|m| m.name == to) {
            return Ok(to.to_string());
        }
        let names: Vec<&str> = inner.members.iter().map(|m| m.name.as_str()).collect();
        Err(format!(
            "there is no sub-agent `{to}`; these are: {}",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        ))
    }

    /// Sends `text` from `from` to `to`. A working recipient reads it with
    /// its next tool result; an idle, parked or stopped one is started again.
    pub fn send(&self, from: &str, to: &str, text: &str) -> Result<String, String> {
        if text.trim().is_empty() {
            return Err("the message is empty".into());
        }
        let to = self.resolve(from, to)?;
        if to == from {
            return Err("an agent cannot message itself".into());
        }
        let revive = {
            let mut inner = self.lock();
            inner.inboxes.entry(to.clone()).or_default().push(Mail {
                from: from.to_string(),
                text: text.to_string(),
                result: None,
            });
            inner
                .members
                .iter()
                .find(|m| m.name == to)
                .is_some_and(|m| !m.status.running())
        };
        if let Some(l) = self.launcher.get() {
            l.message(from, &to, text);
        }
        self.changed.notify_waiters();
        if revive {
            self.start(&to);
        }
        Ok(to)
    }

    /// Everything waiting for `name`, taken.
    pub fn drain(&self, name: &str) -> Vec<Mail> {
        self.lock().inboxes.remove(name).unwrap_or_default()
    }

    /// Whether anything is waiting for `name`.
    pub fn has_mail(&self, name: &str) -> bool {
        self.lock().inboxes.get(name).is_some_and(|b| !b.is_empty())
    }

    /// `parent`'s sub-agents still working or waiting to.
    pub fn running_children(&self, parent: &str) -> Vec<String> {
        self.lock()
            .members
            .iter()
            .filter(|m| m.parent == parent && m.status.running())
            .map(|m| m.name.clone())
            .collect()
    }

    /// Waits until something arrives for `name`, or none of its sub-agents
    /// is working any more. False when cancelled.
    pub async fn wait_for_mail(&self, name: &str, cancel: &CancellationToken) -> bool {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.has_mail(name) || self.running_children(name).is_empty() {
                return true;
            }
            tokio::select! {
                _ = notified => {}
                _ = cancel.cancelled() => return false,
            }
        }
    }

    /// Waits until `names` (every working sub-agent of `parent`'s when
    /// empty), or with `any` the first of them, are no longer working, and
    /// takes their results from `parent`'s messages. `None` when cancelled.
    pub async fn wait(
        &self,
        parent: &str,
        names: &[String],
        any: bool,
        cancel: &CancellationToken,
    ) -> Option<Vec<(String, &'static str, Option<Ended>)>> {
        let names: Vec<String> = if names.is_empty() {
            let mut all = self.running_children(parent);
            // Those already done, with a result not yet read, count too.
            for mail in self.lock().inboxes.get(parent).into_iter().flatten() {
                if mail.result.is_some() && !all.contains(&mail.from) {
                    all.push(mail.from.clone());
                }
            }
            all
        } else {
            names.to_vec()
        };
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let running = {
                let inner = self.lock();
                names
                    .iter()
                    .filter(|n| {
                        inner
                            .members
                            .iter()
                            .any(|m| &m.name == *n && m.status.running())
                    })
                    .count()
            };
            if running == 0 || (any && running < names.len()) {
                let mut inner = self.lock();
                let mut out = Vec::new();
                let inbox = inner.inboxes.entry(parent.to_string()).or_default();
                let mut kept = Vec::new();
                let mut results: HashMap<String, Ended> = HashMap::new();
                for mail in inbox.drain(..) {
                    match &mail.result {
                        Some(r) if names.contains(&mail.from) => {
                            results.insert(mail.from.clone(), r.clone());
                        }
                        _ => kept.push(mail),
                    }
                }
                *inbox = kept;
                for n in &names {
                    let status = inner
                        .members
                        .iter()
                        .find(|m| &m.name == n)
                        .map(|m| m.status.as_str())
                        .unwrap_or("unknown");
                    out.push((n.clone(), status, results.remove(n)));
                }
                return Some(out);
            }
            tokio::select! {
                _ = notified => {}
                _ = cancel.cancelled() => return None,
            }
        }
    }

    /// Stops `name`: a working one at its next step, a waiting one at once.
    pub fn stop(&self, name: &str) -> Result<(), String> {
        let standing = {
            let mut inner = self.lock();
            let Some(m) = inner.members.iter_mut().find(|m| m.name == name) else {
                return Err(format!("there is no sub-agent `{name}`"));
            };
            m.cancel.cancel();
            if m.status == Status::Queued {
                m.status = Status::Stopped;
                Some(m.standing())
            } else {
                None
            }
        };
        if let Some(s) = standing {
            self.report(s);
        }
        Ok(())
    }

    /// Stops every member: the session's turn was cancelled or it closed.
    pub fn stop_all(&self) {
        let names: Vec<String> = self
            .lock()
            .members
            .iter()
            .filter(|m| m.status.running())
            .map(|m| m.name.clone())
            .collect();
        for n in names {
            let _ = self.stop(&n);
        }
    }

    /// Parks `name` if it has been idle since before `park_after` ago.
    pub fn park_if_idle(&self, name: &str) {
        let standing = {
            let mut inner = self.lock();
            let Some(m) = inner.members.iter_mut().find(|m| m.name == name) else {
                return;
            };
            if m.status != Status::Idle
                || m.idle_since
                    .is_none_or(|t| t.elapsed() < self.limits.park_after)
            {
                return;
            }
            m.status = Status::Parked;
            m.standing()
        };
        self.report(standing);
    }

    /// What `name` last called, told to the node.
    pub fn activity(&self, name: &str, tool: &str) {
        let standing = {
            let mut inner = self.lock();
            let Some(m) = inner.members.iter_mut().find(|m| m.name == name) else {
                return;
            };
            m.last_activity = Some(tool.to_string());
            m.standing()
        };
        self.report(standing);
    }

    /// A model request of `name`'s, counted and told to the node.
    pub fn request(&self, name: &str, usage: &Usage) {
        let standing = {
            let mut inner = self.lock();
            let Some(m) = inner.members.iter_mut().find(|m| m.name == name) else {
                return;
            };
            m.requests += 1;
            m.usage.input += usage.input;
            m.usage.output += usage.output;
            m.usage.cache_read += usage.cache_read;
            m.standing()
        };
        self.report(standing);
    }

    /// Usage of runs since the last call, for the session's turn to count.
    pub fn add_usage(&self, usage: &Usage) {
        let mut inner = self.lock();
        inner.usage.input += usage.input;
        inner.usage.output += usage.output;
        inner.usage.cache_read += usage.cache_read;
    }

    pub fn take_usage(&self) -> Usage {
        std::mem::take(&mut self.lock().usage)
    }

    pub fn member(&self, name: &str) -> Option<Member> {
        self.lock().members.iter().find(|m| m.name == name).cloned()
    }

    pub fn members(&self) -> Vec<Member> {
        self.lock().members.clone()
    }

    /// The member whose calls are made under `key`, or whose name it is.
    pub fn by_key(&self, key: &str) -> Option<String> {
        self.lock()
            .members
            .iter()
            .find(|m| m.key == key || m.name == key)
            .map(|m| m.name.clone())
    }

    /// Members carried on from the journal, parked.
    pub fn restore(&self, saved: Vec<Saved>) {
        let mut inner = self.lock();
        for s in saved {
            let mut conv = Conversation::new(s.system);
            conv.messages = s.messages;
            let key = format!("{}/{}", s.call, s.name);
            inner.members.retain(|m| m.name != s.name);
            inner.members.push(Member {
                name: s.name,
                agent_type: s.agent_type,
                model: s.model,
                window: s.window,
                call: s.call,
                key,
                parent: s.parent,
                depth: s.depth,
                schema: s.schema,
                status: Status::Parked,
                conv: Some(conv),
                requests: 0,
                usage: Usage::default(),
                last_activity: None,
                cancel: CancellationToken::new(),
                idle_since: None,
            });
        }
    }
}

/// A name a model can write back: lower case, digits and dashes.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "agent".into()
    } else {
        out
    }
}

/// What a sub-agent last said in words, for a run stopped before it
/// returned.
pub fn last_said(conv: &Conversation) -> String {
    conv.messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| m.blocks.iter())
        .find_map(|b| match b {
            Block::Text(t) if !t.trim().is_empty() => Some(t.trim().to_string()),
            _ => None,
        })
        .unwrap_or_else(|| "nothing".into())
}

/// Answers the calls of the conversation's last response that have no
/// result, so it can be carried on: a run that returns leaves its `finish`,
/// and any call after it, open.
pub fn close_open_calls(conv: &mut Conversation) {
    let Some(last) = conv.messages.last() else {
        return;
    };
    if last.role != Role::Assistant {
        return;
    }
    let results: Vec<Block> = last
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::ToolUse { id, name, .. } => Some(Block::ToolResult {
                id: id.clone(),
                content: if name == crate::subagent::FINISH {
                    "returned".into()
                } else {
                    "not run: the result was returned first".into()
                },
                is_error: name != crate::subagent::FINISH,
            }),
            _ => None,
        })
        .collect();
    if !results.is_empty() {
        conv.push(Role::User, results);
    }
}

/// How the crew stands, for `wait`'s answer and the model's reading.
pub fn waited(results: &[(String, &'static str, Option<Ended>)]) -> Value {
    Value::Array(
        results
            .iter()
            .map(|(name, status, ended)| match ended {
                Some(Ended::Returned(v)) => json!({
                    "name": name,
                    "status": status,
                    "result": serde_json::from_str::<Value>(v).unwrap_or(Value::String(v.clone())),
                }),
                Some(e) => json!({"name": name, "status": status, "error": e.text()}),
                None => json!({"name": name, "status": status}),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Default)]
    struct Seen {
        launched: Mutex<Vec<String>>,
        reports: Mutex<Vec<(String, &'static str)>>,
        messages: Mutex<Vec<(String, String)>>,
    }

    struct Watch(Arc<Seen>);

    impl Launcher for Watch {
        fn launch(&self, name: String) {
            self.0.launched.lock().unwrap().push(name);
        }
        fn report(&self, s: &Standing) {
            self.0
                .reports
                .lock()
                .unwrap()
                .push((s.name.clone(), s.status));
        }
        fn message(&self, from: &str, to: &str, _text: &str) {
            self.0
                .messages
                .lock()
                .unwrap()
                .push((from.into(), to.into()));
        }
    }

    fn crew(parallel: usize) -> (Crew, Arc<Seen>) {
        let crew = Crew::new(Limits {
            parallel,
            ..Limits::default()
        });
        let seen = Arc::new(Seen::default());
        crew.set_launcher(Box::new(Watch(seen.clone())));
        (crew, seen)
    }

    fn member(name: &str, parent: &str) -> NewMember {
        NewMember {
            name: name.into(),
            agent_type: "explore".into(),
            model: "m".into(),
            window: None,
            call: "c1".into(),
            parent: parent.into(),
            depth: 1,
            schema: json!({"type": "object"}),
            conv: Conversation::new("sys"),
        }
    }

    #[test]
    fn names_are_its_own_and_places_are_shared() {
        let (crew, seen) = crew(1);
        let a = crew.add(member("Find the Ledger!", ROOT));
        let b = crew.add(member("find the ledger", ROOT));
        let p = crew.add(member("parent", ROOT));
        assert_eq!(
            (a.as_str(), b.as_str(), p.as_str()),
            ("find-the-ledger", "find-the-ledger-2", "parent-2")
        );
        crew.start(&a);
        crew.start(&b);
        assert_eq!(*seen.launched.lock().unwrap(), vec![a.clone()]);
        assert_eq!(crew.member(&b).unwrap().status, Status::Queued);
        // The first's end gives the second its place, and the parent its
        // result.
        let run = crew.take_run(&a).unwrap();
        assert_eq!(run.key, "c1/find-the-ledger");
        crew.finish_run(&a, run.conv, Ended::Returned("{\"summary\":\"x\"}".into()));
        assert_eq!(crew.member(&a).unwrap().status, Status::Idle);
        assert_eq!(*seen.launched.lock().unwrap(), vec![a.clone(), b.clone()]);
        let mail = crew.drain(ROOT);
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0].from, a);
    }

    #[test]
    fn a_message_reaches_its_parent_a_sibling_and_wakes_an_idle_one() {
        let (crew, seen) = crew(4);
        let a = crew.add(member("a", ROOT));
        let b = crew.add(member("b", ROOT));
        crew.start(&a);
        crew.start(&b);
        let run = crew.take_run(&b).unwrap();
        crew.finish_run(&b, run.conv, Ended::Returned("{}".into()));
        crew.drain(ROOT);
        assert_eq!(crew.send(&a, PARENT, "halfway").unwrap(), ROOT);
        assert_eq!(
            crew.drain(ROOT)[0].block(),
            Block::Text("[message from `a`] halfway".into())
        );
        // To an idle sibling: it starts again, with the message first.
        crew.send(&a, &b, "check the tests too").unwrap();
        assert_eq!(seen.launched.lock().unwrap().last().unwrap(), &b);
        let run = crew.take_run(&b).unwrap();
        assert_eq!(
            run.conv.messages.last().unwrap().blocks,
            vec![Block::Text("[message from `a`] check the tests too".into())]
        );
        assert!(crew
            .send(&a, "nobody", "hi")
            .unwrap_err()
            .contains("these are: a, b"));
        assert!(crew.send(ROOT, PARENT, "hi").is_err());
        assert_eq!(seen.messages.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn wait_takes_the_results_it_waited_for() {
        let (crew, _) = crew(4);
        let crew = Arc::new(crew);
        let a = crew.add(member("a", ROOT));
        let b = crew.add(member("b", ROOT));
        crew.start(&a);
        crew.start(&b);
        let cancel = CancellationToken::new();
        let waiting = {
            let crew = crew.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move { crew.wait(ROOT, &[], true, &cancel).await })
        };
        tokio::task::yield_now().await;
        let run = crew.take_run(&a).unwrap();
        crew.finish_run(&a, run.conv, Ended::Returned("{\"n\":1}".into()));
        let got = waiting.await.unwrap().unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "a");
        assert_eq!(got[0].2, Some(Ended::Returned("{\"n\":1}".into())));
        assert_eq!(got[1], ("b".to_string(), "working", None));
        // Taken: not delivered again as a message.
        assert!(crew.drain(ROOT).is_empty());
    }

    #[test]
    fn an_idle_one_is_parked_after_its_time_and_a_stop_ends_a_waiting_one() {
        let (crew, _) = crew(1);
        let crew = Crew {
            limits: Limits {
                park_after: Duration::ZERO,
                parallel: 1,
                ..Limits::default()
            },
            ..crew
        };
        let a = crew.add(member("a", ROOT));
        let b = crew.add(member("b", ROOT));
        crew.start(&a);
        crew.start(&b);
        crew.stop(&b).unwrap();
        assert_eq!(crew.member(&b).unwrap().status, Status::Stopped);
        let run = crew.take_run(&a).unwrap();
        let saved = crew.finish_run(&a, run.conv, Ended::Returned("{}".into()));
        assert_eq!(saved.unwrap().name, "a");
        crew.park_if_idle(&a);
        assert_eq!(crew.member(&a).unwrap().status, Status::Parked);
    }

    #[test]
    fn a_returned_run_is_closed_so_it_can_be_carried_on() {
        let mut conv = Conversation::new("s");
        conv.push(
            Role::Assistant,
            vec![Block::ToolUse {
                id: "f".into(),
                name: crate::subagent::FINISH.into(),
                input: json!({}),
            }],
        );
        close_open_calls(&mut conv);
        assert_eq!(
            conv.messages.last().unwrap().blocks,
            vec![Block::ToolResult {
                id: "f".into(),
                content: "returned".into(),
                is_error: false
            }]
        );
    }
}
