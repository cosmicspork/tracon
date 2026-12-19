//! Establishing and verifying the harness boundary. A node that cannot prove
//! the boundary refuses to run harnesses; there is no advisory mode.
//!
//! The boundary has more than one implementation — rootless Podman on a
//! laptop, sandbox pods behind a NetworkPolicy on a cluster — and every one of
//! them answers the same five checks (`checks::CheckId`) and hands out the
//! same `Runner`. `Backend` is that seam; `backend_for` picks one from the
//! `[runtime.<name>]` table the node declares.

pub mod checks;
pub mod reconcile;
pub mod registry;

use std::sync::Arc;

use async_trait::async_trait;

pub use checks::{BoundaryReport, CheckId, CheckResult};

use crate::config::Config;
use crate::runner::{Mount, Runner};

#[derive(Debug, thiserror::Error)]
pub enum BoundaryError {
    #[error("podman: {0}")]
    Podman(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

/// One client's way out: proxy credentials that open exactly the hosts they
/// were issued for, for as long as this is held. A repository's dependency
/// preparation and a session each hold their own, so
/// none of them is ever served what another was granted. Dropping it revokes
/// the credentials.
pub struct EgressGrant {
    /// `http://host:port`, without credentials: what a browser is given.
    pub server: String,
    pub username: String,
    pub password: String,
    revoke: Option<Box<dyn FnOnce() + Send>>,
}

impl EgressGrant {
    pub fn new(
        server: String,
        username: String,
        password: String,
        revoke: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            server,
            username,
            password,
            revoke: Some(Box::new(revoke)),
        }
    }

    /// The proxy as a URL carrying its credentials, which is how every
    /// package manager and Git take one.
    pub fn url(&self) -> String {
        match self.server.split_once("://") {
            Some((scheme, rest)) => {
                format!("{scheme}://{}:{}@{rest}", self.username, self.password)
            }
            None => self.server.clone(),
        }
    }

    /// The proxy variables that send a container through this grant instead
    /// of the harness proxy. Both spellings: curl and Git read the lowercase
    /// names, and most package managers read either. Secret, because the URL
    /// carries the grant's password: whoever reads it is served the grant's
    /// hosts for as long as it is held.
    pub fn env(&self) -> crate::runner::SecretEnv {
        ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"]
            .into_iter()
            .map(|name| (name.to_string(), self.url()))
            .collect::<Vec<_>>()
            .into()
    }
}

impl Drop for EgressGrant {
    fn drop(&mut self) {
        if let Some(revoke) = self.revoke.take() {
            revoke();
        }
    }
}

/// What a build step is told when it asks for a host the repository's
/// entry does not name.
pub(crate) const BUILD_REFUSAL: &str =
    "not reachable from this repository's build steps; add it to its egress";

/// The proxy variables a build's steps are given, in both spellings: curl
/// reads only the lowercase ones, apt and most package managers either.
pub(crate) const BUILD_PROXY_VARS: [&str; 4] =
    ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"];

/// One build's listener on the node's loopback, serving a grant of the
/// node's egress proxy for exactly the build's hosts. Both go when it is
/// dropped, a build abandoned at its deadline included.
pub(crate) struct BuildEgress {
    task: tokio::task::JoinHandle<()>,
    grants: crate::gateway::proxy::Grants,
    token: String,
    /// The listener's port on the node's loopback.
    pub port: u16,
}

impl BuildEgress {
    pub(crate) async fn serve(
        grants: &crate::gateway::proxy::Grants,
        refusal: crate::gateway::proxy::Refusal,
        hosts: &[String],
    ) -> Result<Self, BuildFailure> {
        let unready = |error: std::io::Error| {
            BuildFailure::transient(format!("build egress listener: {error}"))
        };
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(unready)?;
        let port = listener.local_addr().map_err(unready)?.port();
        let token = grants
            .issue(crate::gateway::proxy::GrantSpec {
                client: "build".into(),
                hosts: hosts.to_vec(),
                refusal: BUILD_REFUSAL.into(),
                ..Default::default()
            })
            .map_err(|error| BuildFailure::transient(format!("build egress grant: {error}")))?;
        let granted = crate::gateway::proxy::Granted::refusing(grants.clone(), refusal);
        Ok(BuildEgress {
            task: tokio::spawn(crate::gateway::proxy::serve_granted(listener, granted)),
            grants: grants.clone(),
            token,
            port,
        })
    }

    /// The grant's proxy URL, as a step reaches it at loopback `port`.
    pub(crate) fn proxy(&self, port: u16) -> String {
        format!("http://build:{}@127.0.0.1:{port}", self.token)
    }
}

impl Drop for BuildEgress {
    fn drop(&mut self) {
        self.task.abort();
        self.grants.revoke(&self.token);
    }
}

/// A repository's `build` steps: run as root on `base`, each in turn,
/// reaching only `hosts`.
pub struct StepsBuild<'a> {
    /// The stock base, pinned by digest.
    pub base: &'a str,
    pub steps: &'a [String],
    pub hosts: &'a [String],
}

/// One image to build: a Containerfile and the directory it may copy from.
pub struct ImageBuild<'a> {
    /// `name:tag`. The built image is reported by digest, under `name`.
    pub tag: &'a str,
    pub containerfile: &'a std::path::Path,
    pub context: &'a std::path::Path,
    pub labels: &'a [(String, String)],
    pub timeout: std::time::Duration,
}

/// A build that produced an image, and the end of what it printed.
#[derive(Debug, Clone)]
pub struct BuiltImage {
    /// `name@sha256:…`: the reference a run pins, which a later build under
    /// the same tag cannot move.
    pub image: String,
    pub log_tail: String,
}

