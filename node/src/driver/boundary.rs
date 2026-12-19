//! What the node does the same way on every runtime, written once over a
//! [`Driver`]: the runners that run commands over the sandbox protocol, the
//! preparer, per-client egress grants, and the volumes the node keeps in its
//! own files store, with the driver's own volumes, where it has any, beside
//! them. [`Boundary`] is the `Backend` the rest of the node uses.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;

use super::{Ctx, Driver, ImageRef};
use crate::boundary::{
    Backend, BoundaryError, BoundaryReport, BuildFailure, BuiltImage, HarnessImage, ImageBuild,
    ImageBuilder, ImageStore, StepsBuild, StepsBuilder, TransferInfo, VolumeInfo,
};
use crate::config::Config;
use crate::runner::sandbox_files::FilesStore;
use crate::runner::{Mount, Runner};

/// A runtime's driver, with what the node keeps for every runtime.
pub struct Boundary {
    /// The node's own, shared.
    cfg: Arc<Config>,
    driver: Arc<dyn Driver>,
    /// Who may leave through the node's proxy, and to where. Issued here,
    /// honoured by the listener the node serves.
    grants: crate::gateway::proxy::Grants,
}

impl Boundary {
    pub fn new(cfg: &Arc<Config>, driver: Arc<dyn Driver>, ctx: &Ctx) -> Self {
        Self {
            cfg: cfg.clone(),
            driver,
            grants: ctx.grants.clone(),
        }
    }

    /// The boundary of the runtime `cfg` declares (the first it tries, on
    /// a node with several), from the registry; `None` on a node that
    /// declares none.
    pub fn for_config(cfg: &Arc<Config>) -> Option<Self> {
        let def = cfg.primary_runtime()?.def;
        let ctx = Ctx::default();
        Some(Self::new(cfg, (def.build)(cfg, &ctx), &ctx))
    }

    pub fn driver(&self) -> &Arc<dyn Driver> {
        &self.driver
    }

    fn runner_with(&self, harness_id: &str, image: String, mounts: Vec<Mount>) -> Arc<dyn Runner> {
        protocol_runner(
            &self.cfg,
            self.driver.clone(),
            harness_id,
            image,
            mounts,
            "/work".into(),
        )
    }

    /// The node's files store when it keeps `volume`, or is to keep a new
    /// one of this name. Where the driver holds volumes of its own beside
    /// it, a dependency cache is the driver's (`sandbox_files::backs`), and a
    /// tree an older node kept there is read from there until the store holds
    /// a copy of it.
    fn store_for(&self, volume: &str) -> Option<FilesStore> {
        let store = self.driver.files();
        match self.driver.volumes() {
            None => Some(store),
            Some(_) => {
                let keeps = store.holds(volume) || crate::runner::sandbox_files::backs(volume);
                keeps.then_some(store)
            }
        }
    }

    /// A failure of the node's store with `volume`, worded as each runtime's
    /// volumes always have been: where the store keeps every volume the
    /// error names it, and beside the driver's own volumes it says `prefix`.
    fn store_error(
        &self,
        prefix: &str,
        volume: &str,
        error: impl std::fmt::Display,
    ) -> BoundaryError {
        match self.driver.volumes() {
            None => BoundaryError::Other(format!("{volume}: {error}")),
            Some(_) => BoundaryError::Other(format!("{prefix}{error}")),
        }
    }

    /// The driver's volumes where they are the store's own directories,
    /// which it copies in and out itself.
    fn claim(&self) -> Option<&dyn super::Volumes> {
        self.driver.store_volumes()
    }

    /// The driver's volumes, for one the node does not keep.
    fn volumes(&self, volume: &str) -> Result<&dyn super::Volumes, BoundaryError> {
        self.driver.volumes().ok_or_else(|| {
            BoundaryError::Other(format!(
                "the {} backend holds no runtime volume {volume}",
                self.kind()
            ))
        })
    }
}

