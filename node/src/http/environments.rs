//! The `[[repo]]` table as the node holds it, and the images it built for it.

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{ApiError, ApiResult, AppState};
use super::passkey::AdminRequest;
use crate::config::{Config, Repo};
use crate::repo_image;

/// Every entry, with the newest build of each repository it answers for. A
/// relative `path` can match several clones, so an entry may carry more than
/// one build. `hash` is `node.toml`'s version, which a save names.
pub async fn list(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let hash = crate::config::edit::file_hash(&Config::config_path())?;
    let builds = s.store().repo_images()?;
    let repos = s.cfg.repos();
    let unbuilt = repo_image::unbuilt();
    let ensuring = repo_image::ensuring();
    let node_builds = s.store().repo_builds()?;
    let nodes = s.store().list_nodes()?;
    let mut entries: Vec<Value> = Vec::with_capacity(repos.len());
    for (index, entry) in repos.iter().enumerate() {
        // The first matching entry wins, here as everywhere else.
        let builds: Vec<_> = builds
            .iter()
            .filter(|build| {
                repos
                    .iter()
                    .position(|entry| entry.matches(Path::new(&build.repo_path)))
                    == Some(index)
            })
            .collect();
        let refused = refused(entry, builds.first().map(|b| b.repo_path.as_str())).await;
        let ours = |path: &str| {
            repos
                .iter()
                .position(|entry| entry.matches(Path::new(path)))
                == Some(index)
        };
        // Why a repository's last attempt built nothing, unless a build
        // started since says more.
        let unbuilt: Vec<_> = unbuilt
            .iter()
            .filter(|note| ours(&note.repo_path))
            .filter(|note| {
                !builds
                    .iter()
                    .any(|build| build.repo_path == note.repo_path && build.started_ms > note.at_ms)
            })
            .collect();
        let ensuring: Vec<_> = ensuring.iter().filter(|path| ours(path)).collect();
        // The channel whose record this entry is, when it is one: its
        // setup is the same on every node of the channel.
        let held = crate::repo_records::identity(entry)
            .and_then(|id| s.store().repo_record_get(&id).ok().flatten())
            .filter(|held| held.record.setup.is_some());
        let channel = held.as_ref().map(|held| {
            json!({
                "name": held.record.channel,
                "issued_ms": held.record.issued_ms,
                "nodes": built_on(&held.record, &node_builds, &nodes),
            })
        });
        entries.push(json!({
            "entry": entry,
            "channel": channel,
            "builds": builds,
            "refused": refused,
            "unbuilt": unbuilt,
            "ensuring": ensuring,
        }));
    }
    Ok(Json(json!({
        "can_build": s.manager.backend().image_store().is_some(),
        // The node's tools image (`[sandbox] build`), when it names steps.
        "tools": crate::tools_image::status(&s.cfg, s.store()),
        "presets": crate::config::egress_presets(),
        "entries": entries,
        "hash": hash,
        // Whether this node can sign a change to a channel's entry.
        "holds_operator_key": crate::policy::bundle::holds_key(),
        // `[[repo]]` entries, this node's or another's, waiting for the
        // operator before a channel owns them.
        "waiting": crate::repo_migration::waiting(s.store()),
        // This node's own changes to channels' setups, sent to a node that
        // holds the operator key and not yet settled.
        "forwarded": crate::repo_records::pending_edits(s.store())
            .into_iter()
            .map(|edit| json!({
                "repo": edit.repo,
                "channel": edit.channel,
                "entry": edit.setup.as_deref().and_then(|setup| {
                    serde_json::from_str::<Repo>(setup).ok().map(|mut entry| {
                        entry.path = edit.repo.clone().into();
                        entry
                    })
                }),
                "removed": edit.setup.is_none(),
                "made_ms": edit.made_ms,
            }))
            .collect::<Vec<_>>(),
    })))
}

/// Where `record`'s repository is built, per node that said: `built`,
/// `rebuilding` or `failed` (with the step) for the current record, or
/// `pending` for a node still on an older one, `away` when the hub has not
/// heard from it lately.
fn built_on(
    record: &proto::repo_record::RepoRecord,
    builds: &[crate::store::repo_records::BuildRow],
    nodes: &[crate::store::NodeRow],
) -> Vec<Value> {
    builds
        .iter()
        .filter(|row| row.build.repo == record.repo && row.channel == record.channel)
        .map(|row| {
            let node = nodes.iter().find(|node| node.id == row.node);
            let current = row.build.issued_ms >= record.issued_ms;
            let state = match current {
                true => row.build.state.as_str(),
                false => "pending",
            };
            json!({
                "node": row.node,
                "name": node.map(|node| node.name.as_str()).unwrap_or_default(),
                "state": state,
                "step": current.then_some(row.build.step.as_deref()).flatten(),
                "error": current.then_some(row.build.error.as_deref()).flatten(),
                "away": node.is_some_and(|node| node.is_self == 0 && node.reachable == 0),
                "at_ms": row.build.at_ms,
            })
        })
        .collect()
}

