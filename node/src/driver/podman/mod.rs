//! Rootless Podman, on a Linux host: every harness, check and preparation in
//! a sandbox container of its own, under `tracon-sandbox` from the harness
//! bundle, over the sandbox protocol. A sandbox has no network
//! (`--network none`): its one way out is the node's socket, and the MCP and
//! model gateway, the allowlist proxy and the per-client egress proxy are
//! tunnels over that connection, on the sandbox's loopback. Its workspace
//! and harness state are on its own disk, sent in and read back over the
//! files channel; it runs the stock base or a repository's image built on
//! it.
//!
//! - `sandbox`: making, reaching, reading back and removing one sandbox.
//! - `spec`: the single place its `podman run` line is built.
//! - `checks`, `setup`, `base`: the startup checks, and what every sandbox
//!   starts from.
//! - `build`: a repository's image.
//! - `images`: Podman's image store, swept by `tracon gc`, and what builds
//!   keep beside it.
//! - `volumes`: Podman's own named volumes, for dependency caches.
//! - `cli`: running `podman` itself.

pub mod base;
pub mod build;
pub mod checks;
pub mod cli;
pub mod images;
pub mod sandbox;
pub mod setup;
pub mod spec;
pub mod table;
pub mod volumes;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::carrier::Listener;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{
    BoundaryError, BoundaryReport, BuildCache, CreateSpec, Ctx, Def, Described, Driver, Frees,
    HarnessImage, ImageBuilder, ImageRef, ImageStore, Images, Kept, Observed, PutAway, Snapshots,
    Volumes,
};
use crate::config::Config;
use crate::provider::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use crate::provider::described::{size, Facts, Figures, Fitting, Keys, Words};
use crate::provider::{Capacity, Handle, ProviderError, ProviderKind, SnapshotId, Status};

pub use cli::{CliError, PodmanCli, SystemCli};
pub use sandbox::{other_binds, service_bundles, PodmanOptions};
pub use spec::RunSpec;

/// Podman, as the registry knows it.
pub const DEF: Def = Def {
    name: "podman",
    described: &DESCRIBED,
    build,
    table: &table::TABLE,
};

fn build(cfg: &Arc<Config>, ctx: &Ctx) -> Arc<dyn Driver> {
    // Before the first spawn: everything after this goes through
    // `cli::podman`.
    cli::detect(cfg);
    Arc::new(PodmanDriver::from_config(cfg, ctx))
}

/// Podman as it describes itself (`provider::described`). What today's
/// boundary checks establish: no network but the node's socket, and no DNS.
pub static DESCRIBED: Described = Described::new(
    ProviderKind::Podman,
    Capabilities {
        tier: Tier::Container,
        route: Route::NodeOnly,
        dns: Dns::None,
        privilege: Privilege::Unprivileged,
        runtime_socket: RuntimeSocket::Absent,
        image_identity: ImageIdentityKind::Exact,
    },
    Words {
        // Lower case: the interface has always named it by its command.
        title: "podman",
        about: "Rootless Podman on the node's own machine: each sandbox a container.",
        noun: "Podman runtime",
    },
    Keys {
        memory: "runtime.podman.memory",
        check_memory: "runtime.podman.memory",
        cpu: "runtime.podman.cpu",
    },
    Some(
        "start the container runtime, or set `podman` under [runtime.podman] in node.toml, \
         then restart the node",
    ),
    Facts {
        no_network: true,
        local_browser: true,
        always_on: false,
        state_in_runtime_volumes: true,
        units: &[setup::GATEWAY_UNIT],
        billed: false,
    },
    figures,
);

