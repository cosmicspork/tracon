//! Sandbox runtimes as drivers. A driver is everything one runtime does for
//! the node — make, reach, watch and remove a sandbox; bring in what its
//! sandboxes start from; prove its boundary — and nothing the node does the
//! same way whatever it runs on, which is [`Boundary`]'s, written once over
//! any driver.
//!
//! A driver assumes neither a local container store nor a builder: what only
//! some runtimes have (committing a sandbox as an image, a sandbox run as
//! root to commit, a store of the images the node makes, building an image,
//! named volumes of their own, an image store and a builder's cache for
//! `tracon gc` to sweep) is an optional part ([`Driver::snapshots`],
//! [`Driver::as_root`], [`Driver::image_store`], [`Driver::builder`],
//! [`Driver::volumes`], [`Driver::images`], [`Driver::build_cache`]).
//! Nothing runs a command through a driver: a command runs over the sandbox
//! protocol, on the [`SandboxConn`] the driver hands back.
//!
//! A repository's `build` steps are built by the runtime's builder where it
//! builds them itself, and otherwise run in a root sandbox that is then
//! snapshotted, as a `prepare` is; [`build_steps`] decides which from what
//! the driver declares. A builder is what a Dockerfile needs.
//!
//! Each driver is one module here and one line in [`registry::DRIVERS`].

pub mod apple;
pub(crate) mod boundary;
pub(crate) mod build_steps;
pub mod carrier;
pub mod kubernetes;
pub mod podman;
pub mod registry;
pub mod sprites;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

pub use boundary::{protocol_runner, Boundary};
pub use registry::{Ctx, Def};

pub use crate::boundary::{
    BoundaryError, BoundaryReport, HarnessImage, ImageBuilder, ImageStore, StepsBuilder,
};
pub use crate::boundary::{TransferInfo, VolumeInfo};
pub use crate::provider::described::Described;
pub use crate::provider::{
    Bootstrap, Capabilities, Capacity, Handle, ImageIdentity, Network, ProviderError, Resources,
    Shape, SnapshotId, Status,
};

use crate::config::Config;
use crate::runner::{Mount, RunLabels};

/// Where the harness bundle is mounted inside a sandbox.
pub const BUNDLE_TARGET: &str = "/opt/tracon";

/// An image as the node names it to a driver. Only a registry's reference
/// today; an image a sandbox service holds under a name of its own would be
/// another kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageRef {
    /// `name:tag` or `name@sha256:…`, as an OCI registry or a local store
    /// knows it.
    Oci { reference: String },
}

impl ImageRef {
    pub fn oci(reference: impl Into<String>) -> Self {
        Self::Oci {
            reference: reference.into(),
        }
    }

    pub fn reference(&self) -> &str {
        match self {
            Self::Oci { reference } => reference,
        }
    }
}

/// One sandbox to make.
#[derive(Debug, Clone, Copy)]
pub struct CreateSpec<'a> {
    /// The harness the sandbox is for, whose state layout its environment
    /// names (`adapter::layout`). A command that is no harness's runs under
    /// the node's own.
    pub harness: &'a str,
    /// The name the node knows the sandbox by, for a driver that can give it
    /// one (Podman's container name, which a later `kill` and the session's
    /// services address it by). `None`, or a driver that names its own,
    /// leaves it to the driver; the handle says what it got.
    pub name: Option<&'a str>,
    /// By digest.
    pub image: &'a str,
    pub resources: &'a Resources,
    /// The session's directories; the harness bundle is the driver's own.
    pub mounts: &'a [Mount],
    pub bootstrap: &'a Bootstrap,
    /// What the run is for, for a driver that labels what it makes. Never a
    /// secret: see `RunLabels`.
    pub labels: &'a RunLabels,
    pub shape: Shape,
}

/// What a driver reads back about one sandbox from outside it, never from
/// inside: the harness may have changed anything in there. Each part is
/// read on its own, and may fail on its own.
#[derive(Debug)]
pub struct Observed {
    /// The capabilities it actually has, or why it has none of the ones
    /// promised (a boundary broken, a sandbox this driver did not make).
    pub isolation: Result<Capabilities, ProviderError>,
    pub network: Result<Network, ProviderError>,
    pub image: Result<ImageIdentity, ProviderError>,
}

