//! `provider_cli_run`: a provider's command-line tool, run on the node's
//! host for an agent that never holds its credential.
//!
//! The operator names each tool in `[[provider_cli]]`: the program (held to
//! the path guard's rules for a program the node runs, checked again before
//! every spawn), the broker credential whose variables are its environment,
//! and the argument prefixes a run may begin with. The agent names only the
//! tool and its arguments.
//!
//! A run whose arguments begin with one of those prefixes is decided by the
//! signed policy and its grants, as any tool call is, with the tool's name
//! and its arguments as one line (`cli`, `command`) for a rule to scope. Any
//! other run is put to the operator, and a signed denial holds either way.
//!
//! The credential reaches the program from the node, never from the agent:
//! as environment, in the entry's fixed `args` (`{cred.FIELD}`), or in a
//! file under the run's home (`credential_files`, `{file.FIELD}`), all of it
//! operator config. An agent's argument that carries one of its values is
//! refused, a placeholder in an agent's argument is passed as written, and a
//! credential variable that would replace what the node sets itself (`PATH`,
//! `HOME`) is dropped. The program starts with no other environment of the
//! node's, in an empty directory of its own that is also its `HOME`, so it
//! reads no operator profile beside the credential it was lent. An agent's
//! argument that passes one of the entry's `deny_args` options is refused
//! before anything is asked, since an allowed prefix says nothing of what
//! follows it.
//!
//! Every stream is redacted of the credential's values as it is read (a
//! value split over two reads included) and written whole, up to the
//! entry's `output_max_bytes`, to a file the caller reads with its own
//! shell: `.tracon/output/<run>/` in a session's workspace, or the
//! channel's directory for external harnesses (`crate::external_files`).
//! The result shows each stream's first [`SHOWN_MAX`] bytes. Nothing but the
//! credential's values is redacted: a secret the program derives and prints
//! itself (`gh auth token`) reaches the caller, and the control for that is
//! leaving such a command off `allow`.
//! Every run is recorded on the caller's log (`provider_cli_ran`): the fixed
//! and the agent's arguments, the exit status, the output's place, and a
//! digest of everything each stream printed.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::config::{Config, ProviderCli};
use crate::policy::{Decision, Verdict};

use super::{CallContext, SessionAccess};

pub const RUN: &str = "provider_cli_run";

/// The most arguments one run may take.
const MAX_ARGS: usize = 128;
/// The longest one argument may be.
const MAX_ARG_LEN: usize = 4096;
/// How much of each stream the caller is shown, after redaction.
pub const SHOWN_MAX: usize = 32 * 1024;
/// What stands in for a credential's value in what is shown.
pub const REDACTED: &str = "[redacted credential]";
/// The environment the node sets itself, which a credential does not
/// replace.
const NODE_SET: &[&str] = &["PATH", "HOME", "TMPDIR"];
/// Credential values shorter than this are not searched for in what a run
/// prints or in its arguments: a value of a character or two would redact
/// half of every line and refuse every argument that contains it.
const MIN_SECRET_LEN: usize = 4;

/// The tool, offered for the `[[provider_cli]]` entries a channel may use.
pub fn definitions(cfg: &Config, channel: &str, available: &[&str]) -> Vec<Value> {
    let offered: Vec<&ProviderCli> = cfg
        .provider_cli
        .iter()
        .filter(|cli| cli.serves(channel) && lendable(cli, available))
        .collect();
    if offered.is_empty() {
        return Vec::new();
    }
    let names: Vec<&str> = offered.iter().map(|cli| cli.name.as_str()).collect();
    let described: Vec<String> = offered
        .iter()
        .map(|cli| match cli.allow.is_empty() {
            true => format!("{} (every run asked)", cli.name),
            false => format!("{} (follows policy: {})", cli.name, cli.allow.join(", ")),
        })
        .collect();
    definitions_for(&names, &described.join("; "))
}

/// The tool for `names`. With none, `cli` is any text: that is the schema an
/// operator's edit of a held call is checked against.
pub fn definitions_for(names: &[&str], offered: &str) -> Vec<Value> {
    let mut cli = json!({
        "type": "string",
        "description": "The provider CLI's name, as the node's configuration names it.",
    });
    if !names.is_empty() {
        cli["enum"] = json!(names);
    }
    let offered = match offered.is_empty() {
        true => String::new(),
        false => format!(" Offered here: {offered}."),
    };
    vec![json!({
        "name": RUN,
        "description": format!(
            "Run a provider's command-line tool on the node, with its credential, which you \
             never see. Give the arguments as a list, without the program's name: no shell \
             reads them, so quoting, pipes and variables mean nothing. A run whose arguments \
             begin with one of the operator's prefixes follows the node's policy; any other \
             run is put to the operator and answered once they decide. The result shows the \
             first {} KiB of each stream; every stream is also written whole to a file, and \
             for one that was cut the result gives its path (`stdout_file.path`, relative to \
             your workspace in a session), byte and line counts and SHA-256: read it with your \
             own shell (sed -n, grep, jq) instead of running the command again. The \
             credential's values are replaced in the output and the file; nothing else is \
             redacted.{offered}",
            SHOWN_MAX / 1024
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "cli": cli,
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "maxItems": MAX_ARGS,
                    "description": "The arguments, one element each, e.g. [\"s3\", \"ls\", \"s3://bucket\"].",
                },
            },
            "required": ["cli", "args"],
        },
    })]
}

/// Whether the channel may be lent the entry's credential, if it names one.
fn lendable(cli: &ProviderCli, available: &[&str]) -> bool {
    cli.credential
        .as_deref()
        .is_none_or(|credential| available.contains(&credential))
}

