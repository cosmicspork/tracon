//! Kubernetes: the node is an unprivileged pod that runs every harness,
//! check and preparation in a sandbox pod of its own over the sandbox
//! protocol (`sandbox`). One NetworkPolicy makes the node pod's sandbox port
//! a sandbox's only route, and everything else it reaches (the MCP and model
//! gateway, the allowlist proxy, the per-client egress proxy) is a tunnel
//! over that one connection. Everything the node needs to exist (the claim,
//! the policies, its own labels and RBAC) is the deployment's, in
//! `deploy/kubernetes/base`, and is verified rather than created here.
//!
//! There are no harness images: every sandbox runs the stock base, or a
//! repository's image built on it from its `build` steps, with the harness
//! from the bundle. The node pins the base by the manifest its registry
//! holds for this machine's architecture when it converges (nothing is
//! pulled here: a pod's kubelet pulls the digest), and with
//! `[runtime.kubernetes.builder]` it builds the steps and each repository's
//! prepared snapshot on the cluster's BuildKit.
//!
//! - `sandbox`: making, reaching, reading back and removing one sandbox pod,
//!   and snapshotting it with the builder.
//! - `pod`: what every sandbox pod is made of besides its own rendering.
//! - `room`: how much room the cluster has for one more session.
//! - `checks`: the startup checks.
//! - `build`: a repository's image on the cluster's BuildKit.

pub mod build;
pub mod checks;
pub mod pod;
pub mod room;
pub mod sandbox;
pub mod table;

pub use sandbox::*;

use std::ops::Deref;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use rust_embed::Embed;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{
    BoundaryError, BoundaryReport, BuildCache, CreateSpec, Ctx, Def, Described, Driver,
    ImageBuilder, ImageRef, ImageStore, Observed, VolumeInfo, Volumes,
};
use crate::config::Config;
use crate::gateway::proxy::{Grants, Refusal};
use crate::provider::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use crate::provider::described::{size, Facts, Figures, Fitting, Keys, Words};
use crate::provider::{Capacity, Handle, ProviderError, ProviderKind, SnapshotId, Status};
use crate::runner::protocol::ImageIdentity as _;
use crate::runner::sandbox_files::FilesStore;
use pod::{DigestIdentity, KubeSpec, PodEnv};
use room::Fit;

/// Kubernetes, as the registry knows it.
pub const DEF: Def = Def {
    name: "kubernetes",
    described: &DESCRIBED,
    build,
    table: &table::TABLE,
};

fn build(cfg: &Arc<Config>, ctx: &Ctx) -> Arc<dyn Driver> {
    Arc::new(KubernetesDriver::from_config(cfg, ctx))
}

/// Kubernetes as it describes itself (`provider::described`). What the
/// checks establish: a pod with no privileges, no resolver and one route,
/// to the node pod's sandbox port.
pub static DESCRIBED: Described = Described::new(
    ProviderKind::Kubernetes,
    Capabilities {
        tier: Tier::Container,
        route: Route::NodeOnly,
        dns: Dns::None,
        privilege: Privilege::Unprivileged,
        runtime_socket: RuntimeSocket::Absent,
        image_identity: ImageIdentityKind::Exact,
    },
    Words {
        title: "Kubernetes pod",
        about: "The node's cluster: each sandbox a pod of its own, with no privileges.",
        noun: "Kubernetes runtime",
    },
    Keys {
        memory: "runtime.kubernetes.memory",
        check_memory: "runtime.kubernetes.resources.command.memory_limit",
        cpu: "runtime.kubernetes.cpu",
    },
    Some(
        "run `tracon check-boundary --deep` at the node for detail: the cluster, the node's \
         service account and its sandbox pool are what this check reads; then Set up again \
         under Settings › Nodes",
    ),
    Facts {
        no_network: false,
        local_browser: false,
        always_on: true,
        state_in_runtime_volumes: false,
        units: &[],
        billed: false,
    },
    figures,
);

/// `[runtime.kubernetes]`: the session pod's and the check pod's specs
/// (`limits::apply` writes `memory`, `cpu` and `disk` into the session
/// pod's). The cluster says when it has no room, so checks are not counted.
fn figures(cfg: &crate::config::Config) -> Figures {
    let resources = &table::settings(cfg).resources;
    let session = resources.session();
    let command = resources.command();
    let millis = room::millis(&session.cpu_request);
    Figures {
        max_sessions: cfg.runtime.common_of("kubernetes").max_sessions,
        max_checks: None,
        memory: size(&session.memory_limit),
        check_memory: size(&command.memory_limit),
        fitting: Fitting::Capped,
        cpu: (millis > 0).then_some(millis as f64 / 1000.0),
        disk_bytes: session
            .disk_limit
            .as_deref()
            .map(room::bytes)
            .filter(|bytes| *bytes > 0),
        check_sizing: Some(format!(
            " A check pod requests {} of memory and may use up to {} \
             ([runtime.kubernetes.resources.command]), so its machine needs about that much \
             free beside everything else it runs.",
            command.memory_request, command.memory_limit
        )),
    }
}