/// A build that produced none.
#[derive(Debug, Clone, Default)]
pub struct BuildFailure {
    pub error: String,
    pub log_tail: String,
    /// The builder could not build at all (a daemon that does not answer, a
    /// registry that refuses the credential, a builder configured wrong),
    /// rather than the recipe failing. Such a failure says nothing about the
    /// recipe, so it is not remembered against it: the next start tries
    /// again.
    pub transient: bool,
}

impl BuildFailure {
    /// A failure of the builder rather than of the recipe.
    pub fn transient(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            transient: true,
            ..Default::default()
        }
    }
}

/// Whether a builder holds an image, as far as it can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Absent,
    /// It could not be asked: a registry that did not answer. What is
    /// standing keeps being used, and nothing is rebuilt on its account.
    Unknown,
}

/// Where a runtime keeps the images the node makes there (built, or
/// snapshotted from a sandbox), as every repository image and snapshot asks
/// after them: whether one is still there, what a tag names now, removing
/// one superseded.
#[async_trait]
pub trait ImageStore: Send + Sync {
    /// Whether the runtime still holds this image. One it pruned has to be
    /// built again before anything can run in it.
    async fn exists(&self, image: &str) -> bool;
    /// `name@sha256:…` for an image the runtime holds under a tag: what the
    /// tag names right now, which a rebuild under the same tag changes.
    async fn identity(&self, image: &str) -> Option<String>;
    /// Drop an image nothing uses any more. Best effort: one a container
    /// still runs from stays.
    async fn remove(&self, image: &str);
    /// Where a build's context and Containerfile are staged. `None` is the
    /// system temporary directory; a builder whose host keeps that on small
    /// ephemeral storage (a pod's container filesystem) names one with room.
    fn scratch_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// `exists`, with a third answer for a store that may be unable to ask.
    async fn presence(&self, image: &str) -> Presence {
        match self.exists(image).await {
            true => Presence::Present,
            false => Presence::Absent,
        }
    }
    /// Why no image could be made here right now, asked before anything is
    /// staged or recorded. `None` for a runtime that is always there.
    async fn unavailable(&self) -> Option<String> {
        None
    }
    /// Whether a superseded image is kept for one more generation before it
    /// is removed. A registry's is, because a pod already scheduled on it may
    /// not have pulled it yet; a local store's need not be, because the
    /// runtime refuses to remove an image a container uses.
    fn retains_previous(&self) -> bool {
        false
    }
    /// The registry every image made here is pushed to, without a trailing
    /// slash; `None` for a store on the node's machine.
    fn registry(&self) -> Option<String> {
        None
    }
}

/// A runtime that can build an image from a Containerfile where the node's
/// runs will find it. A build reaches the network and runs the
/// Containerfile's commands outside the harness boundary, so only what the
/// operator named is ever built.
#[async_trait]
pub trait ImageBuilder: Send + Sync {
    async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure>;
    /// `build`, with the network its `RUN` steps get held to `hosts`,
    /// through a grant on the node's egress proxy, where this builder can
    /// hold it there (Podman's). One that cannot builds on its own network,
    /// as it builds a Dockerfile: a cluster's BuildKit.
    async fn build_with_egress(
        &self,
        build: ImageBuild<'_>,
        _hosts: &[String],
    ) -> Result<BuiltImage, BuildFailure> {
        self.build(build).await
    }
    /// Whether this builder builds a repository's `build` steps itself, from
    /// the Containerfile written from them. One that does not (Apple's,
    /// whose builder VM has a network nothing here can hold to a list)
    /// leaves them to run in a sandbox (`driver::build_steps`).
    fn builds_steps(&self) -> bool {
        true
    }
    /// A repository's `build` steps, as `build`'s Containerfile (written
    /// from them) has them, with their network held to the steps' hosts
    /// where the builder can.
    async fn build_steps(
        &self,
        build: ImageBuild<'_>,
        steps: &StepsBuild<'_>,
    ) -> Result<BuiltImage, BuildFailure> {
        self.build_with_egress(build, steps.hosts).await
    }
}

/// What makes a repository's `build` steps into its image on one runtime,
/// whichever way it does (`driver::build_steps`).
#[async_trait]
pub trait StepsBuilder: Send + Sync {
    async fn build_steps(
        &self,
        build: ImageBuild<'_>,
        steps: &StepsBuild<'_>,
    ) -> Result<BuiltImage, BuildFailure>;
}

/// The end of what a build printed, at most 8 KiB of it.
pub(crate) fn log_tail(bytes: &[u8]) -> String {
    const MAX: usize = 8192;
    let text = String::from_utf8_lossy(bytes);
    let start = text.len().saturating_sub(MAX);
    let start = (start..text.len())
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(text.len());
    text[start..].to_string()
}

/// Whether `image` can only be in this host's store: the name a local
/// runtime gives what it built or committed. One that is missing is not
/// anywhere, yet a runtime asks `https://localhost/v2/` for it unless told
/// not to pull.
pub(crate) fn local_only(image: &str) -> bool {
    image.starts_with("localhost/")
}

/// One harness's image as the runtime holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessImage {
    pub harness_id: String,
    pub image: String,
    pub state: &'static str,
}