/// One way of running sandboxes. See the module's documentation.
#[async_trait]
pub trait Driver: Send + Sync {
    /// The runtime as it describes itself, whatever its configuration.
    fn describe(&self) -> &'static Described;

    /// `name@sha256:…` for what a run of `image` runs here now, as the
    /// runtime itself resolves it: the evidence a run records. `None` where
    /// it cannot be confirmed; evidence never invents a pin.
    async fn identify(&self, image: &ImageRef) -> Option<String>;

    /// Make and start a sandbox, with the harness bundle in it and its
    /// supervisor told how to meet the node.
    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError>;

    /// The sandbox's connection, handshake done, within `within` of being
    /// asked: accepted from it or made to it, whichever way this driver's
    /// carrier runs. Called once per sandbox, after `create`.
    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError>;

    /// For a sandbox an earlier node process left running: set up again the
    /// carrier [`Self::connect`] set up, so its supervisor can redial this
    /// process with its run's resume secret. `conn` is the run restored,
    /// waiting for that redial.
    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        let _ = (handle, server, conn);
        Err(ProviderError::Unsupported {
            provider: self.describe().kind.as_str(),
            operation: "reattach",
        })
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError>;

    /// Why its machine put the sandbox out for lack of room (a kubelet's
    /// eviction under memory pressure), in the runtime's words, when it
    /// did. `None` when it was not, or the runtime cannot say: only a
    /// runtime whose machines evict has anything to answer.
    async fn evicted(&self, handle: &Handle) -> Option<String> {
        let _ = handle;
        None
    }

    /// Stop it and remove everything the driver made for it. Idempotent.
    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError>;

    /// Its isolation, network and image, read back from the runtime.
    async fn observe(&self, handle: &Handle) -> Result<Observed, ProviderError>;

    /// How many sandboxes of this node's run here, and how many may.
    async fn capacity(&self) -> Result<Capacity, ProviderError>;

    /// How much room the runtime has for one more session, where it measures
    /// it (a cluster): `None` where sessions are bounded by counts alone,
    /// `Err` with why where it could not be read. `figure` is the
    /// repository's own (`[[repo]] memory`). Asked apart from
    /// [`Self::capacity`] because placement asks it of every candidate, and
    /// a runtime that only counts would be asked to count for nothing.
    async fn room(
        &self,
        figure: Option<u64>,
    ) -> Option<Result<crate::provider::room::Fit, String>> {
        let _ = figure;
        None
    }

    /// How much longer than a harness's usual start a sandbox may take here
    /// before it is given up (a cluster's autoscaler adding a machine).
    fn start_allowance(&self) -> Duration {
        Duration::ZERO
    }

    /// Remove sandboxes a previous node process left, by name.
    async fn reclaim(&self, names: &[String]) {
        for name in names {
            if let Err(error) = self.destroy(&Handle(name.clone())).await {
                tracing::warn!(%name, %error, "could not remove a leftover sandbox");
            }
        }
    }

    /// Make what every sandbox here starts from exist, touching only what
    /// differs from what this binary and `node.toml` describe. `rebuild`
    /// asks for what the node builds itself to be built again. `Ok(true)`
    /// when anything changed.
    async fn converge(&self, cfg: &Config, rebuild: bool) -> Result<bool, BoundaryError>;

    /// `tracon setup`: [`Self::converge`], and whatever the operator is to
    /// be told of what the runtime needs around it that the node does not
    /// make itself.
    async fn setup(&self, cfg: &Config, rebuild: bool) -> Result<(), BoundaryError> {
        self.converge(cfg, rebuild).await.map(|_| ())
    }

    /// `configured`, a base image, pulled as this runtime's sandboxes run it,
    /// without pinning it in this process: what `tracon update` fetches for
    /// the next release's node before it restarts into it. The reference
    /// to pin it by, and `true` when it pulled; `None` where each sandbox
    /// pulls its own.
    async fn pull_base(&self, configured: &str) -> Option<Result<(String, bool), String>> {
        let _ = configured;
        None
    }

