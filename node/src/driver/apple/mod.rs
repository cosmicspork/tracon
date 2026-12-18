//! Apple Containerization, on a Mac: every harness, check and preparation in
//! a lightweight VM of its own, made with Apple's `container`, over the
//! sandbox protocol. No Podman is involved.
//!
//! - **Network.** A sandbox has `--network none` and no resolver; its one
//!   way out is the protocol's published socket. The MCP and model gateway,
//!   the allowlist proxy and the per-client egress proxy are tunnels over
//!   that connection to the node's own listeners, on the sandbox's loopback.
//!   `container` has no way to add a hosts entry, so the harness reaches the
//!   gateway at `127.0.0.1` rather than by name.
//! - **Trees.** Every volume is a directory in the node's files store,
//!   sent into a sandbox when it starts and taken back over the files
//!   channel, as on a Kubernetes node over the protocol.
//! - **Images.** Harnesses come from the bundle, mounted read-only, on the
//!   stock base image or a repository's image built on it with
//!   `container build` (BuildKit in a builder VM of `container`'s own), and
//!   kept in `container`'s image store.
//!
//! - `sandbox`: making, reaching, reading back and removing one sandbox, and
//!   committing it as a snapshot.
//! - `setup`, `checks`: what every sandbox starts from, and the startup
//!   checks.
//! - `build`: a repository's image, and the builder VM's upkeep.
//! - `images`: `container`'s image store, swept by `tracon gc`.
//! - `oci_layout`: a commit reconfigured as a snapshot.
//! - `cli`: running `container` itself.

pub mod build;
pub mod checks;
pub mod cli;
pub mod images;
pub mod oci_layout;
pub mod sandbox;
pub mod setup;
pub mod table;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{
    BoundaryError, BoundaryReport, BuildCache, CreateSpec, Ctx, Def, Described, Driver,
    HarnessImage, ImageBuilder, ImageRef, Images, Observed, Snapshots,
};
use crate::config::Config;
use crate::gateway::proxy::Grants;
use crate::provider::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use crate::provider::described::{size, Facts, Figures, Fitting, Keys, Words};
use crate::provider::{Capacity, Handle, ProviderError, ProviderKind, SnapshotId, Status};
use crate::runner::sandbox_files::FilesStore;

pub use build::{
    builder_disk, measure_builder, reclaim_builder, BuilderStatus, BUILDER, BUILDER_NAME,
};
pub use cli::{CliError, ContainerCli, SystemCli};
pub use sandbox::AppleOptions;

/// Where a harness reaches the node's gateways: the sandbox's own loopback,
/// where the tunnels listen.
pub const GATEWAY_HOST: &str = "127.0.0.1";

/// The only platform a Mac's VMs run: an index's other variants are never
/// pulled.
pub(crate) const VM_ARCH: &str = "arm64";
const VM_PLATFORM: &str = "linux/arm64";

/// Apple Containerization, as the registry knows it.
pub const DEF: Def = Def {
    name: "apple",
    described: &DESCRIBED,
    build,
    table: &table::TABLE,
};

fn build(cfg: &Arc<Config>, ctx: &Ctx) -> Arc<dyn Driver> {
    Arc::new(AppleDriver::from_config(cfg, ctx))
}

/// Apple Containerization as it describes itself (`provider::described`):
/// each sandbox a VM of its own, whose root is the VM's.
pub static DESCRIBED: Described = Described::new(
    ProviderKind::Apple,
    Capabilities {
        tier: Tier::Microvm,
        route: Route::NodeOnly,
        dns: Dns::None,
        privilege: Privilege::RootInVm,
        // The container API server is reached over XPC on the host, and
        // virtiofs relays no sockets into the VM.
        runtime_socket: RuntimeSocket::Absent,
        image_identity: ImageIdentityKind::Exact,
    },
    Words {
        title: "Apple container",
        about: "Apple's container CLI on the node's Mac: each sandbox a lightweight VM of its own.",
        noun: "Apple container runtime",
    },
    Keys {
        memory: "runtime.apple.memory",
        check_memory: "runtime.apple.memory",
        cpu: "runtime.apple.cpu",
    },
    None,
    Facts {
        no_network: true,
        local_browser: true,
        always_on: false,
        state_in_runtime_volumes: false,
        units: &[],
    },
    figures,
);

/// `[runtime.apple]`: one figure for every VM, a repository's own held
/// between `min_memory` and `max_memory`.
fn figures(cfg: &Config) -> Figures {
    let apple = cfg.runtime.common_of("apple");
    let memory = size(&apple.memory);
    Figures {
        max_sessions: apple.max_sessions,
        max_checks: Some(
            apple
                .max_checks
                .unwrap_or(crate::config::limits::DEFAULT_MAX_CHECKS)
                .max(1),
        ),
        memory,
        check_memory: memory,
        fitting: Fitting::Made {
            min: size(&apple.min_memory).map(|bytes| (bytes, "runtime.apple.min_memory")),
            max: size(&apple.max_memory).map(|bytes| (bytes, "runtime.apple.max_memory")),
        },
        cpu: apple.cpu,
        disk_bytes: None,
        check_sizing: None,
    }
}

