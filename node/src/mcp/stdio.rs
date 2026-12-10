//! `[[mcp_server]]` entries with a `command`: MCP servers the node starts
//! itself and speaks to over stdio.
//!
//! One process per server and channel, since a credential is bound per
//! channel: started on the first request, stopped after the entry's
//! `idle_timeout_secs`, and started again on the next request after it
//! exits. A start that fails backs off, and the reason (with the tail of
//! what it wrote to stderr) is the server's status.
//!
//! The process gets an environment as a provider CLI's run does
//! (`provider_cli`): cleared, a `PATH` the path guard trusts, `LANG`, its own
//! private directory as `HOME`, `TMPDIR` and working directory (deleted when
//! it stops), and the credential's fields. When the channel's binding for
//! that credential changes or is revoked, the process is stopped, since its
//! environment holds the old value; the next request starts it again with the
//! binding as it is then, or is refused.
//!
//! The transport is newline-delimited JSON-RPC (MCP's stdio transport),
//! requests multiplexed over the one process by id. A line that is not a
//! JSON-RPC message ends the process. A request from the server (sampling,
//! roots, elicitation) is answered method-not-found; a
//! `notifications/tools/list_changed` marks the server's listing stale, and
//! other notifications are ignored. A request past its timeout is cancelled
//! with `notifications/cancelled`.
//!
//! What the process writes to stderr is kept in a bounded ring, the
//! credential's values replaced when it is shown, and never returned to an
//! agent.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use super::upstream::{Failure, METHOD_NOT_FOUND};
use crate::config::McpServer;

/// The revision the node offers a stdio server.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// How long `initialize` may take.
pub const START_WITHIN: Duration = Duration::from_secs(30);
/// How much of stderr is kept.
pub const STDERR_MAX: usize = 64 * 1024;
/// The longest line read from stdout.
const MAX_LINE: usize = 8 << 20;
/// How often idle processes and changed bindings are looked for.
const REAP_EVERY: Duration = Duration::from_secs(2);
/// The longest a failed start backs off.
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// What the node sets itself, which a credential field does not replace.
const NODE_SET: &[&str] = &["PATH", "HOME", "TMPDIR", "LANG"];

/// The credential a process is lent, and how to read it again: `check`
/// answers the channel's binding as it is now.
pub struct Lend {
    pub env: BTreeMap<String, String>,
    pub check: Arc<dyn Fn() -> Result<BTreeMap<String, String>, String> + Send + Sync>,
}

/// A digest of an environment: a changed value is a different binding.
fn env_print(env: &BTreeMap<String, String>) -> String {
    let mut hash = Sha256::new();
    for (key, value) in env {
        hash.update(key.as_bytes());
        hash.update([0]);
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    hex::encode(hash.finalize())
}

/// What makes a process the entry's: a changed command or argument is a
/// different server.
fn entry_print(server: &McpServer) -> String {
    let mut parts = vec![server.command.clone()];
    parts.extend(server.args.iter().cloned());
    parts.push(server.credential.clone().unwrap_or_default());
    parts.join("\u{1f}")
}

/// The last [`STDERR_MAX`] bytes a process wrote to stderr.
#[derive(Default)]
struct Ring {
    bytes: VecDeque<u8>,
    cut: bool,
}

impl Ring {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk);
        while self.bytes.len() > STDERR_MAX {
            self.bytes.pop_front();
            self.cut = true;
        }
    }

    /// As text, `secrets` replaced. A ring that lost its start drops its
    /// first, partial, line, which could hold the end of a value.
    fn shown(&self, secrets: &[String]) -> String {
        let bytes: Vec<u8> = self.bytes.iter().copied().collect();
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if self.cut {
            text = match text.split_once('\n') {
                Some((_, rest)) => rest.to_string(),
                None => String::new(),
            };
        }
        redact(&text, secrets)
    }
}

/// `text` with every one of `secrets` replaced, longest first.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut secrets: Vec<&String> = secrets.iter().filter(|s| s.len() >= 4).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for secret in secrets {
        out = out.replace(secret.as_str(), super::provider_cli::REDACTED);
    }
    out
}

/// The last `max` bytes of `text`, from a line's start where there is one.
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.trim_end().to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let rest = &text[start..];
    rest.split_once('\n')
        .map_or(rest, |(_, after)| after)
        .trim_end()
        .to_string()
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, Failure>>>;

