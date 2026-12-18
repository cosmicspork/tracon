//! Setting a repository up once.
//!
//! A `[[repo]]` entry — the image, the preparation, the checks and what
//! preparation may reach — is the operator's, and writing one by hand means
//! reading the repository for what it already says. These are the node's
//! tools for that reading: a draft from what the default branch holds (its
//! devcontainer, its lockfiles, its `just` recipe or `package.json`
//! scripts), a trial of a draft in a fresh container, and a proposal the
//! operator answers on a card. The node writes the entry when the operator
//! approves it, never the agent: a proposal is always an approval, whatever
//! the policy says, and an agent can neither waive a check nor open its own
//! sessions' network by proposing.
//!
//! Everything is read from the default branch's commit, not a session's
//! workspace, so what a session wrote cannot shape the draft or the trial.
//! A trial prepares with egress only to the hosts the asking session can
//! already reach: a host the draft names that it cannot is reported as not
//! tried, and asking for it (`request_egress`) is how it becomes reachable.
//! Hosts the operator opened to the session that way are suggested in the
//! draft's `egress`.
//!
//! A draft that names a Dockerfile or `build` steps is tried in the image
//! built from them, never on the stock base in its place: a toolchain that is
//! missing there says nothing about the draft. An image this node already
//! built from the same recipe is reused. Building one runs with the network,
//! outside the boundary, so it is the operator's to allow, as it is when they
//! write the entry themselves.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::boundary::Backend;
use crate::config::{Config, Repo};
use crate::runner::{Mount, RunnerCommand};
use crate::store::Store;
use crate::telemetry::telemetry;

/// Where a drafted field came from, for the agent to check and the operator
/// to read.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Source {
    /// The file it was read from, relative to the repository root, or the
    /// approval it was opened by.
    pub from: String,
    /// What it gave the draft.
    pub gave: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Draft {
    pub repo: PathBuf,
    /// The default branch's commit the draft was read at.
    pub commit: String,
    pub entry: Repo,
    /// The entry the table holds for the repository now, if any.
    pub current: Option<Repo>,
    pub sources: Vec<Source>,
    /// What the draft could not settle, for the agent to decide.
    pub notes: Vec<String>,
}

/// Each lockfile: what preparation runs for it and the preset its downloads
/// come from. One JavaScript lockfile per directory, in this order.
const LOCKFILES: &[(&str, &str, &str)] = &[
    ("Cargo.lock", "cargo fetch --locked", "crates"),
    (
        "bun.lock",
        "bun install --frozen-lockfile --ignore-scripts",
        "npm",
    ),
    (
        "bun.lockb",
        "bun install --frozen-lockfile --ignore-scripts",
        "npm",
    ),
    (
        "pnpm-lock.yaml",
        "pnpm install --frozen-lockfile --ignore-scripts",
        "npm",
    ),
    (
        "yarn.lock",
        "yarn install --frozen-lockfile --ignore-scripts",
        "npm",
    ),
    ("package-lock.json", "npm ci --ignore-scripts", "npm"),
    (
        "composer.lock",
        "composer install --no-scripts --no-interaction",
        "packagist",
    ),
    ("uv.lock", "uv sync --frozen", "pypi"),
];

const JS_LOCKFILES: &[&str] = &[
    "bun.lock",
    "bun.lockb",
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
];

/// The `package.json` scripts a check is drafted from, in order.
const CHECK_SCRIPTS: &[&str] = &["check", "lint", "typecheck", "test"];

/// Directories never looked into for a lockfile.
const SKIPPED_DIRS: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

/// Draft an entry for the repository whose default-branch tree is at `root`.
/// `approved` are hosts the operator opened to the asking session, each with
/// the approval that opened it.
pub fn draft_from_tree(
    repo: &Path,
    root: &Path,
    current: Option<&Repo>,
    approved: &[(String, String)],
) -> (Repo, Vec<Source>, Vec<String>) {
    let mut entry = Repo {
        path: current
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| repo.to_path_buf()),
        // Not the agent's to propose: opening a repository's egress to its
        // sessions is the operator's call, made in Settings or on an egress
        // card, and a proposal keeps whatever the entry says now.
        session_egress: current.is_some_and(|entry| entry.session_egress),
        // Nor which credentials its default branch's preparation is lent.
        prepare_credentials: current
            .map(|entry| entry.prepare_credentials.clone())
            .unwrap_or_default(),
        timeout_secs: current.and_then(|entry| entry.timeout_secs),
        memory: current
            .map(|entry| entry.memory.clone())
            .unwrap_or_default(),
        ..Default::default()
    };
    let mut sources = Vec::new();
    let mut notes = Vec::new();

    draft_image(root, &mut entry, &mut sources, &mut notes);
    keep_toolchain(current, &mut entry, &mut sources);

    let mut presets = BTreeSet::new();
    for dir in lockfile_dirs(root) {
        let at = root.join(&dir);
        let mut js_done = false;
        for (file, command, preset) in LOCKFILES {
            if !at.join(file).is_file() {
                continue;
            }
            if JS_LOCKFILES.contains(file) {
                if js_done {
                    continue;
                }
                js_done = true;
            }
            let command = match dir.as_str() {
                "" => command.to_string(),
                dir => format!("cd {dir} && {command}"),
            };
            sources.push(Source {
                from: join(&dir, file),
                gave: format!("prepare `{command}`, egress `{preset}`"),
            });
            entry.prepare.push(command);
            presets.insert(preset.to_string());
        }
    }
    entry.egress.extend(presets);
    let covered: BTreeSet<String> = entry
        .egress_hosts()
        .unwrap_or_default()
        .into_iter()
        .collect();
    for (host, approval) in approved {
        if !covered.contains(host) && !entry.egress.contains(host) {
            sources.push(Source {
                from: format!("approval {approval}"),
                gave: format!("egress `{host}`, opened to this session by the operator"),
            });
            entry.egress.push(host.clone());
        }
    }

    let checks = draft_checks(root, &mut sources);
    if checks.is_empty() {
        notes.push(
            "no check was found: name the commands that must pass before a change is \
             reviewed (a `just` recipe, a `package.json` script, `cargo test`)"
                .into(),
        );
    }
    entry.checks = Some(checks);
    if entry.prepare.is_empty() {
        notes.push("no lockfile was found, so nothing is prepared before the checks".into());
    }
    if let Err(error) = crate::config::validate_repos(std::slice::from_ref(&entry)) {
        notes.push(format!(
            "the node would refuse this entry as drafted: {error}"
        ));
    }
    (entry, sources, notes)
}

/// The toolchain the node's entry builds now, in place of what the tree
/// suggests: its `build` steps (with the egress they reach), or its
/// Dockerfile and context. A proposal made from the draft then keeps the
/// recipe the repository runs on, unless the agent changes it.
fn keep_toolchain(current: Option<&Repo>, entry: &mut Repo, sources: &mut Vec<Source>) {
    let Some(current) = current else {
        return;
    };
    if !current.build.is_empty() {
        entry.image = None;
        entry.dockerfile = None;
        entry.context = None;
        entry.build = current.build.clone();
        for host in &current.egress {
            if !entry.egress.contains(host) {
                entry.egress.push(host.clone());
            }
        }
        sources.retain(|source| {
            !source.gave.starts_with("dockerfile ") && !source.gave.starts_with("image ")
        });
        sources.push(Source {
            from: "the node's entry".into(),
            gave: format!(
                "build ({} steps) and the egress they reach, as the entry has them now",
                current.build.len()
            ),
        });
    } else if let Some(dockerfile) = &current.dockerfile {
        entry.image = None;
        entry.dockerfile = Some(dockerfile.clone());
        entry.context = current.context.clone();
        sources.retain(|source| {
            !source.gave.starts_with("dockerfile ") && !source.gave.starts_with("image ")
        });
        sources.push(Source {
            from: "the node's entry".into(),
            gave: format!("dockerfile `{dockerfile}`, as the entry has it now"),
        });
    }
}

