//! Setting a repository up once, as tools: draft its `[[repo]]` entry from
//! what its default branch holds, try a draft in a fresh container, and
//! propose one to the operator. See `repo_setup` for what each reads and
//! runs.
//!
//! Drafting reads and trying runs nothing a session could not: the trial is
//! the default branch, prepared with egress only to hosts this session can
//! already reach. Neither is asked, except a trial of a Dockerfile or `build`
//! steps this node has built nothing from: building it runs with the network,
//! outside the boundary, so that trial is held for the operator first. A proposal always
//! is, whatever the policy says: the node writes the entry when the operator
//! allows it, and the operator may edit it on the card first.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use crate::{
    config::Repo,
    mcp::{CallContext, SessionAccess},
    repo_setup,
};

pub const DRAFT: &str = "repo_setup_draft";
pub const TRY: &str = "repo_setup_try";
pub const PROPOSE: &str = crate::store::approvals::SETUP_PROPOSE_TOOL;

/// What a trial held for the operator builds, beside the entry's own fields
/// and `repo`: where on the default branch the Dockerfile was read, and the
/// recipe hash an allowed trial builds and nothing else.
const BUILD_SOURCE: &str = "build_source";
const BUILD_RECIPE: &str = "build_recipe";

/// The fields of an entry an agent may draft. Not `path`, which the node
/// takes from the session, and not `session_egress`, `prepare_credentials`
/// or the rest of the entry, which are the operator's alone and which an
/// allowed proposal keeps as they were.
pub(crate) const ENTRY_FIELDS: &[&str] = &[
    "image",
    "dockerfile",
    "context",
    "build",
    "checks",
    "prepare",
    "egress",
    "timeout_secs",
    "memory",
];

/// The arguments of `repo_setup_try` and `repo_setup_propose` beside the
/// entry's own fields. Any other is refused, naming it, rather than dropped:
/// a field the node does not know is one the agent believes it set.
const META_FIELDS: &[&str] = &[
    REPOSITORY,
    "trial_id",
    "cancel",
    "wait_secs",
    "why",
    "run_notes",
    "blocked",
    "blocked_on",
    "repo",
    BUILD_SOURCE,
    BUILD_RECIPE,
];

/// Refuse an argument that is neither an entry field nor one of the tool's own.
fn refuse_unknown(args: &Value) -> Result<(), String> {
    let Some(object) = args.as_object() else {
        return Ok(());
    };
    let unknown: Vec<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| !ENTRY_FIELDS.contains(key) && !META_FIELDS.contains(key))
        .collect();
    match unknown.as_slice() {
        [] => Ok(()),
        [one] => Err(format!(
            "`{one}` is not a field of a repository's entry; the fields are {}",
            ENTRY_FIELDS.join(", ")
        )),
        many => Err(format!(
            "{} are not fields of a repository's entry; the fields are {}",
            many.iter()
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>()
                .join(", "),
            ENTRY_FIELDS.join(", ")
        )),
    }
}

const MAX_WHY_CHARS: usize = 1000;
const MAX_BLOCKED_CHARS: usize = 200;
const MAX_RUN_NOTES_CHARS: usize = 4000;