/// One running server process.
struct Proc {
    server: String,
    channel: String,
    entry: String,
    env: String,
    secrets: Vec<String>,
    idle: Duration,
    check: Arc<dyn Fn() -> Result<BTreeMap<String, String>, String> + Send + Sync>,
    stdin: tokio::sync::Mutex<tokio::process::ChildStdin>,
    pending: parking_lot::Mutex<Pending>,
    stderr: parking_lot::Mutex<Ring>,
    /// Set once stderr reached its end.
    stderr_done: tokio::sync::watch::Sender<bool>,
    /// Why it ended, once it has.
    ended: parking_lot::Mutex<Option<String>>,
    used: parking_lot::Mutex<Instant>,
    child: parking_lot::Mutex<Option<tokio::process::Child>>,
    /// Its `HOME`, removed with it.
    _home: tempfile::TempDir,
}

impl Proc {
    fn label(&self) -> String {
        format!("MCP server {}", self.server)
    }

    fn alive(&self) -> bool {
        self.ended.lock().is_none()
    }

    fn stderr_tail(&self) -> String {
        tail(&self.stderr.lock().shown(&self.secrets), 2048)
    }

    /// What it wrote to stderr once it has stopped writing (it ended), or
    /// after a second, whichever comes first.
    async fn last_words(&self) -> String {
        let mut done = self.stderr_done.subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(1), done.wait_for(|d| *d)).await;
        self.stderr_tail()
    }

    /// End it, saying why: every request still waiting fails.
    fn end(&self, why: String) {
        {
            let mut ended = self.ended.lock();
            if ended.is_some() {
                return;
            }
            *ended = Some(why.clone());
        }
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.start_kill();
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        for (_, waiting) in self.pending.lock().drain() {
            let _ = waiting.send(Err(Failure::Unknown(why.clone())));
        }
    }

    async fn send(&self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&line).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())
    }

    /// One request, waiting up to `timeout`; one that does not answer in
    /// time is cancelled.
    async fn request(
        &self,
        id: u64,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, Failure> {
        if let Some(why) = self.ended.lock().clone() {
            return Err(Failure::Unreachable(why));
        }
        *self.used.lock() = Instant::now();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(error) = self.send(&message).await {
            self.pending.lock().remove(&id);
            return Err(Failure::Unreachable(format!(
                "could not write to the process: {error}"
            )));
        }
        let answer = tokio::time::timeout(timeout, rx).await;
        *self.used.lock() = Instant::now();
        match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(Failure::Unknown("the process ended".into())),
            Err(_) => {
                self.pending.lock().remove(&id);
                let _ = self
                    .send(&json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/cancelled",
                        "params": { "requestId": id, "reason": "timed out" },
                    }))
                    .await;
                Err(Failure::Unknown(format!(
                    "no answer within {}s",
                    timeout.as_secs()
                )))
            }
        }
    }
}

/// Backing off a server whose start failed.
struct Backoff {
    failures: u32,
    until: Instant,
}

/// Every stdio server process the node runs.
#[derive(Default)]
pub struct Pool {
    procs: parking_lot::Mutex<HashMap<(String, String), Arc<Proc>>>,
    starting: tokio::sync::Mutex<()>,
    backoff: parking_lot::Mutex<HashMap<(String, String), Backoff>>,
    /// Servers that said their tool list changed.
    changed: parking_lot::Mutex<HashSet<String>>,
    /// Each server's last start failure or exit, with its stderr's tail.
    last: parking_lot::Mutex<HashMap<String, String>>,
    reaping: std::sync::OnceLock<()>,
    next_id: AtomicU64,
    /// How long `initialize` may take, when not [`START_WITHIN`]: a test's.
    start_within: Option<Duration>,
}

