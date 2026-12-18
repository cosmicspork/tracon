//! Safe project preparation in a runtime-owned workspace.  Preparation is a
//! separate, credential-free runner command; it never interprets repository
//! setup hooks or grants the agent an additional mount.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    boundary::Backend,
    config::{Config, Repo},
    runner::{Mount, RunKind, RunLabels, RunnerCommand},
    store::Store,
    workspace::Workspace,
};

#[derive(Debug, thiserror::Error)]
pub enum EnvironmentError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid devcontainer.json: {0}")]
    Devcontainer(String),
    #[error("devcontainer requires a pinned image or an operator-approved image")]
    UnapprovedImage,
    #[error("devcontainer field {0} is not permitted for restricted execution")]
    UnsafeDevcontainer(&'static str),
    #[error("no supported locked dependency input was found")]
    NoDependencyInput,
    #[error("runtime refused: {0}")]
    Runtime(String),
    #[error("preparation command failed ({exit}): {tail}")]
    PrepareFailed { exit: i32, tail: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyInput {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationPlan {
    /// The project-selected image. None means the already-approved harness
    /// image, which is the safe fallback for conventional lockfile projects.
    pub image: Option<String>,
    pub dependency_inputs: Vec<DependencyInput>,
    pub command: String,
    pub cache_volume: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparedEnvironment {
    pub image: String,
    pub cache_volume: String,
    pub dependency_inputs: Vec<DependencyInput>,
    pub command: String,
    pub elapsed_ms: u64,
}

/// `image_source` for an image the node built from the repository's Dockerfile.
pub const REPOSITORY_DOCKERFILE: &str = "repository Dockerfile";
/// An image built from the entry's `build` steps on the stock base.
pub const REPOSITORY_BUILD: &str = "repository build steps";

/// Everything the node resolved for one repository's checks and preparation:
/// the operator's `[[repo]]` entry where there is one, the node-wide answer
/// for whatever it left out. Resolved once and passed around whole, so the run
/// path and the approval path cannot disagree about what ran or where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoEnvironment {
    /// The configured image reference, before any runtime confirmed a digest
    /// for it.
    pub image: String,
    /// Whose image that is. A reader of a check that could not run has to be
    /// told: the operator's entry for this repository, the image the node
    /// built from the repository's Dockerfile, or the node's own harness image
    /// because the entry (or the whole table) names none — or names a
    /// Dockerfile nothing has built yet.
    pub image_source: &'static str,
    pub checks: Vec<String>,
    pub timeout_secs: u64,
    /// Commands run before a run's checks, and on a session's workspace
    /// before its harness starts, with `egress` reachable and the cache
    /// writable.
    pub prepare: Vec<String>,
    /// Literal hosts preparation may reach; presets already expanded.
    pub egress: Vec<String>,
    /// `egress` as the entry wrote it — preset names and hosts — and only
    /// when the entry opens it to the repository's sessions. What a session
    /// is told it can reach, in the words its operator used.
    pub session_egress: Vec<String>,
    /// The repository's base dependency cache: written only by a preparation
    /// of the default branch, and never mounted into a candidate's run. Each
    /// candidate, and each session, starts its own cache as a copy of it.
    pub cache_volume: String,
    /// The repository's short name (its directory, as a project's identity
    /// names it), for what labels the runs made for it. `None` for work tied
    /// to no repository.
    pub repo: Option<String>,
    /// Why `checks` is empty, when it is: the line a review with no checks
    /// shows ([`NoChecks::line`]). `None` when there are checks to run.
    pub no_checks: Option<NoChecks>,
    /// A memory figure, in bytes, that sizes its preparation and checks in
    /// place of the repository's own (`[[repo]] memory`): a setup trial's
    /// `memory`, which the committed entry may not state yet. `None` sizes
    /// them by the committed entry, as every other run is.
    pub memory: Option<u64>,
}

/// Why a repository runs no required checks. There is no node-wide list:
/// required checks come only from the repository's own `[[repo]] checks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoChecks {
    /// No `[[repo]]` entry matches the repository, named here.
    NoEntry(String),
    /// The repository's entry has no `checks` key, or names none.
    EntryNamesNone(String),
    /// The work is tied to no repository.
    NoRepository,
}

impl NoChecks {
    /// What a review with no checks says of them, on its page, in
    /// `review_status` and on its "no checks" badge.
    pub fn line(&self) -> String {
        match self {
            NoChecks::NoEntry(repo) => format!("No checks: {repo} has no [[repo]] entry"),
            NoChecks::EntryNamesNone(repo) => {
                format!("No checks: {repo}'s [[repo]] entry names none")
            }
            NoChecks::NoRepository => "No checks: this work isn't tied to a repository".into(),
        }
    }
}

/// The environment for `repo`: the first matching `[[repo]]` entry over the
/// node-wide defaults, or the defaults alone when nothing matches. Required
/// checks are the exception: only an entry names them, so a repository with
/// no entry runs none.
///
/// An entry that names a Dockerfile resolves to what this node last built from
/// it (`repo_image`). This only reads: building is `repo_image::ensure_base`,
/// which a run calls first and an approval never does, so approving cannot
/// start a build and both resolve the same image afterwards.
pub fn environment_for(cfg: &Config, store: &Store, repo: Option<&Path>) -> RepoEnvironment {
    // `repo` is `None` for work the node cannot tie to a repository at all; no
    // entry can claim that, so every one of them is skipped.
    let repos = cfg.repos();
    let entry = repo.and_then(|repo| repos.iter().find(|entry| entry.matches(repo)));
    environment_with(cfg, store, repo, entry)
}

/// The environment `entry` would give `repo`, whether or not the table holds
/// it: what a drafted entry is tried in before the operator is asked for it.
pub fn environment_with(
    cfg: &Config,
    store: &Store,
    repo: Option<&Path>,
    entry: Option<&Repo>,
) -> RepoEnvironment {
    // `[supervision]` as it applies now; the rest as the node started.
    let live = cfg.live();
    // Only the repository's own entry names required checks; without one,
    // or with an entry that names none, nothing runs.
    let checks: Vec<String> = entry
        .and_then(|entry| entry.checks.as_ref())
        .into_iter()
        .flatten()
        .map(|command| command.trim())
        .filter(|command| !command.is_empty())
        .map(str::to_string)
        .collect();
    let no_checks = match (repo, entry) {
        _ if !checks.is_empty() => None,
        (None, _) => Some(NoChecks::NoRepository),
        (Some(repo), None) => Some(NoChecks::NoEntry(repo.display().to_string())),
        (Some(repo), Some(_)) => Some(NoChecks::EntryNamesNone(repo.display().to_string())),
    };
    let built = || {
        let repo = repo?.to_string_lossy();
        store
            .ready_repo_image(&repo, crate::repo_image::BASE)
            .ok()
            .flatten()
    };
    let (image, image_source) = match entry {
        Some(Repo {
            image: Some(image), ..
        }) => (image.clone(), "repository toolchain"),
        Some(Repo {
            dockerfile: Some(_),
            ..
        }) => match built() {
            Some(row) => (row.image, REPOSITORY_DOCKERFILE),
            None => (
                harness_image(cfg),
                "harness image (repository image not built)",
            ),
        },
        Some(entry) if !entry.build.is_empty() => match built() {
            Some(row) => (row.image, REPOSITORY_BUILD),
            None => (
                harness_image(cfg),
                "harness image (repository image not built)",
            ),
        },
        _ => (harness_image(cfg), "harness image"),
    };
    RepoEnvironment {
        checks,
        no_checks,
        timeout_secs: entry
            .and_then(|entry| entry.timeout_secs)
            .unwrap_or(live.supervision.timeout_secs)
            .max(1),
        prepare: entry.map(|entry| entry.prepare.clone()).unwrap_or_default(),
        // Refused at load when it does not parse; a table built any other way
        // fails closed, with no egress at all.
        egress: entry
            .and_then(|entry| entry.egress_hosts().ok())
            .unwrap_or_default(),
        session_egress: entry
            .filter(|entry| entry.session_egress && entry.egress_hosts().is_ok())
            .map(|entry| entry.egress.clone())
            .unwrap_or_default(),
        cache_volume: base_cache_volume(repo, &image),
        image,
        image_source,
        repo: repo
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned()),
        memory: None,
    }
}

/// The base dependency cache of `repo` prepared in `image`: one per image,
/// because what one toolchain fetched and built another may not read.
pub fn base_cache_volume(repo: Option<&Path>, image: &str) -> String {
    let mut hash = Sha256::new();
    if let Some(repo) = repo {
        hash.update(repo.as_os_str().as_encoded_bytes());
    }
    hash.update([0]);
    hash.update(image.as_bytes());
    crate::config::resource_name(&format!(
        "cache-base-{}",
        &hex::encode(hash.finalize())[..24]
    ))
}

impl RepoEnvironment {
    /// Whether the repository's entry answers for the image, so nothing in the
    /// repository itself is asked.
    pub fn names_image(&self) -> bool {
        self.image_source != "harness image"
    }
}

/// The repository a session's work came from. A session resumed on an
/// existing workspace records `workspace://<id>`, and a workspace's id is the
/// session that first imported it, so the chain is followed back to a real
/// path — bounded, because a store is not trusted to be acyclic. `None` for a
/// session the store no longer has, or one with no repository (a harness the
/// operator runs themselves).
///
/// A workspace no session imported, such as a review session's (its review's
/// candidate), answers with the repository the node recorded for it when it
/// built it (`Store::record_workspace_origin`), so that session gets the image
/// and toolchain a session on that repository gets.
pub fn origin_repo(store: &Store, session_id: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let mut id = session_id.to_string();
    let mut followed = false;
    for _ in 0..8 {
        let Some(session) = store.get_session(&id).map_err(|error| error.to_string())? else {
            if !followed {
                return Ok(None);
            }
            return Ok(store
                .workspace_origin(&id)
                .map_err(|error| error.to_string())?
                .flatten()
                .filter(|repo| !repo.trim().is_empty())
                .map(PathBuf::from));
        };
        match session.repo_path.strip_prefix("workspace://") {
            Some(workspace) if workspace != id => {
                id = workspace.to_string();
                followed = true;
            }
            Some(_) => return Ok(None),
            None if session.repo_path.trim().is_empty() => return Ok(None),
            None => return Ok(Some(session.repo_path.into())),
        }
    }
    Ok(None)
}

/// The repository a review is of: the one its submitting session worked in,
/// or for a harness the operator runs, the one recorded on its target
/// (`external_review_repo`). `None` for neither.
pub fn review_repo(
    store: &Store,
    review: &crate::store::ReviewRow,
) -> Result<Option<PathBuf>, String> {
    if let Some(session_id) = review.session_id.as_deref() {
        return origin_repo(store, Some(session_id));
    }
    Ok(
        serde_json::from_str::<crate::review::publish::Target>(&review.target)
            .ok()
            .and_then(|target| target.repo)
            .filter(|repo| !repo.trim().is_empty())
            .map(PathBuf::from),
    )
}

/// The repository a review from a harness the operator runs answers to: the
/// one its worktree belongs to, unless only the node's own clone of its forge
/// project has a `[[repo]]` entry, so an entry written for the clone serves
/// the operator's checkout of the same project too. The clone is where the
/// node would put it: under the forge's clone host as the channel's
/// credential (`forge_env`) names it (`GH_HOST`, `GITLAB_HOST`), as every
/// clone and push resolves it.
pub fn external_review_repo(
    cfg: &Config,
    operator_repo: &Path,
    provider: &str,
    project: &str,
    forge_env: &std::collections::BTreeMap<String, String>,
) -> PathBuf {
    let repos = cfg.repos();
    let has_entry = |repo: &Path| repos.iter().any(|entry| entry.matches(repo));
    if has_entry(operator_repo) {
        return operator_repo.to_path_buf();
    }
    let Some(provider) = crate::review::publish::Provider::parse(provider) else {
        return operator_repo.to_path_buf();
    };
    let host = provider.forge().clone_host(forge_env);
    let parts: Vec<&str> = project.split('/').collect();
    let managed = match parts.split_last() {
        Some((name, owner)) if !owner.is_empty() => crate::forge::clone_dest(
            &crate::forge::managed_root(&Config::state_dir()),
            &host,
            &owner.join("/"),
            name,
        )
        .ok(),
        _ => None,
    };
    match managed {
        Some(managed) if has_entry(&managed) => managed,
        _ => operator_repo.to_path_buf(),
    }
}

/// The environment of the repository a session is working in. A store that
/// cannot answer resolves to the node-wide defaults, as a session with no
/// repository does.
pub fn session_environment(cfg: &Config, store: &Store, session_id: &str) -> RepoEnvironment {
    let repo = origin_repo(store, Some(session_id)).ok().flatten();
    environment_for(cfg, store, repo.as_deref())
}

/// The image the node's own sessions run in, on every runtime: its tools
/// image where `[sandbox] build` makes one and it is built
/// (`crate::tools_image`), else the stock base. A run waits for the tools
/// image (`tools_image::ensure`) before it reads this.
pub fn harness_image(cfg: &Config) -> String {
    match crate::tools_image::current(cfg) {
        Ok(Some(image)) => image,
        _ => crate::sandbox_images::base_image(cfg),
    }
}

/// A repository's session build cache, one per channel, mounted writable
/// into every session that channel runs on it: the dependencies a session
/// fetched and the build output it compiled, kept for the next session. What
/// an agent writes lands here and nowhere a check reads; checks start from
/// the base cache (`RepoEnvironment::cache_volume`) every time.
///
/// Keyed on the base cache's name, which already names the repository, and
/// on the channel, so what one channel's agent left is not built on by
/// another's.
pub fn session_cache_volume(base_cache: &str, channel: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(base_cache.as_bytes());
    hash.update([0]);
    hash.update(channel.as_bytes());
    crate::config::resource_name(&format!("cache-r-{}", &hex::encode(hash.finalize())[..24]))
}

/// What the repository's `prepare` did to a session's workspace before its
/// harness started. Recorded in the session's log and told to the agent in
/// its orientation, so neither has to find out by a check failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePreparation {
    /// The entry's `prepare`, in order.
    pub commands: Vec<String>,
    pub outcome: PrepareOutcome,
    /// What it added to the session's start, run or not.
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareOutcome {
    Prepared,
    /// A command failed or could not run: what it said.
    Failed(String),
    TimedOut {
        after_secs: u64,
    },
    /// The session was stopped while it ran.
    Cancelled(String),
    /// Nothing ran, and why.
    NotRun(String),
    /// Nothing ran because nothing needed to: the session's sandbox starts
    /// from a snapshot prepared at its own commit, which already holds what
    /// `prepare` installs.
    FromSnapshot {
        commit: String,
    },
}

impl PrepareOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            PrepareOutcome::Prepared => "prepared",
            PrepareOutcome::Failed(_) => "failed",
            PrepareOutcome::TimedOut { .. } => "timed_out",
            PrepareOutcome::Cancelled(_) => "cancelled",
            PrepareOutcome::NotRun(_) => "not_run",
            PrepareOutcome::FromSnapshot { .. } => "from_snapshot",
        }
    }
}