fn entry_properties() -> Value {
    let strings = |description: &str| json!({ "type": "array", "items": { "type": "string" }, "description": description });
    json!({
        "image": {
            "type": "string",
            "description": "A toolchain image pinned by digest (`name@sha256:…`). Refused: every repository runs on the node's stock sandbox base, so put a toolchain there with `build` (or a `dockerfile` that begins `FROM ${TRACON_SANDBOX_BASE}`).",
        },
        "dockerfile": {
            "type": "string",
            "description": "The repository's dev Dockerfile, as a path inside it (commonly `.devcontainer/Dockerfile`). The node builds it from the default branch, and refuses one that does not begin `FROM ${TRACON_SANDBOX_BASE}`. Name this or `build`, not both.",
        },
        "context": {
            "type": "string",
            "description": "The build context for `dockerfile`, inside the repository; `.` is the root. Left out, it is the Dockerfile's directory.",
        },
        "build": strings("Root steps run at image build time on the node's stock sandbox base (Debian), in place of a `dockerfile`: how a toolchain the base lacks (Bun, Rust, PHP) gets there, e.g. `apt-get install -y php8.5-cli` or a checksummed install into /usr/local. Each step is one `RUN` of `sh -ec`; the image then runs as the base's own user in /work. The steps reach only the hosts `egress` names. Neither this nor `dockerfile` means the stock base as it is."),
        "checks": strings("The commands that must pass before a change is reviewed. Each runs in a fresh copy of the prepared tree, with no network and the dependency cache read-only."),
        "prepare": strings("Commands run once before the checks, with the dependency cache writable and `egress` reachable: installs and fetches (`cargo fetch --locked`, `bun install --frozen-lockfile`). Prefer flags that skip install scripts."),
        "egress": strings("What preparation may reach: a preset (`crates`, `npm`, `pypi`, `packagist`, `github`) or a host name."),
        "timeout_secs": {
            "type": "integer",
            "minimum": 1,
            "description": "How long preparation, and each check, may take.",
        },
        "memory": {
            "type": "string",
            "description": "The memory one run of the checks needs (`\"2G\"`, `\"512M\"`): checks run in a sandbox this size, and sessions in the harness's memory plus it. A passed repo_setup_try that measured every check gives `suggested_memory`; propose that. Left out, the entry keeps the figure it has, or the runtime's default.",
        },
    })
}

/// The `repository` property, for a harness the operator runs.
fn repository_property() -> Value {
    json!({
        "type": "string",
        "description": "Only for a harness you run yourself: the repository to set up, by its forge identity (`github.com/owner/name`). The node reads and tries its own clone of it, and the channel must hold a forge credential that can clone it.",
    })
}