/// One way of putting a harness behind a boundary the node can verify.
#[async_trait]
pub trait Backend: Send + Sync {
    /// `podman` or `kubernetes`; shown in logs and `/api/nodes`.
    fn kind(&self) -> &'static str;
    /// The runtime this backend runs sandboxes on, as it describes itself
    /// (`provider::described`): what shared code asks rather than deciding
    /// by its kind. `None` for a backend that is no sandbox runtime (a test
    /// double that runs on the host).
    fn describe(&self) -> Option<&'static crate::provider::described::Described>;
    /// How much room the runtime has for one more session (on a cluster, with
    /// one check's pod), for placement (`driver::kubernetes::room`): `None` where it has no
    /// such measure and counts sessions alone, `Err` with why where it could
    /// not be read.
    ///
    /// Only a cluster answers it. This node's own machine on Apple and
    /// Podman is bounded by counts, not measured (`provider::room`).
    ///
    /// `figure` is the repository's own (`[[repo]] memory`).
    async fn room(
        &self,
        _figure: Option<u64>,
    ) -> Option<Result<crate::provider::room::Fit, String>> {
        None
    }
    /// How much longer than a harness's usual start a session's sandbox may
    /// take here before it is given up: the time a cluster's autoscaler may
    /// take to add a node for it (`[runtime.kubernetes.pool]
    /// scale_up_grace_secs`). Nothing where sandboxes start on a machine that
    /// is already there.
    fn start_allowance(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
    /// `tracon setup`: make what the boundary needs exist. Idempotent.
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError>;
    /// What the node runs on its own (`reconcile`): `setup`, touching only
    /// what differs from what this binary and `node.toml` describe, so a
    /// gateway sessions are using is left running unless it has to change.
    /// `Ok(true)` when anything changed. Callers go through
    /// `reconcile::converge`, which keeps it from overlapping container
    /// starts and other setups.
    async fn converge(&self, _cfg: &Config) -> Result<bool, BoundaryError> {
        Ok(false)
    }
    /// A digest of what `converge` would build from: when it changes under a
    /// running node (a new pinned base, a bundle named elsewhere), the node converges
    /// again. `None` where nothing is built.
    fn definitions(&self, _cfg: &Config) -> Option<String> {
        None
    }
    /// The startup verification, against the same specification a session
    /// runs. `deep` adds the active egress probe from inside the boundary.
    async fn check_all(&self, cfg: &Config, deep: bool) -> BoundaryReport;
    /// A runner for the configured harness, carrying these mounts in addition
    /// to the boundary's own.
    fn runner(&self, extra_mounts: Vec<Mount>) -> Arc<dyn Runner>;
    /// A runner for a named harness: its image and its state layout. The
    /// configured harness is only the default; a session runs the one it
    /// names.
    fn runner_for(&self, harness_id: &str, extra_mounts: Vec<Mount>) -> Arc<dyn Runner>;
    /// A runner for a named harness in an image other than the stock base:
    /// the repository's, or its prepared snapshot, with the harness from the
    /// bundle. Everything else is the boundary's, exactly as `runner_for` has
    /// it. A runtime that cannot run one keeps the stock base.
    fn runner_in(
        &self,
        harness_id: &str,
        image: &str,
        extra_mounts: Vec<Mount>,
    ) -> Arc<dyn Runner> {
        let _ = image;
        self.runner_for(harness_id, extra_mounts)
    }
    /// Each supported harness's image and its state: `current`, `stale`,
    /// `missing`, or `unknown` where this runtime cannot say. For display;
    /// `check_all` is what refuses a node whose images are not usable.
    async fn harness_images(&self, _cfg: &Config) -> Vec<HarnessImage> {
        Vec::new()
    }
    /// Where this runtime keeps the images it makes for repositories, built
    /// or snapshotted. `None` for a runtime that only pulls: its
    /// repositories keep the images they are given.
    fn image_store(&self) -> Option<&dyn ImageStore> {
        None
    }
    /// What builds a repository's Dockerfile for this runtime.
    fn image_builder(&self) -> Option<&dyn ImageBuilder> {
        None
    }
    /// What makes a repository's `build` steps into its image here; `Err`
    /// says what the runtime lacks for them.
    fn steps_builder(&self) -> Result<&dyn StepsBuilder, String> {
        Err(format!("the {} runtime cannot build images", self.kind()))
    }
    /// The runtime's image store, which `tracon gc` sweeps. `None` where
    /// the node keeps none on its machine.
    fn images(&self) -> Option<&dyn crate::driver::Images> {
        None
    }
    /// What the runtime's image builder keeps between builds, which
    /// `tracon gc` lists.
    fn build_cache(&self) -> Option<&dyn crate::driver::BuildCache> {
        None
    }
    /// Sandboxes it keeps away from this machine (`driver::Leftovers`).
    fn leftovers(&self) -> Option<&dyn crate::driver::Leftovers> {
        None
    }
    /// Setting a waiting session's sandbox aside with everything in it, where
    /// the runtime can (`driver::PutAway`).
    fn put_away(&self) -> Option<&dyn crate::driver::PutAway> {
        None
    }
    /// What a repository's `prepare` runs in and is snapshotted from, on a
    /// runtime whose repositories start from prepared snapshots.
    fn preparer(&self) -> Option<crate::sandbox_images::Preparer> {
        None
    }
    /// Where a sandbox's trees are kept while it runs over the sandbox
    /// protocol: a session's workspace and its repository's service data.
    /// `None` for a runtime whose sandboxes mount them.
    fn sandbox_files_store(&self) -> Option<crate::runner::sandbox_files::FilesStore> {
        None
    }
    /// The node's store when it keeps `volume`, or is to keep a new one of
    /// this name, in the runtime's place: a run is sent its tree over the
    /// files channel and the runner locks it per send and per take-back.
    /// `None` for a volume the runtime holds and mounts.
    fn files_for(&self, _volume: &str) -> Option<crate::runner::sandbox_files::FilesStore> {
        None
    }
    /// Copy an explicitly staged directory into runtime-owned storage. The
    /// source is never mounted into a harness.
    async fn import_volume(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError>;
    /// As `import_volume`, for a tree a run will work in. A candidate's
    /// snapshot is read-only on the node — directories and files alike — and
    /// carries those modes into the volume, where a run that is root with no
    /// capabilities cannot override them: it could not create `target/` or
    /// `node_modules/`, or let a formatter fix a file. A backend whose import
    /// carries no write bits (`workspace::copy_tree` keeps only whether a file
    /// is executable) has nothing to do.
    async fn import_writable(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        self.import_volume(volume, source).await
    }
    /// Copy a runtime-owned directory into a node-owned staging path. Callers
    /// validate the snapshot before interpreting it as source or Git data.
    async fn export_volume(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError>;
    /// Copy a workspace out as Git sees it: its repository, and the tracked
    /// and untracked files its ignore rules leave in. What a build or an
    /// install put there — `target/`, `node_modules/` and their symlinks — is
    /// neither the candidate nor something the snapshot's limits could hold.
    /// A backend with no way to filter exports the whole volume.
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        self.export_volume(volume, destination).await
    }
    /// The name by which a harness reaches the node (the MCP endpoint and the
    /// deep probe's ping).
    fn harness_host(&self) -> String;
    /// The image every sandbox here runs whatever image the node names, and
    /// the source a session reports for it, where the runtime runs its own
    /// (`Driver::own_image`). `None` where a sandbox runs what it is given.
    fn own_image(&self) -> Option<(String, &'static str)> {
        None
    }
    /// The port the node itself serves the CONNECT allowlist proxy on, where
    /// a harness reaches it directly rather than through a tunnel.
    fn proxy_port(&self) -> Option<u16> {
        None
    }
    /// The grants this backend's containers present to the node's own proxy,
    /// which the node serves (`gateway::proxy::serve_granted`). `None` for a
    /// backend with no per-client egress.
    fn egress_grants(&self) -> Option<&crate::gateway::proxy::Grants> {
        None
    }
    /// Open a way out for one client, to exactly what `spec` names, until the
    /// returned grant is dropped. Each client is filtered by its own grant:
    /// there is no shared allow list to widen and nothing to wait for.
    /// `Err` when this backend has no per-client egress wired: the caller
    /// refuses to run rather than proceed on the harness's own
    /// (LLM-provider-only, and shared with every other session) egress path.
    fn egress_grant(
        &self,
        spec: crate::gateway::proxy::GrantSpec,
    ) -> Result<EgressGrant, BoundaryError> {
        let _ = spec;
        Err(no_egress(self.kind()))
    }
    /// What the node's own proxies will not dial, whatever a grant or the
    /// allowlist names (`gateway::proxy::Refusal`): the per-client egress
    /// proxy, and the allowlist proxy where the node serves it
    /// (`proxy_port`). This machine and its link unless a runtime says more.
    fn egress_refusal(&self) -> crate::gateway::proxy::Refusal {
        crate::gateway::proxy::Refusal::this_machine()
    }
    /// Remove harnesses left over from a previous run, by name.
    async fn reconcile(&self, names: &[String]);
    /// The runtime volumes this backend holds whose names begin with
    /// `tracon-`. A backend that keeps none has nothing to list.
    async fn list_volumes(&self) -> Result<Vec<VolumeInfo>, BoundaryError> {
        Ok(Vec::new())
    }
    /// Whether the runtime holds a volume of this name.
    async fn volume_exists(&self, volume: &str) -> bool {
        self.list_volumes()
            .await
            .is_ok_and(|volumes| volumes.iter().any(|held| held.name == volume))
    }
    /// Make `destination` a copy of `source`, inside the runtime: neither is
    /// read by the node, so what a build or an install left in one (symlinks,
    /// build output) is carried as it is. A source that does not exist leaves
    /// an empty destination.
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        let _ = destination;
        Err(BoundaryError::Other(format!(
            "the {} backend cannot copy runtime volume {source}",
            self.kind()
        )))
    }
    /// Whether a new session cache, or a candidate preparation's run cache,
    /// starts as a copy of the repository's base cache `base`. Podman's does,
    /// from the snapshot's cache when there is one
    /// (`sandbox_images::seed_for`); a runtime whose snapshot carries the
    /// cache inside it, or which holds no base cache, has nothing to copy, and
    /// its run cache starts empty, over the image's own `/cache`.
    async fn seeds_cache(&self, base: &str, from_snapshot: bool) -> bool {
        let _ = (base, from_snapshot);
        true
    }
    /// Remove a runtime volume. One that does not exist is already removed;
    /// one a running harness still mounts is refused, never forced.
    async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        Err(BoundaryError::Other(format!(
            "the {} backend cannot remove runtime volume {volume}",
            self.kind()
        )))
    }
    /// Remove the runtime's own copy of a volume the node keeps in its files
    /// store now ([`VolumeInfo::superseded`]), never the node's. One a
    /// running harness still mounts is refused, never forced.
    async fn remove_superseded_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        Err(BoundaryError::Other(format!(
            "the {} backend holds no runtime volume {volume} of its own",
            self.kind()
        )))
    }
    /// The containers copies into and out of runtime volumes made
    /// (`tracon-transfer-…`) that are still here: an older node's, since
    /// this one copies without them. A copy removed its own when it ended,
    /// so one listed outlived a node that stopped mid-copy, and holds its
    /// image and its volume as in use. A backend that never made one has
    /// none to list.
    async fn list_transfers(&self) -> Result<Vec<TransferInfo>, BoundaryError> {
        Ok(Vec::new())
    }
    /// Remove one of [`Backend::list_transfers`]' containers. One running
    /// is refused, never forced.
    async fn remove_transfer(&self, name: &str) -> Result<(), BoundaryError> {
        Err(BoundaryError::Other(format!(
            "the {} backend cannot remove container {name}",
            self.kind()
        )))
    }
}