/// A sandbox per command, made by `driver` for `harness_id`, over the
/// protocol: the runner keeps the mounts, image and working directory it is
/// given, sends the trees in and takes them back over the files channel,
/// opens the driver's tunnels, runs bundled services under the supervisor,
/// sizes each sandbox on this machine (`provider::room`), and asks the
/// driver what an image is.
pub fn protocol_runner(
    cfg: &Arc<Config>,
    driver: Arc<dyn Driver>,
    harness_id: &str,
    image: String,
    mounts: Vec<Mount>,
    workdir: String,
) -> Arc<dyn Runner> {
    if let Some(why) = driver.unavailable(harness_id) {
        return Arc::new(Unavailable(why));
    }
    let room = crate::provider::room::HostRoom::new(driver.describe(), cfg);
    let runner = crate::runner::protocol::ProtocolRunner::new(driver.clone(), harness_id, image)
        .with_mounts(mounts)
        .with_workdir(workdir)
        .with_identity(Arc::new(Identify(driver.clone())))
        .with_bundled_harness(true)
        .with_sandbox_services(true)
        .with_files(driver.files())
        .with_tunnels(driver.tunnels())
        .with_host_room(room);
    Arc::new(runner)
}

/// A runner that cannot be made reports the reason on first use rather than
/// at construction: `Backend::runner` is infallible because a refused node
/// never reaches it (the checks failed first), and the sync signature keeps
/// the session path free of a second async hop.
pub(crate) struct Unavailable(pub(crate) String);

#[async_trait]
impl Runner for Unavailable {
    async fn spawn(
        &self,
        _cmd: crate::runner::RunnerCommand,
    ) -> Result<crate::runner::Spawned, crate::runner::RunnerError> {
        Err(crate::runner::RunnerError::Other(self.0.clone()))
    }
    async fn run_capture(
        &self,
        _cmd: crate::runner::RunnerCommand,
    ) -> Result<std::process::Output, crate::runner::RunnerError> {
        Err(crate::runner::RunnerError::Other(self.0.clone()))
    }
    async fn kill(&self, _name: &str) -> Result<(), crate::runner::RunnerError> {
        Ok(())
    }
}

/// What a protocol runner asks its driver of an image.
struct Identify(Arc<dyn Driver>);

#[async_trait]
impl crate::runner::protocol::ImageIdentity for Identify {
    async fn identity(&self, image: &str) -> Option<String> {
        self.0.identify(&ImageRef::oci(image)).await
    }
}