pub fn definitions() -> Vec<Value> {
    let mut try_properties = entry_properties();
    try_properties[REPOSITORY] = repository_property();
    try_properties["trial_id"] = json!({
        "type": "string",
        "description": "Read a trial already started, waiting for it if it is still running.",
    });
    try_properties["cancel"] = json!({
        "type": "boolean",
        "description": "With `trial_id`: stop that trial, so this session can start another.",
    });
    try_properties["wait_secs"] = json!({
        "type": "integer",
        "description": format!("How long to block, up to {}. 0 returns at once.", super::wait::MAX_WAIT_SECS),
    });
    // The same fields as a trial, said once there: a proposal follows a
    // trial, so the session has already loaded what each one means.
    let mut propose_properties = entry_properties();
    for (name, property) in propose_properties.as_object_mut().unwrap() {
        if name != "checks" {
            property.as_object_mut().unwrap().remove("description");
        }
    }
    propose_properties["checks"]["description"] =
        json!("The commands that must pass before a change is reviewed.");
    propose_properties["why"] = json!({
        "type": "string",
        "description": "What the trial showed, and anything you could not settle, in a few sentences the operator will read.",
    });
    propose_properties["run_notes"] = json!({
        "type": "string",
        "description": "Optional: how to run the application and give it data, only as you saw it work. Once allowed, a standing note every session on this channel reads.",
    });
    propose_properties["blocked"] = json!({
        "type": "boolean",
        "description": "True when this session cannot go on with its work until the setup changes. The operator may then allow it and restart this session in the new setup.",
    });
    propose_properties["blocked_on"] = json!({
        "type": "string",
        "description": "With `blocked`: what it cannot do, in a line (`libssl-dev is missing, so the crate does not build`).",
    });
    propose_properties[REPOSITORY] = repository_property();
    propose_properties["repo"] = json!({
        "type": "string",
        "description": "Filled in by the node: the repository the entry is written for.",
    });
    vec![
        json!({
            "name": DRAFT,
            "description": "Draft this repository's `[[repo]]` entry (its image, preparation, \
                checks and egress) from what its default branch holds: a devcontainer, lockfiles, \
                a `just check` recipe, `package.json` scripts, Cargo. Returns the draft, where each \
                field came from, what it could not settle, and the entry the node holds now. Hosts \
                the operator opened to this session are suggested in `egress`. The repo-setup skill \
                says how to try and propose it.",
            "inputSchema": { "type": "object", "properties": { REPOSITORY: repository_property() } },
        }),
        json!({
            "name": TRY,
            "description": format!(
                "Try an entry the way required checks run: the default branch in a fresh \
                 container, prepared as `prepare` says, then each check on a copy with no network \
                 and the cache read-only. Give the fields to try, or none to try the draft; \
                 given fields replace the draft entirely, so name every field the trial needs. \
                 Preparation is never lent the entry's `prepare_credentials` (named in \
                 `credentials_not_lent`): a package that needs one fails in a trial, and required \
                 checks install it from the base cache, which is warmed with them. \
                 Preparation reaches only hosts this session can already reach; the rest are \
                 listed in `egress_not_tried`, and request_egress asks for one. From a harness \
                 you run yourself, it reaches only the hosts the entry's `egress` names. Building a \
                 `dockerfile` this node has not built before is the operator's to allow, and \
                 approval_status then gives the started trial. {} Returns `running` (call again \
                 with its `trial_id`), `passed`, or `failed` with each step's exit and the end of \
                 its output. Its preparation and checks run under the entry's `memory` (the \
                 committed entry's when the trial states none), and `memory_limit` names the \
                 limit they ran under, so a check killed for memory says so. One trial runs per \
                 session at a time. While it runs, `refused` lists \
                 hosts preparation asked for and was refused: it will not reach them however \
                 long it runs, and an answer to request_egress does not reach a running trial, \
                 so cancel it (`cancel` with its `trial_id`) and try again once they are \
                 reachable. {}",
                super::aside::ASKED,
                super::wait::pointer()
            ),
            "inputSchema": { "type": "object", "properties": try_properties },
        }),
        json!({
            "name": PROPOSE,
            "description": format!(
                "Propose this repository's `[[repo]]` entry, with repo_setup_try's fields, to the \
                 operator, who may edit it on the card. The node writes it only once they allow \
                 it, replacing the entry it holds now and keeping whether that entry opens its \
                 egress to sessions. Try it first and say in `why` what the trial showed. Leaving \
                 a check out does not waive it: the operator reads the list against what the \
                 repository holds. The operator is always asked. {}",
                super::aside::ASKED
            ),
            "inputSchema": {
                "type": "object",
                "properties": propose_properties,
                "required": ["checks"],
            },
        }),
    ]
}

/// The argument a harness the operator runs names its repository with.
pub const REPOSITORY: &str = "repository";

/// Who a trial belongs to, for a harness the operator runs on `channel`: it
/// has no session, so its trials are its channel's.
fn external_owner(channel: &str) -> String {
    format!("external:{channel}")
}

/// The repository a call sets up, and who its trials belong to. A session
/// sets up the repository it works in. A harness the operator runs names one
/// by its forge identity in `repository`, and only one its channel holds a
/// forge credential to clone; the node's own managed clone of it is what is
/// read and tried, never the harness's checkout.
fn session_repo(
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
) -> Result<(String, PathBuf), String> {
    let named = args
        .get(REPOSITORY)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|named| !named.is_empty());
    if let Some(session_id) = ctx.session_id() {
        if named.is_some() {
            return Err(format!(
                "a session sets up the repository it works in; leave `{REPOSITORY}` out"
            ));
        }
        let repo = crate::environment::origin_repo(&access.store, Some(session_id))?
            .ok_or("this session has no repository to set up")?;
        return Ok((session_id.to_string(), repo));
    }
    if !ctx.is_external() {
        return Err("set a repository up from a session or a harness you run yourself".into());
    }
    let named = named.ok_or(format!(
        "name the repository to set up by its forge identity in `{REPOSITORY}` \
         (`github.com/owner/name`)"
    ))?;
    let state_dir = crate::config::Config::state_dir();
    let repo = crate::forge::session_repo(&state_dir, named)?;
    let identity =
        crate::forge::managed_identity(&state_dir, &repo).unwrap_or_else(|| named.to_string());
    let credentialed = crate::forge::git_token_for(
        access.manager.broker(),
        &state_dir,
        &ctx.channel,
        &repo,
        &ctx.node_id,
    )
    .is_some();
    if !credentialed {
        return Err(format!(
            "{identity}: channel {} holds no forge credential that can clone it",
            ctx.channel
        ));
    }
    Ok((external_owner(&ctx.channel), repo))
}