/// The arguments a call names, checked for shape.
pub fn argv(args: &Value) -> Result<Vec<String>, String> {
    let list = args
        .get("args")
        .and_then(Value::as_array)
        .ok_or("args is required: a list of strings")?;
    if list.len() > MAX_ARGS {
        return Err(format!(
            "args has {} entries; at most {MAX_ARGS}",
            list.len()
        ));
    }
    list.iter()
        .map(|arg| {
            let arg = arg.as_str().ok_or("every entry of args is a string")?;
            if arg.len() > MAX_ARG_LEN {
                return Err(format!("an argument is longer than {MAX_ARG_LEN} bytes"));
            }
            if arg.contains('\0') {
                return Err("an argument contains a NUL byte".to_string());
            }
            Ok(arg.to_string())
        })
        .collect()
}

/// The entry a call names, offered on the caller's channel.
pub fn entry<'a>(
    cfg: &'a Config,
    ctx: &CallContext,
    args: &Value,
) -> Result<&'a ProviderCli, String> {
    let name = args
        .get("cli")
        .and_then(Value::as_str)
        .ok_or("cli is required")?;
    let cli = cfg
        .provider_cli
        .iter()
        .find(|cli| cli.name == name)
        .ok_or_else(|| format!("no provider CLI named {name} is configured on this node"))?;
    if !cli.serves(&ctx.channel) {
        return Err(format!(
            "provider CLI {name} is not offered on channel {}",
            ctx.channel
        ));
    }
    Ok(cli)
}

/// Why a call cannot be asked or run as it stands: an entry the channel is
/// not offered, or arguments that are not a list of strings.
pub fn refusal(cfg: &Config, ctx: &CallContext, args: &Value) -> Option<String> {
    let (cli, argv) = match entry(cfg, ctx, args).and_then(|cli| Ok((cli, argv(args)?))) {
        Ok(found) => found,
        Err(why) => return Some(format!("{why}; nothing was asked or run")),
    };
    denied(cli, &argv).map(|(flag, arg)| deny_reason(cli, flag, arg))
}

/// A call's arguments as the policy matches them: the tool's name and its
/// arguments as one line, so an allow rule can scope `cli` and `command`
/// with globs and a denial's substrings see every word.
pub fn policy_arguments(args: &Value) -> Value {
    let command = argv(args).map(|argv| argv.join(" ")).unwrap_or_default();
    json!({
        "cli": args.get("cli").cloned().unwrap_or(Value::Null),
        "command": command,
    })
}

/// How a run is decided, from the signed policy's decision for it: a denial
/// holds; arguments that begin with none of the entry's prefixes are asked;
/// arguments that begin with one are the policy's (and its grants') to
/// decide.
pub fn decide(cli: &ProviderCli, argv: &[String], policy_decision: Decision) -> Decision {
    if policy_decision.verdict == Verdict::Deny {
        return policy_decision;
    }
    match cli.allowed_prefix(argv) {
        Some(_) => policy_decision,
        None => Decision {
            verdict: Verdict::Ask,
            rule_id: Some(format!("provider_cli.{}.allow", cli.name)),
            reason: Some(format!(
                "the arguments begin with none of the prefixes the operator lets provider CLI \
                 {} run under the policy; the operator decides each such run",
                cli.name
            )),
        },
    }
}

/// Replaces every credential value in a stream as it passes, also one split
/// over two reads or broken over lines (a program that wraps what it prints):
/// it holds back from where a value may be starting until it knows whether
/// one does.
pub struct Redactor {
    secrets: Vec<Vec<u8>>,
    held: Vec<u8>,
}

/// Where one value stands against the stream at a position.
enum Matched {
    /// It is there, over this many bytes of the stream.
    Over(usize),
    No,
    /// What is here so far could be its start.
    Maybe,
}

/// Values shorter than this are searched for as written only: a short
/// value's encodings are a few characters that turn up in any encoded text.
const MIN_ENCODED_LEN: usize = 6;

impl Redactor {
    pub fn new(secrets: &[&str]) -> Self {
        Self::of(secrets.iter().map(|s| s.as_bytes().to_vec()).collect())
    }

    /// As [`Self::new`], and each value as base64 too (see [`base64_forms`]).
    pub fn with_encodings(secrets: &[&str]) -> Self {
        let mut all = Vec::new();
        for secret in secrets {
            all.push(secret.as_bytes().to_vec());
            if secret.len() >= MIN_ENCODED_LEN {
                all.extend(base64_forms(secret.as_bytes()));
            }
        }
        Self::of(all)
    }

    fn of(mut secrets: Vec<Vec<u8>>) -> Self {
        // A value that is nothing but line breaks would match everywhere.
        secrets.retain(|s| s.iter().any(|b| !is_break(*b)));
        secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        secrets.dedup();
        Redactor {
            secrets,
            held: Vec::new(),
        }
    }

    /// `chunk` read, and what may be written of it (and of what was held).
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.held.extend_from_slice(chunk);
        self.drain(false)
    }

    /// The stream is over: what was held, redacted.
    pub fn finish(&mut self) -> Vec<u8> {
        self.drain(true)
    }

    fn drain(&mut self, all: bool) -> Vec<u8> {
        let buf = std::mem::take(&mut self.held);
        let mut out = Vec::with_capacity(buf.len());
        let mut at = 0;
        'scan: while at < buf.len() {
            let mut waiting = false;
            // Longest first, so a value inside another is not replaced alone.
            for secret in &self.secrets {
                match matched(secret, &buf[at..], all) {
                    // A longer value may still be here: wait to know.
                    Matched::Over(_) if waiting => break 'scan,
                    Matched::Over(n) => {
                        out.extend_from_slice(REDACTED.as_bytes());
                        at += n;
                        continue 'scan;
                    }
                    Matched::Maybe => waiting = true,
                    Matched::No => {}
                }
            }
            if waiting {
                break;
            }
            out.push(buf[at]);
            at += 1;
        }
        self.held = buf[at..].to_vec();
        out
    }
}