#[async_trait]
impl Backend for Boundary {
    fn kind(&self) -> &'static str {
        self.driver.describe().kind.as_str()
    }

    fn describe(&self) -> Option<&'static crate::provider::described::Described> {
        Some(self.driver.describe())
    }

    async fn room(
        &self,
        figure: Option<u64>,
    ) -> Option<Result<crate::provider::room::Fit, String>> {
        self.driver.room(figure).await
    }

    fn start_allowance(&self) -> std::time::Duration {
        self.driver.start_allowance()
    }

    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        self.driver.setup(cfg, rebuild).await
    }

    async fn converge(&self, cfg: &Config) -> Result<bool, BoundaryError> {
        self.driver.converge(cfg, false).await
    }

    fn definitions(&self, cfg: &Config) -> Option<String> {
        self.driver.definitions(cfg)
    }

    async fn check_all(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        self.driver.check(cfg, deep).await
    }

    fn runner(&self, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        self.runner_for(&self.cfg.harness.id, extra_mounts)
    }

    fn runner_for(&self, harness_id: &str, extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        self.runner_with(
            harness_id,
            crate::environment::harness_image(&self.cfg),
            extra_mounts,
        )
    }

    fn runner_in(
        &self,
        harness_id: &str,
        image: &str,
        extra_mounts: Vec<Mount>,
    ) -> Arc<dyn Runner> {
        self.runner_with(harness_id, image.to_string(), extra_mounts)
    }

    async fn harness_images(&self, cfg: &Config) -> Vec<HarnessImage> {
        self.driver.harness_images(cfg).await
    }

    fn image_store(&self) -> Option<&dyn ImageStore> {
        self.driver.image_store()
    }

    fn image_builder(&self) -> Option<&dyn ImageBuilder> {
        self.driver.builder()
    }

    fn steps_builder(&self) -> Result<&dyn StepsBuilder, String> {
        match super::build_steps::way(self.driver.as_ref()) {
            super::build_steps::Way::Lacking(why) => Err(why),
            _ => Ok(self),
        }
    }

    fn images(&self) -> Option<&dyn super::Images> {
        self.driver.images()
    }

    fn build_cache(&self) -> Option<&dyn super::BuildCache> {
        self.driver.build_cache()
    }

    fn leftovers(&self) -> Option<&dyn super::Leftovers> {
        self.driver.leftovers()
    }

    fn put_away(&self) -> Option<&dyn super::PutAway> {
        self.driver.put_away()
    }

    /// Where the driver can commit a sandbox, a repository's `prepare` runs
    /// in one and is committed: its tree goes over the files channel into
    /// the sandbox's own filesystem, so the commit carries it.
    fn preparer(&self) -> Option<crate::sandbox_images::Preparer> {
        self.driver.snapshots()?;
        Some(crate::sandbox_images::Preparer {
            driver: self.driver.clone(),
            harness: self.cfg.harness.id.clone(),
            files: Some(self.driver.files()),
            tunnels: self.driver.tunnels(),
        })
    }

    fn sandbox_files_store(&self) -> Option<FilesStore> {
        Some(self.driver.files())
    }

    fn files_for(&self, volume: &str) -> Option<FilesStore> {
        self.store_for(volume)
    }

    async fn import_volume(&self, volume: &str, source: &Path) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.import(volume, source).await;
        }
        if let Some(store) = self.store_for(volume) {
            return crate::boundary::import_into_store(&store, volume, source);
        }
        self.volumes(volume)?.import(volume, source).await
    }

    /// The node's copy carries only whether a file is executable, so a tree
    /// it keeps is writable already.
    async fn import_writable(&self, volume: &str, source: &Path) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.import_writable(volume, source).await;
        }
        if let Some(store) = self.store_for(volume) {
            return crate::boundary::import_into_store(&store, volume, source);
        }
        self.volumes(volume)?.import_writable(volume, source).await
    }

    async fn export_volume(&self, volume: &str, destination: &Path) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.export(volume, destination).await;
        }
        match self.store_for(volume) {
            Some(store) if self.driver.volumes().is_none() || store.holds(volume) => {
                crate::boundary::export_from_store(&store, volume, destination, false).await
            }
            _ => self.volumes(volume)?.export(volume, destination).await,
        }
    }

    async fn export_workspace(
        &self,
        volume: &str,
        destination: &Path,
    ) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.export_workspace(volume, destination).await;
        }
        match self.store_for(volume) {
            Some(store) if self.driver.volumes().is_none() || store.holds(volume) => {
                crate::boundary::export_from_store(&store, volume, destination, true).await
            }
            _ => {
                self.volumes(volume)?
                    .export_workspace(volume, destination)
                    .await
            }
        }
    }

    fn harness_host(&self) -> String {
        self.driver.harness_host()
    }

    fn own_image(&self) -> Option<(String, &'static str)> {
        self.driver.own_image()
    }

    fn proxy_port(&self) -> Option<u16> {
        self.driver.proxy_port()
    }

    fn egress_grants(&self) -> Option<&crate::gateway::proxy::Grants> {
        Some(&self.grants)
    }

    /// Issued from the node's grants, for the address the driver says its
    /// sandboxes reach the egress listener at.
    fn egress_grant(
        &self,
        spec: crate::gateway::proxy::GrantSpec,
    ) -> Result<crate::boundary::EgressGrant, BoundaryError> {
        let server = self.driver.egress_server()?;
        let username = spec.client.clone();
        let token = self
            .grants
            .issue(spec)
            .map_err(|error| BoundaryError::Other(format!("egress grant: {error}")))?;
        let grants = self.grants.clone();
        let revoked = token.clone();
        Ok(crate::boundary::EgressGrant::new(
            server,
            username,
            token,
            move || grants.revoke(&revoked),
        ))
    }

    fn egress_refusal(&self) -> crate::gateway::proxy::Refusal {
        self.driver.egress_refusal()
    }

    async fn reconcile(&self, names: &[String]) {
        self.driver.reclaim(names).await
    }

    async fn list_volumes(&self) -> Result<Vec<VolumeInfo>, BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.list().await;
        }
        let store = self.driver.files();
        let mut volumes = match self.driver.volumes() {
            Some(held) => held.list().await?,
            None => Vec::new(),
        };
        // Everything reads the node's copy of a tree it keeps, so the
        // runtime's volume of the same name is an older node's, and listed
        // as such beside it.
        for volume in &mut volumes {
            volume.superseded = !crate::runner::sandbox_files::is_runtime_cache(&volume.name)
                && store.holds(&volume.name);
        }
        let kept = store
            .list()
            .map_err(|e| BoundaryError::Other(e.to_string()))?;
        volumes.extend(kept);
        volumes.sort_by(|a, b| a.name.cmp(&b.name).then(a.superseded.cmp(&b.superseded)));
        volumes.dedup_by(|a, b| a.name == b.name && a.superseded == b.superseded);
        Ok(volumes)
    }

    async fn remove_superseded_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        self.volumes(volume)?.remove(volume).await
    }

    async fn volume_exists(&self, volume: &str) -> bool {
        if let Some(claim) = self.claim() {
            return claim.exists(volume).await;
        }
        if self.driver.files().holds(volume) {
            return true;
        }
        match self.driver.volumes() {
            Some(held) => held.exists(volume).await,
            None => false,
        }
    }

    /// A tree the node keeps is copied (or, for a check, named) in its
    /// store; the check's sandbox is sent it straight from the node's copy.
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.clone_volume(source, destination).await;
        }
        match self.store_for(source) {
            Some(store) if self.driver.volumes().is_none() || store.holds(source) => store
                .clone_volume(source, destination)
                .await
                .map_err(|e| self.store_error(&format!("copy {source}: "), source, e)),
            _ => {
                self.volumes(source)?
                    .clone_volume(source, destination)
                    .await
            }
        }
    }

    /// Where the driver holds volumes, a new cache starts as a copy of the
    /// base (`sandbox_images::seed_for` fills it from a snapshot's); where
    /// the node keeps them all, a snapshot carries its cache inside it.
    async fn seeds_cache(&self, base: &str, from_snapshot: bool) -> bool {
        match self.driver.volumes() {
            Some(_) => true,
            None => !from_snapshot && self.driver.files().holds(base),
        }
    }

    async fn remove_volume(&self, volume: &str) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.remove(volume).await;
        }
        let store = self.driver.files();
        if store.holds(volume) || self.driver.volumes().is_none() {
            // As a runtime refuses to remove a volume a container mounts.
            crate::boundary::refuse_live(volume)?;
            return store
                .remove(volume)
                .map_err(|e| self.store_error("", volume, e));
        }
        self.volumes(volume)?.remove(volume).await
    }

    async fn list_transfers(&self) -> Result<Vec<TransferInfo>, BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.transfers().await;
        }
        match self.driver.volumes() {
            Some(held) => held.transfers().await,
            None => Ok(Vec::new()),
        }
    }

    async fn remove_transfer(&self, name: &str) -> Result<(), BoundaryError> {
        if let Some(claim) = self.claim() {
            return claim.remove_transfer(name).await;
        }
        match self.driver.volumes() {
            Some(held) => held.remove_transfer(name).await,
            None => Err(BoundaryError::Other(format!(
                "the {} backend cannot remove container {name}",
                self.kind()
            ))),
        }
    }
}