/// The manifests a node of this kind expects around it, printed by
/// `tracon setup` for the operator (or the Coder template) to apply.
#[derive(Embed)]
#[folder = "$TRACON_ASSETS/deploy/kubernetes/base"]
pub struct Manifests;

/// The pod-hosted runtime. Cheap to clone: every clone shares the client,
/// the pods it makes and the room it last read.
#[derive(Clone)]
pub struct KubernetesDriver(Arc<State>);

pub struct State {
    cfg: Arc<Config>,
    /// Resolved once; a node that cannot learn its own pod facts is not a pod.
    env: Result<PodEnv, String>,
    client: tokio::sync::OnceCell<Result<kube::Client, String>>,
    /// The node's sandbox pods, once its client is: every harness's, since a
    /// pod is laid out for the harness it is made for.
    pods: OnceLock<Pods>,
    /// `[runtime.kubernetes.builder]`, or why it is not a builder. `None`
    /// where none is configured.
    builder: Option<Result<Arc<build::BuildKitBuilder>, build::Unusable>>,
    /// What the egress proxy never dials here; an error for an
    /// `internal_cidrs` entry that is not an address block, which turns
    /// per-client egress off and fails the runtime check.
    refusal: Result<Refusal, String>,
    /// The last read of the cluster's room for a session, and when: a burst
    /// of starts reads it once (`ROOM_FRESH`).
    room: tokio::sync::Mutex<Option<(std::time::Instant, Result<Fit, String>)>>,
}

impl Deref for KubernetesDriver {
    type Target = State;

    fn deref(&self) -> &State {
        &self.0
    }
}

/// How long a read of the cluster's room stands for the starts after it.
const ROOM_FRESH: std::time::Duration = std::time::Duration::from_secs(3);

/// The builder `[runtime.kubernetes.builder]` configures, if any, staging on
/// the state volume. Its build steps reach the node's egress proxy, served
/// from `grants`, at the node pod's address when it is known.
fn builder_for(
    cfg: &Config,
    env: Option<&PodEnv>,
    grants: &Grants,
    refused: Option<&str>,
) -> Option<Result<Arc<build::BuildKitBuilder>, build::Unusable>> {
    let settings = table::settings(cfg).builder.as_ref()?;
    let scratch = table::settings(cfg).state_mount.join(build::SCRATCH);
    Some(
        build::BuildKitBuilder::new(settings, scratch)
            .map(|builder| {
                let builder = match env.map(|env| egress_address(&env.pod_ip, cfg)) {
                    Some(proxy) => builder.with_steps_egress(build::StepsEgress {
                        grants: grants.clone(),
                        proxy,
                        refused: refused.map(str::to_string),
                    }),
                    None => builder,
                };
                Arc::new(builder)
            })
            .map_err(|why| {
                build::Unusable(format!(
                    "[runtime.kubernetes.builder] is not usable ({why})"
                ))
            }),
    )
}

/// The node's per-client egress listener as a pod reaches it: the node pod's
/// address, the egress port.
fn egress_address(pod_ip: &str, cfg: &Config) -> String {
    let port = cfg.gateway.egress_port;
    match pod_ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(_)) => format!("[{pod_ip}]:{port}"),
        _ => format!("{pod_ip}:{port}"),
    }
}

impl KubernetesDriver {
    /// The driver a node configured for it runs with, inside its pod.
    pub fn from_config(cfg: &Arc<Config>, ctx: &Ctx) -> Self {
        Self::built(
            cfg,
            ctx,
            PodEnv::detect(cfg),
            tokio::sync::OnceCell::new(),
            OnceLock::new(),
        )
    }

    /// A driver whose sandboxes are `pods`', for a node outside a cluster
    /// (a test against a fake API).
    pub fn with_pods(cfg: &Arc<Config>, pods: Pods) -> Self {
        let env = Ok(pods.options().spec.env.clone());
        let client = tokio::sync::OnceCell::new_with(Some(Ok(pods.client())));
        Self::built(cfg, &Ctx::default(), env, client, OnceLock::from(pods))
    }

    fn built(
        cfg: &Arc<Config>,
        ctx: &Ctx,
        env: Result<PodEnv, String>,
        client: tokio::sync::OnceCell<Result<kube::Client, String>>,
        pods: OnceLock<Pods>,
    ) -> Self {
        let refusal = Refusal::cluster(&table::settings(cfg).internal_cidrs)
            .map_err(|error| format!("[runtime.kubernetes] internal_cidrs: {error}"));
        let builder = builder_for(
            cfg,
            env.as_ref().ok(),
            &ctx.grants,
            refusal.as_ref().err().map(String::as_str),
        );
        Self(Arc::new(State {
            cfg: cfg.clone(),
            env,
            client,
            pods,
            refusal,
            builder,
            room: tokio::sync::Mutex::new(None),
        }))
    }