fn is_break(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

/// The most line-break bytes in a row a value may be broken by (`\r\n`), so
/// a run of empty lines after a value's first bytes is not held back.
const MOST_BREAKS: usize = 2;

/// Whether `secret` starts `here`, line breaks on either side aside: the
/// first of its bytes must match where it starts, and a break that follows
/// it is left for the text. `ended` is that nothing more will come.
fn matched(secret: &[u8], here: &[u8], ended: bool) -> Matched {
    let mut want = secret
        .iter()
        .copied()
        .skip_while(|b| is_break(*b))
        .peekable();
    let mut at = 0;
    let mut breaks = 0;
    loop {
        while want.peek().is_some_and(|b| is_break(*b)) {
            want.next();
        }
        let Some(next) = want.peek().copied() else {
            return Matched::Over(at);
        };
        match here.get(at) {
            None if ended => return Matched::No,
            None => return Matched::Maybe,
            Some(&b) if b == next => {
                want.next();
                at += 1;
                breaks = 0;
            }
            Some(&b) if at > 0 && is_break(b) && breaks < MOST_BREAKS => {
                at += 1;
                breaks += 1;
            }
            Some(_) => return Matched::No,
        }
    }
}

/// How `secret` looks in base64, standard and URL-safe, so a program that
/// prints it encoded (an `Authorization: Basic` header, a config file it
/// dumps) is redacted too: the whole encoding with and without padding, and
/// for each of the three places it can start in a longer encoded text
/// (`user:` before a token) the characters that come from it alone.
pub fn base64_forms(secret: &[u8]) -> Vec<Vec<u8>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    use base64::Engine as _;
    let mut forms = Vec::new();
    for (padded, bare) in [(STANDARD, STANDARD_NO_PAD), (URL_SAFE, URL_SAFE_NO_PAD)] {
        forms.push(padded.encode(secret).into_bytes());
        for offset in 0..3usize {
            let mut shifted = vec![0u8; offset];
            shifted.extend_from_slice(secret);
            let encoded = bare.encode(&shifted).into_bytes();
            // Characters wholly inside the secret's bits.
            let start = (8 * offset).div_ceil(6);
            let end = 8 * (offset + secret.len()) / 6;
            if offset == 0 {
                forms.push(encoded.clone());
            }
            if start < end {
                forms.push(encoded[start..end].to_vec());
            }
        }
    }
    forms
}

/// One stream of a run, as it was read.
#[derive(Debug, Default)]
pub struct Stream {
    /// The first [`SHOWN_MAX`] bytes and a little more, redacted.
    pub head: Vec<u8>,
    /// Every byte it printed.
    pub bytes: u64,
    /// Lines it printed: newlines, and a last line without one.
    pub lines: u64,
    /// SHA-256 of every byte it printed, in hex.
    pub sha256: String,
    /// The redacted bytes, all of them, as the file holds them unless cut.
    pub redacted_bytes: u64,
    /// The file stopped at the entry's `output_max_bytes`.
    pub file_cut: bool,
}

impl Stream {
    /// Whether the caller is shown less than it printed.
    pub fn cut(&self) -> bool {
        self.redacted_bytes > SHOWN_MAX as u64
    }
}

/// Read a stream to its end: digested and counted whole, redacted, written
/// to `file` up to `max` bytes, and its head kept.
async fn read_stream(
    mut from: impl AsyncRead + Unpin,
    secrets: Vec<String>,
    mut file: Option<std::fs::File>,
    max: u64,
) -> Stream {
    use std::io::Write as _;
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut redactor = Redactor::new(&secrets);
    let mut hasher = Sha256::new();
    let mut stream = Stream::default();
    let mut last = b'\n';
    let mut buf = vec![0u8; 64 * 1024];
    let put = |stream: &mut Stream, file: &mut Option<std::fs::File>, out: &[u8]| {
        let room = (SHOWN_MAX + 1).saturating_sub(stream.head.len());
        stream.head.extend_from_slice(&out[..out.len().min(room)]);
        if let Some(f) = file.as_mut() {
            let left = max.saturating_sub(stream.redacted_bytes) as usize;
            let take = out.len().min(left);
            if f.write_all(&out[..take]).is_err() {
                *file = None;
            }
            if take < out.len() {
                stream.file_cut = true;
            }
        }
        stream.redacted_bytes += out.len() as u64;
    };
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let read = &buf[..n];
                hasher.update(read);
                stream.bytes += n as u64;
                stream.lines += read.iter().filter(|b| **b == b'\n').count() as u64;
                last = read[n - 1];
                let out = redactor.feed(read);
                put(&mut stream, &mut file, &out);
            }
        }
    }
    let out = redactor.finish();
    put(&mut stream, &mut file, &out);
    if stream.bytes > 0 && last != b'\n' {
        stream.lines += 1;
    }
    stream.sha256 = hex::encode(hasher.finalize());
    stream
}

/// What a run did.
#[derive(Debug)]
pub struct Ran {
    /// The exit code; `None` when it was killed by a signal or by the timeout.
    pub exit: Option<i32>,
    pub timed_out: bool,
    pub stdout: Stream,
    pub stderr: Stream,
}

/// One run as the node starts it.
pub struct Spawn<'a> {
    pub program: &'a std::path::Path,
    /// Fixed arguments, expanded, then the agent's.
    pub argv: Vec<String>,
    pub env: &'a BTreeMap<String, String>,
    /// Credential files: a path under `home`, and what it holds.
    pub files: Vec<(String, String)>,
    /// The run's own directory: its `HOME`, `TMPDIR` and working directory.
    pub home: &'a std::path::Path,
    /// Where each stream is written whole (`stdout`, `stderr`), redacted.
    pub out: &'a std::path::Path,
    pub output_max: u64,
    pub timeout: Duration,
}