fn no_egress(kind: &str) -> BoundaryError {
    BoundaryError::Other(format!("the {kind} backend has no per-client egress"))
}

/// What `converge` builds from where it pulls rather than builds (Apple,
/// Kubernetes): the release, the base it pins and the bundle.
pub(crate) fn release_definitions(cfg: &Config) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{:?}",
        env!("CARGO_PKG_VERSION"),
        cfg.sandbox.base_image_ref(),
        cfg.sandbox.bundle
    )
}

/// A transfer's container as its backend reports it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TransferInfo {
    pub name: String,
    pub running: bool,
    /// When the backend can say.
    pub created_ms: Option<i64>,
    /// The id of the image it was made from.
    pub image: String,
}

/// A runtime volume as its backend reports it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VolumeInfo {
    pub name: String,
    /// When the backend can say.
    pub created_ms: Option<i64>,
    /// The runtime's own copy of a tree the node now keeps under the same
    /// name in its files store, which is what everything reads: an older
    /// node's, left for `tracon gc --legacy`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub superseded: bool,
}

/// This node's volumes kept as directories under `root`, as the Kubernetes
/// and local backends store them. A staging copy mid-import is not a volume.
pub fn directory_volumes(root: &std::path::Path) -> Result<Vec<VolumeInfo>, BoundaryError> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut volumes = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !crate::gc::is_own(&name) || name.contains(".staging-") || !entry.path().is_dir() {
            continue;
        }
        let created_ms = entry
            .metadata()
            .and_then(|m| m.created().or_else(|_| m.modified()))
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        volumes.push(VolumeInfo {
            name,
            created_ms,
            superseded: false,
        });
    }
    volumes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(volumes)
}