impl Pool {
    /// One `method` request to `server`'s process for `channel`, starting it
    /// first when none runs (or the one that runs was lent another binding).
    pub async fn request(
        self: &Arc<Self>,
        server: &McpServer,
        channel: &str,
        lend: Lend,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, Failure> {
        let proc = self.process(server, channel, lend).await?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        proc.request(id, method, params, timeout).await
    }

    async fn process(
        self: &Arc<Self>,
        server: &McpServer,
        channel: &str,
        lend: Lend,
    ) -> Result<Arc<Proc>, Failure> {
        let key = (server.name.clone(), channel.to_string());
        let entry = entry_print(server);
        let env = env_print(&lend.env);
        let _one = self.starting.lock().await;
        if let Some(proc) = self.procs.lock().get(&key).cloned() {
            if proc.alive() && proc.entry == entry && proc.env == env {
                return Ok(proc);
            }
            proc.end("the entry or its credential's binding changed".into());
        }
        self.procs.lock().remove(&key);
        if let Some(backoff) = self.backoff.lock().get(&key) {
            if backoff.until > Instant::now() {
                let last = self
                    .last
                    .lock()
                    .get(&server.name)
                    .cloned()
                    .unwrap_or_default();
                return Err(Failure::Unreachable(format!(
                    "it failed to start and is tried again in {}s: {last}",
                    backoff
                        .until
                        .saturating_duration_since(Instant::now())
                        .as_secs()
                        + 1
                )));
            }
        }
        match self.start(server, channel, lend, entry, env).await {
            Ok(proc) => {
                self.backoff.lock().remove(&key);
                self.procs.lock().insert(key, proc.clone());
                self.reap_in_background();
                Ok(proc)
            }
            Err(why) => {
                tracing::warn!(server = %server.name, %channel, %why, "an MCP server did not start");
                self.last.lock().insert(server.name.clone(), why.clone());
                let mut backoff = self.backoff.lock();
                let failures = backoff.get(&key).map_or(0, |b| b.failures) + 1;
                let wait = Duration::from_secs(1 << failures.min(9)).min(MAX_BACKOFF);
                backoff.insert(
                    key,
                    Backoff {
                        failures,
                        until: Instant::now() + wait,
                    },
                );
                Err(Failure::Unreachable(why))
            }
        }
    }

    async fn start(
        self: &Arc<Self>,
        server: &McpServer,
        channel: &str,
        lend: Lend,
        entry: String,
        env: String,
    ) -> Result<Arc<Proc>, String> {
        let program = crate::config::path_guard::program(
            crate::config::path_guard::MCP_SERVER_KEY,
            &server.command,
        )
        .map_err(|e| e.to_string())?;
        let home = tempfile::Builder::new()
            .prefix("tracon-mcp-")
            .tempdir()
            .map_err(|e| format!("could not make its directory: {e}"))?;
        let mut command = tokio::process::Command::new(&program);
        command
            .args(&server.args)
            .env_clear()
            .envs(
                lend.env
                    .iter()
                    .filter(|(key, _)| !NODE_SET.contains(&key.as_str())),
            )
            .env("PATH", crate::config::path_guard::child_path())
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .current_dir(home.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        if let Ok(lang) = std::env::var("LANG") {
            command.env("LANG", lang);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", program.display()))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let proc = Arc::new(Proc {
            server: server.name.clone(),
            channel: channel.to_string(),
            entry,
            env,
            secrets: lend.env.values().cloned().collect(),
            idle: Duration::from_secs(server.idle_timeout_secs()),
            check: lend.check,
            stdin: tokio::sync::Mutex::new(stdin),
            pending: Default::default(),
            stderr: Default::default(),
            stderr_done: tokio::sync::watch::channel(false).0,
            ended: Default::default(),
            used: parking_lot::Mutex::new(Instant::now()),
            child: parking_lot::Mutex::new(Some(child)),
            _home: home,
        });
        tokio::spawn(read_stderr(proc.clone(), stderr));
        tokio::spawn(read_stdout(
            proc.clone(),
            Arc::downgrade(self),
            tokio::io::BufReader::new(stdout),
        ));
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let initialized = proc
            .request(
                id,
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "tracon", "version": env!("CARGO_PKG_VERSION") },
                }),
                self.start_within.unwrap_or(START_WITHIN),
            )
            .await;
        let failed = |why: String| {
            // Give stderr a moment to say why.
            let proc = proc.clone();
            async move {
                proc.end(why.clone());
                let said = proc.last_words().await;
                match said.is_empty() {
                    true => why,
                    false => format!("{why}; it wrote to stderr: {said}"),
                }
            }
        };
        match initialized {
            Ok(result) if result["protocolVersion"].is_string() => {}
            Ok(_) => {
                return Err(failed("its initialize answer names no protocolVersion".into()).await)
            }
            Err(Failure::Unknown(e)) if e.starts_with("no answer") => {
                return Err(failed(format!(
                    "it did not answer initialize within {}s",
                    self.start_within.unwrap_or(START_WITHIN).as_secs()
                ))
                .await)
            }
            Err(Failure::Unknown(e)) => {
                return Err(failed(format!("{e} before answering initialize")).await)
            }
            // It ended before it could be asked.
            Err(Failure::Unreachable(e)) => {
                return Err(failed(format!("it ended before answering initialize ({e})")).await)
            }
            Err(failure) => return Err(failed(failure.describe(&proc.label())).await),
        }
        proc.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await
            .map_err(|e| format!("could not write to the process: {e}"))?;
        Ok(proc)
    }

    /// Stop every process whose entry is gone or changed.
    pub fn retain(&self, servers: &[McpServer]) {
        self.procs.lock().retain(|(name, _), proc| {
            let keep = servers
                .iter()
                .any(|s| &s.name == name && s.is_stdio() && entry_print(s) == proc.entry);
            if !keep {
                proc.end("its entry was removed or changed".into());
            }
            keep
        });
    }

    /// Whether `server` said its tool list changed since this was last
    /// asked.
    pub fn take_changed(&self, server: &str) -> bool {
        self.changed.lock().remove(server)
    }

    /// The channels `server` runs a process for now.
    pub fn running(&self, server: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .procs
            .lock()
            .iter()
            .filter(|((name, _), proc)| name == server && proc.alive())
            .map(|((_, channel), _)| channel.clone())
            .collect();
        out.sort();
        out
    }

    /// `server`'s last start failure or exit, with what it wrote to stderr.
    pub fn last_error(&self, server: &str) -> Option<String> {
        self.last.lock().get(server).cloned()
    }

    /// Stop processes idle past their entry's timeout, ended ones, and those
    /// whose channel's binding for their credential changed or went.
    pub fn reap(&self) {
        let procs: Vec<((String, String), Arc<Proc>)> = self
            .procs
            .lock()
            .iter()
            .map(|(k, p)| (k.clone(), p.clone()))
            .collect();
        for (key, proc) in procs {
            let why = if !proc.alive() {
                Some(String::new())
            } else if proc.used.lock().elapsed() > proc.idle && proc.pending.lock().is_empty() {
                Some(format!("idle for {}s", proc.idle.as_secs()))
            } else {
                match (proc.check)() {
                    Ok(env) if env_print(&env) == proc.env => None,
                    Ok(_) => Some("its credential's binding changed".to_string()),
                    Err(e) => Some(format!("its credential is no longer lent: {e}")),
                }
            };
            let Some(why) = why else { continue };
            if !why.is_empty() {
                tracing::info!(server = %proc.server, channel = %proc.channel, %why, "stopping an MCP server process");
                proc.end(why);
            }
            let mut procs = self.procs.lock();
            if procs.get(&key).is_some_and(|p| Arc::ptr_eq(p, &proc)) {
                procs.remove(&key);
            }
        }
    }

    fn reap_in_background(self: &Arc<Self>) {
        if self.reaping.set(()).is_err() {
            return;
        }
        let pool = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REAP_EVERY).await;
                let Some(pool) = pool.upgrade() else { return };
                pool.reap();
            }
        });
    }
}