/// [`session_repo`], with the node's clone of an external caller's
/// repository made first when it is not on disk yet: drafting and trying
/// read its default branch.
async fn cloned_repo(
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
) -> Result<(String, PathBuf), String> {
    let (owner, repo) = session_repo(access, ctx, args)?;
    if ctx.session_id().is_none() && !repo.exists() {
        let state_dir = crate::config::Config::state_dir();
        let identity = crate::forge::managed_identity(&state_dir, &repo)
            .ok_or("the repository is not one the node can clone")?;
        crate::forge::ensure_clone_of(
            access.manager.broker(),
            &ctx.channel,
            &ctx.node_id,
            &identity,
        )
        .await
        .map_err(|error| format!("{identity} could not be cloned: {error}"))?;
    }
    Ok((owner, repo))
}

/// The hosts the operator opened to this session, each with its approval.
fn approved_hosts(access: &SessionAccess, session_id: &str) -> Vec<(String, String)> {
    access
        .store
        .allowed_egress_asks(session_id)
        .unwrap_or_default()
        .iter()
        .filter_map(|approval| {
            super::egress::host_of(approval)
                .ok()
                .map(|host| (host, approval.id.clone()))
        })
        .collect()
}

/// The entry the arguments name, for `repo`. `None` when they name no field.
pub fn entry_from(args: &Value, repo: &std::path::Path) -> Result<Option<Repo>, String> {
    let fields: serde_json::Map<String, Value> = ENTRY_FIELDS
        .iter()
        .filter_map(|field| {
            args.get(*field)
                .filter(|value| !value.is_null())
                .map(|value| (field.to_string(), value.clone()))
        })
        .collect();
    if fields.is_empty() {
        return Ok(None);
    }
    let mut entry: Repo = serde_json::from_value(Value::Object(fields))
        .map_err(|error| format!("the entry does not parse: {error}"))?;
    entry.path = repo.to_path_buf();
    // A proposal never opens the repository's egress to its sessions.
    entry.session_egress = false;
    if !entry.memory.trim().is_empty() {
        crate::config::limits::parse_size(&entry.memory)
            .map_err(|error| format!("`memory`: {error}"))?;
    }
    crate::config::validate_repos(std::slice::from_ref(&entry))?;
    Ok(Some(entry))
}