    /// What the builder check found, in the words the `runtime` check
    /// carries. Never a failure: a node without a working builder still runs
    /// everything but a repository's `dockerfile`, which says why it is not
    /// built.
    pub async fn builder_status(&self) -> String {
        match &self.builder {
            None => "builder: not configured ([runtime.kubernetes.builder]), so a repository's \
                     dockerfile is not built here"
                .to_string(),
            Some(Err(build::Unusable(why))) => format!("builder: {}", build::unusable(why)),
            Some(Ok(builder)) => match builder.check().await {
                Ok(said) => format!("builder: {said}"),
                Err(why) => format!("builder: {}", build::unusable(&why)),
            },
        }
    }

    /// The bundle fetched or checked, and the stock base pinned by the manifest its registry holds for this
    /// machine's architecture, which is every sandbox's: affinity keeps them
    /// on the node pod's machine, and a pool's pods select that
    /// architecture (a pool of another is refused by the `runtime` check). Nothing is pulled here; a pod's
    /// kubelet pulls the pinned digest. The release's browser bundle too,
    /// where a `[[service]]` names it: a session's pod copies it in from the
    /// node.
    /// `Ok(true)` when a bundle was fetched or the pin moved.
    pub async fn converge_images(&self) -> Result<bool, String> {
        let fetched = match crate::bundle::ensure(&self.cfg).await {
            Ok(Some(crate::bundle::Ensured::Fetched(path))) => {
                tracing::info!(bundle = %path.display(), "fetched the harness bundle for this release");
                true
            }
            Ok(_) => false,
            Err(error) => return Err(format!("harness bundle: {error}")),
        };
        // Sessions want the browser, and a peer's request waits on it:
        // fetched whether or not the pin succeeds.
        let browser = crate::service_bundle::converge(&self.cfg).await;
        let configured = self.cfg.sandbox.base_image_ref();
        // The builder's credential for a base kept in its registry; a base
        // anywhere else (the release's, on GHCR) is public and read without.
        let docker_config = table::settings(&self.cfg)
            .builder
            .as_ref()
            .and_then(|builder| {
                let host = builder
                    .registry
                    .trim()
                    .split('/')
                    .next()
                    .unwrap_or_default();
                (!host.is_empty() && configured.starts_with(&format!("{host}/")))
                    .then(|| builder.docker_config.clone())
            });
        let registry = crate::boundary::registry::Registry::new(docker_config);
        let arch = crate::boundary::registry::host_architecture();
        let pinned = crate::sandbox_images::resolve_base(&registry, &configured, arch)
            .await
            .map_err(|error| format!("pin the sandbox base {configured}: {error}"))?
            .ok_or_else(|| {
                format!(
                    "the sandbox base {configured} is only in a local image store, which no pod \
                     pulls from: set [sandbox] base_image to an image in a registry"
                )
            })?;
        let moved = crate::sandbox_images::active_base().as_deref() != Some(pinned.as_str());
        if moved {
            tracing::info!(image = %pinned, "pinned the sandbox base for linux/{arch}");
        }
        crate::sandbox_images::pin(&configured, &pinned);
        Ok(fetched || moved || browser?)
    }

    /// The `internal_cidrs` entry that is not an address block, if one is.
    pub fn refusal_error(&self) -> Option<&str> {
        self.refusal.as_ref().err().map(String::as_str)
    }

    /// Why no grant can be issued, naming what to change; `None` when one
    /// can. A sandbox reaches the egress proxy through its tunnel, and the
    /// grant's credentials travel over the protocol: neither a policy port
    /// nor a Secret is involved.
    pub fn egress_unavailable(&self) -> Option<String> {
        self.refusal
            .as_ref()
            .err()
            .map(|error| format!("per-client egress is off on this node: {error}"))
    }

    pub async fn client(&self) -> Result<kube::Client, String> {
        self.client
            .get_or_init(|| async {
                let config =
                    kube::Config::incluster().map_err(|e| format!("in-cluster config: {e}"))?;
                kube::Client::try_from(config).map_err(|e| format!("client: {e}"))
            })
            .await
            .clone()
    }

    pub fn spec(&self) -> Result<KubeSpec, String> {
        self.spec_for(&self.cfg.harness.id)
    }

    pub fn spec_for(&self, harness_id: &str) -> Result<KubeSpec, String> {
        Ok(KubeSpec::for_harness(
            &self.cfg,
            harness_id,
            self.env.clone()?,
        ))
    }

    /// The node's sandbox pods, once its client has been made (the checks
    /// make it): until then nothing can be made here, and a runner says why
    /// on first use.
    pub fn pods(&self) -> Result<&Pods, String> {
        if let Some(pods) = self.pods.get() {
            return Ok(pods);
        }
        let client = match self.client.get() {
            Some(Ok(client)) => client.clone(),
            Some(Err(error)) => return Err(error.clone()),
            None => return Err("kubernetes client not initialised (checks did not run)".into()),
        };
        let spec = self.spec()?;
        Ok(self.pods.get_or_init(|| {
            let pods = Pods::new(client, KubeSandboxOptions::from_config(&self.cfg, spec));
            match &self.builder {
                Some(Ok(builder)) => pods.with_snapshots(sandbox::Snapshots::new(
                    builder.clone(),
                    crate::repo_image::BUILD_TIMEOUT,
                )),
                _ => pods,
            }
        }))
    }