/// `[runtime.podman]`: one figure for every sandbox, a repository's own
/// held between `min_memory` and `max_memory`.
fn figures(cfg: &Config) -> Figures {
    let podman = cfg.runtime.common_of("podman");
    let memory = size(&podman.memory);
    Figures {
        max_sessions: podman.max_sessions,
        max_checks: Some(
            podman
                .max_checks
                .unwrap_or(crate::config::limits::DEFAULT_MAX_CHECKS)
                .max(1),
        ),
        memory,
        check_memory: memory,
        fitting: Fitting::Made {
            min: size(&podman.min_memory).map(|bytes| (bytes, "runtime.podman.min_memory")),
            max: size(&podman.max_memory).map(|bytes| (bytes, "runtime.podman.max_memory")),
        },
        cpu: podman.cpu,
        disk_bytes: None,
        check_sizing: None,
    }
}

pub struct PodmanDriver {
    /// The node's own, shared.
    cfg: Arc<Config>,
    cli: Box<dyn PodmanCli>,
    options: PodmanOptions,
    /// Bound at create, taken by the first connect.
    listeners: Mutex<HashMap<String, Listener>>,
    /// The node's per-client egress grants, which a build's steps are held
    /// to.
    grants: crate::gateway::proxy::Grants,
}

impl PodmanDriver {
    /// The driver a node configured for it runs with.
    pub fn from_config(cfg: &Arc<Config>, ctx: &Ctx) -> Self {
        Self::for_spec(cfg, RunSpec::from_config(cfg), ctx)
    }

    /// As [`Self::from_config`], with every sandbox's boundary as `spec`
    /// says: its image the default where a create names none, its
    /// `extra_mounts` mounted into every sandbox.
    pub fn for_spec(cfg: &Arc<Config>, spec: RunSpec, ctx: &Ctx) -> Self {
        let options = PodmanOptions::from_config(cfg, spec);
        let bin = options.spec.podman_bin.clone();
        Self {
            cfg: cfg.clone(),
            cli: Box::new(SystemCli { bin }),
            options,
            listeners: Mutex::new(HashMap::new()),
            grants: ctx.grants.clone(),
        }
    }

    /// A driver around `options`, running `podman` through `cli`.
    pub fn with_cli(options: PodmanOptions, cli: Box<dyn PodmanCli>) -> Self {
        Self {
            cfg: Arc::new(Config::default()),
            cli,
            options,
            listeners: Mutex::new(HashMap::new()),
            grants: Default::default(),
        }
    }
}

/// A sandbox per command for a one-off use of `cfg` (a probe, a test): a
/// driver of its own, made as `spec` says, and a runner over it with `spec`'s
/// image, mounts and working directory.
pub fn protocol_runner(cfg: &Arc<Config>, spec: RunSpec) -> Arc<dyn crate::runner::Runner> {
    let mut boundary = spec.clone();
    boundary.extra_mounts = Vec::new();
    let driver = PodmanDriver::for_spec(cfg, boundary, &Ctx::default());
    super::protocol_runner(
        cfg,
        Arc::new(driver),
        &spec.harness,
        spec.image,
        spec.extra_mounts,
        spec.workdir,
    )
}

/// A driver made as `spec` says.
pub fn driver(cfg: &Config, spec: RunSpec) -> PodmanDriver {
    PodmanDriver::for_spec(&Arc::new(cfg.clone()), spec, &Ctx::default())
}