pub async fn call(
    access: &SessionAccess,
    ctx: &CallContext,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let (session_id, repo) = cloned_repo(access, ctx, args).await?;
    let cfg = access.manager.cfg();
    match name {
        DRAFT => {
            let approved = approved_hosts(access, &session_id);
            let mut draft = repo_setup::draft(cfg, &repo, &approved).await?;
            repo_setup::suggest_from_trials(&mut draft, &session_id);
            let mut out = serde_json::to_value(&draft).map_err(|e| e.to_string())?;
            out["next"] = json!(format!(
                "Try it with {TRY} (no arguments tries this draft), fix what fails, then propose \
                 it with {PROPOSE}."
            ));
            Ok(out)
        }
        TRY => {
            if args.get("cancel").and_then(Value::as_bool) == Some(true) {
                let id = args
                    .get("trial_id")
                    .and_then(Value::as_str)
                    .ok_or("name the trial to cancel with `trial_id`")?;
                repo_setup::trial(id)
                    .filter(|trial| trial.session_id == session_id)
                    .ok_or("no such trial for this session; a node restart drops trials")?;
                let trial = repo_setup::cancel(id).ok_or("the trial is gone")?;
                return serde_json::to_value(&trial).map_err(|e| e.to_string());
            }
            let id = match args.get("trial_id").and_then(Value::as_str) {
                Some(id) => {
                    let trial = repo_setup::trial(id)
                        .filter(|trial| trial.session_id == session_id)
                        .ok_or("no such trial for this session; a node restart drops trials")?;
                    trial.id
                }
                None => {
                    if let Some(running) = repo_setup::running_for(&session_id) {
                        let mut out = serde_json::to_value(&running).map_err(|e| e.to_string())?;
                        out["note"] = json!(
                            "a trial is already running for this session; this is that trial. Cancel it \
                             (`cancel` with its `trial_id`) to start another."
                        );
                        return Ok(out);
                    }
                    let entry = try_entry(access, &session_id, &repo, args).await?;
                    start_trial(access, ctx, &session_id, repo, entry, None)?.id
                }
            };
            let deadline = tokio::time::Instant::now()
                + Duration::from_secs(super::wait::wait_secs(ctx, args));
            loop {
                let trial = repo_setup::trial(&id).ok_or("the trial is gone")?;
                if trial.state != "running" || tokio::time::Instant::now() >= deadline {
                    return serde_json::to_value(&trial).map_err(|e| e.to_string());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        _ => Err(format!("{name} is not a setup tool")),
    }
}

/// The entry a trial tries: the fields the arguments name, or the draft.
async fn try_entry(
    access: &SessionAccess,
    session_id: &str,
    repo: &std::path::Path,
    args: &Value,
) -> Result<Repo, String> {
    refuse_unknown(args)?;
    match entry_from(args, repo)? {
        Some(entry) => Ok(entry),
        None => {
            let approved = approved_hosts(access, session_id);
            Ok(repo_setup::draft(access.manager.cfg(), repo, &approved)
                .await?
                .entry)
        }
    }
}

fn start_trial(
    access: &SessionAccess,
    ctx: &CallContext,
    session_id: &str,
    repo: PathBuf,
    entry: Repo,
    build: Option<String>,
) -> Result<repo_setup::Trial, String> {
    let grants = access
        .manager
        .egress_grants()
        .filter(|grants| grants.holds_session(session_id));
    // A harness the operator runs has no session grant: its trial reaches
    // the hosts the draft's own `egress` names, and nothing else.
    let external = ctx.session_id().is_none();
    let reachable = |host: &str| {
        external
            || grants
                .as_ref()
                .is_some_and(|grants| grants.session_allows(session_id, host))
    };
    repo_setup::start(
        access.manager.backend().clone(),
        access.manager.cfg().clone(),
        access.store.clone(),
        session_id,
        repo,
        entry,
        reachable,
        build,
    )
}

/// The trial to hold for the operator, when this call would start one that
/// has to build its Dockerfile first: the entry it tries, written out in
/// full so a later draft cannot change what was allowed, with what the build
/// is of. `None` for every other call to the tool, which runs at once.
pub async fn build_to_ask(
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
) -> Result<Option<Value>, String> {
    if args.get("trial_id").and_then(Value::as_str).is_some()
        || args.get("cancel").and_then(Value::as_bool) == Some(true)
    {
        return Ok(None);
    }
    let (session_id, repo) = cloned_repo(access, ctx, args).await?;
    if repo_setup::running_for(&session_id).is_some() {
        return Ok(None);
    }
    let entry = try_entry(access, &session_id, &repo, args).await?;
    let (backend, cfg) = (access.manager.backend(), access.manager.cfg());
    let Some(recipe) =
        repo_setup::build_needed(backend.as_ref(), cfg, &access.store, &repo, &entry).await
    else {
        return Ok(None);
    };
    let mut asked = serde_json::to_value(&entry).map_err(|e| e.to_string())?;
    let object = asked.as_object_mut().ok_or("the entry is not an object")?;
    object.retain(|field, _| ENTRY_FIELDS.contains(&field.as_str()));
    object.insert("repo".into(), json!(repo.display().to_string()));
    if let Some(named) = args.get(REPOSITORY).filter(|named| !named.is_null()) {
        object.insert(REPOSITORY.into(), named.clone());
    }
    let at = format!(
        "{} at {}",
        recipe.source_ref,
        recipe
            .source_commit
            .get(..12)
            .unwrap_or(&recipe.source_commit)
    );
    let source = match recipe.steps.len() {
        0 => at,
        1 => format!("1 build step on the stock base ({at})"),
        steps => format!("{steps} build steps on the stock base ({at})"),
    };
    object.insert(BUILD_SOURCE.into(), json!(source));
    object.insert(BUILD_RECIPE.into(), json!(recipe.hash));
    Ok(Some(asked))
}

/// Start a trial the operator allowed to build its Dockerfile. It builds
/// only the recipe they were shown; the trial runs on, and the agent reads
/// it with the `trial_id` this returns.
pub fn start_allowed(
    access: &SessionAccess,
    ctx: &CallContext,
    args: &Value,
) -> Result<Value, String> {
    let (session_id, repo) = session_repo(access, ctx, args)?;
    if args.get("repo").and_then(Value::as_str) != Some(&*repo.to_string_lossy()) {
        return Err("the trial names a repository other than the caller's".into());
    }
    let recipe = args
        .get(BUILD_RECIPE)
        .and_then(Value::as_str)
        .ok_or("the trial names no build")?;
    let entry = entry_from(args, &repo)?.ok_or("the trial names no field")?;
    if let Some(running) = repo_setup::running_for(&session_id) {
        return Err(format!(
            "trial {} is still running for this session; nothing was built",
            running.id
        ));
    }
    let trial = start_trial(
        access,
        ctx,
        &session_id,
        repo,
        entry,
        Some(recipe.to_string()),
    )?;
    let mut out = serde_json::to_value(&trial).map_err(|e| e.to_string())?;
    out["next"] = json!(format!(
        "The image is building. Call {TRY} with this trial_id to wait for the trial."
    ));
    Ok(out)
}

/// The proposal as it is put to the operator: the arguments as asked, with
/// the repository the node will write the entry for, and checked now so a
/// card is never raised for an entry the node would refuse.
pub fn proposal(access: &SessionAccess, ctx: &CallContext, args: &Value) -> Result<Value, String> {
    let (_, repo) = session_repo(access, ctx, args)?;
    refuse_unknown(args)?;
    entry_from(args, &repo)?.ok_or("name the entry's fields; `checks` at least")?;
    let mut args = args.clone();
    let object = args
        .as_object_mut()
        .ok_or("the arguments must be an object")?;
    object.insert("repo".into(), json!(repo.display().to_string()));
    if let Some(why) = object.get("why").and_then(Value::as_str) {
        let why: String = why.trim().chars().take(MAX_WHY_CHARS).collect();
        object.insert("why".into(), json!(why));
    }
    // Blocked is the session's own account, said on the card; it decides
    // nothing, and a session that is not blocked says nothing of it.
    let blocked = object.get("blocked").and_then(Value::as_bool) == Some(true);
    let blocked_on = object
        .get("blocked_on")
        .and_then(Value::as_str)
        .map(|on| {
            on.trim()
                .chars()
                .take(MAX_BLOCKED_CHARS)
                .collect::<String>()
        })
        .filter(|on| !on.is_empty());
    object.remove("blocked");
    object.remove("blocked_on");
    if blocked {
        object.insert("blocked".into(), json!(true));
        if let Some(on) = blocked_on {
            object.insert("blocked_on".into(), json!(on));
        }
    } else if blocked_on.is_some() {
        return Err("`blocked_on` says what blocks the session; set `blocked` with it".into());
    }
    match object
        .get("run_notes")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(notes) if !notes.is_empty() => {
            let notes: String = notes.chars().take(MAX_RUN_NOTES_CHARS).collect();
            object.insert("run_notes".into(), json!(notes));
        }
        _ => {
            object.remove("run_notes");
        }
    }
    Ok(args)
}

/// The name the run notes for `repo` are kept under among the channel's
/// operator notes: one per repository, so a later proposal replaces them.
/// `run-<repository>`, with anything but letters, digits, `.`, `-` and `_`
/// written as `-` and the whole cut to 64 characters, so the operator's
/// routes (which take only such names) can edit and remove it.
pub fn run_notes_name(repo: &std::path::Path) -> String {
    let repo: String = repo_file_name(repo)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .take(64 - "run-".len())
        .collect();
    format!("run-{repo}")
}

/// The name run notes for `repo` were kept under before they took
/// `run_notes_name`: a new proposal replaces a note under it.
fn old_run_notes_name(repo: &std::path::Path) -> String {
    format!("Running {}", repo_file_name(repo))
}

fn repo_file_name(repo: &std::path::Path) -> String {
    repo.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| repo.display().to_string())
}

/// Write an allowed proposal. Only an approval runs this.
///
/// The entry is the node's, for every channel; the run notes go to the
/// operator notes of the channel the session asked from, the one place a
/// session's standing text comes from. Notes are written after the entry, so
/// a refused entry leaves no notes describing a setup that does not exist.
pub fn write(access: &SessionAccess, ctx: &CallContext, args: &Value) -> Result<Value, String> {
    let (session_id, repo) = session_repo(access, ctx, args)?;
    if args.get("repo").and_then(Value::as_str) != Some(&*repo.to_string_lossy()) {
        return Err("the proposal names a repository other than the caller's".into());
    }
    let entry = entry_from(args, &repo)?.ok_or("the proposal names no field")?;
    let saved = repo_setup::save(
        access.manager.cfg(),
        &access.store,
        &repo,
        entry,
        &format!("an approved repository setup (session {session_id})"),
    )?;
    let repos = access.manager.cfg().repos();
    let written = repos.iter().find(|entry| entry.matches(&repo)).cloned();
    let mut out = json!({ "repo": saved, "entry": written });
    let notes = args
        .get("run_notes")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|notes| !notes.is_empty());
    if let Some(notes) = notes {
        // A harness the operator runs asked from its channel.
        let channel = match ctx.session_id() {
            Some(id) => {
                access
                    .store
                    .get_session(id)
                    .map_err(|e| e.to_string())?
                    .ok_or("this session is gone")?
                    .channel
            }
            None => ctx.channel.clone(),
        };
        let name = run_notes_name(&repo);
        let cfg = access.manager.cfg().clone();
        crate::channel_settings::writer(&cfg, &access.store, &channel)?;
        access
            .store
            .manifest_put_text(
                &channel,
                crate::store::manifest::KIND_INSTRUCTION,
                &name,
                notes,
            )
            .map_err(|e| e.to_string())?;
        if let Err(error) = crate::channel_settings::publish_manifest(
            &cfg,
            &access.store,
            &channel,
            crate::store::manifest::KIND_INSTRUCTION,
            &name,
        ) {
            tracing::warn!(%error, "operator notes kept here were not signed for the channel");
        }
        // Notes an earlier proposal kept under the old name are replaced, not
        // left beside the new ones.
        let old = old_run_notes_name(&repo);
        if access
            .store
            .manifest_remove(&channel, crate::store::manifest::KIND_INSTRUCTION, &old)
            .map_err(|e| e.to_string())?
        {
            if let Err(error) = crate::channel_settings::publish_manifest(
                &cfg,
                &access.store,
                &channel,
                crate::store::manifest::KIND_INSTRUCTION,
                &old,
            ) {
                tracing::warn!(%error, "the removal of old run notes was not signed for the channel");
            }
        }
        out["run_notes"] = json!({
            "channel": channel,
            "name": name,
            "note": "kept in this channel's operator notes; the next session launched on it reads them",
        });
    }
    Ok(out)
}