    /// The node's sandbox pods, its client made first if need be, for the
    /// checks.
    pub async fn sandbox_pods(&self) -> Result<&Pods, String> {
        self.spec()?;
        self.client().await?;
        self.pods()
    }

    fn pods_now(&self) -> Result<&Pods, ProviderError> {
        self.pods().map_err(ProviderError::Failed)
    }

    /// Where a node running sandboxes keeps the trees it sends them: the
    /// state claim's own directories, every volume a run names among them,
    /// except the harness state every session once shared, which no sandbox
    /// is handed (a session gets its own, `materialize::own_state`).
    pub fn files_store(&self) -> FilesStore {
        FilesStore::new(&table::settings(&self.cfg).state_mount)
            .withholding(crate::session::materialize::harness_state_volume())
            .keeping_every_volume()
    }

    /// Copy a volume on the claim to a node-owned path through a staging
    /// directory beside it, so a refused or failed copy never leaves a partial
    /// tree where a snapshot is expected.
    fn export_with(
        &self,
        volume: &str,
        destination: &std::path::Path,
        copy: impl FnOnce(
            &std::path::Path,
            &std::path::Path,
        ) -> Result<(), crate::workspace::WorkspaceError>,
    ) -> Result<(), BoundaryError> {
        let source = table::settings(&self.cfg).state_mount.join(volume);
        if !source.is_dir() {
            return Err(BoundaryError::Other(format!(
                "runtime volume {volume} does not exist"
            )));
        }
        let staged = destination.with_extension(format!("staging-{}", uuid::Uuid::now_v7()));
        let _ = std::fs::remove_dir_all(&staged);
        if let Err(error) = copy(&source, &staged) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(BoundaryError::Other(error.to_string()));
        }
        if destination.exists() {
            std::fs::remove_dir_all(destination)?;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(staged, destination)?;
        crate::workspace::validate_tree(destination)
            .map_err(|e| BoundaryError::Other(e.to_string()))
    }

    pub fn manifests() -> String {
        let mut out = String::new();
        let mut names: Vec<_> = Manifests::iter().collect();
        names.sort();
        for name in names {
            if let Some(f) = Manifests::get(&name) {
                out.push_str(&format!("# --- {name}\n"));
                out.push_str(&String::from_utf8_lossy(&f.data));
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        out
    }
}

#[async_trait]
impl Driver for KubernetesDriver {
    fn describe(&self) -> &'static Described {
        &DESCRIBED
    }

    /// A digest-pinned image is its own identity, answered without running
    /// anything.
    async fn identify(&self, image: &ImageRef) -> Option<String> {
        DigestIdentity.identity(image.reference()).await
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        self.pods_now()?.create(spec).await
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        self.pods_now()?.connect(handle, server, within).await
    }

    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        self.pods_now()?.reattach(handle, server, conn).await
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        self.pods_now()?.status(handle).await
    }

    async fn evicted(&self, handle: &Handle) -> Option<String> {
        self.pods().ok()?.evicted(handle).await
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.pods_now()?.destroy(handle).await
    }

    async fn observe(&self, handle: &Handle) -> Result<Observed, ProviderError> {
        let pods = self.pods_now()?;
        let isolation = pods.verify_isolation(handle).await;
        let network = pods.network(handle).await;
        let image = pods.image_identity(handle).await;
        Ok(Observed {
            isolation,
            network,
            image,
        })
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        self.pods_now()?.capacity().await
    }

    /// The room on the node pod's machine, or in `[runtime.kubernetes.pool]`
    /// where one is set, read at most every `ROOM_FRESH`.
    async fn room(&self, _figure: Option<u64>) -> Option<Result<Fit, String>> {
        let mut last = self.room.lock().await;
        if let Some((at, read)) = last.as_ref() {
            if at.elapsed() < ROOM_FRESH {
                return Some(read.clone());
            }
        }
        let read = match &self.env {
            Err(why) => Err(why.clone()),
            Ok(env) => match self.client().await {
                Err(why) => Err(why),
                Ok(client) => {
                    let k = table::settings(&self.cfg);
                    let needs = room::needs(&k.resources);
                    match k.pool.is_set() {
                        true => {
                            let arch = crate::boundary::registry::host_architecture();
                            room::read_pool(&client, &k.pool, arch, needs).await
                        }
                        false => room::read(&client, &env.node_name, needs).await,
                    }
                }
            },
        };
        *last = Some((std::time::Instant::now(), read.clone()));
        Some(read)
    }

    /// A pool may have to grow a node for a session's pod first.
    fn start_allowance(&self) -> Duration {
        let pool = &table::settings(&self.cfg).pool;
        match pool.is_set() {
            true => Duration::from_secs(pool.scale_up_grace_secs),
            false => Duration::ZERO,
        }
    }

    /// Remove the named sandboxes a previous node process left.
    async fn reclaim(&self, names: &[String]) {
        let pods = match self.sandbox_pods().await {
            Ok(pods) => pods,
            Err(error) => {
                tracing::warn!(%error, "could not remove leftover sandboxes");
                return;
            }
        };
        for name in names {
            if let Err(error) = pods.destroy(&Handle(name.clone())).await {
                tracing::warn!(%name, %error, "could not remove a leftover sandbox");
            }
        }
    }