impl WorkspacePreparation {
    /// The `workspace_prepared` event's payload.
    pub fn payload(&self) -> Value {
        let mut payload = serde_json::json!({
            "outcome": self.outcome.as_str(),
            "commands": self.commands,
            "ms": self.elapsed_ms,
        });
        match &self.outcome {
            PrepareOutcome::Failed(detail) => payload["detail"] = detail.as_str().into(),
            PrepareOutcome::TimedOut { after_secs } => {
                payload["timeout_secs"] = (*after_secs).into()
            }
            PrepareOutcome::Cancelled(reason) | PrepareOutcome::NotRun(reason) => {
                payload["reason"] = reason.as_str().into()
            }
            PrepareOutcome::FromSnapshot { commit } => payload["commit"] = commit.as_str().into(),
            PrepareOutcome::Prepared => {}
        }
        payload
    }
}

/// Where a session keeps its build output, under the cache mount, so it
/// outlives the session. Only a session gets these: a check's cache is
/// read-only and its build starts from nothing it did not prepare.
pub fn session_build_env() -> Vec<(String, String)> {
    vec![("CARGO_TARGET_DIR".to_string(), "/cache/target".to_string())]
}

/// Where each package manager keeps what it fetched, under the cache mount.
/// Preparation and the check after it get the same names, so what one
/// downloaded the other finds.
pub fn cache_env() -> Vec<(String, String)> {
    [
        ("CARGO_HOME", "/cache/cargo"),
        ("npm_config_cache", "/cache/npm"),
        ("BUN_INSTALL_CACHE_DIR", "/cache/bun"),
        ("PIP_CACHE_DIR", "/cache/pip"),
        ("UV_CACHE_DIR", "/cache/uv"),
        ("COMPOSER_CACHE_DIR", "/cache/composer"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .collect()
}

/// What a check, or a trial of one, runs with: the names preparation used,
/// over a cache mounted read-only, with nothing fetched. uv opens its cache
/// for writing on every invocation, even `uv run --no-sync`, and cannot start
/// on a read-only one, so it is told to keep a temporary cache of its own; the
/// environment preparation installed is in the tree, not the cache.
pub fn check_env() -> Vec<(String, String)> {
    let mut env = cache_env();
    env.push(("CARGO_NET_OFFLINE".into(), "true".into()));
    env.push(("UV_NO_CACHE".into(), "1".into()));
    env
}

/// What the broker lends one preparation: environment in its container, and
/// what that takes out of anything the preparation says; or credentials the
/// node attaches to its requests for their declared hosts, which never enter
/// the container at all (`[upstreams] preparation = "attach"`). Only the
/// default branch's preparation is lent any (`prepare_credentials`); every
/// other preparation runs with none.
#[derive(Clone, Default)]
pub struct PrepareSecrets {
    env: Vec<(String, String)>,
    upstreams: Vec<crate::broker::Attachment>,
}

impl std::fmt::Debug for PrepareSecrets {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_list()
            .entries(self.env.iter().map(|(key, _)| key))
            .entries(self.upstreams.iter().map(|attached| attached.host()))
            .finish()
    }
}

/// The shortest value redaction looks for. A shorter one (a `1`, a `true`) is
/// configuration rather than a secret, and replacing it everywhere would make
/// the output unreadable.
const SHORTEST_REDACTED: usize = 6;

impl PrepareSecrets {
    pub fn new(env: Vec<(String, String)>) -> Self {
        Self {
            env,
            upstreams: Vec::new(),
        }
    }

    /// Nothing in the container; `upstreams` attached by the node.
    pub fn attached(upstreams: Vec<crate::broker::Attachment>) -> Self {
        Self {
            env: Vec::new(),
            upstreams,
        }
    }

    pub fn upstreams(&self) -> &[crate::broker::Attachment] {
        &self.upstreams
    }

    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    pub fn is_empty(&self) -> bool {
        self.env.is_empty()
    }

    /// `text` with every lent value taken out, and every string inside one
    /// that is JSON (`COMPOSER_AUTH`), since a tool that echoes a password
    /// echoes the password, not the document it came in.
    pub fn redact(&self, text: &str) -> String {
        fn leaves(value: &Value, out: &mut Vec<String>) {
            match value {
                Value::String(text) => out.push(text.clone()),
                Value::Array(items) => items.iter().for_each(|item| leaves(item, out)),
                Value::Object(fields) => fields.values().for_each(|item| leaves(item, out)),
                _ => {}
            }
        }
        let mut needles = Vec::new();
        for (_, value) in &self.env {
            needles.push(value.clone());
            if let Ok(parsed) = serde_json::from_str::<Value>(value) {
                leaves(&parsed, &mut needles);
            }
        }
        needles.retain(|needle| needle.len() >= SHORTEST_REDACTED);
        // The whole document before its parts, so it is replaced in one piece.
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        let mut text = text.to_string();
        for needle in &needles {
            if text.contains(needle.as_str()) {
                text = text.replace(needle.as_str(), "[redacted]");
            }
        }
        text
    }
}

/// A preparation's way out, and the proxy variables that send its container
/// through it instead of through the harness proxy. Dropping it closes it.
/// The variables carry the grant's credentials, so they travel as secret
/// environment.
pub struct ScopedEgress {
    _grant: Option<crate::boundary::EgressGrant>,
    refusals: Refusals,
    pub secret_env: crate::runner::SecretEnv,
}

impl ScopedEgress {
    /// The hosts this preparation was refused so far, first refused first.
    pub fn refused(&self) -> Vec<String> {
        self.refusals.hosts()
    }

    /// Where to read what this preparation is refused, from outside the run
    /// and after it.
    pub fn refusals(&self) -> Refusals {
        self.refusals.clone()
    }
}

/// What one preparation's grant refused, readable while it runs and once it
/// is over. Empty where nothing was granted, as on a backend with no
/// per-client egress.
#[derive(Debug, Clone, Default)]
pub struct Refusals(Option<std::sync::Arc<crate::gateway::proxy::Grant>>);

impl Refusals {
    /// The hosts refused so far, first refused first.
    pub fn hosts(&self) -> Vec<String> {
        self.0
            .as_ref()
            .map(|grant| grant.refused())
            .unwrap_or_default()
    }
}

/// What a session is told when it asks for a host its repository does not
/// open to it. It names the one thing that changes the answer, which is the
/// operator's to change and not the agent's to work around.
pub const SESSION_REFUSAL: &str =
    "not reachable from a session; add it to this repository's egress";

/// A session's own way out: the hosts every harness may reach, and its
/// repository's registries where the entry opens them to sessions. Held for
/// the life of the session. Every refusal under it is this session's, and is
/// recorded on it (`gateway::proxy::Grants::on_refusal`).
/// `upstreams` are the credentials attached for it (`Upstream::sessions`).
pub fn session_grant(
    cfg: &Config,
    environment: &RepoEnvironment,
    session_id: &str,
    upstreams: Vec<crate::broker::Attachment>,
) -> crate::gateway::proxy::GrantSpec {
    let hosts = match environment.session_egress.is_empty() {
        true => Vec::new(),
        false => environment.egress.clone(),
    };
    crate::gateway::proxy::GrantSpec {
        client: "session".into(),
        session_id: Some(session_id.to_string()),
        hosts,
        patterns: cfg.gateway.allow_hosts.clone(),
        refusal: SESSION_REFUSAL.into(),
        upstreams,
        ..Default::default()
    }
}

/// Add `host` to the `egress` of the `[[repo]]` entry for this session's
/// repository and open that egress to its sessions, so the next session
/// starts with it: the operator's "save to the repository's egress".
///
/// Written to `node.toml` and to the live table, as Settings writes them.
/// A repository with no entry gets one naming this host alone. An entry
/// whose egress is open to preparation only is refused rather than flipped:
/// opening it to sessions would open every host it names, which is not what
/// was asked. Returns the entry's path, as written.
pub fn save_session_host(
    cfg: &Config,
    store: &std::sync::Arc<Store>,
    session_id: &str,
    host: &str,
) -> Result<String, String> {
    let repo = origin_repo(store, Some(session_id))?
        .ok_or("this session has no repository whose egress could keep it")?;
    let actor = format!("an approved egress ask (session {session_id})");
    let (path, _) = crate::config::edit::update_repos(cfg, store, &actor, |entries| {
        let path = match entries.iter_mut().find(|entry| entry.matches(&repo)) {
            None => {
                let path = crate::forge::entry_path(&Config::state_dir(), &repo);
                let shown = path.display().to_string();
                entries.push(crate::config::Repo {
                    path,
                    egress: vec![host.to_string()],
                    session_egress: true,
                    ..Default::default()
                });
                shown
            }
            Some(entry) => {
                let hosts = entry.egress_hosts()?;
                if !entry.session_egress && !hosts.is_empty() {
                    return Err(format!(
                        "{}'s egress is open to its preparation only; opening it to sessions would                      also open {}. Allow {host} for this session, or change the entry in                      Settings → Channels → Repositories",
                        entry.path.display(),
                        hosts.join(", ")
                    ));
                }
                if !hosts.iter().any(|named| named == host) {
                    entry.egress.push(host.to_string());
                }
                entry.session_egress = true;
                entry.path.display().to_string()
            }
        };
        crate::config::validate_repos(entries)?;
        Ok(path)
    })?;
    Ok(path)
}

/// Add `host` to the `egress` of the `[[repo]]` entry for `repo`, whose
/// warm-up it refused: the operator's "save to the repository's egress" on a
/// warm-up's card. Unlike a session's, it leaves `session_egress` as it was,
/// so it opens the host to sessions only where the entry already opens its
/// egress to them. A repository with no entry gets one naming this host
/// alone, open to its preparation only. Returns the entry's path, as written.
pub fn save_preparation_host(
    cfg: &Config,
    store: &std::sync::Arc<Store>,
    repo: &Path,
    host: &str,
) -> Result<String, String> {
    let actor = format!("an approved warm-up egress ask ({})", repo.display());
    let (path, _) = crate::config::edit::update_repos(cfg, store, &actor, |entries| {
        let path = match entries.iter_mut().find(|entry| entry.matches(repo)) {
            None => {
                let path = crate::forge::entry_path(&Config::state_dir(), repo);
                let shown = path.display().to_string();
                entries.push(crate::config::Repo {
                    path,
                    egress: vec![host.to_string()],
                    ..Default::default()
                });
                shown
            }
            Some(entry) => {
                if !entry.egress_hosts()?.iter().any(|named| named == host) {
                    entry.egress.push(host.to_string());
                }
                entry.path.display().to_string()
            }
        };
        crate::config::validate_repos(entries)?;
        Ok::<_, String>(path)
    })?;
    Ok(path)
}

/// What a preparation is told when it asks for a host its repository's entry
/// does not name.
pub const PREPARATION_REFUSAL: &str =
    "not reachable from preparation; add it to this repository's egress";

/// Open the backend's egress to exactly `hosts` for one preparation. The
/// grant is this preparation's own: its credentials reach these hosts and
/// nobody else's do, so it neither waits for another run nor widens one.
///
/// No hosts still opens a grant, to nothing, where the backend issues them:
/// what the preparation asks for is then refused under its own grant, so its
/// failure (and a trial while it runs) can name the hosts. A backend that
/// cannot issue one leaves the container on the harness proxy, which serves
/// it nothing and says nothing about which run asked.
///
/// The grant filters by host, not by method: a host named here that accepts
/// uploads accepts them from this preparation. That is the cost of naming it.
///
/// `warming` names the repository when this is its default-branch warm-up,
/// whose refusals ask the operator to save the host (`mcp::egress::PREPARE`).
/// `upstreams` are the credentials the grant attaches, each to its own host;
/// only that warm-up is given any, and a backend that issues no grant can
/// attach none, so it refuses rather than run the preparation without them.
pub fn scoped_egress(
    backend: &dyn Backend,
    hosts: &[String],
    warming: Option<&Path>,
    upstreams: &[crate::broker::Attachment],
) -> Result<ScopedEgress, String> {
    let unscoped = || ScopedEgress {
        _grant: None,
        refusals: Refusals::default(),
        secret_env: Default::default(),
    };
    if hosts.is_empty() && upstreams.is_empty() && backend.egress_grants().is_none() {
        return Ok(unscoped());
    }
    let grant = backend.egress_grant(crate::gateway::proxy::GrantSpec {
        client: "prepare".into(),
        warming: warming.map(Path::to_path_buf),
        hosts: hosts.to_vec(),
        refusal: PREPARATION_REFUSAL.into(),
        upstreams: upstreams.to_vec(),
        ..Default::default()
    });
    let grant = match grant {
        Ok(grant) => grant,
        Err(error) if !upstreams.is_empty() => {
            return Err(format!(
                "could not open preparation egress, through which its credentials are attached: \
                 {error}"
            ))
        }
        // Nothing was asked for, so nothing is lost without the grant but
        // the names of what it would have refused.
        Err(error) if hosts.is_empty() => {
            tracing::debug!(%error, "preparation runs on the harness proxy");
            return Ok(unscoped());
        }
        Err(error) => return Err(format!("could not open preparation egress: {error}")),
    };
    let refusals = backend
        .egress_grants()
        .and_then(|grants| grants.holder(&grant.password));
    Ok(ScopedEgress {
        secret_env: grant.env(),
        refusals: Refusals(refusals),
        _grant: Some(grant),
    })
}

/// The lockfiles preparation recognises, in the order it prefers them, and the
/// command each is installed with. Every one runs with the package manager's
/// own scripts turned off: an install hook is repository code.
pub(crate) const LOCKFILES: &[(&str, &str)] = &[
    ("Cargo.lock", "cargo fetch --locked"),
    ("package-lock.json", "npm ci --ignore-scripts"),
    ("npm-shrinkwrap.json", "npm ci --ignore-scripts"),
    ("bun.lock", "bun install --frozen-lockfile --ignore-scripts"),
    (
        "bun.lockb",
        "bun install --frozen-lockfile --ignore-scripts",
    ),
    (
        "pnpm-lock.yaml",
        "pnpm install --frozen-lockfile --ignore-scripts",
    ),
    (
        "yarn.lock",
        "yarn install --frozen-lockfile --ignore-scripts",
    ),
    (
        "composer.lock",
        "composer install --no-interaction --no-scripts --prefer-dist",
    ),
];

/// The `devcontainer.json` fields that would run repository code, grant the
/// container something of the host's, or install into it. None is honoured,
/// and none is partially honoured.
pub(crate) const UNSAFE_DEVCONTAINER_KEYS: &[&str] = &[
    "privileged",
    "capAdd",
    "mounts",
    "workspaceMount",
    "runArgs",
    "initializeCommand",
    "onCreateCommand",
    "updateContentCommand",
    "postCreateCommand",
    "postStartCommand",
    "features",
    "containerEnv",
    "remoteEnv",
];

/// Inspect normal project conventions without executing repository-controlled
/// commands. `devcontainer.json` supplies an image only when it is a plain,
/// pinned image configuration; setup hooks, mounts, sockets, privilege, and
/// feature installers are rejected rather than partially honored.
///
/// A repository whose `[[repo]]` entry names its image is not asked: the
/// operator already answered, and a devcontainer that builds (as most do)
/// would otherwise refuse a preparation the entry makes possible.
pub fn inspect(
    workspace: &Path,
    environment: &RepoEnvironment,
) -> Result<PreparationPlan, EnvironmentError> {
    let image = match environment.names_image() {
        true => None,
        false => inspect_devcontainer(workspace)?,
    };
    let mut inputs = Vec::new();
    let mut command = None;
    for &(file, prepare) in LOCKFILES {
        let path = workspace.join(file);
        if path.is_file() {
            inputs.push(DependencyInput {
                path: file.into(),
                sha256: file_hash(&path)?,
            });
            command.get_or_insert(prepare);
        }
    }
    let command = command.ok_or(EnvironmentError::NoDependencyInput)?;
    let mut hash = Sha256::new();
    if let Some(image) = &image {
        hash.update(image.as_bytes());
    }
    for input in &inputs {
        hash.update(input.path.as_bytes());
        hash.update(input.sha256.as_bytes());
    }
    Ok(PreparationPlan {
        image,
        dependency_inputs: inputs,
        command: command.to_string(),
        cache_volume: crate::config::resource_name(&format!(
            "cache-{}",
            &hex::encode(hash.finalize())[..24]
        )),
    })
}

/// Execute dependency preparation in an isolated cache. Only a project image
/// with an immutable digest, or one an operator explicitly approved in config,
/// can replace the node's own prepared runner image. `environment` is that of
/// the repository the workspace came from, so preparation happens in the same
/// toolchain image its required checks will run in and reaches the hosts its
/// `[[repo]]` entry names.
pub async fn prepare(
    backend: &dyn Backend,
    cfg: &Config,
    workspace: &Workspace,
    plan: &PreparationPlan,
    environment: &RepoEnvironment,
) -> Result<PreparedEnvironment, EnvironmentError> {
    let image = approved_image(environment, cfg, plan.image.as_deref())?;
    let egress = scoped_egress(backend, &environment.egress, None, &[])
        .map_err(EnvironmentError::Runtime)?;
    let mut env = cache_env();
    env.push(("HOME".into(), "/cache/home".into()));
    let runner = backend.runner(Vec::new());
    let started = Instant::now();
    let output = runner
        .run_capture(RunnerCommand {
            argv: vec!["sh".into(), "-lc".into(), plan.command.clone()],
            env,
            secret_env: egress.secret_env.clone(),
            mounts: vec![
                workspace.mount("/work", false),
                Mount::volume(plan.cache_volume.clone(), "/cache", false),
            ],
            workdir: Some("/work".into()),
            image: Some(image.clone()),
            name: crate::config::resource_name(&format!("prepare-{}", workspace.id)),
            labels: RunLabels {
                repo: environment.repo.clone(),
                memory: environment.memory,
                ..RunLabels::of(RunKind::Prepare)
            },
            deadline: None,
        })
        .await;
    drop(egress);
    let prepared = output.as_ref().is_ok_and(|output| output.status.success());
    crate::telemetry::telemetry().preparation_finished(
        crate::telemetry::Purpose::Environment,
        environment.repo.as_deref(),
        if prepared { "prepared" } else { "failed" },
        started.elapsed(),
    );
    let output = output.map_err(|e| EnvironmentError::Runtime(e.to_string()))?;
    let exit = output.status.code().unwrap_or(-1);
    let tail = tail(&[output.stdout, output.stderr].concat());
    if !output.status.success() {
        return Err(EnvironmentError::PrepareFailed { exit, tail });
    }
    Ok(PreparedEnvironment {
        image,
        cache_volume: plan.cache_volume.clone(),
        dependency_inputs: plan.dependency_inputs.clone(),
        command: plan.command.clone(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

fn inspect_devcontainer(workspace: &Path) -> Result<Option<String>, EnvironmentError> {
    let path = workspace.join(".devcontainer/devcontainer.json");
    if !path.exists() {
        return Ok(None);
    }
    let source = std::fs::read_to_string(&path)?;
    let value: Value =
        serde_json::from_str(&source).map_err(|e| EnvironmentError::Devcontainer(e.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| EnvironmentError::Devcontainer("top level must be an object".into()))?;
    for &unsafe_key in UNSAFE_DEVCONTAINER_KEYS {
        if object.get(unsafe_key).is_some_and(non_empty) {
            return Err(EnvironmentError::UnsafeDevcontainer(unsafe_key));
        }
    }
    match object.get("image") {
        Some(Value::String(image)) if !image.trim().is_empty() => Ok(Some(image.clone())),
        Some(_) => Err(EnvironmentError::Devcontainer(
            "image must be a string".into(),
        )),
        None => Err(EnvironmentError::Devcontainer(
            "a build-based devcontainer is not allowed; use an approved image digest".into(),
        )),
    }
}

pub(crate) fn non_empty(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(false) => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        _ => true,
    }
}

pub(crate) fn approved_image(
    environment: &RepoEnvironment,
    cfg: &Config,
    selected: Option<&str>,
) -> Result<String, EnvironmentError> {
    match selected {
        // Nothing in the devcontainer: the repository's own toolchain image,
        // which is the stock base when it has none. This is
        // the same resolution required checks use, so preparation validates the
        // environment those checks will actually get.
        None => Ok(environment.image.clone()),
        Some(image)
            if image.contains("@sha256:")
                || cfg
                    .live()
                    .sandbox
                    .approved_images
                    .iter()
                    .any(|allowed| allowed == image) =>
        {
            Ok(image.to_string())
        }
        Some(_) => Err(EnvironmentError::UnapprovedImage),
    }
}

fn file_hash(path: &Path) -> Result<String, std::io::Error> {
    let mut input = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut input, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

fn tail(bytes: &[u8]) -> String {
    const MAX: usize = 4096;
    let start = bytes.len().saturating_sub(MAX);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Repo;

    /// An entry answers for what it names and nothing else: a repository with
    /// no entry, and an entry that leaves a field out, stay on the node-wide
    /// answer for it. Checks are the exception: no entry names none, and none
    /// run, with why said (#1236).
    #[test]
    fn a_repo_entry_overrides_only_what_it_names() {
        let image =
            "localhost/tc@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut cfg = Config::pod_hosted();
        cfg.supervision.timeout_secs = 900;
        cfg.repo = vec![
            Repo {
                path: "/src/app".into(),
                image: Some(image.into()),
                checks: Some(vec!["just check".into(), "just test".into()]),
                timeout_secs: Some(1800),
                prepare: vec!["composer install".into()],
                egress: vec!["packagist".into()],
                ..Default::default()
            },
            Repo {
                path: "owner/notes".into(),
                checks: Some(Vec::new()),
                ..Default::default()
            },
        ];

        let store = Store::open_in_memory().unwrap();
        let app = environment_for(&cfg, &store, Some(Path::new("/src/app")));
        assert_eq!(app.image, image);
        assert_eq!(app.image_source, "repository toolchain");
        assert_eq!(app.checks, ["just check", "just test"]);
        assert_eq!(app.timeout_secs, 1800);
        assert_eq!(app.prepare, ["composer install"]);
        assert!(app.egress.contains(&"repo.packagist.org".to_string()));
        // Preparation's hosts are not a session's until the entry says so.
        assert!(app.session_egress.is_empty());
        cfg.repo[0].session_egress = true;
        let closed = session_grant(&cfg, &app, "s1", Vec::new());
        assert!(closed.hosts.is_empty());
        assert_eq!(closed.patterns, cfg.gateway.allow_hosts);
        cfg.repo[0].session_egress = true;
        let opened = environment_for(&cfg, &store, Some(Path::new("/src/app")));
        assert_eq!(opened.session_egress, ["packagist"]);
        // The session's grant: the registries, expanded to the hosts they
        // are, beside what every harness may reach, and no plain HTTP.
        let grant = session_grant(&cfg, &opened, "s1", Vec::new());
        assert_eq!(grant.hosts, opened.egress);
        assert_eq!(grant.patterns, cfg.gateway.allow_hosts);
        assert_eq!(grant.session_id.as_deref(), Some("s1"));
        assert_eq!(grant.refusal, SESSION_REFUSAL);
        assert!(!grant.plain_http);

        // No image, no preparation, and explicitly no checks.
        let notes = environment_for(
            &cfg,
            &store,
            Some(Path::new("/clones/github.com/owner/notes")),
        );
        assert_eq!(notes.image, harness_image(&cfg));
        assert_eq!(notes.image_source, "harness image");
        assert!(notes.checks.is_empty());
        assert_eq!(
            notes.no_checks.as_ref().map(NoChecks::line).as_deref(),
            Some("No checks: /clones/github.com/owner/notes's [[repo]] entry names none")
        );
        assert_eq!(app.no_checks, None);
        assert_eq!(notes.timeout_secs, 900);
        assert!(notes.prepare.is_empty() && notes.egress.is_empty());

        for (unmatched, why) in [
            (
                Some(Path::new("/src/other")),
                "No checks: /src/other has no [[repo]] entry",
            ),
            (None, "No checks: this work isn't tied to a repository"),
        ] {
            let other = environment_for(&cfg, &store, unmatched);
            assert_eq!(other.image_source, "harness image");
            assert!(other.checks.is_empty(), "no node-wide checks");
            assert_eq!(
                other.no_checks.as_ref().map(NoChecks::line).as_deref(),
                Some(why)
            );
            assert!(other.prepare.is_empty());
        }
        // An entry with no `checks` key names none too.
        cfg.repo[1].checks = None;
        let keyless = environment_for(
            &cfg,
            &store,
            Some(Path::new("/clones/github.com/owner/notes")),
        );
        assert!(keyless.checks.is_empty());
        assert!(matches!(
            keyless.no_checks,
            Some(NoChecks::EntryNamesNone(_))
        ));

        // An entry that names a Dockerfile resolves to what the node built
        // from it, and says so while nothing has been built.
        cfg.repo.push(Repo {
            path: "/src/built".into(),
            dockerfile: Some(".devcontainer/Dockerfile".into()),
            ..Default::default()
        });
        let unbuilt = environment_for(&cfg, &store, Some(Path::new("/src/built")));
        assert_eq!(unbuilt.image, harness_image(&cfg));
        assert_eq!(
            unbuilt.image_source,
            "harness image (repository image not built)"
        );
        assert!(unbuilt.names_image() && !notes.names_image());
        let build = store
            .start_repo_image(&crate::store::RepoImageStart {
                repo_path: "/src/built",
                kind: crate::repo_image::BASE,
                recipe_hash: "r1",
                source_ref: "origin/main",
                source_commit: "c1",
                parent_image: "",
            })
            .unwrap();
        assert_eq!(
            environment_for(&cfg, &store, Some(Path::new("/src/built"))).image,
            harness_image(&cfg)
        );
        store.finish_repo_image(&build, Ok(image), "", &[]).unwrap();
        let built = environment_for(&cfg, &store, Some(Path::new("/src/built")));
        assert_eq!(built.image, image);
        assert_eq!(built.image_source, REPOSITORY_DOCKERFILE);

        // One base cache per repository and image: two repositories never
        // share what their preparations fetched.
        assert_ne!(app.cache_volume, notes.cache_volume);
        assert_eq!(
            app.cache_volume,
            environment_for(&cfg, &store, Some(Path::new("/src/app"))).cache_volume
        );
    }

    /// What a lent credential's preparation says is read with its values
    /// taken out, whole or in part, and the lent environment never prints.
    #[test]
    fn lent_values_are_taken_out_of_what_preparation_says() {
        let auth = r#"{"http-basic":{"nova.laravel.com":{"username":"ops@example.com","password":"nova-licence-key"}}}"#;
        let secrets = PrepareSecrets::new(vec![
            ("COMPOSER_AUTH".into(), auth.into()),
            ("NPM_TOKEN".into(), "npm_0123456789".into()),
            ("COMPOSER_NO_INTERACTION".into(), "1".into()),
        ]);
        let said = format!(
            "env: {auth}\npassword nova-licence-key rejected for ops@example.com\n\
             //registry.npmjs.org/:_authToken=npm_0123456789\nstep 1 of 1\n"
        );
        let read = secrets.redact(&said);
        for secret in [
            "nova-licence-key",
            "ops@example.com",
            "npm_0123456789",
            "http-basic",
        ] {
            assert!(!read.contains(secret), "{secret} survived: {read}");
        }
        // A value too short to be a secret is left where it is.
        assert!(read.contains("step 1 of 1"), "{read}");
        assert_eq!(read.matches("[redacted]").count(), 4, "{read}");
        assert!(PrepareSecrets::default().is_empty());
        assert_eq!(PrepareSecrets::default().redact(&said), said);
        let shown = format!("{secrets:?}");
        assert!(shown.contains("NPM_TOKEN") && !shown.contains("npm_0123456789"));
    }

    #[test]
    fn a_session_build_cache_is_the_repositorys_and_the_channels() {
        let mine = session_cache_volume("tracon-cache-base-app", "personal");
        // The next session on the same repository and channel finds it.
        assert_eq!(
            mine,
            session_cache_volume("tracon-cache-base-app", "personal")
        );
        assert!(mine.starts_with("tracon-cache-r-"));
        // Another repository, or another channel's agent, starts its own.
        assert_ne!(
            mine,
            session_cache_volume("tracon-cache-base-notes", "personal")
        );
        assert_ne!(mine, session_cache_volume("tracon-cache-base-app", "work"));
        // Build output goes under the cache, and only a session is told so:
        // a check's cache is read-only and shared names would point its
        // build at it.
        assert!(session_build_env()
            .iter()
            .all(|(name, value)| value.starts_with("/cache/")
                && !cache_env().iter().any(|(shared, _)| shared == name)));
    }

    /// An external review answers to the node's own clone of its project
    /// when only that has an entry, and the clone is where the channel's
    /// credential says its forge clones from: a self-hosted GitLab's host, not
    /// gitlab.com.
    #[test]
    fn an_external_review_finds_the_clone_of_its_project_on_its_own_forge_host() {
        let mut cfg = Config {
            repo: vec![Repo {
                path: "git.example.com/group/app".into(),
                ..Default::default()
            }],
            ..Config::pod_hosted()
        };
        let operator = Path::new("/home/me/src/app");
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "GITLAB_HOST".to_string(),
            "https://git.example.com/".to_string(),
        );
        let managed =
            crate::forge::managed_root(&Config::state_dir()).join("git.example.com/group/app");
        assert_eq!(
            external_review_repo(&cfg, operator, "gitlab", "group/app", &env),
            managed
        );
        // Asked of the public forge, nothing has an entry, so it stays the
        // operator's checkout.
        assert_eq!(
            external_review_repo(&cfg, operator, "gitlab", "group/app", &Default::default()),
            operator
        );
        // An entry for the operator's own checkout is the one it answers to.
        cfg.repo.insert(
            0,
            Repo {
                path: "src/app".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            external_review_repo(&cfg, operator, "gitlab", "group/app", &env),
            operator
        );
    }
}