/// The entry the node holds for this session's repository now, before an
/// allowed proposal replaces it.
pub fn entry_now(access: &SessionAccess, ctx: &CallContext, args: &Value) -> Option<Repo> {
    let (_, repo) = session_repo(access, ctx, args).ok()?;
    access
        .manager
        .cfg()
        .repos()
        .iter()
        .find(|entry| entry.matches(&repo))
        .cloned()
}

/// A plain Allow's result: the entry is written, and the session that
/// proposed it goes on in the sandbox it has.
pub fn kept_sandbox(mut written: Value) -> Value {
    written["note"] = json!(
        "The entry is written. This session keeps its old sandbox; a session started from now \
         on gets the new setup."
    );
    written
}

/// What changed between the entry the node held and the one written, a
/// line for each field that differs, as the restarted session is told.
pub fn describe_change(before: Option<&Repo>, after: Option<&Repo>) -> String {
    let fields = |entry: Option<&Repo>| -> serde_json::Map<String, Value> {
        entry
            .and_then(|entry| serde_json::to_value(entry).ok())
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default()
    };
    let (was, now) = (fields(before), fields(after));
    let shown = |value: Option<&Value>| match value {
        None | Some(Value::Null) => "nothing".to_string(),
        Some(Value::Array(items)) if items.is_empty() => "nothing".to_string(),
        Some(value) => format!("`{value}`"),
    };
    let lines: Vec<String> = ENTRY_FIELDS
        .iter()
        .filter(|field| was.get(**field) != now.get(**field))
        .map(|field| {
            format!(
                "- `{field}`: was {}, now {}",
                shown(was.get(*field)),
                shown(now.get(*field))
            )
        })
        .collect();
    if lines.is_empty() {
        "- nothing in the entry itself; the image and preparation were rebuilt from it".into()
    } else {
        lines.join("\n")
    }
}