    /// Nothing to build: images come from the release, and what the pod
    /// needs around it is applied by the operator. Say what that is.
    async fn setup(&self, _cfg: &Config, _rebuild: bool) -> Result<(), BoundaryError> {
        self.converge_images().await.map_err(BoundaryError::Other)?;
        println!("{}", Self::manifests());
        eprintln!(
            "apply the manifests above (kubectl apply -k deploy/kubernetes/base, or an overlay of it); \
             then `tracon check-boundary --deep` inside the node pod"
        );
        Ok(())
    }

    /// A base that could not be pinned (its registry did not answer) fails
    /// the converge, which the node's upkeep tries again with backoff.
    async fn converge(&self, _cfg: &Config, _rebuild: bool) -> Result<bool, BoundaryError> {
        self.converge_images().await.map_err(BoundaryError::Other)
    }

    async fn check(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        let mut report = checks::check_all(self, cfg, deep).await;
        let builder = self.builder_status().await;
        if let Some(runtime) = report
            .checks
            .iter_mut()
            .find(|check| check.id == crate::boundary::CheckId::Runtime)
        {
            runtime.detail = format!("{}; {builder}", runtime.detail);
        }
        report
    }

    fn harness_host(&self) -> String {
        table::settings(&self.cfg).gateway_host.clone()
    }

    fn proxy_port(&self) -> Option<u16> {
        Some(self.cfg.gateway.proxy_port)
    }

    /// As Podman's: a sandbox reaches the proxy under `gateway_host`, its
    /// own loopback, through its tunnel. The grant's URL carries its
    /// password, so it goes in the run's `secret_env`, which travels with
    /// the spawn over the protocol.
    fn egress_server(&self) -> Result<String, BoundaryError> {
        if let Some(why) = self.egress_unavailable() {
            return Err(BoundaryError::Other(why));
        }
        Ok(format!(
            "http://{}:{}",
            table::settings(&self.cfg).gateway_host,
            self.cfg.gateway.egress_port
        ))
    }

    fn egress_refusal(&self) -> Refusal {
        // An unusable `internal_cidrs` issues no grants at all; the listener
        // still refuses at least what it always would.
        self.refusal
            .clone()
            .unwrap_or_else(|_| Refusal::cluster(&[]).expect("the private blocks parse"))
    }

    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec> {
        crate::runner::tunnels::kube_tunnels(&self.cfg)
    }

    /// Every volume a run mounts is kept on the state claim here.
    fn files(&self) -> FilesStore {
        self.files_store()
    }

    /// With a builder to push each snapshot, once the pods can be made: the
    /// node's own sandboxes, whose snapshots are built from what their
    /// preparation left.
    fn snapshots(&self) -> Option<&dyn super::Snapshots> {
        self.pods().ok()?.snapshots()?;
        Some(self)
    }

    /// The registry the builder pushes to, asked through the builder.
    fn image_store(&self) -> Option<&dyn ImageStore> {
        match &self.builder {
            Some(Ok(builder)) => Some(builder.as_ref()),
            Some(Err(unusable)) => Some(unusable),
            None => None,
        }
    }

    fn builder(&self) -> Option<&dyn ImageBuilder> {
        match &self.builder {
            Some(Ok(builder)) => Some(builder.as_ref()),
            Some(Err(unusable)) => Some(unusable),
            None => None,
        }
    }

    /// The state claim's directories are the files store's own, and are
    /// copied on and off it here.
    fn store_volumes(&self) -> Option<&dyn Volumes> {
        Some(self)
    }

    /// The BuildKit daemon `[runtime.kubernetes.builder]` names, usable or
    /// not: it is listed either way.
    fn build_cache(&self) -> Option<&dyn BuildCache> {
        table::settings(&self.cfg).builder.as_ref()?;
        Some(self)
    }

    fn sandbox_port(&self) -> Option<u16> {
        Some(table::settings(&self.cfg).sandbox_port)
    }

    /// A runner that cannot be made says why on its first command: a node
    /// whose checks failed never reaches one.
    fn unavailable(&self, _harness: &str) -> Option<String> {
        self.pods().err()
    }

    /// The sandbox's own image fetches the bundle (a shell, `curl` or
    /// `wget`, `sha256sum` and `tar`), so it is the stock base the node's
    /// sandboxes run.
    fn probe_image(&self, cfg: &Config) -> String {
        cfg.sandbox.base_image_ref()
    }