/// The image: a devcontainer's pinned `image` or its Dockerfile, or a
/// Dockerfile in `.devcontainer/` with no `devcontainer.json` to point at it.
fn draft_image(root: &Path, entry: &mut Repo, sources: &mut Vec<Source>, notes: &mut Vec<String>) {
    let candidates = [".devcontainer/devcontainer.json", ".devcontainer.json"];
    let found = candidates
        .iter()
        .find(|relative| root.join(relative).is_file());
    if let Some(relative) = found {
        let text = std::fs::read_to_string(root.join(relative)).unwrap_or_default();
        let parsed: Option<Value> = serde_json::from_str(&strip_jsonc(&text)).ok();
        let Some(config) = parsed else {
            notes.push(format!(
                "{relative} is not JSON the node can read, so no image was drafted from it"
            ));
            return;
        };
        let base = Path::new(relative).parent().unwrap_or(Path::new(""));
        let dockerfile = config["build"]["dockerfile"]
            .as_str()
            .or_else(|| config["build"]["dockerFile"].as_str())
            .or_else(|| config["dockerFile"].as_str());
        if let Some(dockerfile) = dockerfile {
            let path = normalize(&base.join(dockerfile));
            let context = config["build"]["context"]
                .as_str()
                .or_else(|| config["context"].as_str())
                .and_then(|context| normalize(&base.join(context)))
                // The repository root is `.` to the table.
                .map(|context| {
                    if context.is_empty() {
                        ".".into()
                    } else {
                        context
                    }
                });
            if path
                .as_deref()
                .is_some_and(|path| root.join(path).is_file())
            {
                entry.dockerfile = path.clone();
                // The default context is the Dockerfile's own directory.
                let default = path
                    .as_deref()
                    .and_then(|path| Path::new(path).parent())
                    .map(|dir| dir.to_string_lossy().to_string());
                if context.is_some() && context != default {
                    entry.context = context;
                }
                sources.push(Source {
                    from: relative.to_string(),
                    gave: format!(
                        "dockerfile `{}`; the node builds it from the default branch",
                        path.unwrap_or_default()
                    ),
                });
            } else {
                notes.push(format!(
                    "{relative} names a Dockerfile ({dockerfile}) the default branch does not hold"
                ));
            }
        } else if let Some(image) = config["image"].as_str() {
            if image.contains("@sha256:") {
                entry.image = Some(image.to_string());
                sources.push(Source {
                    from: relative.to_string(),
                    gave: format!("image `{image}`"),
                });
            } else {
                notes.push(format!(
                    "{relative} names `{image}` by tag; an entry's image must be pinned by \
                     digest (`name@sha256:…`), so pull it and pin what you pulled"
                ));
            }
        }
        if config.get("dockerComposeFile").is_some() {
            notes.push(format!(
                "{relative} is a compose setup; only one image is honoured, and a service it \
                 starts belongs in a node's service catalogue instead"
            ));
        }
        for hook in [
            "initializeCommand",
            "onCreateCommand",
            "updateContentCommand",
            "postCreateCommand",
            "postStartCommand",
        ] {
            if config.get(hook).is_some() {
                notes.push(format!(
                    "{relative} has a `{hook}`, which the node never runs: what it installs \
                     belongs in `prepare` or the Dockerfile"
                ));
            }
        }
        return;
    }
    if root.join(".devcontainer/Dockerfile").is_file() {
        entry.dockerfile = Some(".devcontainer/Dockerfile".into());
        sources.push(Source {
            from: ".devcontainer/Dockerfile".into(),
            gave: "dockerfile `.devcontainer/Dockerfile`; the node builds it from the default \
                   branch"
                .into(),
        });
        return;
    }
    notes.push(
        "no devcontainer was found: the checks run on the node's stock sandbox base unless \
         the entry names `build` steps (or a `dockerfile` on that base) to add a toolchain"
            .into(),
    );
}

/// The checks: a `just check` recipe over everything else, then the root
/// `package.json`'s check scripts, then Cargo's tests.
fn draft_checks(root: &Path, sources: &mut Vec<Source>) -> Vec<String> {
    for name in ["justfile", "Justfile", ".justfile"] {
        let Ok(text) = std::fs::read_to_string(root.join(name)) else {
            continue;
        };
        if text.lines().any(is_check_recipe) {
            sources.push(Source {
                from: name.into(),
                gave: "check `just check`".into(),
            });
            return vec!["just check".into()];
        }
    }
    if let Ok(text) = std::fs::read_to_string(root.join("package.json")) {
        let scripts = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|package| package.get("scripts").cloned())
            .unwrap_or(Value::Null);
        let runner = JS_LOCKFILES
            .iter()
            .find(|file| root.join(file).is_file())
            .map(|file| match *file {
                "bun.lock" | "bun.lockb" => "bun",
                "pnpm-lock.yaml" => "pnpm",
                "yarn.lock" => "yarn",
                _ => "npm",
            })
            .unwrap_or("npm");
        let checks: Vec<String> = CHECK_SCRIPTS
            .iter()
            .filter(|name| {
                scripts[**name]
                    .as_str()
                    .is_some_and(|script| !script.contains("no test specified"))
            })
            .map(|name| format!("{runner} run {name}"))
            .collect();
        if !checks.is_empty() {
            for check in &checks {
                sources.push(Source {
                    from: "package.json".into(),
                    gave: format!("check `{check}`"),
                });
            }
            return checks;
        }
    }
    if root.join("Cargo.toml").is_file() {
        let check = if root.join("Cargo.lock").is_file() {
            "cargo test --locked"
        } else {
            "cargo test"
        };
        sources.push(Source {
            from: "Cargo.toml".into(),
            gave: format!("check `{check}`"),
        });
        return vec![check.into()];
    }
    Vec::new()
}

/// A `just` recipe named `check`: `check:` or `check arg:`, not an
/// assignment (`check := …`).
fn is_check_recipe(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("check") else {
        return false;
    };
    if rest.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_') {
        return false;
    }
    match rest.find(':') {
        Some(at) => !rest[at..].starts_with(":="),
        None => false,
    }
}