/// Why a session, check or preparation for `entry` would be refused on this
/// node, so the operator reads it here before starting one. A Dockerfile is
/// read from a clone the entry answers for: one it built in, else its own
/// path, else the managed clone at it.
async fn refused(entry: &Repo, built_in: Option<&str>) -> Option<String> {
    let clone = match built_in {
        Some(path) => PathBuf::from(path),
        None if entry.path.is_absolute() => entry.path.clone(),
        None => crate::forge::managed_root(&Config::state_dir()).join(&entry.path),
    };
    repo_image::refusal(&clone, entry).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveBody {
    entries: Vec<crate::config::Repo>,
    /// `node.toml`'s `hash` as the list gave it. Required: the table is
    /// saved whole, so a save decided against an older file would undo
    /// whatever changed since.
    #[serde(default)]
    expected_hash: Option<String>,
}

/// Replace the table: refused whole if any entry is one the node could not
/// honour, written to `node.toml`, and in effect for the next session and
/// the next check without a restart. A session already running keeps the
/// image and the egress it started with. An admin action: off this machine
/// a passkey confirms it, and the prompt lists the keys it changes.
pub async fn save(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::config_api::Refused> {
    let raw: Value = req.json()?;
    super::config_api::refuse_hidden(&raw)?;
    let body: SaveBody = serde_json::from_value(raw).map_err(|e| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("the request body does not read: {e}"),
        )
    })?;
    let expected = super::config_api::expected_version(body.expected_hash.as_deref(), &req)?;
    crate::config::validate_repos(&body.entries)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let (text, now) = super::config_api::read_expected(&expected)?;
    // A recorded repository's entry is its channel's, signed as a record
    // rather than written to the file.
    let plan = crate::repo_records::plan(s.store(), &body.entries)
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    // Without the operator key, a change to a channel's setup is sent to
    // the nodes that hold it, for their operator to confirm; outside a mesh
    // there is no one to send it to.
    let forwarded = !plan.changes.is_empty() && !crate::policy::bundle::holds_key();
    if forwarded && !crate::repo_records::record_mode(&s.cfg) {
        let first = &plan.changes[0];
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!(
                "{}'s setup belongs to channel {}; change it on a node that holds the operator key",
                first.repo, first.channel
            ),
        )
        .into());
    }
    let ops = crate::config::Op::replace_repos(&now.repo, &plan.file)
        .map_err(super::config_api::edit_refusal)?;
    let (changes, file_summary) = if ops.is_empty() {
        (Vec::new(), String::new())
    } else {
        super::config_api::prompt(&text, &ops)?
    };
    let summary = plan
        .changes
        .iter()
        .map(|change| match forwarded {
            true => format!(
                "{}, sent to a node that holds the operator key for its operator to confirm",
                change.describe()
            ),
            false => change.describe(),
        })
        .chain((!file_summary.is_empty()).then_some(file_summary))
        .collect::<Vec<_>>()
        .join("; ");
    if changes.is_empty() && plan.changes.is_empty() {
        return Ok(Json(json!({
            "changed": false,
            "restart_required": false,
            "hash": expected,
        })));
    }
    req.confirm(&s, &summary).await?;
    let outcome = crate::config::edit::replace_repos_expecting(
        &s.cfg,
        s.store(),
        &expected,
        &body.entries,
        "Settings (repositories)",
    )
    .map_err(super::config_api::edit_refusal)?;
    if outcome.wrote() || !plan.changes.is_empty() {
        warm_newly_lent(&s, &now.repo, &body.entries);
    }
    let (restart_required, pending) = super::config_api::restart_owed(&s, &outcome).await;
    Ok(Json(json!({
        "changed": outcome.wrote() || !plan.changes.is_empty(),
        // Repositories whose change waits for the operator key's operator.
        "forwarded": match forwarded {
            true => plan.changes.iter().map(|c| c.repo.clone()).collect::<Vec<_>>(),
            false => Vec::new(),
        },
        "restart_required": restart_required,
        "pending_restart": pending,
        "hash": outcome.new_hash,
    })))
}