#[derive(Clone)]
pub struct AppleDriver {
    /// The node's own, shared.
    cfg: Arc<Config>,
    /// One `container`, shared with every driver this one makes.
    cli: Arc<dyn ContainerCli>,
    options: AppleOptions,
    /// Every live per-client grant, served by the node on its egress
    /// listener and reached through each sandbox's egress tunnel.
    grants: Grants,
}

impl AppleDriver {
    /// The driver a node configured for it runs with.
    pub fn from_config(cfg: &Arc<Config>, ctx: &Ctx) -> Self {
        let cli = SystemCli {
            bin: table::settings(cfg).container.clone(),
        };
        Self::from_config_with_cli(cfg, ctx, Arc::new(cli))
    }

    /// As [`Self::from_config`], running `container` through `cli`.
    pub fn from_config_with_cli(cfg: &Arc<Config>, ctx: &Ctx, cli: Arc<dyn ContainerCli>) -> Self {
        let apple = cfg.runtime.common_of("apple");
        let options = AppleOptions {
            bin: table::settings(cfg).container.clone(),
            bundle: crate::bundle::effective(cfg).unwrap_or_default(),
            socket_dir: AppleOptions::default_socket_dir(),
            limit: apple.max_sessions,
            proxy_port: Some(cfg.gateway.proxy_port),
            env: Vec::new(),
            cpus: apple.cpu.map(|cpu| cpu as u32),
            memory: table::memory(cfg),
            service_bundles: crate::service_bundle::mounts(cfg),
            user: None,
        };
        AppleDriver {
            cfg: cfg.clone(),
            cli,
            options,
            grants: ctx.grants.clone(),
        }
    }

    /// A driver around `options`, running `container` through `cli`.
    pub fn with_cli(options: AppleOptions, cli: Box<dyn ContainerCli>) -> Self {
        AppleDriver {
            cfg: Arc::new(Config::default()),
            cli: Arc::from(cli),
            options,
            grants: Default::default(),
        }
    }

    async fn container(&self, args: &[&str]) -> Result<String, CliError> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        self.cli.run(&args).await
    }

    /// Where the trees a sandbox is sent are kept: every volume a run names,
    /// except the harness state every session once shared, which no sandbox
    /// is handed (a session gets its own, `materialize::own_state`).
    pub fn files_store(&self) -> FilesStore {
        FilesStore::for_node()
            .withholding(crate::session::materialize::harness_state_volume())
            .keeping_every_volume()
    }
}

#[async_trait]
impl Driver for AppleDriver {
    fn describe(&self) -> &'static Described {
        &DESCRIBED
    }

    async fn identify(&self, image: &ImageRef) -> Option<String> {
        setup::identity(self.cli.as_ref(), image.reference()).await
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        self.create_sandbox(spec).await
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        self.connect_sandbox(handle, server, within).await
    }

    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        self.reattach_sandbox(handle, server, conn);
        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        self.sandbox_status(handle).await
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.destroy_sandbox(handle).await
    }

    async fn observe(&self, handle: &Handle) -> Result<Observed, ProviderError> {
        self.observe_sandbox(handle).await
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        self.count_sandboxes().await
    }

    /// The bundle fetched or checked and the base pulled and pinned; there
    /// is nothing of the node's own to build, so `rebuild` asks for nothing
    /// more.
    async fn converge(&self, _cfg: &Config, _rebuild: bool) -> Result<bool, BoundaryError> {
        self.converge_images().await.map_err(BoundaryError::Other)
    }

    async fn pull_base(&self, configured: &str) -> Option<Result<(String, bool), String>> {
        Some(AppleDriver::pull_base(self, configured).await)
    }

    async fn check(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        checks::check_all(self, cfg, deep).await
    }

    async fn harness_images(&self, cfg: &Config) -> Vec<HarnessImage> {
        self.harness_images_of(cfg).await
    }

    fn harness_host(&self) -> String {
        GATEWAY_HOST.into()
    }

    /// As Podman's over tunnels: the grant's proxy is the sandbox's egress
    /// tunnel, which leads to the node's own egress listener.
    fn egress_server(&self) -> Result<String, BoundaryError> {
        if self.cfg.gateway.qa_proxy_port == 0 {
            return Err(BoundaryError::Other(
                "per-client egress is not configured (gateway.qa_proxy_port)".into(),
            ));
        }
        Ok(format!(
            "http://{GATEWAY_HOST}:{}",
            self.cfg.gateway.qa_proxy_port
        ))
    }

    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec> {
        crate::runner::tunnels::gateway_tunnels(&self.cfg)
    }

    /// Every volume a run mounts is the node's here.
    fn files(&self) -> FilesStore {
        self.files_store()
    }

    fn snapshots(&self) -> Option<&dyn Snapshots> {
        Some(self)
    }

    fn builder(&self) -> Option<&dyn ImageBuilder> {
        Some(self)
    }

    fn images(&self) -> Option<&dyn Images> {
        Some(self)
    }

    fn build_cache(&self) -> Option<&dyn BuildCache> {
        Some(self)
    }
}

#[async_trait]
impl Snapshots for AppleDriver {
    async fn snapshot_as(
        &self,
        handle: &Handle,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        self.snapshot_sandbox(handle, reference, labels).await
    }
}

#[cfg(test)]
mod tests;