    /// A digest of what [`Self::converge`] works from: when it changes under
    /// a running node, the node converges again.
    fn definitions(&self, cfg: &Config) -> Option<String> {
        Some(crate::boundary::release_definitions(cfg))
    }

    /// The startup verification, against the same specification a session
    /// runs. `deep` adds the active egress probe from inside the boundary.
    async fn check(&self, cfg: &Config, deep: bool) -> BoundaryReport;

    /// Each supported harness's image and its state, for display.
    async fn harness_images(&self, cfg: &Config) -> Vec<HarnessImage> {
        let _ = cfg;
        Vec::new()
    }

    /// The name by which a harness reaches the node from its sandbox.
    fn harness_host(&self) -> String;

    /// The image every sandbox here runs whatever image the node names, and
    /// the source a session reports for it, where the runtime runs its own
    /// rather than the node's (`[runtime.sprites] image = "sprites"`).
    /// `None` where a sandbox runs the image it is given.
    fn own_image(&self) -> Option<(String, &'static str)> {
        None
    }

    /// The port the node serves the allowlist proxy on, where a harness
    /// reaches it directly rather than through a tunnel.
    fn proxy_port(&self) -> Option<u16> {
        None
    }

    /// `http://host:port`, where a sandbox reaches the node's per-client
    /// egress proxy. `Err`, saying why, when no grant can be served now.
    fn egress_server(&self) -> Result<String, BoundaryError> {
        Err(BoundaryError::Other(format!(
            "the {} backend has no per-client egress",
            self.describe().kind.as_str()
        )))
    }

    /// What the node's own proxies will not dial for a sandbox here.
    fn egress_refusal(&self) -> crate::gateway::proxy::Refusal {
        crate::gateway::proxy::Refusal::this_machine()
    }

    /// The routes to the node opened on every sandbox's connection.
    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec>;

    /// Where the node keeps the trees it sends its sandboxes over the files
    /// channel.
    fn files(&self) -> crate::runner::sandbox_files::FilesStore;

    /// Committing a running sandbox as an image, where the runtime can.
    fn snapshots(&self) -> Option<&dyn Snapshots> {
        None
    }

    /// A driver like this one whose sandboxes run as root, with none of the
    /// node's environment, service bundles or limits: what a repository's
    /// `build` steps run in before [`Self::snapshots`] saves the sandbox,
    /// where the runtime's builder does not build them ([`build_steps`]).
    fn as_root(&self) -> Option<Arc<dyn Driver>> {
        None
    }

    /// Where the runtime keeps the images the node builds or snapshots
    /// there, asked after by every repository image and snapshot.
    fn image_store(&self) -> Option<&dyn ImageStore> {
        None
    }

    /// Setting a sandbox aside with everything in it kept, and bringing it
    /// back as it was, where the runtime can: what a waiting session's
    /// sandbox becomes instead of being released.
    fn put_away(&self) -> Option<&dyn PutAway> {
        None
    }

    /// Building an image from a Containerfile where the node's runs will
    /// find it: a repository's own (`[[repo]] dockerfile`), and its `build`
    /// steps where [`ImageBuilder::builds_steps`] says it builds them.
    fn builder(&self) -> Option<&dyn ImageBuilder> {
        None
    }

    /// Named volumes of the runtime's own, beside the node's files store.
    fn volumes(&self) -> Option<&dyn Volumes> {
        None
    }

    /// Where the node's files store is the runtime's own storage (a
    /// cluster's state claim): its directories are every volume, and the
    /// driver copies them in and out itself.
    fn store_volumes(&self) -> Option<&dyn Volumes> {
        None
    }

    /// The image store the runtime keeps on the node's machine, where what
    /// the node pulls, builds and commits stays until `tracon gc` removes
    /// it.
    fn images(&self) -> Option<&dyn Images> {
        None
    }