/// The entries of `after` that lend their preparation credentials `before`
/// did not lend them: newly lent, or lent a different set. An entry that
/// lends none, or the same ones in another order, is not among them.
fn newly_lent<'a>(before: &[Repo], after: &'a [Repo]) -> Vec<&'a Repo> {
    let lent = |entry: &Repo| {
        let mut names = entry.prepare_credentials.clone();
        names.sort();
        names.dedup();
        names
    };
    after
        .iter()
        .filter(|entry| !entry.prepare_credentials.is_empty())
        .filter(|entry| {
            before
                .iter()
                .find(|was| was.path == entry.path)
                .is_none_or(|was| lent(was) != lent(entry))
        })
        .collect()
}

/// Warm the base cache of each repository whose entry now lends its
/// preparation a credential it did not, without a rebuild: lending one
/// changes no recipe, so nothing else would warm with it, and the next
/// check would install from a cache filled without it.
fn warm_newly_lent(s: &AppState, before: &[Repo], after: &[Repo]) {
    for entry in newly_lent(before, after) {
        let Ok(repo) = repo_root(&entry.path.to_string_lossy()) else {
            tracing::debug!(path = %entry.path.display(), "newly lent entry names no one repository; not warmed");
            continue;
        };
        let (backend, cfg, store) = (
            s.manager.backend().clone(),
            s.cfg.clone(),
            s.store().clone(),
        );
        tokio::spawn(async move {
            repo_image::warm_base_cache(backend.as_ref(), &cfg, &store, &repo).await;
        });
    }
}

#[derive(Deserialize)]
pub struct BuildBody {
    #[serde(default)]
    repo: String,
    /// Build the node's tools image (`[sandbox] build`) again instead.
    #[serde(default)]
    tools: bool,
}

/// Build a repository's image now, whether or not its recipe changed. The
/// recipe is resolved before answering, so a Dockerfile the default branch
/// does not hold is refused here rather than discovered by polling; the build
/// itself runs on after the response and is read back from the list. An
/// admin action: a build runs the repository's Dockerfile with the node's
/// builder and registry credentials.
pub async fn build(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let body: BuildBody = req.json()?;
    if body.tools {
        return build_tools(&s, req).await;
    }
    if let Some(c) = super::config_api::hidden_char(&body.repo, &[]) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!(
                "repo holds U+{:04X}, a character a confirmation could not show",
                c as u32
            ),
        )
        .into());
    }
    // Confirmed before the name is resolved: resolving it looks at the
    // host's directories, which is not for a caller who has not confirmed.
    req.confirm(
        &s,
        &format!(
            "Build the image for the repository {}",
            super::config_prompt::quote(body.repo.trim())
        ),
    )
    .await?;
    let unprocessable = |message: String| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message);
    // A repository named by its forge identity that is not on this node yet
    // is cloned, once its entry is known to build: the usual order is `repo
    // set` and then `repo build`, before any session has made the clone.
    let state_dir = Config::state_dir();
    let (repo, uncloned) = match repo_root(&body.repo) {
        Ok(repo) => (repo, None),
        Err(error) => match uncloned(&crate::forge::managed_root(&state_dir), &body.repo) {
            Some((identity, dest)) => (dest, Some(identity)),
            None => return Err(unprocessable(error).into()),
        },
    };
    let entry = repo_image::building_entry(&s.cfg, &repo).ok_or_else(|| {
        unprocessable(format!(
            "no [[repo]] entry with a dockerfile or build steps matches {}",
            repo.display()
        ))
    })?;
    let Some(images) = s.manager.backend().image_store() else {
        return Err(unprocessable(format!(
            "the {} runtime cannot build images",
            s.manager.backend().kind()
        ))
        .into());
    };
    // A builder that cannot build now would build nothing and record
    // nothing, leaving the caller to poll for a build that never starts.
    if let Some(why) = images.unavailable().await {
        tracing::warn!(repo = %repo.display(), reason = %why, "repository image build refused: the image builder is unavailable");
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("the image builder is unavailable, so nothing was built: {why}"),
        )
        .into());
    }
    if let Some(identity) = &uncloned {
        crate::forge::ensure_clone_for_build(&s.tools.broker, &s.node_id, identity)
            .await
            .map_err(|error| {
                ApiError::new(
                    super::api::clone_status(&error),
                    format!("{identity} could not be cloned, so nothing was built: {error}"),
                )
            })?;
    } else {
        // A managed clone is fetched first: its default branch is otherwise
        // whatever the last session fetched, and a Dockerfile change that
        // just merged would not be built. Refused rather than built from a
        // branch that may be stale, which would look like a build of the
        // new one.
        crate::forge::refresh_for_build(&s.tools.broker, &repo, &s.node_id)
            .await
            .map_err(|error| {
                ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    format!(
                        "the managed clone could not be fetched, so nothing was built: {error}"
                    ),
                )
            })?;
    }
    // The node's tools image not built yet is built first, behind this
    // answer, by the build it starts: the recipe is keyed on it.
    let recipe =
        match repo_image::recipe(&s.cfg, &repo, &entry, &repo_image::RunAs::sandbox()).await {
            Ok(recipe) => Some(recipe),
            Err(_) if crate::tools_image::will_build(&s.cfg) => None,
            Err(error) => return Err(unprocessable(error).into()),
        };
    // A build of this recipe already running is the one this request gets
    // (`ensure_base` joins it), so the caller follows that build's record.
    let running = recipe
        .as_ref()
        .and_then(|recipe| repo_image::in_flight(s.store(), &repo, &recipe.hash));
    let since_ms = running.unwrap_or_else(crate::store::now_ms);
    let (backend, cfg, store) = (
        s.manager.backend().clone(),
        s.cfg.clone(),
        s.store().clone(),
    );
    let building = repo.clone();
    tokio::spawn(async move {
        repo_image::ensure_base(backend.as_ref(), &cfg, &store, &building, true).await;
    });
    Ok(Json(json!({
        "repo": repo,
        "since_ms": since_ms,
        "source_ref": recipe.as_ref().map_or("", |recipe| recipe.source_ref.as_str()),
        "source_commit": recipe.as_ref().map_or("", |recipe| recipe.source_commit.as_str()),
        "joined": running.is_some(),
        "cloned": uncloned.is_some(),
        "tools_first": recipe.is_none(),
    })))
}