/// Put the tree at `staged` in place of the volume at `dest`. A volume
/// already there is moved aside first, as `<volume>.staging-<id>-old`, and
/// removed only once the new tree is in place: a swap cut short leaves a
/// copy [`sweep_staging`] puts back, never no volume and nothing to restore.
pub fn swap_staged(staged: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(dest).is_err() {
        return std::fs::rename(staged, dest);
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let old = dest.with_file_name(format!(
        "{name}.staging-{}-old",
        uuid::Uuid::now_v7().simple()
    ));
    std::fs::rename(dest, &old)?;
    if let Err(error) = std::fs::rename(staged, dest) {
        let _ = std::fs::rename(&old, dest);
        return Err(error);
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// For a staging copy beside the volumes under a directory-backed root
/// (`<volume>.staging-<id>`, made by an import, a clone or a sync), the
/// volume it is for, and whether it is that volume's own copy moved aside to
/// be replaced (`<volume>.staging-<id>-old`). `None` for any other name.
pub fn staging_of(name: &str) -> Option<(&str, bool)> {
    let (volume, rest) = name.split_once(".staging-")?;
    if volume.is_empty() || rest.is_empty() || !crate::gc::is_own(volume) {
        return None;
    }
    Some((volume, rest.ends_with("-old")))
}

/// What [`sweep_staging`] did, by entry name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StagingSwept {
    pub removed: Vec<String>,
    /// Copies moved aside by a swap that never finished, put back as their
    /// volume.
    pub restored: Vec<String>,
}

/// At node start, before anything syncs: every staging copy under `root` is
/// left by work a restart ended, since none outlives the process that made
/// it, and goes. One a swap moved aside (`-old`) whose volume is missing is
/// the volume's only copy, and is put back instead.
pub fn sweep_staging(root: &std::path::Path) -> std::io::Result<StagingSwept> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StagingSwept::default())
        }
        Err(error) => return Err(error),
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| staging_of(name).is_some())
        .collect();
    // Newest first (the ids are UUIDv7): of two copies of a missing volume,
    // the later one is put back.
    names.sort_unstable_by(|a, b| b.cmp(a));
    let mut swept = StagingSwept::default();
    for name in names {
        let Some((volume, old)) = staging_of(&name) else {
            continue;
        };
        let path = root.join(&name);
        if tracon_sandbox::files::in_flight(&path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let volume_path = root.join(volume);
        if old && meta.is_dir() && std::fs::symlink_metadata(&volume_path).is_err() {
            match std::fs::rename(&path, &volume_path) {
                Ok(()) => swept.restored.push(name),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "could not put a volume's copy back")
                }
            }
            continue;
        }
        let removed = match meta.is_dir() {
            true => std::fs::remove_dir_all(&path),
            false => std::fs::remove_file(&path),
        };
        match removed {
            Ok(()) => swept.removed.push(name),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "could not remove a staging copy")
            }
        }
    }
    Ok(swept)
}