/// Run `spawn.program` with its arguments and `env` (and nothing else of the
/// node's), in its own empty directory, killed at the timeout.
pub async fn run(spawn: Spawn<'_>) -> Result<Ran, String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    for (relative, value) in &spawn.files {
        let path = spawn.home.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not write a credential file: {e}"))?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, value.as_bytes()))
            .map_err(|e| format!("could not write a credential file: {e}"))?;
    }
    let mut command = tokio::process::Command::new(spawn.program);
    command
        .args(&spawn.argv)
        .env_clear()
        .envs(
            spawn
                .env
                .iter()
                .filter(|(key, _)| !NODE_SET.contains(&key.as_str())),
        )
        .env("PATH", crate::config::path_guard::child_path())
        .env("HOME", spawn.home)
        .env("TMPDIR", spawn.home)
        .current_dir(spawn.home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Ok(lang) = std::env::var("LANG") {
        command.env("LANG", lang);
    }
    let file = |name: &str| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(spawn.out.join(name))
            .ok()
    };
    let (stdout_file, stderr_file) = (file("stdout"), file("stderr"));
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", spawn.program.display()))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let secrets: Vec<String> = secrets_of(spawn.env)
        .into_iter()
        .map(str::to_string)
        .collect();
    let readers = async {
        tokio::join!(
            read_stream(stdout, secrets.clone(), stdout_file, spawn.output_max),
            read_stream(stderr, secrets.clone(), stderr_file, spawn.output_max)
        )
    };
    let waited = async {
        let streams = readers.await;
        (streams, child.wait().await)
    };
    match tokio::time::timeout(spawn.timeout, waited).await {
        Ok(((stdout, stderr), status)) => {
            let status =
                status.map_err(|e| format!("waiting for {}: {e}", spawn.program.display()))?;
            Ok(Ran {
                exit: status.code(),
                timed_out: false,
                stdout,
                stderr,
            })
        }
        // The child is killed as the future that holds it is dropped.
        Err(_) => Ok(Ran {
            exit: None,
            timed_out: true,
            stdout: Stream::default(),
            stderr: Stream::default(),
        }),
    }
}

/// The values a run's output and arguments are searched for, longest
/// first, so a value that holds another is replaced whole.
fn secrets_of(env: &BTreeMap<String, String>) -> Vec<&str> {
    let mut secrets: Vec<&str> = env
        .values()
        .map(String::as_str)
        .filter(|v| v.len() >= MIN_SECRET_LEN)
        .collect();
    secrets.sort_by_key(|v| std::cmp::Reverse(v.len()));
    secrets.dedup();
    secrets
}

/// The head of one stream as the caller is shown it: its first
/// [`SHOWN_MAX`] bytes, credential values already replaced.
pub fn shown(stream: &Stream) -> String {
    let text = String::from_utf8_lossy(&stream.head);
    if !stream.cut() {
        return text.into_owned();
    }
    let mut end = SHOWN_MAX.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… (cut; {} bytes in all)", &text[..end], stream.bytes)
}

/// The arguments as the record keeps them: secret-looking ones redacted
/// as an audit record's are.
fn recorded_argv(argv: &[String]) -> Value {
    super::audit::redacted(&json!(argv))
}

/// The agent's argument a `deny_args` entry refuses, and that entry. Every
/// argument counts, those after `--` too.
pub fn denied<'a>(cli: &'a ProviderCli, argv: &'a [String]) -> Option<(&'a str, &'a str)> {
    argv.iter()
        .find_map(|arg| cli.denied(arg).map(|flag| (flag, arg.as_str())))
}

/// `cli.args` with `{cred.FIELD}` and `{file.FIELD}` filled in from `env`
/// and the credential files under `home`. A field the credential does not
/// hold refuses the run.
pub fn expand(
    cli: &ProviderCli,
    env: &BTreeMap<String, String>,
    home: &std::path::Path,
) -> Result<Vec<String>, String> {
    cli.args
        .iter()
        .map(|arg| {
            let mut out = arg.clone();
            for (kind, field) in crate::config::placeholders(arg) {
                let value = match kind {
                    "cred" => env.get(field).cloned().ok_or_else(|| {
                        format!(
                            "credential {} has no field {field} for {{cred.{field}}}",
                            cli.credential.as_deref().unwrap_or_default()
                        )
                    })?,
                    _ => {
                        let relative = cli.credential_files.get(field).ok_or_else(|| {
                            format!("credential_files writes no {field} for {{file.{field}}}")
                        })?;
                        home.join(relative).display().to_string()
                    }
                };
                out = out.replace(&format!("{{{kind}.{field}}}"), &value);
            }
            Ok(out)
        })
        .collect()
}

/// The credential files to write: each `credential_files` entry's path and
/// the field's value. A field the credential does not hold refuses the run.
fn credential_files(
    cli: &ProviderCli,
    env: &BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    cli.credential_files
        .iter()
        .map(|(field, relative)| {
            env.get(field)
                .map(|value| (relative.clone(), value.clone()))
                .ok_or_else(|| {
                    format!(
                        "credential {} has no field {field} for credential_files",
                        cli.credential.as_deref().unwrap_or_default()
                    )
                })
        })
        .collect()
}

/// Where a session finds a run's output, relative to its workspace.
pub const OUTPUT_DIR: &str = ".tracon/output";