/// The root and its immediate subdirectories, as paths relative to the root.
fn lockfile_dirs(root: &Path) -> Vec<String> {
    let mut dirs = vec![String::new()];
    let Ok(read) = std::fs::read_dir(root) else {
        return dirs;
    };
    let mut children: Vec<String> = read
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str()))
        .filter(|name| {
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .collect();
    children.sort();
    dirs.extend(children);
    dirs
}

fn join(dir: &str, file: &str) -> String {
    match dir {
        "" => file.to_string(),
        dir => format!("{dir}/{file}"),
    }
}

/// A path inside the repository with `.` and `..` resolved, or `None` for one
/// that leaves it.
fn normalize(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for part in path.components() {
        match part {
            std::path::Component::Normal(name) => parts.push(name.to_string_lossy().to_string()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// `devcontainer.json` is JSON with comments and trailing commas.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for next in chars.by_ref() {
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
            }
            _ => out.push(c),
        }
    }
    // A comma before a closing bracket.
    let mut cleaned = String::with_capacity(out.len());
    let mut in_string = false;
    let mut escaped = false;
    let bytes: Vec<char> = out.chars().collect();
    for (at, &c) in bytes.iter().enumerate() {
        if in_string {
            cleaned.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
        }
        if c == ',' {
            let next = bytes[at + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                continue;
            }
        }
        cleaned.push(c);
    }
    cleaned
}

/// Draft an entry for `repo` from its default branch.
pub async fn draft(
    cfg: &Config,
    repo: &Path,
    approved: &[(String, String)],
) -> Result<Draft, String> {
    let (_, commit) = crate::repo_image::default_commit(repo).await?;
    let tree = crate::review::snapshot_candidate(
        &repo.to_string_lossy(),
        &commit,
        cfg.live().supervision.max_snapshot_bytes,
    )
    .await
    .map_err(|error| error.to_string())?;
    let repos = cfg.repos();
    let current = repos.iter().find(|entry| entry.matches(repo)).cloned();
    let (entry, sources, notes) = draft_from_tree(repo, &tree.root, current.as_ref(), approved);
    Ok(Draft {
        repo: repo.to_path_buf(),
        commit,
        entry,
        current,
        sources,
        notes,
    })
}

/// Put the figure the session's newest passed trial of `draft`'s repository
/// measured into the draft, when the entry states none yet; when it states
/// one, say what the trial measured beside it.
pub fn suggest_from_trials(draft: &mut Draft, session_id: &str) {
    let newest = trials()
        .lock()
        .unwrap()
        .values()
        .filter(|trial| trial.session_id == session_id && trial.repo == draft.repo)
        .filter(|trial| trial.suggested_memory.is_some())
        .max_by_key(|trial| trial.started_ms)
        .cloned();
    let Some(trial) = newest else {
        return;
    };
    let figure = trial.suggested_memory.unwrap_or_default();
    if draft.entry.memory.trim().is_empty() {
        draft.notes.push(format!(
            "`memory = \"{figure}\"` is from what the checks of trial {} used, with a \
             quarter over it",
            trial.id
        ));
        draft.entry.memory = figure;
    } else if draft.entry.memory.trim() != figure {
        draft.notes.push(format!(
            "the entry states `memory = \"{}\"`; trial {} suggests \"{figure}\" from what \
             its checks used",
            draft.entry.memory.trim(),
            trial.id
        ));
    }
}

/// Write `entry` as the table's entry for `repo`, in place of the one that
/// matches it now or after the rest. Only an approved proposal calls this.
/// Only the fields a proposal carries change; what the entry says about its
/// sessions' egress, which credentials it lends its default branch's
/// preparation, and every other field are kept as they were (see
/// [`proposed_onto`]).
pub fn save(
    cfg: &Config,
    store: &std::sync::Arc<crate::store::Store>,
    repo: &Path,
    entry: Repo,
    actor: &str,
) -> Result<String, String> {
    let (path, _) = crate::config::edit::update_repos(cfg, store, actor, |entries| {
        let path = match entries.iter_mut().find(|current| current.matches(repo)) {
            Some(current) => {
                *current = proposed_onto(current, entry);
                current.path.display().to_string()
            }
            None => {
                let path = crate::forge::entry_path(&Config::state_dir(), repo);
                let shown = path.display().to_string();
                entries.push(Repo {
                    path,
                    session_egress: false,
                    prepare_credentials: Vec::new(),
                    ..entry
                });
                shown
            }
        };
        crate::config::validate_repos(entries)?;
        Ok::<_, String>(path)
    })?;
    Ok(path)
}

/// `current` with the fields a proposal carries (`ENTRY_FIELDS` in the
/// setup tools) taken from `proposed`, and every other field kept: its path,
/// its sessions' egress, the credentials it lends, what else its sessions
/// read, what they need to run, and the rest. A proposal cannot name those,
/// so allowing one never erases them.
pub fn proposed_onto(current: &Repo, proposed: Repo) -> Repo {
    Repo {
        image: proposed.image,
        dockerfile: proposed.dockerfile,
        context: proposed.context,
        build: proposed.build,
        checks: proposed.checks,
        prepare: proposed.prepare,
        egress: proposed.egress,
        timeout_secs: proposed.timeout_secs,
        // A proposal that states no figure keeps the operator's.
        memory: match proposed.memory.is_empty() {
            true => current.memory.clone(),
            false => proposed.memory,
        },
        ..current.clone()
    }
}

/// One step of a trial.
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    /// `build`, `prepare` or `check`.
    pub phase: &'static str,
    pub command: String,
    pub ok: bool,
    pub exit: Option<i32>,
    pub ms: u64,
    /// The end of what it printed.
    pub tail: String,
    /// The most memory a check used, in MiB, as its sandbox measured it
    /// (see [`measured_shell`]). `None` for other steps, and for a check
    /// whose sandbox could not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_memory_mib: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Trial {
    pub id: String,
    pub session_id: String,
    pub repo: PathBuf,
    /// `running`, `passed` or `failed`.
    pub state: &'static str,
    pub commit: Option<String>,
    pub image: Option<String>,
    pub image_source: Option<String>,
    pub entry: Repo,
    /// The hosts preparation could reach.
    pub egress_tried: Vec<String>,
    /// Hosts the entry names that this session cannot reach, so the trial
    /// prepared without them.
    pub egress_not_tried: Vec<String>,
    pub steps: Vec<Step>,
    /// Hosts preparation asked for and was refused, first refused first:
    /// filled in while it runs, so a trial that will not recover says so
    /// before its time runs out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// The credentials the operator's entry lends its default branch's
    /// preparation, by name: a trial runs code an agent chose, so it is lent
    /// none of them, and a package needing one fails here and nowhere else.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credentials_not_lent: Vec<String>,
    /// What that means for the trial, said when any were not lent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credentials_note: Option<&'static str>,
    /// Why the trial stopped before its steps, if it did.
    pub error: Option<String>,
    /// The `memory` figure the entry could state, from what its checks used
    /// ([`suggest_memory`]): set once every check passed and each was
    /// measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_memory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_note: Option<String>,
    /// The memory limit its preparation and checks ran under: the bytes, the
    /// key that set it (`memory` for the trial's own figure) and the
    /// runtime. Set once the trial knows its runtime; `bytes` is absent where
    /// the runtime gave the sandboxes no limit of the node's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_limit: Option<serde_json::Value>,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    /// What preparation's grant refused, read whenever the trial is.
    #[serde(skip)]
    refusals: Arc<std::sync::OnceLock<crate::environment::Refusals>>,
    /// Set when the session cancels the trial; its run stops at the next poll.
    #[serde(skip)]
    cancelled: Arc<AtomicBool>,
}

impl Trial {
    /// The trial with what its preparation was refused so far.
    fn read(mut self) -> Self {
        if let Some(refusals) = self.refusals.get() {
            self.refused = refusals.hosts();
        }
        self
    }
}

/// A trial's run is no longer wanted once its session cancelled it.
struct Cancelling<'a>(&'a AtomicBool);

impl crate::review::checks::Cancel for Cancelling<'_> {
    fn cancelled(&self) -> Option<String> {
        self.0
            .load(Ordering::Relaxed)
            .then(|| "the session cancelled the trial".to_string())
    }
}

/// What a cancelled trial says it stopped for.
pub const CANCELLED: &str = "cancelled";

/// What a trial that was not lent the entry's credentials is told.
pub const CREDENTIALS_NOTE: &str = "this trial ran without the credentials in \
    `credentials_not_lent`, as every trial does, so a package that needs one fails here; \
    required checks install from the base cache, which the default branch's preparation warms \
    with them";