/// Remove a directory-backed volume; a missing one is already gone.
pub fn remove_directory_volume(root: &std::path::Path, volume: &str) -> Result<(), BoundaryError> {
    if volume.is_empty() || volume.contains('/') || volume.contains("..") {
        return Err(BoundaryError::Other(format!("not a volume name: {volume}")));
    }
    match std::fs::remove_dir_all(root.join(volume)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// A volume a running sandbox holds is its, not the node's copy: as a
/// runtime refuses to replace or remove a volume a container mounts.
pub(crate) fn refuse_live(volume: &str) -> Result<(), BoundaryError> {
    match crate::runner::sandbox_files::is_live(volume) {
        true => Err(BoundaryError::Other(format!(
            "volume {volume} is in use by a running sandbox"
        ))),
        false => Ok(()),
    }
}

/// Copy a staging tree into a volume the node keeps. A check's copy of an
/// immutable snapshot is the snapshot itself, sent straight into its
/// sandbox; nothing reads a check's changes back.
pub(crate) fn import_into_store(
    store: &crate::runner::sandbox_files::FilesStore,
    volume: &str,
    source: &std::path::Path,
) -> Result<(), BoundaryError> {
    use crate::runner::sandbox_files as files;
    refuse_live(volume)?;
    let done = match files::is_check(volume) {
        true => crate::workspace::validate_tree(source)
            .map_err(files::FilesError::from)
            .and_then(|()| store.alias(volume, source)),
        false => store.import(volume, source),
    };
    done.map_err(|e| BoundaryError::Other(format!("copy into {volume}: {e}")))
}

/// Export a volume the node keeps: from the sandbox holding it while one
/// runs, else the node's copy. Checked either way before anything reads it.
pub(crate) async fn export_from_store(
    store: &crate::runner::sandbox_files::FilesStore,
    volume: &str,
    destination: &std::path::Path,
    checkout: bool,
) -> Result<(), BoundaryError> {
    let failed = |e: crate::runner::sandbox_files::FilesError| {
        BoundaryError::Other(format!("copy out of {volume}: {e}"))
    };
    match crate::runner::sandbox_files::export_live(volume, destination, checkout).await {
        Some(exported) => exported.map(|_| ()).map_err(failed)?,
        None => {
            let store = store.clone();
            let (volume, destination) = (volume.to_string(), destination.to_path_buf());
            tokio::task::spawn_blocking(move || store.export(&volume, &destination, checkout))
                .await
                .map_err(|e| BoundaryError::Other(e.to_string()))?
                .map_err(failed)?
        }
    }
    crate::workspace::validate_tree(destination).map_err(|e| BoundaryError::Other(e.to_string()))
}

fn check_volume_names(names: &[&str]) -> Result<(), BoundaryError> {
    for volume in names {
        if volume.is_empty() || volume.contains('/') || volume.contains("..") {
            return Err(BoundaryError::Other(format!("not a volume name: {volume}")));
        }
    }
    Ok(())
}

/// Copy one directory-backed volume to another, as the runtime's own copy
/// would: everything, symlinks as symlinks. Nothing here is validated, because
/// nothing here is read — the node interprets a volume only through an export.
pub fn clone_directory_volume(
    root: &std::path::Path,
    source: &str,
    destination: &str,
) -> Result<(), BoundaryError> {
    check_volume_names(&[source, destination])?;
    fn copy(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let target = to.join(entry.file_name());
            if kind.is_dir() {
                copy(&entry.path(), &target)?;
            } else if kind.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(std::fs::read_link(entry.path())?, &target)?;
            } else {
                std::fs::copy(entry.path(), &target)?;
            }
        }
        Ok(())
    }
    let (from, to) = (root.join(source), root.join(destination));
    if to.exists() {
        std::fs::remove_dir_all(&to)?;
    }
    match from.is_dir() {
        true => Ok(copy(&from, &to)?),
        false => Ok(std::fs::create_dir_all(&to)?),
    }
}

/// `clone_directory_volume` through the system `cp`, which keeps modes,
/// links and times in one pass and shares extents where the filesystem can
/// (`--reflink=auto`): a run's dependency cache and each check's tree are
/// clones, of tens of thousands of files. The flags are the ones Podman's
/// clone uses (`CLONE_TREE`), `-a` without extended attributes and security
/// labels, which GNU coreutils and busybox both take. A `cp` that is missing
/// or refuses them leaves the copy to the node itself.
pub async fn clone_directory_volume_with(
    cp: &str,
    root: &std::path::Path,
    source: &str,
    destination: &str,
) -> Result<(), BoundaryError> {
    check_volume_names(&[source, destination])?;
    let (from, to) = (root.join(source), root.join(destination));
    if !from.is_dir() {
        return clone_directory_volume(root, source, destination);
    }
    if to.exists() {
        std::fs::remove_dir_all(&to)?;
    }
    std::fs::create_dir_all(&to)?;
    let copied = tokio::process::Command::new(cp)
        .args(["-dRp", "--reflink=auto", "--"])
        .arg(from.join("."))
        .arg(&to)
        .output()
        .await;
    match copied {
        Ok(out) if out.status.success() => return Ok(()),
        Ok(out) => tracing::warn!(
            source,
            destination,
            stderr = %String::from_utf8_lossy(&out.stderr).trim(),
            "cp could not clone the volume; copying it in process"
        ),
        Err(error) => tracing::warn!(
            source,
            destination,
            %error,
            "cp is unavailable; copying the volume in process"
        ),
    }
    clone_directory_volume(root, source, destination)
}

/// The backend of the first runtime in the order `cfg` gives
/// ([`Backends::primary`]), or one that runs nothing on a node that declares
/// none.
pub async fn backend_for(cfg: &Arc<Config>) -> Arc<dyn Backend> {
    backends_for(cfg).primary().clone()
}

/// A backend for each runtime `cfg` declares, each its driver from the
/// registry. They share what the node lends every driver (one set of egress
/// grants, which one listener serves), so a grant issued for a sandbox on
/// any of them is honoured.
pub fn backends_for(cfg: &Arc<Config>) -> Backends {
    let ctx = crate::driver::Ctx::default();
    let list = cfg
        .runtime
        .all()
        .iter()
        .map(|runtime| {
            let driver = (runtime.def.build)(cfg, &ctx);
            Arc::new(crate::driver::Boundary::new(cfg, driver, &ctx)) as Arc<dyn Backend>
        })
        .collect();
    Backends::new(list, Some(cfg.clone()))
}