/// Where the caller reads the run `run_id`'s files, or why it cannot: in a
/// session's workspace, or the channel's external directory.
pub async fn hand_output(
    access: &SessionAccess,
    ctx: &CallContext,
    run_id: &str,
    out: &std::path::Path,
    max: u64,
) -> Result<String, String> {
    match &ctx.caller {
        super::Caller::Session(session) => {
            let stage = tempfile::Builder::new()
                .prefix("tracon-provider-out-")
                .tempdir()
                .map_err(|e| e.to_string())?;
            let dir = stage.path().join(OUTPUT_DIR);
            let run_dir = dir.join(run_id);
            std::fs::create_dir_all(&run_dir).map_err(|e| e.to_string())?;
            std::fs::write(dir.join(".gitignore"), "*\n").map_err(|e| e.to_string())?;
            for name in ["stdout", "stderr"] {
                std::fs::rename(out.join(name), run_dir.join(name))
                    .or_else(|_| std::fs::copy(out.join(name), run_dir.join(name)).map(|_| ()))
                    .map_err(|e| e.to_string())?;
            }
            let limits = tracon_sandbox::files::Limits {
                max_bytes: max.saturating_mul(2).saturating_add(64),
                max_files: 3,
                max_dirs: 8,
                ..Default::default()
            };
            access
                .manager
                .hand_files(session, stage.path(), limits, "the run's output")
                .await?;
            Ok(format!("{OUTPUT_DIR}/{run_id}"))
        }
        super::Caller::External { .. } => {
            let root = crate::external_files::root()?;
            let dir = crate::external_files::dir(&root, &ctx.channel, &["output", run_id])?;
            for name in ["stdout", "stderr"] {
                crate::external_files::hand(&out.join(name), &dir.join(name))
                    .map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            Ok(dir.display().to_string())
        }
        _ => Err("this caller has no place the node hands files to".into()),
    }
}

/// What a result says of one stream beyond its head: for one that was cut,
/// where the whole is and what it is.
fn stream_file(stream: &Stream, name: &str, kept: &Result<String, String>) -> Value {
    if !stream.cut() {
        return Value::Null;
    }
    let mut file = json!({
        "bytes": stream.bytes,
        "lines": stream.lines,
        "sha256": stream.sha256,
    });
    match kept {
        Ok(dir) => {
            file["path"] = json!(format!("{dir}/{name}"));
            if stream.file_cut {
                file["file_cut"] = json!(format!(
                    "the file stops at the entry's output_max_bytes; the stream printed {} bytes",
                    stream.bytes
                ));
            }
        }
        Err(why) => file["not_kept"] = json!(format!("the rest was not kept: {why}")),
    }
    file
}

/// Run an allowed call: the entry is read again, its program checked again
/// and its credential lent again, now. `approval` is the operator's card
/// that allowed it, when one did.
pub async fn call(
    tools: &super::Tools,
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
    approval: Option<&str>,
) -> Result<Value, String> {
    let cfg = tools.cfg.live();
    let cli = entry(&cfg, ctx, args)?.clone();
    let argv = argv(args)?;
    if let Some((flag, arg)) = denied(&cli, &argv) {
        return Err(deny_reason(&cli, flag, arg));
    }
    let env = match &cli.credential {
        None => BTreeMap::new(),
        Some(name) => {
            let broker = tools.broker.read().unwrap();
            if broker
                .get(name)
                .is_some_and(|c| c.kind != crate::broker::KIND_ENV)
            {
                return Err(format!(
                    "nothing ran: credential {name} is a model sign-in, not an env credential a \
                     provider CLI is lent"
                ));
            }
            broker
                .env_for(name, &ctx.channel, &ctx.node_id)
                .map_err(|e| format!("nothing ran: {e}"))?
        }
    };
    let secrets = secrets_of(&env);
    if argv
        .iter()
        .any(|arg| secrets.iter().any(|secret| arg.contains(secret)))
    {
        return Err(format!(
            "nothing ran: an argument carries the value of credential {}, which reaches the \
             program as environment only",
            cli.credential.as_deref().unwrap_or_default()
        ));
    }
    let program = crate::config::path_guard::program(
        crate::config::path_guard::PROVIDER_CLI_KEY,
        &cli.binary,
    )
    .map_err(|e| format!("nothing ran: {e}"))?;
    let home = tempfile::Builder::new()
        .prefix("tracon-provider-cli-")
        .tempdir()
        .map_err(|e| format!("nothing ran: could not make the run's directory: {e}"))?;
    let out = tempfile::Builder::new()
        .prefix("tracon-provider-out-")
        .tempdir()
        .map_err(|e| format!("nothing ran: could not make the output's directory: {e}"))?;
    let fixed = expand(&cli, &env, home.path()).map_err(|e| format!("nothing ran: {e}"))?;
    let files = credential_files(&cli, &env).map_err(|e| format!("nothing ran: {e}"))?;
    let run_id = uuid::Uuid::now_v7().simple().to_string();
    let started = std::time::Instant::now();
    let ran = run(Spawn {
        program: &program,
        argv: fixed.into_iter().chain(argv.iter().cloned()).collect(),
        env: &env,
        files,
        home: home.path(),
        out: out.path(),
        output_max: cli.output_max_bytes(),
        timeout: Duration::from_secs(cli.timeout_secs()),
    })
    .await;
    drop(home);
    let ms = started.elapsed().as_millis() as u64;
    let mut record = json!({
        "cli": cli.name,
        "argv": recorded_argv(&argv),
        "credential": cli.credential,
        "ms": ms,
    });
    if !cli.args.is_empty() {
        record["fixed"] = json!(cli.args);
    }
    if let Some(prefix) = cli.allowed_prefix(&argv) {
        record["prefix"] = json!(prefix);
    }
    if let Some(approval) = approval {
        record["approval_id"] = json!(approval);
    }
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) => {
            record["error"] = json!(error);
            access.manager.record_for(
                ctx,
                crate::session::state::event_kind::PROVIDER_CLI_RAN,
                approval,
                record,
            );
            return Err(error);
        }
    };
    let kept = match ran.timed_out {
        true => Err("the run was stopped".to_string()),
        false => hand_output(access, ctx, &run_id, out.path(), cli.output_max_bytes()).await,
    };
    if let Err(why) = &kept {
        tracing::debug!(cli = %cli.name, %why, "a provider CLI's output was not handed over");
    }
    record["exit"] = json!(ran.exit);
    record["timed_out"] = json!(ran.timed_out);
    record["stdout"] = json!({ "bytes": ran.stdout.bytes, "sha256": ran.stdout.sha256 });
    record["stderr"] = json!({ "bytes": ran.stderr.bytes, "sha256": ran.stderr.sha256 });
    if let Ok(dir) = &kept {
        record["output"] = json!(dir);
    }
    access.manager.record_for(
        ctx,
        crate::session::state::event_kind::PROVIDER_CLI_RAN,
        approval,
        record,
    );
    if ran.timed_out {
        return Err(format!(
            "{} was stopped after {}s without finishing; what it did before then is not known",
            cli.name,
            cli.timeout_secs()
        ));
    }
    let mut result = json!({
        "cli": cli.name,
        "exit": ran.exit,
        "ok": ran.exit == Some(0),
        "stdout": shown(&ran.stdout),
        "stderr": shown(&ran.stderr),
        "stdout_cut": ran.stdout.cut(),
        "stderr_cut": ran.stderr.cut(),
        "stdout_sha256": ran.stdout.sha256,
        "stderr_sha256": ran.stderr.sha256,
    });
    for (name, stream) in [("stdout", &ran.stdout), ("stderr", &ran.stderr)] {
        let file = stream_file(stream, name, &kept);
        if !file.is_null() {
            result[format!("{name}_file")] = file;
        }
    }
    Ok(result)
}