/// The names of the credentials the operator's entry for `repo` lends its
/// default branch's preparation, which no trial is lent. Names only: a value
/// never reaches a trial, nor its report.
fn credentials_not_lent(cfg: &Config, repo: &Path) -> Vec<String> {
    cfg.repos()
        .iter()
        .find(|entry| entry.matches(repo))
        .map(|entry| entry.prepare_credentials.clone())
        .unwrap_or_default()
}

/// Trials, newest last per session. Held in memory: a trial is advice for
/// the session that asked, and a restart that drops one loses a report, not
/// a decision.
fn trials() -> &'static Mutex<HashMap<String, Trial>> {
    static TRIALS: std::sync::OnceLock<Mutex<HashMap<String, Trial>>> = std::sync::OnceLock::new();
    TRIALS.get_or_init(Default::default)
}

pub fn trial(id: &str) -> Option<Trial> {
    trials().lock().unwrap().get(id).cloned().map(Trial::read)
}

/// The trial a session has running, if any: one at a time.
pub fn running_for(session_id: &str) -> Option<Trial> {
    trials()
        .lock()
        .unwrap()
        .values()
        .find(|trial| trial.session_id == session_id && trial.state == "running")
        .cloned()
        .map(Trial::read)
}

/// Stop a running trial: it ends now, as `failed` with the error
/// [`CANCELLED`], so its session may start another at once, while its run
/// kills what it started and removes its volumes behind it. A trial already
/// over is returned as it ended.
pub fn cancel(id: &str) -> Option<Trial> {
    let mut all = trials().lock().unwrap();
    let trial = all.get_mut(id)?;
    if trial.state == "running" {
        trial.cancelled.store(true, Ordering::Relaxed);
        trial.state = "failed";
        trial.error = Some(CANCELLED.into());
        trial.finished_ms = Some(crate::store::now_ms());
    }
    Some(trial.clone().read())
}

fn update(id: &str, change: impl FnOnce(&mut Trial)) {
    if let Some(trial) = trials().lock().unwrap().get_mut(id) {
        change(trial);
    }
}

/// The image the operator is asked to build before `entry` can be tried: the
/// recipe its Dockerfile names on the default branch, when this node has built
/// nothing from it yet. `None` when the trial needs no build, when the
/// operator's own entry already names this recipe (the node builds that one
/// unasked anyway), and when it cannot have one (no builder, a Dockerfile the
/// default branch does not hold), which the trial itself then reports.
pub async fn build_needed(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    repo: &Path,
    entry: &Repo,
) -> Option<crate::repo_image::Recipe> {
    if !builds_image(entry) {
        return None;
    }
    let images = backend.image_store()?;
    let recipe = crate::repo_image::recipe(cfg, repo, entry, &crate::repo_image::RunAs::sandbox())
        .await
        .ok()?;
    if held_recipe(cfg, repo).await.as_deref() == Some(&recipe.hash) {
        return None;
    }
    match crate::repo_image::already_built(images, store, repo, &recipe.hash).await {
        Some(_) => None,
        None => Some(recipe),
    }
}

/// Whether a trial of `entry` runs in an image built for it: one its
/// Dockerfile or its `build` steps make, rather than the stock base as it is.
fn builds_image(entry: &Repo) -> bool {
    entry.image.is_none() && (entry.dockerfile.is_some() || !entry.build.is_empty())
}

/// What a trial's image is built from, in words: the Dockerfile, or the steps.
fn built_from(recipe: &crate::repo_image::Recipe) -> String {
    match recipe.steps.len() {
        0 => recipe.dockerfile.clone(),
        1 => "its 1 build step".into(),
        steps => format!("its {steps} build steps"),
    }
}

/// The recipe of the Dockerfile or build steps the operator's entry for
/// `repo` names, if it names either: what the node builds for it without
/// asking.
async fn held_recipe(cfg: &Config, repo: &Path) -> Option<String> {
    let held = crate::repo_image::building_entry(cfg, repo)?;
    crate::repo_image::recipe(cfg, repo, &held, &crate::repo_image::RunAs::sandbox())
        .await
        .ok()
        .map(|recipe| recipe.hash)
}

/// Start trying `entry` for `repo` on behalf of `session_id`, with
/// preparation reaching only `reachable` of the hosts the entry names. The
/// trial runs on; read it back with [`trial`].
///
/// `build` is the recipe the operator allowed this trial to build, when they
/// did: without it, a Dockerfile this node has not built stops the trial.
#[allow(clippy::too_many_arguments)]
pub fn start(
    backend: Arc<dyn Backend>,
    cfg: Arc<Config>,
    store: Arc<Store>,
    session_id: &str,
    repo: PathBuf,
    entry: Repo,
    reachable: impl Fn(&str) -> bool,
    build: Option<String>,
) -> Result<Trial, String> {
    let hosts = entry.egress_hosts()?;
    trial_memory(&entry)?;
    let (egress_tried, egress_not_tried): (Vec<String>, Vec<String>) =
        hosts.into_iter().partition(|host| reachable(host));
    let id = uuid::Uuid::now_v7().simple().to_string();
    let credentials_not_lent = credentials_not_lent(&cfg, &repo);
    let trial = Trial {
        id: id.clone(),
        session_id: session_id.to_string(),
        repo: repo.clone(),
        state: "running",
        commit: None,
        image: None,
        image_source: None,
        entry: entry.clone(),
        egress_tried: egress_tried.clone(),
        egress_not_tried,
        steps: Vec::new(),
        refused: Vec::new(),
        credentials_note: (!credentials_not_lent.is_empty()).then_some(CREDENTIALS_NOTE),
        credentials_not_lent,
        error: None,
        suggested_memory: None,
        memory_note: None,
        memory_limit: None,
        started_ms: crate::store::now_ms(),
        finished_ms: None,
        refusals: Default::default(),
        cancelled: Default::default(),
    };
    let (refusals, cancelled) = (trial.refusals.clone(), trial.cancelled.clone());
    {
        let mut all = trials().lock().unwrap();
        // Keep the newest few per session.
        let mut mine: Vec<(i64, String)> = all
            .values()
            .filter(|old| old.session_id == session_id && old.state != "running")
            .map(|old| (old.started_ms, old.id.clone()))
            .collect();
        mine.sort();
        let excess = mine.len().saturating_sub(4);
        for (_, old) in mine.into_iter().take(excess) {
            all.remove(&old);
        }
        all.insert(id.clone(), trial.clone());
    }
    tokio::spawn(async move {
        let outcome = run(
            backend.as_ref(),
            &cfg,
            &store,
            &id,
            &repo,
            &entry,
            egress_tried,
            build.as_deref(),
            (&refusals, &cancelled),
        )
        .await;
        update(&id, |trial| {
            // A cancelled trial already ended as it was cancelled.
            if trial.state != "running" {
                return;
            }
            if let Err(error) = outcome {
                trial.error = Some(error);
            }
            let passed = trial.error.is_none() && trial.steps.iter().all(|step| step.ok);
            trial.state = if passed { "passed" } else { "failed" };
            if passed {
                let peaks: Vec<Option<u64>> = trial
                    .steps
                    .iter()
                    .filter(|step| step.phase == "check")
                    .map(|step| step.peak_memory_mib)
                    .collect();
                if let Some(figure) = suggest_memory(&peaks) {
                    let most = peaks.iter().flatten().max().copied().unwrap_or(0);
                    trial.memory_note = Some(format!(
                        "the most memory a check used was {most} MiB; `memory = \"{figure}\"` \
                         leaves a quarter over it. Propose it with the entry, so checks run in \
                         a sandbox that size and sessions in the harness's memory plus it"
                    ));
                    trial.suggested_memory = Some(figure);
                }
            }
            trial.finished_ms = Some(crate::store::now_ms());
        });
    });
    Ok(trial)
}