/// The node's runtimes, one backend each, and which one a thing runs on.
/// A backend is named by its `kind`, which is its driver's name and its
/// table's (`[runtime.podman]`). Everything tied to a session, a snapshot or
/// an image runs on the runtime it was made on ([`Backends::of`]); what is
/// tied to none runs on the first in the node's order ([`Backends::primary`]);
/// and what looks after every runtime (checks, setup, sweeps) goes through
/// each ([`Backends::in_order`]).
#[derive(Clone)]
pub struct Backends {
    /// In the order the node declares them.
    list: Vec<Arc<dyn Backend>>,
    /// What a node with no runtime answers with.
    none: Arc<dyn Backend>,
    /// Where the node's `[placement] order` is read, as it is now.
    cfg: Option<Arc<Config>>,
}

impl Backends {
    /// `list`, in the order the node declares them; `cfg` gives the order
    /// they are tried in, read live.
    pub fn new(list: Vec<Arc<dyn Backend>>, cfg: Option<Arc<Config>>) -> Self {
        Self {
            list,
            none: Arc::new(crate::driver::boundary::NoRuntime),
            cfg,
        }
    }

    /// A node with this one backend.
    pub fn one(backend: Arc<dyn Backend>) -> Self {
        Self::new(vec![backend], None)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// More than one runtime: only then is there a choice among them.
    pub fn several(&self) -> bool {
        self.list.len() > 1
    }

    /// Each runtime's name, in the order the node declares them.
    pub fn names(&self) -> Vec<String> {
        self.list.iter().map(|b| b.kind().to_string()).collect()
    }

    /// The backends in `order` (names), each once; one `order` leaves out
    /// follows in the order the node declares them.
    pub fn ordered_by(&self, order: &[String]) -> Vec<&Arc<dyn Backend>> {
        let mut out: Vec<&Arc<dyn Backend>> =
            order
                .iter()
                .filter_map(|name| self.on(name))
                .fold(Vec::new(), |mut out, backend| {
                    if !out.iter().any(|seen| Arc::ptr_eq(seen, backend)) {
                        out.push(backend);
                    }
                    out
                });
        for backend in &self.list {
            if !out.iter().any(|seen| Arc::ptr_eq(seen, backend)) {
                out.push(backend);
            }
        }
        out
    }

    /// The backends in the node's order: `[placement] order` as it is now,
    /// else the order the tables are declared in.
    pub fn in_order(&self) -> Vec<&Arc<dyn Backend>> {
        match &self.cfg {
            Some(cfg) => self.ordered_by(&cfg.live().placement.order),
            None => self.list.iter().collect(),
        }
    }

    /// The first runtime in the node's order: what runs whatever is tied to
    /// no session, snapshot or image of another runtime. One that runs
    /// nothing on a node with none.
    pub fn primary(&self) -> &Arc<dyn Backend> {
        self.in_order().first().copied().unwrap_or(&self.none)
    }

    /// Each backend in the node's order, as [`Backend`]s: what looks after
    /// every runtime goes through these.
    pub fn each(&self) -> Vec<&dyn Backend> {
        self.in_order()
            .into_iter()
            .map(|backend| backend.as_ref())
            .collect()
    }

    /// The runtime called `name`, if the node runs it.
    pub fn on(&self, name: &str) -> Option<&Arc<dyn Backend>> {
        self.list.iter().find(|backend| backend.kind() == name)
    }

    /// The runtime something recorded as running on `runs_on` (a session's,
    /// a snapshot's) is on, or the primary where it names none this node
    /// runs.
    pub fn of(&self, runs_on: Option<&str>) -> &Arc<dyn Backend> {
        runs_on
            .and_then(|name| self.on(name))
            .unwrap_or_else(|| self.primary())
    }

    /// The runtime that holds `volume`, asked of each in the node's order;
    /// the primary where none does (or there is only one to ask).
    pub async fn holding(&self, volume: &str) -> &Arc<dyn Backend> {
        if self.several() {
            for backend in self.in_order() {
                if backend.volume_exists(volume).await {
                    return backend;
                }
            }
        }
        self.primary()
    }

    /// Make sure `to` holds `volume`: where another runtime holds it and
    /// `to` does not, it is copied across through the node. A volume no
    /// runtime holds is left for `to` to make.
    pub async fn bring(&self, volume: &str, to: &Arc<dyn Backend>) -> Result<(), BoundaryError> {
        if !self.several() || to.volume_exists(volume).await {
            return Ok(());
        }
        for from in self.in_order() {
            if Arc::ptr_eq(from, to) || !from.volume_exists(volume).await {
                continue;
            }
            let stage = tempfile::tempdir()?;
            let tree = stage.path().join("tree");
            from.export_volume(volume, &tree).await?;
            to.import_writable(volume, &tree).await?;
            tracing::info!(
                volume,
                from = from.kind(),
                to = to.kind(),
                "carried a volume to the runtime that runs it now"
            );
            return Ok(());
        }
        Ok(())
    }

    /// What the node's own proxies refuse for every runtime's sandboxes:
    /// what any of them would refuse.
    pub fn egress_refusal(&self) -> crate::gateway::proxy::Refusal {
        self.list
            .iter()
            .map(|backend| backend.egress_refusal())
            .reduce(crate::gateway::proxy::Refusal::union)
            .unwrap_or_else(|| self.none.egress_refusal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At start every staging copy left beside the volumes goes, but a
    /// volume's own copy that a swap cut short moved aside is put back when
    /// the volume is missing; another node's names are left alone.
    #[test]
    fn a_start_sweeps_staging_and_puts_back_a_volume_cut_short() {
        let root = tempfile::tempdir().unwrap();
        let a = crate::config::resource_name("workspace-a");
        let b = crate::config::resource_name("workspace-b");
        let make = |name: &str, file: &str| {
            std::fs::create_dir_all(root.path().join(name)).unwrap();
            std::fs::write(root.path().join(name).join(file), name).unwrap();
        };
        make(&a, "live");
        make(&format!("{a}.staging-x"), "partial");
        make(&format!("{a}.staging-y-old"), "replaced");
        make(&format!("{b}.staging-x-old"), "only");
        make("another-volume.staging-x", "theirs");

        let swept = sweep_staging(root.path()).unwrap();
        assert_eq!(swept.restored, vec![format!("{b}.staging-x-old")]);
        let mut removed = swept.removed.clone();
        removed.sort();
        assert_eq!(
            removed,
            vec![format!("{a}.staging-x"), format!("{a}.staging-y-old")]
        );
        let mut left: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let mut want = vec![a.clone(), b.clone(), "another-volume.staging-x".to_string()];
        want.sort();
        assert_eq!(left, want);
        assert!(root.path().join(&a).join("live").exists());
        assert!(root.path().join(&b).join("only").exists());
        assert_eq!(sweep_staging(root.path()).unwrap(), StagingSwept::default());
    }

    /// A swap moves the old volume aside and puts the staged tree in its
    /// place, leaving neither copy behind.
    #[test]
    fn a_staged_tree_replaces_its_volume() {
        let root = tempfile::tempdir().unwrap();
        let volume = root
            .path()
            .join(crate::config::resource_name("workspace-a"));
        let staged = root.path().join("staged");
        std::fs::create_dir_all(&volume).unwrap();
        std::fs::write(volume.join("old"), "").unwrap();
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("new"), "").unwrap();
        swap_staged(&staged, &volume).unwrap();
        assert!(volume.join("new").exists() && !volume.join("old").exists());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    /// A prepared tree is copied as the runtime would copy it: what an install
    /// left behind — a `.bin` of symlinks — arrives as it was, where the
    /// node's own imports and exports would refuse it.
    #[cfg(unix)]
    #[test]
    fn a_directory_volume_is_cloned_with_its_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("tracon-prep-a/node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(root.path().join("tracon-prep-a/a.txt"), "one").unwrap();
        std::os::unix::fs::symlink("../acorn/bin/acorn", bin.join("acorn")).unwrap();
        std::fs::create_dir_all(root.path().join("tracon-check-b")).unwrap();
        std::fs::write(root.path().join("tracon-check-b/stale"), "x").unwrap();

        clone_directory_volume(root.path(), "tracon-prep-a", "tracon-check-b").unwrap();
        let copy = root.path().join("tracon-check-b");
        assert_eq!(std::fs::read_to_string(copy.join("a.txt")).unwrap(), "one");
        assert_eq!(
            std::fs::read_link(copy.join("node_modules/.bin/acorn")).unwrap(),
            std::path::Path::new("../acorn/bin/acorn")
        );
        assert!(!copy.join("stale").exists());

        // A source that does not exist is an empty volume to copy.
        clone_directory_volume(root.path(), "tracon-cache-base-none", "tracon-prep-cache-c")
            .unwrap();
        assert!(root.path().join("tracon-prep-cache-c").is_dir());
        assert!(clone_directory_volume(root.path(), "../etc", "tracon-x").is_err());
    }

    /// The system `cp` and the in-process copy it falls back to make the same
    /// clone: executable bits and links kept, a stale destination replaced.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_clone_keeps_modes_and_links_with_or_without_cp() {
        use std::os::unix::fs::PermissionsExt;

        for cp in ["cp", "/nonexistent/tracon-cp"] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("tracon-prep-a");
            std::fs::create_dir_all(source.join("node_modules/.bin")).unwrap();
            std::fs::write(source.join("run.sh"), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(
                source.join("run.sh"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
            std::os::unix::fs::symlink(
                "../acorn/bin/acorn",
                source.join("node_modules/.bin/acorn"),
            )
            .unwrap();
            std::fs::create_dir_all(root.path().join("tracon-check-b")).unwrap();
            std::fs::write(root.path().join("tracon-check-b/stale"), "x").unwrap();

            clone_directory_volume_with(cp, root.path(), "tracon-prep-a", "tracon-check-b")
                .await
                .unwrap();
            let copy = root.path().join("tracon-check-b");
            let mode = std::fs::metadata(copy.join("run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755, "{cp}");
            assert_eq!(
                std::fs::read_link(copy.join("node_modules/.bin/acorn")).unwrap(),
                std::path::Path::new("../acorn/bin/acorn"),
                "{cp}"
            );
            assert!(!copy.join("stale").exists(), "{cp}");
            assert!(
                !copy.join("tracon-prep-a").exists(),
                "{cp} nested the source"
            );

            clone_directory_volume_with(cp, root.path(), "tracon-none", "tracon-empty")
                .await
                .unwrap();
            assert!(root.path().join("tracon-empty").is_dir());
            assert!(
                clone_directory_volume_with(cp, root.path(), "../etc", "tracon-x")
                    .await
                    .is_err()
            );
        }
    }

    /// #1581: Apple's and Podman's machines are not measured, so placement
    /// reads no room from them, however `reserve_memory` is set.
    #[tokio::test]
    async fn a_machines_backend_reads_no_room() {
        for table in ["apple", "podman"] {
            let text = format!("[runtime.{table}]\nreserve_memory = \"1000G\"\n");
            let cfg =
                Arc::new(Config::from_toml(&text, std::path::Path::new("node.toml")).unwrap());
            let backend = backend_for(&cfg).await;
            assert!(backend.room(Some(2 << 30)).await.is_none(), "{table}");
        }
    }
}