/// After an allowed proposal is written, at the operator's word: rebuild the
/// repository's image and the prepared snapshot its sandboxes start from on
/// this node, then carry the session that proposed it on in the new setup.
/// A step that fails leaves the session as it was, in its old sandbox, and
/// the card's outcome says which step and why. The entry stays written.
pub async fn restart(
    access: &SessionAccess,
    ctx: &CallContext,
    before: Option<Repo>,
    mut written: Value,
) -> Result<Value, String> {
    let (session_id, repo) = session_repo(access, ctx, &Value::Null)?;
    let after: Option<Repo> = serde_json::from_value(written["entry"].clone()).ok();
    let rebuilding = repo_setup::Rebuilding::start(&session_id)
        .ok_or("the session's setup is already being rebuilt")?;
    let failed = |step: &str, error: String| {
        format!(
            "the entry was written, but rebuilding stopped at its {step} step: {error}. The \
             session carries on in its old sandbox"
        )
    };
    let (backend, cfg, store) = (
        access.manager.backend(),
        access.manager.cfg(),
        &access.store,
    );
    let image = match crate::repo_image::ensure_base(backend.as_ref(), cfg, store, &repo, false)
        .await
    {
        crate::repo_image::Ensured::Stale { error, .. } => return Err(failed("image", error)),
        crate::repo_image::Ensured::Unavailable { reason } => return Err(failed("image", reason)),
        ensured => ensured.image().map(str::to_string),
    };
    rebuilding.step("prepare");
    crate::repo_image::try_warm_base_cache(backend.as_ref(), cfg, store, &repo)
        .await
        .map_err(|error| failed("prepare", error))?;
    rebuilding.step("restart");
    let change = describe_change(before.as_ref(), after.as_ref());
    let row = access
        .manager
        .restart_in_new_setup(&session_id, &change)
        .await
        .map_err(|error| failed("restart", error.to_string()))?;
    written["image"] = json!(image);
    written["restarted_as"] = json!(row.id);
    written["note"] = json!(format!(
        "The setup was rebuilt and the session carried on in it as {}.",
        crate::names::session(&row.id)
    ));
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn run_notes_take_a_name_the_operators_routes_accept() {
        assert_eq!(
            run_notes_name(Path::new("/src/hounddogreading")),
            "run-hounddogreading"
        );
        let long = format!("/src/{}", "x".repeat(200));
        for repo in [
            "/src/hounddogreading",
            "/home/op/My Project (old)",
            "/src/naïve-ünïcode",
            "/src/a\u{200b}b",
            "/",
            long.as_str(),
        ] {
            let name = run_notes_name(Path::new(repo));
            assert!(
                crate::http::api::plain_item_name(&name),
                "{repo:?} -> {name:?}"
            );
        }
    }
}