    /// What the runtime's image builder keeps between builds, which
    /// `tracon gc` lists whether or not it is asked to reclaim it.
    fn build_cache(&self) -> Option<&dyn BuildCache> {
        None
    }

    /// Sandboxes it keeps away from this machine, which `tracon gc` lists
    /// and removes once no open session runs in them.
    fn leftovers(&self) -> Option<&dyn Leftovers> {
        None
    }

    /// The one port on this machine the node listens on for every sandbox
    /// of its, where it has one: a second process cannot listen there while
    /// a serving node does. `None` where each sandbox has a socket of its
    /// own.
    fn sandbox_port(&self) -> Option<u16> {
        None
    }

    /// Why only the serving node can check this runtime, where that is so:
    /// its sandboxes reach the node through something `tracon serve` alone
    /// holds (a hub relay stream). `None` where any process with the node's
    /// configuration can.
    fn checked_by_serving_node(&self) -> Option<String> {
        None
    }

    /// Why `tracon sandbox probe` cannot make a sandbox here, said before it
    /// fetches anything. `None` where it can.
    fn probe_refused(&self) -> Option<String> {
        None
    }

    /// Why no sandbox can be made for `harness` now, which a runner made
    /// meanwhile says on its first command rather than when it is made.
    fn unavailable(&self, harness: &str) -> Option<String> {
        let _ = harness;
        None
    }

    /// The image `tracon sandbox probe` runs when it is given none: any
    /// small image does where the bundle is mounted from the host.
    fn probe_image(&self, cfg: &Config) -> String {
        let _ = cfg;
        "ubuntu:24.04".into()
    }

    /// What the probe calls its sandbox, given what it was asked to call
    /// it; `Err` saying why a name given is refused here.
    fn probe_name(&self, given: Option<&str>) -> Result<Option<String>, String> {
        Ok(given.map(str::to_string))
    }