/// Build the node's tools image (`[sandbox] build`) again now, and retry
/// steps that failed. It runs on after the response; the caller reads it
/// back from the list's `tools`.
async fn build_tools(
    s: &AppState,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    req.confirm(s, "Build the node's tools image ([sandbox] build)")
        .await?;
    let unprocessable = |message: String| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message);
    if crate::tools_image::layer(&s.cfg).is_none() {
        return Err(unprocessable(
            "[sandbox] build names no steps, so there is no tools image".into(),
        )
        .into());
    }
    let backend = s.manager.backend();
    if let Err(why) = backend.steps_builder() {
        return Err(unprocessable(format!(
            "[sandbox] build is set, but this node cannot make its tools image: {why}"
        ))
        .into());
    }
    if crate::sandbox_images::active_base().is_none() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "the stock sandbox base is not pinned yet, so nothing was built; the node pins it when its boundary converges".to_string(),
        )
        .into());
    }
    let since_ms = crate::store::now_ms();
    let (backend, cfg, store) = (backend.clone(), s.cfg.clone(), s.store().clone());
    tokio::spawn(async move {
        let _ = crate::tools_image::ensure(backend.as_ref(), &cfg, &store, true).await;
    });
    Ok(Json(json!({ "tools": true, "since_ms": since_ms })))
}

/// The repository a caller named: a checkout by its path, or a clone the node
/// manages by the end of its path (`owner/name`).
pub(super) fn repo_root(given: &str) -> Result<PathBuf, String> {
    let path = crate::config::expand_home(Path::new(given.trim()));
    if path.as_os_str().is_empty() {
        return Err("name the repository to build".into());
    }
    if path.is_absolute() {
        return match path.is_dir() {
            true => Ok(path),
            false => Err(format!("{} is not a directory", path.display())),
        };
    }
    let root = crate::forge::managed_root(&Config::state_dir());
    let want: Vec<_> = path.components().collect();
    let mut matches = crate::forge::managed_repos(&Config::state_dir())
        .into_iter()
        .map(|repo| root.join(&repo.host).join(&repo.owner).join(&repo.name))
        .filter(|clone| {
            let have: Vec<_> = clone.components().collect();
            have.len() >= want.len() && have[have.len() - want.len()..] == want[..]
        });
    match (matches.next(), matches.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err(format!(
            "no managed clone ends in {given}; name the repository by its forge identity \
             (host/owner/name) to clone it, or clone it from the repository picker"
        )),
        (Some(_), Some(_)) => Err(format!(
            "more than one managed clone ends in {given}; name its host too"
        )),
    }
}