async fn read_stderr(proc: Arc<Proc>, mut stderr: tokio::process::ChildStderr) {
    let mut buf = [0u8; 8192];
    loop {
        match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => proc.stderr.lock().push(&buf[..n]),
        }
    }
    proc.stderr_done.send_replace(true);
}

async fn read_stdout(
    proc: Arc<Proc>,
    pool: Weak<Pool>,
    mut stdout: tokio::io::BufReader<tokio::process::ChildStdout>,
) {
    let mut line = Vec::new();
    let why = loop {
        line.clear();
        match (&mut stdout)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) => break "it exited".to_string(),
            Err(e) => break format!("reading its output failed: {e}"),
            Ok(_) if line.len() > MAX_LINE => {
                break format!("it wrote a line longer than {MAX_LINE} bytes")
            }
            Ok(_) => {}
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message: Value = match serde_json::from_slice(&line) {
            Ok(message @ Value::Object(_)) if message["jsonrpc"] == "2.0" => message,
            _ => {
                let text = String::from_utf8_lossy(&line);
                break format!(
                    "it wrote a line that is not a JSON-RPC message: {}",
                    redact(&tail(text.trim(), 200), &proc.secrets)
                );
            }
        };
        match (
            message.get("method").and_then(Value::as_str),
            message.get("id"),
        ) {
            // A request of the server's: the node offers none.
            (Some(method), Some(id)) if !id.is_null() => {
                let _ = proc
                    .send(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": METHOD_NOT_FOUND,
                            "message": format!("the node does not answer {method}"),
                        },
                    }))
                    .await;
            }
            (Some("notifications/tools/list_changed"), _) => {
                if let Some(pool) = pool.upgrade() {
                    pool.changed.lock().insert(proc.server.clone());
                }
            }
            (Some(_), _) => {}
            (None, id) => {
                let Some(id) = id.and_then(Value::as_u64) else {
                    continue;
                };
                let Some(waiting) = proc.pending.lock().remove(&id) else {
                    continue;
                };
                let answer = match message.get("error") {
                    Some(error) => Err(Failure::Rpc {
                        code: error["code"].as_i64().unwrap_or(0),
                        message: error["message"].as_str().unwrap_or("an error").to_string(),
                        data: error.get("data").cloned().unwrap_or(Value::Null),
                    }),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = waiting.send(answer);
            }
        }
    };
    let ended_already = !proc.alive();
    proc.end(why.clone());
    if !ended_already {
        let said = proc.last_words().await;
        let reason = match said.is_empty() {
            true => why,
            false => format!("{why}; it wrote to stderr: {said}"),
        };
        tracing::warn!(server = %proc.server, channel = %proc.channel, %reason, "an MCP server process ended");
        if let Some(pool) = pool.upgrade() {
            pool.last.lock().insert(proc.server.clone(), reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAKE: &str = include_str!("../../tests/support/fake_stdio_mcp.sh");

    struct Rig {
        _dir: tempfile::TempDir,
        server: McpServer,
        pool: Arc<Pool>,
        token: Arc<parking_lot::Mutex<Option<String>>>,
    }

    fn rig(args: &[&str]) -> Rig {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("fake-mcp");
        std::fs::write(&program, FAKE).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Rig {
            server: McpServer {
                name: "mail".into(),
                command: program.display().to_string(),
                args: args.iter().map(|a| a.to_string()).collect(),
                channels: vec!["personal".into()],
                credential: Some("bridge".into()),
                idle_timeout_secs: 1,
                ..Default::default()
            },
            _dir: dir,
            pool: Arc::new(Pool {
                start_within: Some(Duration::from_millis(800)),
                ..Default::default()
            }),
            token: Arc::new(parking_lot::Mutex::new(Some("bridgepass1".into()))),
        }
    }

    impl Rig {
        fn lend(&self) -> Lend {
            let token = self.token.clone();
            let read = move || match token.lock().clone() {
                Some(t) => Ok(BTreeMap::from([("TOKEN".to_string(), t)])),
                None => Err("credential bridge is not bound to channel personal".to_string()),
            };
            Lend {
                env: read().unwrap(),
                check: Arc::new(read),
            }
        }

        async fn call(&self, tool: &str, timeout: Duration) -> Result<String, Failure> {
            self.pool
                .request(
                    &self.server,
                    "personal",
                    self.lend(),
                    "tools/call",
                    json!({ "name": tool, "arguments": {} }),
                    timeout,
                )
                .await
                .map(|r| {
                    r["content"][0]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
        }
    }

    fn field<'a>(text: &'a str, key: &str) -> &'a str {
        text.split(' ')
            .find_map(|w| w.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
    }

    const SECOND: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn a_process_gets_its_credential_and_its_own_home_and_nothing_else() {
        let rig = rig(&[]);
        let said = rig.call("env", SECOND).await.unwrap();
        assert_eq!(field(&said, "token"), "bridgepass1");
        let home = std::path::PathBuf::from(field(&said, "home"));
        assert!(home.join("marker").exists(), "{said}");
        assert_eq!(field(&said, "tmp"), home.display().to_string());
        assert_eq!(field(&said, "pwd"), home.display().to_string());
        let names = said.split("names=").nth(1).unwrap();
        for name in names.split_whitespace() {
            // What the shell adds itself aside.
            assert!(
                ["HOME", "TMPDIR", "PATH", "LANG", "TOKEN", "PWD", "SHLVL", "_", "OLDPWD"]
                    .contains(&name),
                "{name} reached the process: {names}"
            );
        }
        // One process per server and channel: the same one answers again.
        let again = rig.call("env", SECOND).await.unwrap();
        assert_eq!(field(&again, "pid"), field(&said, "pid"));
        assert_eq!(rig.pool.running("mail"), vec!["personal".to_string()]);

        // Idle past its timeout, it is stopped and its home goes with it.
        tokio::time::sleep(Duration::from_millis(1300)).await;
        rig.pool.reap();
        assert!(rig.pool.running("mail").is_empty());
        for _ in 0..50 {
            if !home.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!home.exists(), "its home outlived it");
        // The next call starts it again.
        let restarted = rig.call("env", SECOND).await.unwrap();
        assert_ne!(field(&restarted, "pid"), field(&said, "pid"));
    }

    #[tokio::test]
    async fn a_changed_or_revoked_binding_stops_the_process() {
        let rig = rig(&[]);
        let first = rig.call("env", SECOND).await.unwrap();
        *rig.token.lock() = Some("bridgepass2".into());
        rig.pool.reap();
        assert!(rig.pool.running("mail").is_empty(), "stopped at once");
        let second = rig.call("env", SECOND).await.unwrap();
        assert_eq!(field(&second, "token"), "bridgepass2");
        assert_ne!(field(&second, "pid"), field(&first, "pid"));
        *rig.token.lock() = None;
        rig.pool.reap();
        assert!(rig.pool.running("mail").is_empty());
    }

    #[tokio::test]
    async fn the_server_is_answered_and_listened_to_and_held_to_the_transport() {
        let rig = rig(&[]);
        // Its sampling request is answered method-not-found.
        let said = rig.call("sample", SECOND).await.unwrap();
        assert_eq!(said, format!("code={METHOD_NOT_FOUND}"));
        // A changed list is noted for the next listing.
        assert!(!rig.pool.take_changed("mail"));
        rig.call("change", SECOND).await.unwrap();
        assert!(rig.pool.take_changed("mail"));
        assert!(!rig.pool.take_changed("mail"), "taken once");
        // A call past its timeout is cancelled and says so.
        match rig.call("slow", Duration::from_millis(300)).await {
            Err(Failure::Unknown(why)) => assert!(why.contains("no answer"), "{why}"),
            other => panic!("{other:?}"),
        }
        // A line that is not JSON-RPC ends the process, saying why.
        assert!(rig.call("garble", SECOND).await.is_err());
        for _ in 0..50 {
            if rig.pool.last_error("mail").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let why = rig.pool.last_error("mail").unwrap();
        assert!(
            why.contains("not a JSON-RPC message: this is not json"),
            "{why}"
        );
        // Its stderr is in the reason, the credential's value replaced.
        assert!(why.contains("the token is [redacted credential]"), "{why}");
        assert!(!why.contains("bridgepass1"), "{why}");
        // The next call starts it again.
        assert_eq!(rig.call("anything", SECOND).await.unwrap(), "ran anything");
    }

    #[tokio::test]
    async fn a_start_that_fails_says_why_and_backs_off() {
        let rig = rig(&["--fail"]);
        let why = match rig.call("env", SECOND).await {
            Err(Failure::Unreachable(why)) => why,
            other => panic!("{other:?}"),
        };
        assert!(why.contains("before answering initialize"), "{why}");
        assert!(
            why.contains("no account configured for [redacted credential]"),
            "{why}"
        );
        assert!(!why.contains("bridgepass1"));
        match rig.call("env", SECOND).await {
            Err(Failure::Unreachable(why)) => assert!(why.contains("tried again in"), "{why}"),
            other => panic!("{other:?}"),
        }

        let mute = super::tests::rig(&["--mute"]);
        let started = Instant::now();
        let why = match mute.call("env", SECOND).await {
            Err(Failure::Unreachable(why)) => why,
            other => panic!("{other:?}"),
        };
        assert!(why.contains("did not answer initialize within"), "{why}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn stderr_is_bounded_and_shown_redacted() {
        let mut ring = Ring::default();
        ring.push(b"start sekritvalue\n");
        assert_eq!(
            ring.shown(&["sekritvalue".into()]),
            format!("start {}\n", super::super::provider_cli::REDACTED)
        );
        ring.push(&vec![b'x'; STDERR_MAX]);
        ring.push(b"\nlast line sekritvalue\n");
        let shown = ring.shown(&["sekritvalue".into()]);
        assert!(ring.bytes.len() <= STDERR_MAX);
        assert!(!shown.contains("sekrit"), "the cut first line goes");
        assert!(
            shown.ends_with("last line [redacted credential]\n"),
            "{shown}"
        );
    }

    #[test]
    fn a_tail_starts_at_a_line() {
        assert_eq!(tail("one\ntwo\nthree\n", 100), "one\ntwo\nthree");
        assert_eq!(tail("one\ntwo\nthree\n", 8), "three");
    }
}