/// Prepare the default branch the way the entry says, in a volume and a
/// cache of the trial's own, then run each check on a copy of the result
/// with the cache read-only and no egress — the shape a required check
/// runs in. Every volume is removed when it ends, cancelled or not.
#[allow(clippy::too_many_arguments)]
async fn run(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    id: &str,
    repo: &Path,
    entry: &Repo,
    egress: Vec<String>,
    build: Option<&str>,
    (refusals, cancelled): (
        &std::sync::OnceLock<crate::environment::Refusals>,
        &AtomicBool,
    ),
) -> Result<(), String> {
    let stop = Cancelling(cancelled);
    let (_, commit) = crate::repo_image::default_commit(repo).await?;
    let mut environment = crate::environment::environment_with(cfg, store, Some(repo), Some(entry));
    environment.egress = egress;
    // The trial's own figure sizes its sandboxes, as the committed entry's
    // would once it states it; without one, the committed entry's does.
    environment.memory = trial_memory(entry)?;
    let limit = memory_limit(cfg, backend.kind(), environment.memory, repo);
    update(id, |trial| {
        trial.commit = Some(commit.clone());
        trial.memory_limit = limit;
    });
    if builds_image(entry) {
        // What `environment_with` found is the image of the entry the node
        // holds, if any; the draft's own recipe is what is tried.
        let Some(image) = dockerfile_image(backend, cfg, store, id, repo, entry, build).await?
        else {
            return Ok(());
        };
        if cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        environment.cache_volume = crate::environment::base_cache_volume(Some(repo), &image);
        environment.image = image;
        environment.image_source = image_source(entry);
    }
    update(id, |trial| {
        trial.image = Some(environment.image.clone());
        trial.image_source = Some(environment.image_source.to_string());
    });
    let tree = crate::review::snapshot_candidate(
        &repo.to_string_lossy(),
        &commit,
        cfg.live().supervision.max_snapshot_bytes,
    )
    .await
    .map_err(|error| error.to_string())?;
    let work = crate::config::resource_name(&format!("try-{id}"));
    let cache = crate::config::resource_name(&format!("try-cache-{id}"));
    let runner = backend.runner(Vec::new());
    let timeout = Duration::from_secs(environment.timeout_secs);
    // What a check prints its peak memory after; the trial's own, so a
    // check printing something like it is not read as the figure.
    let marker = format!("tracon-peak-{id}");
    let outcome = async {
        backend
            .import_writable(&work, &tree.root)
            .await
            .map_err(|error| format!("could not stage the trial: {error}"))?;
        // A cold cache is a slower trial, not a failed one.
        let _ = backend
            .clone_volume(&environment.cache_volume, &cache)
            .await;
        if !environment.prepare.is_empty() {
            let started = std::time::Instant::now();
            let prepared = crate::review::checks::run_preparation_watched(
                backend,
                runner.as_ref(),
                &environment,
                (&work, &cache),
                &crate::config::resource_name(&format!("t-{}", &id[..12])),
                tokio::time::Instant::now() + timeout,
                &stop,
                "the checks were not run",
                refusals,
            )
            .await;
            let step = Step {
                phase: "prepare",
                command: environment.prepare.join(" && "),
                ok: prepared.is_ok(),
                exit: None,
                ms: started.elapsed().as_millis() as u64,
                tail: prepared
                    .as_ref()
                    .err()
                    .map(|stopped| tail(&stopped.to_string()))
                    .unwrap_or_default(),
                peak_memory_mib: None,
            };
            let ok = step.ok;
            update(id, |trial| trial.steps.push(step));
            if !ok {
                return Ok(());
            }
        }
        for (index, command) in environment.checks.iter().enumerate() {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            let copy = crate::config::resource_name(&format!("try-{id}-c{index}"));
            let started = std::time::Instant::now();
            let step = match backend.clone_volume(&work, &copy).await {
                Err(error) => Step {
                    phase: "check",
                    command: command.clone(),
                    ok: false,
                    exit: None,
                    ms: 0,
                    tail: format!("could not stage the check: {error}"),
                    peak_memory_mib: None,
                },
                Ok(()) => {
                    let env = crate::environment::check_env();
                    let name = crate::config::resource_name(&format!("t-{}-c{index}", &id[..12]));
                    let running = runner.capture_name(&name);
                    let cmd = RunnerCommand {
                        argv: measured_shell(command, &marker),
                        env,
                        secret_env: Default::default(),
                        mounts: vec![
                            Mount::volume(copy.clone(), "/work", false),
                            Mount::volume(cache.clone(), "/cache", true),
                        ],
                        workdir: Some("/work".into()),
                        name,
                        image: Some(environment.image.clone()),
                        labels: crate::runner::RunLabels {
                            repo: environment.repo.clone(),
                            memory: environment.memory,
                            ..crate::runner::RunLabels::of(crate::runner::RunKind::Check)
                        },
                        deadline: None,
                    };
                    let finished = tokio::select! {
                        finished = tokio::time::timeout(timeout, runner.run_capture(cmd)) => finished,
                        () = until_cancelled(cancelled) => {
                            let _ = runner.kill(&running).await;
                            let _ = backend.remove_volume(&copy).await;
                            telemetry().check_finished(
                                "trial",
                                environment.repo.as_deref(),
                                "cancelled",
                                Some(started.elapsed()),
                            );
                            break;
                        }
                    };
                    let step = match finished {
                        Err(_) => {
                            let _ = runner.kill(&running).await;
                            Step {
                                phase: "check",
                                command: command.clone(),
                                ok: false,
                                exit: None,
                                ms: started.elapsed().as_millis() as u64,
                                tail: format!(
                                    "timed out after {}s; set `timeout_secs` if it needs longer",
                                    timeout.as_secs()
                                ),
                                peak_memory_mib: None,
                            }
                        }
                        Ok(Err(error)) => Step {
                            phase: "check",
                            command: command.clone(),
                            ok: false,
                            exit: None,
                            ms: started.elapsed().as_millis() as u64,
                            tail: format!("could not run: {error}"),
                            peak_memory_mib: None,
                        },
                        Ok(Ok(output)) => {
                            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                            text.push_str(&String::from_utf8_lossy(&output.stderr));
                            let (text, peak) = split_peak(&text, &marker);
                            let ok = output.status.success();
                            let mut failures = if ok {
                                String::new()
                            } else {
                                crate::review::output::failure_lines(&text)
                            };
                            // Said beside the limit the trial reports, so
                            // running out is not read as a failing test.
                            if crate::runner::reported_oom(&output) {
                                failures = format!("killed: out of memory\n{failures}");
                            }
                            Step {
                                phase: "check",
                                command: command.clone(),
                                ok,
                                exit: output.status.code(),
                                ms: started.elapsed().as_millis() as u64,
                                tail: crate::review::output::with_failures(&failures, &tail(&text)),
                                peak_memory_mib: peak.map(|bytes| bytes.div_ceil(MIB)),
                            }
                        }
                    };
                    // A trial records no outcome of its own; read off the
                    // step as a review's check would have recorded it.
                    telemetry().check_finished(
                        "trial",
                        environment.repo.as_deref(),
                        match (step.ok, step.exit) {
                            (true, _) => "passed",
                            (false, Some(_)) => "failed",
                            (false, None) => "interrupted",
                        },
                        Some(started.elapsed()),
                    );
                    let _ = backend.remove_volume(&copy).await;
                    step
                }
            };
            update(id, |trial| trial.steps.push(step));
        }
        Ok(())
    }
    .await;
    let _ = backend.remove_volume(&work).await;
    let _ = backend.remove_volume(&cache).await;
    outcome
}