/// A held run's card title: the entry, its fixed arguments as configured
/// (placeholders unexpanded) and the agent's, told apart.
pub fn approval_title(cfg: &Config, args: &Value) -> Option<String> {
    let name = args.get("cli").and_then(Value::as_str)?;
    let cli = cfg.provider_cli.iter().find(|cli| cli.name == name)?;
    let agent = argv(args).ok()?.join(" ");
    Some(match cli.args.is_empty() {
        true => format!("{RUN} {name}: {agent}"),
        false => format!("{RUN} {name}: [fixed: {}] {agent}", cli.args.join(" ")),
    })
}

/// Why a call that passes a denied option is refused.
fn deny_reason(cli: &ProviderCli, flag: &str, arg: &str) -> String {
    format!(
        "provider CLI {} never takes {flag} from an agent (deny_args), and argument {arg:?} \
         passes it; nothing was asked or run",
        cli.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(allow: &[&str]) -> ProviderCli {
        ProviderCli {
            name: "aws".into(),
            binary: "aws".into(),
            credential: Some("aws-prod".into()),
            channels: vec!["ops".into()],
            allow: allow.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn decision(verdict: Verdict) -> Decision {
        Decision {
            verdict,
            rule_id: Some("rule".into()),
            reason: None,
        }
    }

    #[test]
    fn a_run_under_an_allowed_prefix_follows_the_policy_and_any_other_is_asked() {
        let cli = sample(&["s3 ls", "cloudfront create-invalidation"]);
        let listed = words("s3 ls s3://bucket");
        for verdict in [Verdict::Allow, Verdict::Ask, Verdict::Deny] {
            assert_eq!(decide(&cli, &listed, decision(verdict)).verdict, verdict);
        }
        // Word by word: `s3 lsx` and `s3` alone begin with no prefix.
        for other in ["s3 rm s3://bucket/x", "s3 lsx", "s3", "", "ls s3"] {
            let got = decide(&cli, &words(other), decision(Verdict::Allow));
            assert_eq!(got.verdict, Verdict::Ask, "{other}");
            assert_eq!(got.rule_id.as_deref(), Some("provider_cli.aws.allow"));
        }
        // A denial holds whatever the arguments.
        let got = decide(&cli, &words("s3 rm x"), decision(Verdict::Deny));
        assert_eq!(got.verdict, Verdict::Deny);
        // No prefixes: every run asked.
        assert_eq!(
            decide(&sample(&[]), &listed, decision(Verdict::Allow)).verdict,
            Verdict::Ask
        );
    }

    #[test]
    fn the_policy_sees_the_tool_and_its_arguments_as_one_line() {
        let args = json!({ "cli": "aws", "args": ["s3", "ls", "s3://b"] });
        assert_eq!(
            policy_arguments(&args),
            json!({ "cli": "aws", "command": "s3 ls s3://b" })
        );
    }

    #[test]
    fn arguments_are_a_bounded_list_of_strings() {
        assert_eq!(
            argv(&json!({ "args": ["a", "b"] })).unwrap(),
            vec!["a", "b"]
        );
        assert!(argv(&json!({ "args": "s3 ls" })).is_err());
        assert!(argv(&json!({ "args": [1] })).is_err());
        assert!(argv(&json!({ "args": ["a\0b"] })).is_err());
        assert!(argv(&json!({ "args": vec!["x"; MAX_ARGS + 1] })).is_err());
        assert!(argv(&json!({ "args": ["x".repeat(MAX_ARG_LEN + 1)] })).is_err());
    }

    async fn read(text: &[u8], secrets: &[&str], max: u64) -> (Stream, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let file = std::fs::File::create(&path).unwrap();
        let secrets = secrets.iter().map(|s| s.to_string()).collect();
        let stream = read_stream(text, secrets, Some(file), max).await;
        (stream, std::fs::read(&path).unwrap())
    }

    #[tokio::test]
    async fn output_is_redacted_of_the_credential_only_and_its_head_is_bounded() {
        let secrets = ["AKIASECRETVALUE"];
        let text = "listing\nkey AKIASECRETVALUE here\npassword=hunter2\nend\n";
        let (stream, file) = read(text.as_bytes(), &secrets, 1 << 20).await;
        let shown = shown(&stream);
        assert!(!stream.cut());
        assert!(!shown.contains("AKIASECRETVALUE"), "{shown}");
        assert!(shown.contains(REDACTED), "{shown}");
        // A secret-looking line is the program's own output now.
        assert!(shown.contains("password=hunter2"), "{shown}");
        assert_eq!(String::from_utf8(file).unwrap(), shown);
        assert_eq!(stream.lines, 4);
        assert_eq!(stream.bytes, text.len() as u64);

        let long = "word ".repeat(SHOWN_MAX);
        let (stream, file) = read(long.as_bytes(), &secrets, 1 << 30).await;
        let shown = super::shown(&stream);
        assert!(stream.cut());
        assert!(shown.len() < SHOWN_MAX + 100, "{}", shown.len());
        assert!(shown.ends_with(&format!("(cut; {} bytes in all)", long.len())));
        assert_eq!(file, long.as_bytes(), "the file holds it all");
        assert_eq!(stream.lines, 1, "no newline: one line");
    }

    #[tokio::test]
    async fn a_value_split_over_two_reads_is_still_redacted() {
        let secret = "AKIASECRETVALUE";
        // Each read ends partway into the value.
        let mut text = Vec::new();
        for _ in 0..3000 {
            text.extend_from_slice(b"line with ");
            text.extend_from_slice(secret.as_bytes());
            text.extend_from_slice(b" in it\n");
        }
        let reader = tokio_test_reader(&text, 7);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let file = std::fs::File::create(&path).unwrap();
        let stream = read_stream(reader, vec![secret.into()], Some(file), 1 << 30).await;
        let file = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
        assert!(!file.contains("AKIA"), "a fragment got through");
        assert_eq!(file.matches(REDACTED).count(), 3000);
        assert_eq!(stream.bytes, text.len() as u64);
        assert_eq!(stream.sha256, hex::encode(Sha256::digest(&text)));
        // The redactor alone, a byte at a time.
        let mut redactor = Redactor::new(&[secret, "VALUE"]);
        let mut out = Vec::new();
        for b in format!("a {secret} b").bytes() {
            out.extend(redactor.feed(&[b]));
        }
        out.extend(redactor.finish());
        assert_eq!(String::from_utf8(out).unwrap(), format!("a {REDACTED} b"));
    }

    /// `text` through a redactor of `secrets`, a byte a read.
    fn bytewise(redactor: &mut Redactor, text: &str) -> String {
        let mut out = Vec::new();
        for b in text.bytes() {
            out.extend(redactor.feed(&[b]));
        }
        out.extend(redactor.finish());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_value_inside_a_longer_one_waits_for_it() {
        let mut redactor = Redactor::new(&["tok", "tok-and-more"]);
        assert_eq!(
            bytewise(&mut redactor, "a tok-and-more b tok-and c tok"),
            format!("a {REDACTED} b {REDACTED}-and c {REDACTED}")
        );
    }

    #[test]
    fn a_value_broken_over_lines_is_redacted_and_the_lines_kept() {
        let mut redactor = Redactor::new(&["AKIASECRETVALUE", "\n"]);
        assert_eq!(
            bytewise(&mut redactor, "a AKIASECRET\r\nVALUE\nb AKIA\nc\n"),
            format!("a {REDACTED}\nb AKIA\nc\n")
        );
        // Paragraphs apart are two texts, not one value.
        assert_eq!(
            bytewise(&mut redactor, "AKIASECRET\n\n\nVALUE"),
            "AKIASECRET\n\n\nVALUE"
        );
    }

    #[test]
    fn base64_forms_cover_each_alignment() {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;
        let secret = b"0123456789";
        let forms = base64_forms(secret);
        let mut redactor = Redactor::with_encodings(&["0123456789"]);
        for before in ["", "a", "ab", "abc"] {
            let encoded = STANDARD.encode([before.as_bytes(), secret].concat());
            let shown = bytewise(&mut redactor, &encoded);
            assert!(shown.contains(REDACTED), "{before:?}: {shown}");
            // What is left is the prefix's group and a partial last group.
            let left = shown.replace(REDACTED, "");
            assert!(left.len() <= 8, "{before:?}: {encoded} left {left}");
        }
        assert!(forms.contains(&STANDARD.encode(secret).into_bytes()));
        // Too short to search for encoded.
        let mut short = Redactor::with_encodings(&["abc"]);
        assert_eq!(bytewise(&mut short, "YWJj abc"), format!("YWJj {REDACTED}"));
    }

    /// A reader that hands out at most `chunk` bytes a read.
    fn tokio_test_reader(bytes: &[u8], chunk: usize) -> impl AsyncRead + Unpin {
        struct Chunked(std::io::Cursor<Vec<u8>>, usize);
        impl AsyncRead for Chunked {
            fn poll_read(
                mut self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                let n = self.1.min(buf.remaining());
                let mut piece = vec![0u8; n];
                let read = std::io::Read::read(&mut self.0, &mut piece)?;
                buf.put_slice(&piece[..read]);
                std::task::Poll::Ready(Ok(()))
            }
        }
        Chunked(std::io::Cursor::new(bytes.to_vec()), chunk)
    }

    #[tokio::test]
    async fn the_file_stops_at_output_max_bytes_and_says_so() {
        let text = "x".repeat(SHOWN_MAX * 2);
        let (stream, file) = read(text.as_bytes(), &[], 1000).await;
        assert!(stream.file_cut);
        assert_eq!(file.len(), 1000);
        assert_eq!(stream.bytes, text.len() as u64);
        let described = stream_file(&stream, "stdout", &Ok(".tracon/output/r".into()));
        assert_eq!(described["path"], ".tracon/output/r/stdout");
        assert_eq!(described["bytes"], text.len());
        assert!(described["file_cut"]
            .as_str()
            .unwrap()
            .contains("output_max_bytes"));
        let not = stream_file(&stream, "stdout", &Err("no XDG_RUNTIME_DIR".into()));
        assert!(not["not_kept"]
            .as_str()
            .unwrap()
            .contains("not kept: no XDG"));
        // A stream shown whole needs no file note.
        let (short, _) = read(b"ok\n", &[], 1000).await;
        assert!(stream_file(&short, "stdout", &Ok("d".into())).is_null());
    }

    #[test]
    fn an_agent_never_passes_a_denied_option() {
        let mut cli = sample(&["envelope list"]);
        cli.deny_args = vec!["-c".into(), "--config".into()];
        cli.args = vec!["-c".into(), "/x".into()];
        for refused in [
            "envelope list -c x",
            "envelope list -cx",
            "envelope list -c=x",
            "envelope list -qc x",
            "envelope list --config x",
            "envelope list --config=x",
            "envelope list --conf=x",
            "envelope list --c x",
            "envelope list -- -c x",
            "envelope list -cats",
        ] {
            let argv = words(refused);
            let (flag, _) = denied(&cli, &argv).unwrap_or_else(|| panic!("{refused}"));
            assert!(flag == "-c" || flag == "--config", "{refused}");
        }
        for passed in [
            "envelope list --json",
            "envelope list x",
            "envelope list --configure",
        ] {
            assert!(denied(&cli, &words(passed)).is_none(), "{passed}");
        }
        // Fixed arguments are never the agent's, so they are not checked.
        assert!(denied(&cli, &words("envelope list")).is_none());
        // Refused before anything is asked, naming the entry and the flag.
        let cfg = Config {
            provider_cli: vec![cli],
            ..Default::default()
        };
        let ctx = CallContext {
            caller: super::super::Caller::Session("s".into()),
            channel: "ops".into(),
            node_id: "n".into(),
        };
        let why = refusal(
            &cfg,
            &ctx,
            &json!({ "cli": "aws", "args": ["envelope", "list", "--conf=x"] }),
        )
        .unwrap();
        assert!(why.contains("aws") && why.contains("--config"), "{why}");
        assert!(refusal(
            &cfg,
            &ctx,
            &json!({ "cli": "aws", "args": ["envelope", "list"] })
        )
        .is_none());
    }

    #[test]
    fn fixed_arguments_take_the_credential_from_the_node_and_allow_reads_the_agents() {
        let mut cli = sample(&["search"]);
        cli.args = vec![
            "--config=/c".into(),
            "--user=me:{cred.PASS}".into(),
            "--netrc-file={file.NETRC}".into(),
        ];
        cli.credential_files = BTreeMap::from([("NETRC".into(), "auth/netrc".into())]);
        let env = BTreeMap::from([
            ("PASS".to_string(), "hunter22".to_string()),
            ("NETRC".to_string(), "machine x".to_string()),
        ]);
        let home = std::path::Path::new("/run/home");
        assert_eq!(
            expand(&cli, &env, home).unwrap(),
            vec![
                "--config=/c".to_string(),
                "--user=me:hunter22".to_string(),
                "--netrc-file=/run/home/auth/netrc".to_string(),
            ]
        );
        assert_eq!(
            credential_files(&cli, &env).unwrap(),
            vec![("auth/netrc".to_string(), "machine x".to_string())]
        );
        // A field the credential lacks refuses the run.
        let missing = BTreeMap::from([("NETRC".to_string(), "m".to_string())]);
        assert!(expand(&cli, &missing, home).unwrap_err().contains("PASS"));
        // `allow` reads the agent's arguments, after the fixed ones.
        assert_eq!(
            cli.allowed_prefix(&words("search tag:inbox")),
            Some("search")
        );
        // The card shows the fixed arguments unexpanded, apart from the agent's.
        let cfg = Config {
            provider_cli: vec![cli],
            ..Default::default()
        };
        let title =
            approval_title(&cfg, &json!({ "cli": "aws", "args": ["search", "x"] })).unwrap();
        assert!(
            title.contains("[fixed: --config=/c --user=me:{cred.PASS}"),
            "{title}"
        );
        assert!(title.ends_with("] search x"), "{title}");
        assert!(!title.contains("hunter22"));
    }

    fn script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join(name);
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[tokio::test]
    async fn a_run_gets_its_credential_from_the_node_and_nothing_else_of_the_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(
            dir.path(),
            "fake-cli",
            "#!/bin/sh\necho \"args: $*\"\necho \"key: $FAKE_KEY\"\necho \"node: ${CARGO:-none}\"\npwd\nstat -c %a \"$HOME/auth/pass\"\ncat \"$HOME/auth/pass\"; echo\necho oops >&2\nexit 3\n",
        );
        let env = BTreeMap::from([
            ("FAKE_KEY".to_string(), "sekritvalue".to_string()),
            ("HOME".to_string(), "/somewhere/else".to_string()),
        ]);
        let home = tempfile::Builder::new()
            .prefix("tracon-provider-cli-")
            .tempdir()
            .unwrap();
        let out = tempfile::tempdir().unwrap();
        let ran = run(Spawn {
            program: &program,
            argv: words("--fixed s3 ls"),
            env: &env,
            files: vec![("auth/pass".into(), "filesecret".into())],
            home: home.path(),
            out: out.path(),
            output_max: 1 << 20,
            timeout: Duration::from_secs(20),
        })
        .await
        .unwrap();
        assert_eq!(ran.exit, Some(3));
        assert!(!ran.timed_out);
        let file = std::fs::read_to_string(out.path().join("stdout")).unwrap();
        assert!(file.contains("args: --fixed s3 ls"), "{file}");
        // Redacted as it was read: the value never reaches the file.
        assert!(file.contains(&format!("key: {REDACTED}")), "{file}");
        assert!(!file.contains("sekritvalue"), "{file}");
        assert!(file.contains("node: none"), "{file}");
        // Its own directory, not the HOME the credential named.
        assert!(file.contains("tracon-provider-cli-"), "{file}");
        assert!(file.contains("600\nfilesecret"), "{file}");
        assert_eq!(shown(&ran.stdout), file);
        assert_eq!(
            std::fs::read_to_string(out.path().join("stderr")).unwrap(),
            "oops\n"
        );
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(out.path().join("stdout"))
                .unwrap()
                .permissions(),
        ) & 0o777;
        assert_eq!(mode, 0o600);
        // The credential file goes with the run's home.
        let path = home.path().join("auth/pass");
        drop(home);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_run_past_its_timeout_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "slow-cli", "#!/bin/sh\nsleep 30\n");
        let started = std::time::Instant::now();
        let out = tempfile::tempdir().unwrap();
        let ran = run(Spawn {
            program: &program,
            argv: Vec::new(),
            env: &BTreeMap::new(),
            files: Vec::new(),
            home: dir.path(),
            out: out.path(),
            output_max: 1 << 20,
            timeout: Duration::from_millis(300),
        })
        .await
        .unwrap();
        assert!(ran.timed_out);
        assert_eq!(ran.exit, None);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