#[async_trait]
impl StepsBuilder for Boundary {
    async fn build_steps(
        &self,
        build: ImageBuild<'_>,
        steps: &StepsBuild<'_>,
    ) -> Result<BuiltImage, BuildFailure> {
        super::build_steps::build_steps(
            self.driver.as_ref(),
            &self.grants,
            &self.cfg.harness.id,
            build,
            steps,
        )
        .await
    }
}

/// The `Backend` of a node that declares no runtime: it runs nothing, holds
/// nothing, and says why to anything that asks it to.
pub struct NoRuntime;

fn no_runtime() -> BoundaryError {
    BoundaryError::Other(crate::config::NO_RUNTIME.into())
}

#[async_trait]
impl Backend for NoRuntime {
    fn kind(&self) -> &'static str {
        "none"
    }

    fn describe(&self) -> Option<&'static crate::provider::described::Described> {
        None
    }

    async fn setup(&self, _cfg: &Config, _rebuild: bool) -> Result<(), BoundaryError> {
        Err(no_runtime())
    }

    async fn check_all(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
        BoundaryReport { checks: Vec::new() }
    }

    fn runner(&self, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        Arc::new(Unavailable(crate::config::NO_RUNTIME.into()))
    }

    fn runner_for(&self, _harness_id: &str, _extra_mounts: Vec<Mount>) -> Arc<dyn Runner> {
        Arc::new(Unavailable(crate::config::NO_RUNTIME.into()))
    }

    async fn import_volume(&self, _volume: &str, _source: &Path) -> Result<(), BoundaryError> {
        Err(no_runtime())
    }

    async fn export_volume(&self, _volume: &str, _destination: &Path) -> Result<(), BoundaryError> {
        Err(no_runtime())
    }

    fn harness_host(&self) -> String {
        "localhost".into()
    }

    async fn reconcile(&self, _names: &[String]) {}
}