/// The trial's own `memory` figure, in bytes: `None` when it states none.
fn trial_memory(entry: &Repo) -> Result<Option<u64>, String> {
    match entry.memory.trim() {
        "" => Ok(None),
        figure => crate::config::limits::parse_size(figure)
            .map(Some)
            .map_err(|error| format!("`memory = \"{figure}\"`: {error}")),
    }
}

/// The limit a trial's checks run under on the `backend` runtime, as the
/// trial reports it: its own figure where it states one, else the
/// committed entry's, else the runtime's. `None` for a runtime this node
/// cannot name.
fn memory_limit(
    cfg: &Config,
    backend: &str,
    own: Option<u64>,
    repo: &Path,
) -> Option<serde_json::Value> {
    use crate::provider::memory;
    let runtime = crate::provider::ProviderKind::parse(backend)?;
    let figure = own.or_else(|| memory::repo_figure(cfg, repo));
    let limit = memory::limit(cfg, runtime, figure, None, true);
    let key = match (own.is_some(), limit.key) {
        (true, "repo.memory") => "memory",
        (_, key) => key,
    };
    Some(serde_json::json!({
        "runtime": runtime.as_str(),
        "bytes": limit.bytes,
        "key": key,
    }))
}

/// What a trial of `entry` says its image is.
fn image_source(entry: &Repo) -> &'static str {
    match entry.build.is_empty() {
        true => crate::environment::REPOSITORY_DOCKERFILE,
        false => crate::environment::REPOSITORY_BUILD,
    }
}

/// The image a trial of `entry`, which names a Dockerfile or build steps,
/// runs in: one this node already built from the same recipe, or the one
/// built now, when the operator allowed this trial to build `build` or their
/// own entry names the same recipe. `None` when that build failed, which is
/// the trial's `build` step rather than an error.
async fn dockerfile_image(
    backend: &dyn Backend,
    cfg: &Config,
    store: &Store,
    id: &str,
    repo: &Path,
    entry: &Repo,
    build: Option<&str>,
) -> Result<Option<String>, String> {
    let makers = crate::repo_image::Makers::of(backend).ok_or_else(|| {
        format!(
            "the {} runtime cannot build images, so a `{}` cannot be tried on this node",
            backend.kind(),
            if entry.build.is_empty() {
                "dockerfile"
            } else {
                "build"
            }
        )
    })?;
    // A trial's image stands where the entry's would: on the node's tools
    // image, built first if it is not yet.
    crate::tools_image::ensure(backend, cfg, store, false).await?;
    let recipe =
        crate::repo_image::recipe(cfg, repo, entry, &crate::repo_image::RunAs::sandbox()).await?;
    if let Some(image) =
        crate::repo_image::already_built(makers.store, store, repo, &recipe.hash).await
    {
        return Ok(Some(image));
    }
    let held = held_recipe(cfg, repo).await.as_deref() == Some(&recipe.hash);
    match build {
        _ if held => {}
        None => {
            return Err(format!(
                "no image is built from {} on this node yet; call repo_setup_try again to ask \
                 the operator to build it",
                built_from(&recipe)
            ))
        }
        Some(allowed) if allowed != recipe.hash => {
            return Err(match recipe.steps.is_empty() {
                true => format!(
                    "{} or its build context changed on {} since the operator allowed the \
                     build; call repo_setup_try again to ask for this one",
                    recipe.dockerfile, recipe.source_ref
                ),
                false => "the build steps, their egress or the stock base are not the ones the \
                     operator allowed to build; call repo_setup_try again to ask for these"
                    .into(),
            })
        }
        Some(_) => {}
    }
    update(id, |trial| {
        trial.image_source = Some(format!("{} (building)", image_source(entry)))
    });
    let started = std::time::Instant::now();
    let built = match held {
        // The entry's own image, built as its next run would build it.
        true => {
            let ensured = crate::repo_image::ensure_base(backend, cfg, store, repo, false).await;
            match crate::repo_image::already_built(makers.store, store, repo, &recipe.hash).await {
                Some(image) => Ok(image),
                None => Err(match ensured {
                    crate::repo_image::Ensured::Stale { error, .. } => error,
                    crate::repo_image::Ensured::Unavailable { reason } => reason,
                    _ => "the image built is not the one this trial read".into(),
                }),
            }
        }
        false => crate::repo_image::build_for_trial(&makers, cfg, store, repo, &recipe)
            .await
            .map(|built| built.image)
            .map_err(|failure| format!("{}\n{}", failure.log_tail, failure.error)),
    };
    let step = Step {
        phase: "build",
        command: format!(
            "build {} from {} ({})",
            built_from(&recipe),
            recipe.source_ref,
            recipe
                .source_commit
                .get(..12)
                .unwrap_or(&recipe.source_commit)
        ),
        ok: built.is_ok(),
        exit: None,
        ms: started.elapsed().as_millis() as u64,
        tail: match &built {
            Ok(_) => String::new(),
            Err(said) => tail(said),
        },
        peak_memory_mib: None,
    };
    update(id, |trial| {
        if !step.ok {
            trial.image_source = Some(format!("{} (build failed)", image_source(entry)));
        }
        trial.steps.push(step)
    });
    Ok(built.ok())
}

const MIB: u64 = 1024 * 1024;

/// Runs `command` as [`crate::review::output::merged_shell`] does, then
/// prints `<marker> <bytes>` on a line of its own: the most memory the
/// sandbox used while it ran. A container reads its cgroup's `memory.peak`;
/// one whose kernel has no such file samples `memory.current` each second;
/// a VM, whose root cgroup has neither, samples `/proc/meminfo`. The
/// command's exit status is kept.
pub(crate) fn measured_shell(command: &str, marker: &str) -> Vec<String> {
    vec![
        "sh".into(),
        "-c".into(),
        MEASURED_SCRIPT.into(),
        "sh".into(),
        marker.into(),
        command.into(),
    ]
}

const MEASURED_SCRIPT: &str = r#"exec 2>&1
m=$1
g=/sys/fs/cgroup
used() {
  if [ -r $g/memory.current ]; then cat $g/memory.current; return; fi
  t=0; a=0
  while read -r k v _; do
    case $k in MemTotal:) t=$v ;; MemAvailable:) a=$v ;; esac
  done < /proc/meminfo
  echo $(( (t - a) * 1024 ))
}
if [ -r $g/memory.peak ]; then
  sh -lc "$2"; rc=$?
  printf '\n%s %s\n' "$m" "$(cat $g/memory.peak)"
  exit $rc
fi
(
  max=0
  trap 'printf "\n%s %s\n" "$m" "$max"; exit 0' TERM
  while :; do
    u=$(used 2>/dev/null) || u=0
    [ "${u:-0}" -gt "$max" ] 2>/dev/null && max=$u
    sleep 1 & wait $!
  done
) &
s=$!
sh -lc "$2"; rc=$?
kill $s 2>/dev/null; wait $s 2>/dev/null
exit $rc
"#;

/// What a measured check printed, without the line its sandbox printed
/// its peak on, and that peak in bytes. The last such line counts.
fn split_peak(text: &str, marker: &str) -> (String, Option<u64>) {
    let mut peak = None;
    let mut kept = Vec::new();
    for line in text.split('\n') {
        match line
            .strip_prefix(marker)
            .and_then(|rest| rest.strip_prefix(' '))
        {
            Some(bytes) => peak = bytes.trim().parse::<u64>().ok().filter(|b| *b > 0).or(peak),
            None => kept.push(line),
        }
    }
    let mut kept = kept.join("\n");
    // The marker's line began with a newline of its own.
    while kept.ends_with("\n\n") {
        kept.pop();
    }
    (kept, peak)
}