/// A repository named by its forge identity, `host/owner/name`, with no
/// managed clone under `root`: the identity and where its clone goes. A bare
/// suffix names no forge to clone from, and is not one.
fn uncloned(root: &Path, given: &str) -> Option<(String, PathBuf)> {
    let identity = given.trim();
    let (host, owner, name) = crate::forge::identity_parts(identity).ok()?;
    let dest = crate::forge::clone_dest(root, host, owner, name).ok()?;
    (!dest.join(".git").exists()).then(|| (identity.to_string(), dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lending(path: &str, credentials: &[&str]) -> Repo {
        Repo {
            path: path.into(),
            prepare_credentials: credentials.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        }
    }

    /// Only lending a credential anew warms: adding one, or changing which,
    /// to an entry old or new. Saving the same ones, in any order, or taking
    /// them all away, does not.
    #[test]
    fn only_an_entry_newly_lent_a_credential_is_warmed_again() {
        let before = [
            lending("/src/same", &["nova", "npm"]),
            lending("/src/added", &[]),
            lending("/src/changed", &["nova"]),
            lending("/src/removed", &["nova"]),
        ];
        let after = [
            lending("/src/same", &["npm", "nova"]),
            lending("/src/added", &["nova"]),
            lending("/src/changed", &["npm"]),
            lending("/src/removed", &[]),
            lending("/src/new", &["nova"]),
            lending("/src/new-bare", &[]),
        ];
        let warmed: Vec<_> = newly_lent(&before, &after)
            .into_iter()
            .map(|entry| entry.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(warmed, ["/src/added", "/src/changed", "/src/new"]);
    }

    #[test]
    fn only_a_forge_identity_without_a_clone_is_cloned_for_a_build() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (identity, dest) = uncloned(root, " gitlab.com/group/sub/proj ").unwrap();
        assert_eq!(identity, "gitlab.com/group/sub/proj");
        assert_eq!(dest, root.join("gitlab.com/group/sub/proj"));
        assert!(uncloned(root, "group/proj").is_none());
        assert!(uncloned(root, "gitlab.com/proj").is_none());
        assert!(uncloned(root, "gitlab.com/../proj").is_none());
        std::fs::create_dir_all(dest.join(".git")).unwrap();
        assert!(uncloned(root, "gitlab.com/group/sub/proj").is_none());
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareBody {
    /// The entry's path, a forge identity (`github.com/owner/name`).
    repo: String,
    channel: String,
}

/// `POST /api/repos/share`: make a repository's entry the setup `channel`
/// owns, signed by the operator key and sent to every node of the channel,
/// which then runs the repository with it. The entry leaves `node.toml`. An
/// admin action, on a node that holds the operator key.
pub async fn share(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let body: ShareBody = req.json()?;
    let (repo, channel) = (body.repo.trim(), body.channel.trim());
    for text in [repo, channel] {
        if let Some(c) = super::config_api::hidden_char(text, &[]) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "{} holds U+{:04X}, a character a confirmation could not show",
                    super::config_prompt::quote(text),
                    c as u32
                ),
            )
            .into());
        }
    }
    req.confirm(
        &s,
        &format!(
            "Give the setup of {} to channel {}: every node that holds it runs the repository with it",
            super::config_prompt::quote(repo),
            super::config_prompt::quote(channel)
        ),
    )
    .await?;
    let record = crate::repo_records::share(&s.cfg, s.store(), repo, channel)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(Json(json!({
        "repo": record.repo,
        "channel": record.channel,
        "issued_ms": record.issued_ms,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveBody {
    repo: String,
    /// The node whose entry the channel keeps; left out, the channel's own
    /// record is kept.
    #[serde(default)]
    from: Option<String>,
    channel: String,
}

/// `POST /api/repos/waiting/resolve`: the operator's choice for a
/// repository whose nodes' entries disagree, or whose channel could not be
/// told: the setup kept is signed for `channel`, and the others are dropped.
/// An admin action, on a node that holds the operator key.
pub async fn resolve(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let body: ResolveBody = req.json()?;
    let (repo, channel) = (body.repo.trim(), body.channel.trim());
    let from = body
        .from
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty());
    for text in [repo, channel].into_iter().chain(from) {
        if let Some(c) = super::config_api::hidden_char(text, &[]) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "{} holds U+{:04X}, a character a confirmation could not show",
                    super::config_prompt::quote(text),
                    c as u32
                ),
            )
            .into());
        }
    }
    let whose = match from {
        Some(node) => format!(
            "the setup {} proposed or changed it to",
            super::config_prompt::quote(node)
        ),
        None => "the setup the channel holds".to_string(),
    };
    req.confirm(
        &s,
        &format!(
            "Keep {whose} for {} on channel {}",
            super::config_prompt::quote(repo),
            super::config_prompt::quote(channel)
        ),
    )
    .await?;
    let record = crate::repo_migration::resolve(&s.cfg, s.store(), repo, from, channel)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error))?;
    if let Some(mesh) = &s.mesh {
        mesh.send_signed_records();
    }
    Ok(Json(json!({
        "repo": record.repo,
        "channel": record.channel,
        "issued_ms": record.issued_ms,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclineBody {
    repo: String,
    /// The node whose change is declined.
    from: String,
}

/// `POST /api/repos/waiting/decline`: the operator declines a change a node
/// without the operator key made to a channel's setup, or an entry it
/// proposes from its `[[repo]]` table. Nothing is signed; it stops waiting
/// until that node sends a newer change or a different entry. An admin
/// action.
pub async fn decline(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let body: DeclineBody = req.json()?;
    let (repo, from) = (body.repo.trim(), body.from.trim());
    for text in [repo, from] {
        if let Some(c) = super::config_api::hidden_char(text, &[]) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "{} holds U+{:04X}, a character a confirmation could not show",
                    super::config_prompt::quote(text),
                    c as u32
                ),
            )
            .into());
        }
    }
    req.confirm(
        &s,
        &format!(
            "Decline the change {} made to {}",
            super::config_prompt::quote(from),
            super::config_prompt::quote(repo)
        ),
    )
    .await?;
    crate::repo_migration::decline(s.store(), repo, from)
        .map_err(|error| ApiError::new(StatusCode::NOT_FOUND, error))?;
    Ok(Json(
        json!({ "repo": repo, "from": from, "declined": true }),
    ))
}