#[async_trait]
impl Driver for PodmanDriver {
    fn describe(&self) -> &'static Described {
        &DESCRIBED
    }

    async fn identify(&self, image: &ImageRef) -> Option<String> {
        use crate::runner::protocol::ImageIdentity as _;
        spec::PodmanImages::new(self.options.spec.podman_bin.clone())
            .identity(image.reference())
            .await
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
        self.reattach_sandbox(handle, server, conn).await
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

    async fn reclaim(&self, names: &[String]) {
        for name in names {
            let _ = cli::podman(&["rm", "-f", "-i", name]).await;
            // And the socket directory a sandbox of that name had.
            let _ = self.destroy(&Handle(name.clone())).await;
        }
    }

    /// Everything converged; `rebuild` asks for nothing more: there are no
    /// images of the node's own to build.
    async fn converge(&self, cfg: &Config, _rebuild: bool) -> Result<bool, BoundaryError> {
        setup::converge(cfg).await
    }

    async fn pull_base(&self, configured: &str) -> Option<Result<(String, bool), String>> {
        Some(base::pin_base(configured).await)
    }

    fn definitions(&self, cfg: &Config) -> Option<String> {
        Some(setup::definitions(cfg))
    }

    async fn check(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        checks::check_all(cfg, deep).await
    }

    async fn harness_images(&self, cfg: &Config) -> Vec<HarnessImage> {
        setup::harness_images(cfg).await
    }

    fn harness_host(&self) -> String {
        table::settings(&self.cfg).gateway_name.clone()
    }

    fn egress_server(&self) -> Result<String, BoundaryError> {
        if self.cfg.gateway.qa_proxy_port == 0 {
            return Err(BoundaryError::Podman(
                "per-client egress is not configured (gateway.qa_proxy_port)".into(),
            ));
        }
        Ok(format!(
            "http://{}:{}",
            table::settings(&self.cfg).gateway_name,
            self.cfg.gateway.qa_proxy_port
        ))
    }

    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec> {
        crate::runner::tunnels::gateway_tunnels(&self.cfg)
    }

    /// Every tree a sandbox is sent but a dependency cache, which stays a
    /// Podman volume (`sandbox_files::backs`); the harness state every
    /// session once shared is kept and never sent (a session gets its own,
    /// `materialize::own_state`).
    fn files(&self) -> crate::runner::sandbox_files::FilesStore {
        crate::runner::sandbox_files::FilesStore::for_node()
            .withholding(crate::session::materialize::harness_state_volume())
    }

    fn snapshots(&self) -> Option<&dyn Snapshots> {
        Some(self)
    }

    fn image_store(&self) -> Option<&dyn ImageStore> {
        Some(self)
    }

    fn put_away(&self) -> Option<&dyn PutAway> {
        Some(self)
    }

    fn builder(&self) -> Option<&dyn ImageBuilder> {
        Some(self)
    }

    fn volumes(&self) -> Option<&dyn Volumes> {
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
impl Snapshots for PodmanDriver {
    async fn snapshot_as(
        &self,
        handle: &Handle,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        PodmanDriver::snapshot_as(self, handle, reference, labels).await
    }
}

/// `podman pause` and `unpause`: rootless, through the cgroup freezer. The
/// memory stays resident; the kernel reclaims a frozen cgroup's cold pages
/// under pressure as it would any others.
#[async_trait]
impl PutAway for PodmanDriver {
    fn keeps(&self) -> Kept {
        Kept::Everything { frees: Frees::Cpu }
    }

    async fn put_away(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.pause_sandbox(handle).await
    }

    async fn bring_back(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.unpause_sandbox(handle).await
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// A sandbox reaches its grant's proxy at the gateway's name on the
    /// per-client port; with that port off no grant is issued, and a grant
    /// dropped is revoked.
    #[test]
    fn a_grant_is_served_on_the_gateways_per_client_port() {
        use crate::boundary::{Backend, BoundaryError};
        let mut cfg = crate::config::Config::default();
        cfg.gateway.qa_proxy_port = 7423;
        let boundary = |cfg: crate::config::Config| {
            let cfg = Arc::new(cfg);
            let ctx = crate::driver::Ctx::default();
            let driver = Arc::new(super::PodmanDriver::from_config(&cfg, &ctx));
            (crate::driver::Boundary::new(&cfg, driver, &ctx), ctx.grants)
        };
        let (backend, grants) = boundary(cfg.clone());
        let grant = backend
            .egress_grant(crate::gateway::proxy::GrantSpec {
                client: "s-1".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            grant.server,
            format!("http://{}:7423", super::table::settings(&cfg).gateway_name)
        );
        assert_eq!(grant.username, "s-1");
        assert!(grants.holder(&grant.password).is_some());
        let token = grant.password.clone();
        drop(grant);
        assert!(grants.holder(&token).is_none());

        cfg.gateway.qa_proxy_port = 0;
        let (off, _) = boundary(cfg);
        match off.egress_grant(Default::default()) {
            Err(BoundaryError::Podman(why)) => assert_eq!(
                why,
                "per-client egress is not configured (gateway.qa_proxy_port)"
            ),
            Err(other) => panic!("{other}"),
            Ok(_) => panic!("a grant with no per-client port"),
        }
    }

    /// Every sandbox is made by the driver from the bundle; the settings
    /// it reads are its own block's and the sandbox section's.
    #[test]
    fn sandboxes_read_their_settings_and_sockets_from_the_node() {
        let default = crate::config::Config::default();
        assert!(!super::table::settings(&default).sandbox_init);
        assert!(default.sandbox.bundle.is_none());
        let on: crate::config::Config = toml::from_str(
            "[runtime.podman]\nsandbox_init = true\n[sandbox]\nbundle = \"/opt/bundle\"\n",
        )
        .unwrap();
        assert!(super::table::settings(&on).sandbox_init);
        assert_eq!(on.sandbox.bundle.as_deref(), Some(Path::new("/opt/bundle")));
        // Beside the harness socket, so a node with its own keeps its own.
        let mut scratch = on.clone();
        scratch.gateway.harness_listen =
            crate::config::HarnessListen::Unix("/tmp/n1/harness.sock".into());
        assert_eq!(scratch.sandbox_socket_dir(), Path::new("/tmp/n1/sandbox"));
        assert_eq!(
            scratch.allow_proxy_socket(),
            Path::new("/tmp/n1/allow.sock")
        );
    }

    /// A sandbox's mounts are named volumes the driver mounts. Storage of
    /// the sandbox's own is an anonymous volume owned by the image's user,
    /// which `--rm` removes with it.
    #[test]
    fn only_a_planned_mount_is_storage_of_the_sandboxs_own() {
        use super::spec::{SandboxEntry, SandboxLaunch};
        use crate::runner::Mount;
        let launch = SandboxLaunch {
            bundle: "/b".into(),
            socket_dir: "/s".into(),
            pin: "sha256:00".into(),
            entry: SandboxEntry::Pid1,
            cpu_millis: None,
            memory_bytes: None,
            connect_timeout_ms: 1000,
            log_file: None,
            user: None,
            userns: None,
            env: Vec::new(),
            service_bundles: Vec::new(),
        };
        let spec = super::RunSpec::from_config(&crate::config::Config::default());
        let mounts = vec![
            Mount::volume(
                crate::session::materialize::harness_state_volume(),
                "/root/.claude",
                false,
            ),
            Mount::volume("tracon-workspace-x", "/work", false),
        ];
        let joined = spec
            .sandbox_args("tracon-h-x", "img", &mounts, &launch, false)
            .join(" ");
        assert!(joined.contains("type=volume,src=tracon-harness-state,dst=/root/.claude"));
        assert!(joined.contains("type=volume,src=tracon-workspace-x,dst=/work"));
        assert!(!joined.contains("U=true"));
        let local = spec
            .sandbox_args(
                "tracon-h-x",
                "img",
                &[Mount::local("/work")],
                &launch,
                false,
            )
            .join(" ");
        assert!(local.contains("--mount type=volume,dst=/work,U=true"));
    }

    #[test]
    fn every_service_bundle_is_mounted_under_its_name() {
        let catalogue = "[[service]]\nname = \"browser\"\nport = 9222\n\
                         bundle = \"/srv/browser/amd64\"\n\
                         [[service]]\nname = \"db\"\nport = 5432\n\
                         bundle = \"/srv/pg/amd64\"\n";
        let on: crate::config::Config = toml::from_str(catalogue).unwrap();
        assert_eq!(
            super::service_bundles(&on),
            [
                (
                    PathBuf::from("/srv/browser/amd64"),
                    "/opt/tracon-services/browser".to_string()
                ),
                (
                    PathBuf::from("/srv/pg/amd64"),
                    "/opt/tracon-services/db".to_string()
                )
            ]
        );
    }
}