/// The `memory` figure for checks that used at most these many MiB: the
/// most of them with a quarter over it, rounded up to whole GiB, and never
/// under 1G. `None` unless there is at least one check and every one was
/// measured: a figure from part of the suite would be too small.
pub fn suggest_memory(peaks_mib: &[Option<u64>]) -> Option<String> {
    if peaks_mib.is_empty() || peaks_mib.iter().any(Option::is_none) {
        return None;
    }
    let most = peaks_mib.iter().flatten().max().copied()?;
    let with_headroom = most + most.div_ceil(4);
    let gib = with_headroom.div_ceil(1024).max(1);
    Some(format!("{gib}G"))
}

/// Returns once `cancelled` is set.
async fn until_cancelled(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The last lines of what a step printed: enough to see why it failed.
fn tail(text: &str) -> String {
    const MAX: usize = 3000;
    let text = text.trim_end();
    if text.len() <= MAX {
        return text.to_string();
    }
    let mut start = text.len() - MAX;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_trials_own_memory_sizes_its_checks_over_the_committed_entrys() {
        const GI: u64 = 1 << 30;
        let mut cfg = Config::default();
        cfg.runtime.common_mut("podman").memory = "2G".into();
        let repo = Path::new("/src/tracon");
        cfg.repo = vec![Repo {
            path: repo.into(),
            memory: "4G".into(),
            ..Default::default()
        }];
        let trial = Repo {
            memory: "12G".into(),
            ..Default::default()
        };
        let own = trial_memory(&trial).unwrap();
        assert_eq!(own, Some(12 * GI));
        assert_eq!(
            memory_limit(&cfg, "podman", own, repo),
            Some(serde_json::json!({"runtime": "podman", "bytes": 12 * GI, "key": "memory"}))
        );
        // Stating none, the trial runs as the committed entry says.
        let none = trial_memory(&Repo::default()).unwrap();
        assert_eq!(none, None);
        assert_eq!(
            memory_limit(&cfg, "podman", none, repo),
            Some(serde_json::json!({"runtime": "podman", "bytes": 4 * GI, "key": "repo.memory"}))
        );
        // And with no committed figure either, as the runtime says.
        assert_eq!(
            memory_limit(&cfg, "podman", None, Path::new("/src/other")),
            Some(
                serde_json::json!({"runtime": "podman", "bytes": 2 * GI, "key": "runtime.podman.memory"})
            )
        );
        assert!(trial_memory(&Repo {
            memory: "lots".into(),
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    fn the_suggested_figure_is_the_most_a_check_used_with_a_quarter_over_it() {
        assert_eq!(
            suggest_memory(&[Some(1600), Some(300)]).as_deref(),
            Some("2G")
        );
        // 1700 MiB + a quarter is 2125 MiB: over 2 GiB, so 3G.
        assert_eq!(suggest_memory(&[Some(1700)]).as_deref(), Some("3G"));
        assert_eq!(suggest_memory(&[Some(40)]).as_deref(), Some("1G"));
        // Part of the suite is not the suite.
        assert_eq!(suggest_memory(&[Some(400), None]), None);
        assert_eq!(suggest_memory(&[]), None);
    }

    #[test]
    fn a_checks_peak_line_is_read_and_left_out_of_what_it_printed() {
        let marker = "tracon-peak-abc";
        let (text, peak) = split_peak("ok 12 tests\n\ntracon-peak-abc 2147483648\n", marker);
        assert_eq!(text, "ok 12 tests\n");
        assert_eq!(peak, Some(2147483648));
        let (text, peak) = split_peak("tracon-peak-abcd 5\nmore", marker);
        assert_eq!(text, "tracon-peak-abcd 5\nmore");
        assert_eq!(peak, None);
        let (_, peak) = split_peak("tracon-peak-abc nonsense\n", marker);
        assert_eq!(peak, None);
    }

    #[test]
    fn a_measured_check_keeps_its_exit_status_and_reports_a_peak() {
        for (command, code) in [("echo hi", 0), ("echo no; exit 3", 3)] {
            let argv = measured_shell(command, "tracon-peak-t");
            let out = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(code), "{command}");
            let text = String::from_utf8_lossy(&out.stdout);
            let (printed, peak) = split_peak(&text, "tracon-peak-t");
            assert!(
                printed.contains(if code == 0 { "hi" } else { "no" }),
                "{text}"
            );
            assert!(peak.is_some_and(|bytes| bytes > 0), "{text}");
        }
    }

    #[test]
    fn a_proposal_without_a_figure_keeps_the_operators() {
        let current = Repo {
            memory: "4G".into(),
            ..Default::default()
        };
        let kept = proposed_onto(&current, Repo::default());
        assert_eq!(kept.memory, "4G");
        let changed = proposed_onto(
            &current,
            Repo {
                memory: "2G".into(),
                ..Default::default()
            },
        );
        assert_eq!(changed.memory, "2G");
    }

    #[test]
    fn a_draft_reads_what_the_repository_already_says() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            ".devcontainer/devcontainer.json",
            r#"{
                // the dev image
                "build": { "dockerfile": "Dockerfile", "context": ".." },
                "postCreateCommand": "bun install", /* never run */
                "customizations": { "url": "http://x//y" },
            }"#,
        );
        write(root, ".devcontainer/Dockerfile", "FROM debian\n");
        write(root, "Cargo.lock", "");
        write(root, "Cargo.toml", "[package]\n");
        write(root, "spa/bun.lock", "");
        write(root, "spa/package-lock.json", "");
        write(root, "node_modules/x/yarn.lock", "");
        write(
            root,
            "justfile",
            "set shell := [\"bash\"]\ncheck_dir := \"x\"\ncheck: lint\n    cargo test\n",
        );
        let (entry, sources, notes) = draft_from_tree(
            Path::new("/src/app"),
            root,
            None,
            &[
                ("example.test".into(), "a1".into()),
                ("crates.io".into(), "a2".into()),
            ],
        );
        assert_eq!(entry.path, Path::new("/src/app"));
        assert_eq!(
            entry.dockerfile.as_deref(),
            Some(".devcontainer/Dockerfile")
        );
        assert_eq!(entry.context.as_deref(), Some("."));
        assert_eq!(
            entry.prepare,
            [
                "cargo fetch --locked",
                "cd spa && bun install --frozen-lockfile --ignore-scripts"
            ]
        );
        // A preset's own hosts are not repeated; a host the operator opened
        // to the session is suggested, with the approval that opened it.
        assert_eq!(entry.egress, ["crates", "npm", "example.test"]);
        assert!(sources.iter().any(|s| s.from == "approval a1"));
        assert_eq!(
            entry.checks.as_deref(),
            Some(&["just check".to_string()][..])
        );
        assert!(!entry.session_egress);
        assert!(
            notes.iter().any(|n| n.contains("postCreateCommand")),
            "{notes:?}"
        );
    }

    #[test]
    fn a_draft_keeps_the_toolchain_the_entry_builds_now() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            ".devcontainer/devcontainer.json",
            r#"{"build":{"dockerfile":"Dockerfile"}}"#,
        );
        write(root, ".devcontainer/Dockerfile", "FROM debian\n");
        write(root, "bun.lock", "");
        let current = Repo {
            path: "github.com/o/app".into(),
            build: vec!["curl -fsSL https://bun.sh/install | sh".into()],
            egress: vec!["bun.sh".into()],
            also_read: vec!["github.com/o/lib".into()],
            ..Default::default()
        };
        let (entry, sources, _) = draft_from_tree(Path::new("/src/app"), root, Some(&current), &[]);
        assert_eq!(entry.build, current.build);
        assert_eq!(entry.dockerfile, None);
        assert_eq!(entry.context, None);
        assert_eq!(entry.egress, ["bun.sh", "npm"]);
        assert!(
            sources.iter().any(|s| s.from == "the node's entry"),
            "{sources:?}"
        );
        assert!(
            !sources.iter().any(|s| s.gave.starts_with("dockerfile ")),
            "{sources:?}"
        );

        let current = Repo {
            path: "github.com/o/app".into(),
            dockerfile: Some("tools/Dockerfile".into()),
            context: Some(".".into()),
            ..Default::default()
        };
        let (entry, _, _) = draft_from_tree(Path::new("/src/app"), root, Some(&current), &[]);
        assert_eq!(entry.dockerfile.as_deref(), Some("tools/Dockerfile"));
        assert_eq!(entry.context.as_deref(), Some("."));
        assert!(entry.build.is_empty());
    }

    #[test]
    fn an_allowed_proposal_changes_only_what_it_names() {
        let current = Repo {
            path: "github.com/o/app".into(),
            build: vec!["apt-get install -y php8.5-cli".into()],
            checks: Some(vec!["just check".into()]),
            egress: vec!["apt".into()],
            session_egress: true,
            prepare_credentials: vec!["registry".into()],
            prepare: vec!["composer install".into()],
            also_read: vec!["github.com/o/lib".into()],
            needs_memory: "6G".into(),
            needs_cpu: Some(2.0),
            service_volumes: vec!["db".into()],
            timeout_secs: Some(900),
            ..Default::default()
        };
        let proposed = Repo {
            path: "elsewhere".into(),
            build: vec!["apt-get install -y php8.5-cli php8.5-intl".into()],
            checks: Some(vec!["composer test".into()]),
            egress: vec!["apt".into(), "packagist".into()],
            ..Default::default()
        };
        let written = proposed_onto(&current, proposed.clone());
        assert_eq!(written.path, current.path);
        assert_eq!(written.build, proposed.build);
        assert_eq!(written.checks, proposed.checks);
        assert_eq!(written.egress, proposed.egress);
        assert!(written.prepare.is_empty());
        assert_eq!(written.timeout_secs, None);
        assert!(written.session_egress);
        assert_eq!(written.prepare_credentials, current.prepare_credentials);
        assert_eq!(written.also_read, current.also_read);
        assert_eq!(written.needs_memory, "6G");
        assert_eq!(written.needs_cpu, Some(2.0));
        assert_eq!(written.service_volumes, current.service_volumes);
    }

    #[test]
    fn package_scripts_are_checks_when_there_is_no_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "package.json",
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1","lint":"eslint .","build":"x","check":"tsc"}}"#,
        );
        write(root, "pnpm-lock.yaml", "");
        write(
            root,
            ".devcontainer.json",
            r#"{"image":"node:22","dockerComposeFile":"c.yml"}"#,
        );
        let current = Repo {
            path: "github.com/o/r".into(),
            session_egress: true,
            prepare_credentials: vec!["npm-private".into()],
            ..Default::default()
        };
        let (entry, _, notes) = draft_from_tree(Path::new("/x"), root, Some(&current), &[]);
        assert_eq!(entry.checks.unwrap(), ["pnpm run check", "pnpm run lint"]);
        // The entry it would replace keeps its path, its sessions' egress,
        // and the credentials it lends its default branch's preparation.
        assert_eq!(entry.path, Path::new("github.com/o/r"));
        assert!(entry.session_egress);
        assert_eq!(entry.prepare_credentials, ["npm-private"]);
        assert!(entry.image.is_none());
        assert!(notes.iter().any(|n| n.contains("by tag")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("compose")), "{notes:?}");
    }

    /// A trial names the credentials it was not lent, never their values,
    /// and says nothing of credentials where the entry lends none.
    #[test]
    fn a_trial_names_the_credentials_it_was_not_lent() {
        let lends = |credentials: &[&str]| Config {
            repo: vec![Repo {
                path: "/src/app".into(),
                prepare_credentials: credentials.iter().map(|name| name.to_string()).collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let app = Path::new("/src/app");
        assert_eq!(credentials_not_lent(&lends(&["nova"]), app), ["nova"]);
        assert!(credentials_not_lent(&lends(&[]), app).is_empty());
        assert!(credentials_not_lent(&lends(&["nova"]), Path::new("/src/other")).is_empty());
    }

    #[test]
    fn an_empty_repository_says_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let (entry, sources, notes) = draft_from_tree(Path::new("/x"), dir.path(), None, &[]);
        assert!(sources.is_empty());
        assert_eq!(entry.checks.as_deref(), Some(&[][..]));
        assert!(notes.iter().any(|n| n.contains("no check")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("no lockfile")), "{notes:?}");
    }

    #[test]
    fn a_check_recipe_is_not_an_assignment() {
        assert!(is_check_recipe("check:"));
        assert!(is_check_recipe("check *args: lint"));
        assert!(!is_check_recipe("check := 1"));
        assert!(!is_check_recipe("checks:"));
        assert!(!is_check_recipe("check-all:"));
    }

    #[test]
    fn a_path_cannot_leave_the_repository() {
        assert_eq!(
            normalize(Path::new(".devcontainer/../Dockerfile")).unwrap(),
            "Dockerfile"
        );
        assert!(normalize(Path::new("../x")).is_none());
        assert!(normalize(Path::new("/etc/x")).is_none());
    }
}

/// A session being carried on in its repository's new setup: the operator
/// allowed its proposal with a restart, and the node is rebuilding what its
/// next sandbox starts from. Kept in this process only; a node restart drops
/// it, and the session is then as the restart left it.
#[derive(Debug, Clone, Serialize)]
pub struct Rebuild {
    pub session_id: String,
    /// `image`, `prepare` or `restart`.
    pub step: &'static str,
    pub started_ms: i64,
    pub step_started_ms: i64,
}

fn rebuilds() -> &'static Mutex<HashMap<String, Rebuild>> {
    static REBUILDS: std::sync::OnceLock<Mutex<HashMap<String, Rebuild>>> =
        std::sync::OnceLock::new();
    REBUILDS.get_or_init(Default::default)
}

/// The rebuild `session_id` is waiting on, if one is running.
pub fn rebuilding(session_id: &str) -> Option<Rebuild> {
    rebuilds().lock().unwrap().get(session_id).cloned()
}

/// A rebuild's place in [`rebuilding`] while it runs: dropped, it is gone.
pub struct Rebuilding {
    session_id: String,
}

impl Rebuilding {
    /// `None` when one is already running for the session.
    pub fn start(session_id: &str) -> Option<Self> {
        let now = crate::store::now_ms();
        let mut running = rebuilds().lock().unwrap();
        if running.contains_key(session_id) {
            return None;
        }
        running.insert(
            session_id.to_string(),
            Rebuild {
                session_id: session_id.to_string(),
                step: "image",
                started_ms: now,
                step_started_ms: now,
            },
        );
        Some(Self {
            session_id: session_id.to_string(),
        })
    }

    pub fn step(&self, step: &'static str) {
        if let Some(rebuild) = rebuilds().lock().unwrap().get_mut(&self.session_id) {
            rebuild.step = step;
            rebuild.step_started_ms = crate::store::now_ms();
        }
    }
}

impl Drop for Rebuilding {
    fn drop(&mut self) {
        rebuilds().lock().unwrap().remove(&self.session_id);
    }
}