/// `GET /api/channels/waiting`: each channel setting (a manifest item or a
/// channel-wide grant) whose nodes disagree, or that differs from the
/// channel's record, for the operator to choose
/// (`crate::channel_settings::waiting`). Kept where the operator key is.
/// `GET /api/records/waiting`: the channel records waiting for the
/// operator, for the home queue (#1655). Only a node that holds the operator
/// key can settle them, so only such a node lists them; any other answers
/// empty lists.
pub async fn records_waiting(State(s): State<AppState>) -> Json<Value> {
    Json(crate::notify::records_waiting(s.store()))
}

pub async fn settings_waiting(State(s): State<AppState>) -> Json<Value> {
    Json(json!({ "waiting": crate::channel_settings::waiting(s.store()) }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingResolveBody {
    channel: String,
    key: String,
    /// The node whose value the channel keeps; left out, the channel's own
    /// record is kept.
    #[serde(default)]
    from: Option<String>,
}

/// `POST /api/channels/waiting/resolve`: the operator's choice for a
/// waiting channel setting: the value kept is signed for the channel, and
/// every node's proposal for it is dropped. An admin action, on a node that
/// holds the operator key.
pub async fn settings_resolve(
    State(s): State<AppState>,
    req: AdminRequest,
) -> Result<Json<Value>, super::passkey::Refusal> {
    let body: SettingResolveBody = req.json()?;
    let (channel, key) = (body.channel.trim(), body.key.trim());
    let from = body
        .from
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty());
    for text in [channel, key].into_iter().chain(from) {
        if let Some(c) = super::config_api::hidden_char(text, &[]) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "{} holds U+{:04X}, a character a confirmation could not show",
                    super::config_prompt::quote(text),
                    c as u32
                ),
            )
            .into());
        }
    }
    let whose = match from {
        Some(node) => format!("the one {} holds", super::config_prompt::quote(node)),
        None => "the one the channel holds".to_string(),
    };
    req.confirm(
        &s,
        &format!(
            "Keep {whose} as {} on channel {}",
            super::config_prompt::quote(key),
            super::config_prompt::quote(channel)
        ),
    )
    .await?;
    let record = crate::channel_settings::resolve(s.store(), channel, key, from)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let issued_ms = record.as_ref().map(|r| r.issued_ms);
    if let Some(record) = record {
        s.cfg.recorded.send_settings(vec![record]);
        if let Some(mesh) = &s.mesh {
            mesh.send_settings();
        }
    }
    Ok(Json(json!({
        "channel": channel,
        "key": key,
        "issued_ms": issued_ms,
    })))
}