    /// A pod is made under its name after any pod of that name is removed,
    /// so a name given here could be the node's own pod or another node's
    /// sandbox: the probe always names its pod itself, uniquely.
    fn probe_name(&self, given: Option<&str>) -> Result<Option<String>, String> {
        if let Some(given) = given {
            return Err(format!(
                "--name {given:?} is refused on Kubernetes: a pod of that name would be \
                 replaced; the probe names its own pod"
            ));
        }
        Ok(Some(crate::config::resource_name(&format!(
            "probe-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        ))))
    }

    /// From inside the node's pod, with its listener bound now, so a port
    /// the running node holds is said before any pod is made.
    async fn probe_ready(&self) -> Result<(), String> {
        self.spec()
            .map_err(|why| format!("run the probe inside the node's pod: {why}"))?;
        self.client().await?;
        let listen = self.pods()?.options().listen;
        match Dispatcher::bind(listen).await {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => Err(format!(
                "port {} is already taken, most likely by the node itself serving its sandboxes: \
                 the probe is for a pod whose node is not serving yet; once it is, the node's \
                 boundary check (`tracon check-boundary --deep`) covers the same ground",
                listen.port()
            )),
            Err(error) => Err(format!("listen for the sandbox on {listen}: {error}")),
        }
    }
}

#[async_trait]
impl super::Snapshots for KubernetesDriver {
    async fn snapshot_as(
        &self,
        _handle: &Handle,
        _reference: &str,
        _labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        Err(ProviderError::Unsupported {
            provider: "kubernetes",
            operation: "snapshot_as",
        })
    }

    /// What the preparation left in the pod, read back over `conn` and
    /// built onto `image` by the node's builder.
    async fn snapshot_from(
        &self,
        handle: &Handle,
        conn: &SandboxConn,
        image: &str,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        self.pods_now()?
            .snapshot_from(handle, conn, image, reference, labels)
            .await
    }
}

// A volume here is a directory on the shared state claim. Nothing stops
// removing one a pod still mounts, so the caller only removes volumes whose
// owner is over.
/// Listed and never reclaimed (`build::builder_item`).
#[async_trait]
impl BuildCache for KubernetesDriver {
    async fn items(&self, _sweep: &crate::gc::Sweep) -> Vec<crate::gc::Item> {
        table::settings(&self.cfg)
            .builder
            .as_ref()
            .map(build::builder_item)
            .into_iter()
            .collect()
    }
}

#[async_trait]
impl Volumes for KubernetesDriver {
    async fn list(&self) -> Result<Vec<VolumeInfo>, BoundaryError> {
        crate::boundary::directory_volumes(&table::settings(&self.cfg).state_mount)
    }

    async fn exists(&self, volume: &str) -> bool {
        self.list()
            .await
            .is_ok_and(|volumes| volumes.iter().any(|held| held.name == volume))
    }

    async fn import(&self, volume: &str, source: &std::path::Path) -> Result<(), BoundaryError> {
        crate::workspace::validate_tree(source).map_err(|e| BoundaryError::Other(e.to_string()))?;
        crate::boundary::refuse_live(volume)?;
        let root = table::settings(&self.cfg).state_mount.join(volume);
        let staged = root.with_extension(format!("staging-{}", uuid::Uuid::now_v7()));
        let _ = std::fs::remove_dir_all(&staged);
        if let Err(error) = crate::workspace::copy_tree(source, &staged, false) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(BoundaryError::Other(error.to_string()));
        }
        if let Err(error) = crate::boundary::swap_staged(&staged, &root) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(error.into());
        }
        Ok(())
    }

    /// The copy carries only whether a file is executable, so a tree it
    /// imports is writable already.
    async fn import_writable(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        self.import(volume, source).await
    }

    async fn export(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        if export_live(volume, destination, false).await? {
            return Ok(());
        }
        self.export_with(volume, destination, |source, staged| {
            crate::workspace::copy_tree(source, staged, false)
        })
    }

    /// The node reads the claim directly, so it stages what Podman's export
    /// stages in a container (`STAGE_WORKSPACE`), with the index and the
    /// ignore rules read as files: no Git runs on configuration the agent
    /// wrote.
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError> {
        if export_live(volume, destination, true).await? {
            return Ok(());
        }
        self.export_with(volume, destination, crate::workspace::copy_checkout)
    }

    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        crate::boundary::clone_directory_volume_with(
            "cp",
            &table::settings(&self.cfg).state_mount,
            source,
            destination,
        )
        .await
    }

    async fn remove(&self, volume: &str) -> Result<(), BoundaryError> {
        crate::boundary::refuse_live(volume)?;
        crate::boundary::remove_directory_volume(&table::settings(&self.cfg).state_mount, volume)
    }

    async fn transfers(&self) -> Result<Vec<crate::boundary::TransferInfo>, BoundaryError> {
        Ok(Vec::new())
    }

    async fn remove_transfer(&self, name: &str) -> Result<(), BoundaryError> {
        Err(BoundaryError::Other(format!(
            "the kubernetes backend cannot remove container {name}"
        )))
    }
}

/// Export a volume a running sandbox holds from the sandbox itself, checked
/// as it arrives. `false` when no sandbox holds it: the claim's copy is
/// then the one to read.
async fn export_live(
    volume: &str,
    destination: &std::path::Path,
    checkout: bool,
) -> Result<bool, BoundaryError> {
    match crate::runner::sandbox_files::export_live(volume, destination, checkout).await {
        None => Ok(false),
        Some(Err(e)) => Err(BoundaryError::Other(format!("copy out of {volume}: {e}"))),
        Some(Ok(_)) => {
            crate::workspace::validate_tree(destination)
                .map_err(|e| BoundaryError::Other(e.to_string()))?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boundary::Backend as _;
    use crate::driver::Boundary;

    fn sh(dir: &std::path::Path, script: &str) {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{script}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn driver(cfg: &Config) -> KubernetesDriver {
        KubernetesDriver::from_config(&Arc::new(cfg.clone()), &Ctx::default())
    }

    fn boundary(driver: &KubernetesDriver) -> Boundary {
        Boundary::new(&driver.cfg, Arc::new(driver.clone()), &Ctx::default())
    }

    fn backend(state: &std::path::Path) -> Boundary {
        let mut cfg = Config::on("kubernetes");
        table::settings_mut(&mut cfg).state_mount = state.to_path_buf();
        boundary(&driver(&cfg))
    }

    /// The node has a bundle to fetch and a base to pin; every harness runs
    /// on the base. Without a builder nothing is snapshotted.
    #[tokio::test]
    async fn every_harness_runs_on_the_base() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::on("kubernetes");
        table::settings_mut(&mut cfg).state_mount = tmp.path().to_path_buf();
        let protocol = boundary(&driver(&cfg));
        assert!(protocol
            .definitions(&cfg)
            .is_some_and(|d| d.contains(&cfg.sandbox.base_image_ref())));
        assert_eq!(
            crate::environment::harness_image(&cfg),
            crate::sandbox_images::base_image(&cfg)
        );
        assert!(protocol.preparer().is_none());
        assert!(!protocol.seeds_cache("tracon-cache-base-x", true).await);
    }

    /// A node whose sessions want the release's browser bundle fetches it as
    /// it converges, whatever becomes of the base's pin, and keeps its trees
    /// where its own sandboxes do.
    #[tokio::test]
    async fn a_node_fetches_the_browser_as_it_converges() {
        use crate::service_bundle::{self, CHROME_VERSION};
        let Some(arch) = crate::bundle::host_arch() else {
            return;
        };
        let release = tempfile::tempdir().unwrap();
        let published = release
            .path()
            .join(format!("v{}", env!("CARGO_PKG_VERSION")));
        std::fs::create_dir_all(&published).unwrap();
        service_bundle::tests::tarball(
            &published,
            CHROME_VERSION,
            arch,
            service_bundle::tests::FILES,
        );
        let (url, _) = crate::bundle::tests::serve(release.path().to_path_buf()).await;

        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::on("kubernetes");
        table::settings_mut(&mut cfg).state_mount = tmp.path().to_path_buf();
        table::settings_mut(&mut cfg).builder =
            Some(crate::driver::kubernetes::table::KubeBuilder {
                registry: "registry.example.com/acme".into(),
                ..Default::default()
            });
        // A bundle of the operator's, so nothing else is fetched, and a base
        // no pod could pull, so the pin fails.
        cfg.sandbox.bundle = Some(tmp.path().join("bundle"));
        cfg.sandbox.base_image = Some("localhost/spike-base:1".into());
        cfg.sandbox.release_url = Some(url);
        cfg.service = vec![crate::config::Service {
            name: "browser".into(),
            bundle: Some(service_bundle::RELEASE.into()),
            port: 9222,
            ..Default::default()
        }];
        let browser = service_bundle::managed_dir(&Config::state_dir(), CHROME_VERSION, arch);
        let _ = std::fs::remove_dir_all(&browser);

        let kubernetes = driver(&cfg);
        let backend = boundary(&kubernetes);
        let pinned = kubernetes.converge_images().await.unwrap_err();
        assert!(pinned.contains("only in a local image store"), "{pinned}");
        assert!(browser.join("run").is_file(), "{}", browser.display());
        let _ = std::fs::remove_dir_all(&browser);

        assert!(backend.sandbox_files_store().is_some());
        assert!(backend.image_builder().is_some());
        let builder = backend.image_store().expect("a store");
        assert_eq!(
            builder.registry().as_deref(),
            Some("registry.example.com/acme")
        );
        assert_eq!(builder.scratch_dir(), Some(tmp.path().join(build::SCRATCH)));
        // A pod's snapshot is its `/cache` and `/work` alone, so build steps
        // are the builder's here, not a root sandbox's.
        assert!(crate::driver::Driver::as_root(&kubernetes).is_none());
        assert!(matches!(
            crate::driver::build_steps::way(&kubernetes),
            crate::driver::build_steps::Way::Builder(_)
        ));
    }

    /// Without `[runtime.kubernetes.builder]` nothing builds and the check
    /// says so. A table that cannot be a builder, and a builder whose daemon
    /// does not answer, are warnings in the check, and a build attempted
    /// anyway fails with the check's own reason. Builds stage on the state
    /// volume.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_builder_is_handed_out_only_when_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::on("kubernetes");
        table::settings_mut(&mut cfg).state_mount = tmp.path().to_path_buf();
        let unconfigured = driver(&cfg);
        assert!(boundary(&unconfigured).image_builder().is_none());
        assert!(boundary(&unconfigured).image_store().is_none());
        assert!(unconfigured
            .builder_status()
            .await
            .contains("builder: not configured"));

        let mut cfg = Config::on("kubernetes");
        table::settings_mut(&mut cfg).builder =
            Some(crate::driver::kubernetes::table::KubeBuilder {
                registry: "cosmicspork".into(),
                ..Default::default()
            });
        let invalid = driver(&cfg);
        let said = invalid.builder_status().await;
        assert!(said.contains("is not usable (registry must be"), "{said}");
        std::fs::write(tmp.path().join("Containerfile"), "FROM scratch\n").unwrap();
        async fn attempt(driver: &KubernetesDriver, dir: &std::path::Path) -> String {
            let containerfile = dir.join("Containerfile");
            boundary(driver)
                .image_builder()
                .expect("a builder is handed out")
                .build(crate::boundary::ImageBuild {
                    tag: "localhost/tracon-repo-a:t",
                    containerfile: &containerfile,
                    context: dir,
                    labels: &[],
                    timeout: std::time::Duration::from_secs(30),
                })
                .await
                .unwrap_err()
                .error
        }
        assert_eq!(
            Some(attempt(&invalid, tmp.path()).await.as_str()),
            said.strip_prefix("builder: ")
        );

        let buildctl = tmp.path().join("buildctl");
        std::fs::write(
            &buildctl,
            format!(
                "#!/bin/sh\necho \"$TMPDIR\" > {}/tmpdir\necho 'error: connection refused' >&2\nexit 1\n",
                tmp.path().display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&buildctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        table::settings_mut(&mut cfg).builder =
            Some(crate::driver::kubernetes::table::KubeBuilder {
                registry: "registry.example.com/cosmicspork".into(),
                buildctl: buildctl.to_string_lossy().into_owned(),
                ..Default::default()
            });
        table::settings_mut(&mut cfg).state_mount = tmp.path().join("state");
        let configured = driver(&cfg);
        assert_eq!(
            boundary(&configured).image_store().unwrap().scratch_dir(),
            Some(tmp.path().join("state/tmp"))
        );
        let said = configured.builder_status().await;
        assert!(
            said.contains("tcp://buildkitd.tracon-build.svc:1234 refused")
                && said.contains("connection refused")
                && said.ends_with("so a repository's image cannot be built"),
            "{said}"
        );
        assert_eq!(
            Some(attempt(&configured, tmp.path()).await.as_str()),
            said.strip_prefix("builder: ")
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("tmpdir"))
                .unwrap()
                .trim(),
            tmp.path().join("state/tmp").to_string_lossy()
        );
    }

    #[cfg(unix)]
    fn mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A workspace moves on and off the claim as Git would see it: scripts
    /// stay executable through an import and a clone, and an export after an
    /// install leaves `node_modules` (and its links) and `target` behind
    /// rather than refusing them.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_workspace_keeps_modes_and_leaves_build_output_on_the_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let backend = backend(&state);

        let snapshot = tmp.path().join("snapshot");
        std::fs::create_dir_all(&snapshot).unwrap();
        sh(
            &snapshot,
            "git init -q -b main . && git config user.email t@e && git config user.name t \
             && printf 'node_modules/\\ntarget/\\n' > .gitignore \
             && printf '#!/bin/sh\\n' > run.sh && chmod 555 run.sh && echo a > a.txt \
             && git add -A && git commit -qm one && chmod 444 a.txt",
        );
        backend
            .import_volume("tracon-workspace-a", &snapshot)
            .await
            .unwrap();
        let volume = state.join("tracon-workspace-a");
        assert_eq!(mode(&volume.join("run.sh")), 0o755);
        // Writable on the claim, though read-only in the snapshot.
        assert_eq!(mode(&volume.join("a.txt")), 0o644);

        backend
            .clone_volume("tracon-workspace-a", "tracon-check-b")
            .await
            .unwrap();
        assert_eq!(mode(&state.join("tracon-check-b/run.sh")), 0o755);

        // What a session's install and build leave behind, including a link
        // that leaves the tree.
        sh(
            &volume,
            "mkdir -p node_modules/.bin node_modules/acorn/bin target \
             && echo x > node_modules/acorn/bin/acorn \
             && ln -s ../acorn/bin/acorn node_modules/.bin/acorn \
             && ln -s /usr/bin/python3 target/python && echo new > b.txt",
        );
        assert!(backend
            .export_volume("tracon-workspace-a", &tmp.path().join("whole"))
            .await
            .is_err());
        assert!(
            !tmp.path().join("whole").exists(),
            "a refused export leaves nothing behind"
        );

        let exported = tmp.path().join("exported");
        backend
            .export_workspace("tracon-workspace-a", &exported)
            .await
            .unwrap();
        assert_eq!(mode(&exported.join("run.sh")), 0o755);
        assert_eq!(
            std::fs::read_to_string(exported.join("b.txt")).unwrap(),
            "new\n"
        );
        assert!(exported.join(".git/HEAD").is_file());
        assert!(!exported.join("node_modules").exists());
        assert!(!exported.join("target").exists());
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains("staging-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