    /// Whether the probe can run here now, said before anything is made.
    async fn probe_ready(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A runtime that can make an image of a sandbox: what a repository's
/// prepared snapshot is.
#[async_trait]
pub trait Snapshots: Send + Sync {
    /// The sandbox's filesystem as the image `reference`, labelled with
    /// `labels` and configured as the image it was made from.
    async fn snapshot_as(
        &self,
        handle: &Handle,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError>;

    /// [`Self::snapshot_as`] for a sandbox made from `image` and still
    /// connected as `conn`. A runtime that can commit a sandbox does that;
    /// one that cannot reads what a preparation left back over the
    /// connection instead, and builds the image from `image` and that.
    async fn snapshot_from(
        &self,
        handle: &Handle,
        conn: &SandboxConn,
        image: &str,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        let _ = (conn, image);
        self.snapshot_as(handle, reference, labels).await
    }
}

/// What a sandbox put away gives back to its machine while it is away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Frees {
    /// Its processes stop running; their memory stays where it is, and
    /// counts wherever room is measured.
    Cpu,
    /// Its memory is kept elsewhere (a runtime's own hibernation) and the
    /// machine has it back too.
    CpuAndMemory,
}

/// What a runtime keeps of a sandbox it puts away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Its processes, their memory and its disk, all as they were: what
    /// runs in it carries on where it stopped when it is brought back.
    Everything { frees: Frees },
}

impl Kept {
    pub fn frees(self) -> Frees {
        match self {
            Self::Everything { frees } => frees,
        }
    }
}

/// A runtime that can set a sandbox aside and bring it back as it was.
/// Nothing in it runs while it is away, so its connection to the node goes
/// quiet; the runner holds its run meanwhile
/// (`tracon_sandbox::node::SandboxConn::hold`).
#[async_trait]
pub trait PutAway: Send + Sync {
    fn keeps(&self) -> Kept;
    /// Set it aside now. Idempotent.
    async fn put_away(&self, handle: &Handle) -> Result<(), ProviderError>;
    /// Bring it back as it was. Idempotent: one that was never put away,
    /// or is back already, is fine.
    async fn bring_back(&self, handle: &Handle) -> Result<(), ProviderError>;
}

/// An image store a runtime keeps, swept for what this node made there.
///
/// One sweep, not a list to remove from item by item: each store has its
/// own way of saying what removing an image frees (Podman's parent chain,
/// `container`'s shared manifests) and its own order of removal, and
/// Podman's lists again after each pass to take what the last one freed.
/// The classes, reasons and guards are `crate::image_gc`'s, the same for
/// every store.
#[async_trait]
pub trait Images: Send + Sync {
    /// This node's images here, each with its class and what removing it
    /// frees, and with `apply` those that go removed, never forced.
    async fn sweep(
        &self,
        knowledge: &crate::image_gc::Knowledge,
        apply: bool,
    ) -> Result<Vec<crate::image_gc::Swept>, String>;
}

/// What an image builder keeps between builds. No owner label ties it to
/// this node, so it is taken as shared with whatever else builds there.
#[async_trait]
pub trait BuildCache: Send + Sync {
    /// What `tracon gc` lists for it, measured where it can be, and with
    /// `sweep.builder` and `sweep.apply` what it may reclaim reclaimed. A
    /// preview, or a sweep without `builder`, changes nothing.
    async fn items(&self, sweep: &crate::gc::Sweep) -> Vec<crate::gc::Item>;
}

/// Sandboxes a runtime keeps away from this machine, which outlive a node
/// that lost track of them (a remote runtime's: Fly Sprites). `tracon gc`
/// lists them and removes those no open session runs in.
#[async_trait]
pub trait Leftovers: Send + Sync {
    /// Every sandbox this node made there, each with the container name of
    /// the open session it is for, where `open` (the open sessions'
    /// container names) holds it, or of the session that is over, where
    /// `closed` does.
    async fn held(
        &self,
        open: &std::collections::HashSet<String>,
        closed: &std::collections::HashSet<String>,
    ) -> Result<Vec<HeldSandbox>, String>;
    /// Remove one, by the name [`Self::held`] gave; one already gone is
    /// removed.
    async fn remove(&self, name: &str) -> Result<(), String>;
}

/// One sandbox a runtime holds, as [`Leftovers::held`] names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldSandbox {
    pub name: String,
    /// The open session's container name it is for.
    pub for_session: Option<String>,
    /// The container name of the session it was for, which is over.
    pub closed_session: Option<String>,
    pub created_ms: Option<i64>,
}

/// Volumes the runtime holds itself, by name, which a sandbox mounts rather
/// than being sent: a dependency cache, or a tree a node kept there before
/// its trees were its own. Every one this node made begins with its
/// resource prefix.
#[async_trait]
pub trait Volumes: Send + Sync {
    /// This node's volumes here.
    async fn list(&self) -> Result<Vec<VolumeInfo>, BoundaryError>;
    async fn exists(&self, volume: &str) -> bool;
    /// Copy a staged directory into a volume. The source is never mounted
    /// into a harness.
    async fn import(&self, volume: &str, source: &std::path::Path) -> Result<(), BoundaryError>;
    /// As [`Self::import`], for a tree a run will work in: left writable to
    /// its owner whatever modes it was staged with.
    async fn import_writable(
        &self,
        volume: &str,
        source: &std::path::Path,
    ) -> Result<(), BoundaryError>;
    async fn export(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError>;
    /// As [`Self::export`], as Git sees the tree: without what its
    /// repository ignores.
    async fn export_workspace(
        &self,
        volume: &str,
        destination: &std::path::Path,
    ) -> Result<(), BoundaryError>;
    /// Make `destination` a copy of `source` inside the runtime.
    async fn clone_volume(&self, source: &str, destination: &str) -> Result<(), BoundaryError>;
    /// One a running sandbox still mounts is refused, never forced.
    async fn remove(&self, volume: &str) -> Result<(), BoundaryError>;
    /// The containers an older node's copies in and out of volumes left
    /// (this node copies without one), still here.
    async fn transfers(&self) -> Result<Vec<TransferInfo>, BoundaryError>;
    /// One still running is refused, never forced.
    async fn remove_transfer(&self, name: &str) -> Result<(), BoundaryError>;
}
