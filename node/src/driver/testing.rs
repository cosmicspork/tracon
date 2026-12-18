//! A driver for tests that make sandboxes of their own (a loop on a thread,
//! a relay over a socket): a double answers [`Sandboxes`] and is a
//! [`Driver`] by that alone. The rest answers as a runtime with nothing to
//! build, check or reclaim, describing itself as Podman, as a double for the
//! protocol runner always has, unless the double offers a snapshot, a root
//! sandbox, an image store or a builder of its own.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{
    BoundaryError, BoundaryReport, Capacity, CreateSpec, Described, Driver, Handle, ImageBuilder,
    ImageRef, ImageStore, Observed, ProviderError, Snapshots, Status,
};
use crate::config::Config;
use crate::provider::ProviderKind;

/// Making, reaching, watching and removing a sandbox: all a test double of a
/// driver must answer.
#[async_trait]
pub trait Sandboxes: Send + Sync {
    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError>;

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError>;

    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        let _ = (handle, server, conn);
        Err(unsupported("reattach"))
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError>;

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError>;

    fn snapshots(&self) -> Option<&dyn Snapshots> {
        None
    }

    fn as_root(&self) -> Option<Arc<dyn Driver>> {
        None
    }

    fn image_store(&self) -> Option<&dyn ImageStore> {
        None
    }

    fn builder(&self) -> Option<&dyn ImageBuilder> {
        None
    }
}

fn described() -> &'static Described {
    crate::provider::described::of(ProviderKind::Podman)
}

fn unsupported(operation: &'static str) -> ProviderError {
    ProviderError::Unsupported {
        provider: described().kind.as_str(),
        operation,
    }
}

#[async_trait]
impl<T: Sandboxes> Driver for T {
    fn describe(&self) -> &'static Described {
        described()
    }

    async fn identify(&self, _image: &ImageRef) -> Option<String> {
        None
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        Sandboxes::create(self, spec).await
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        Sandboxes::connect(self, handle, server, within).await
    }

    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        Sandboxes::reattach(self, handle, server, conn).await
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        Sandboxes::status(self, handle).await
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        Sandboxes::destroy(self, handle).await
    }

    async fn observe(&self, _handle: &Handle) -> Result<Observed, ProviderError> {
        Ok(Observed {
            isolation: Ok(described().capabilities),
            network: Err(unsupported("network")),
            image: Err(unsupported("image identity")),
        })
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        Ok(Capacity {
            running: 0,
            limit: None,
        })
    }

    async fn converge(&self, _cfg: &Config, _rebuild: bool) -> Result<bool, BoundaryError> {
        Ok(false)
    }

    async fn check(&self, _cfg: &Config, _deep: bool) -> BoundaryReport {
        BoundaryReport { checks: Vec::new() }
    }

    fn harness_host(&self) -> String {
        "localhost".into()
    }

    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec> {
        Vec::new()
    }

    fn files(&self) -> crate::runner::sandbox_files::FilesStore {
        crate::runner::sandbox_files::FilesStore::new(std::env::temp_dir())
    }

    fn snapshots(&self) -> Option<&dyn Snapshots> {
        Sandboxes::snapshots(self)
    }

    fn as_root(&self) -> Option<Arc<dyn Driver>> {
        Sandboxes::as_root(self)
    }

    fn image_store(&self) -> Option<&dyn ImageStore> {
        Sandboxes::image_store(self)
    }

    fn builder(&self) -> Option<&dyn ImageBuilder> {
        Sandboxes::builder(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Bootstrap, Resources, Shape};
    use crate::runner::RunLabels;

    /// A double that answers only what it must, to show the rest refuses
    /// rather than pretends.
    struct Minimal;

    #[async_trait]
    impl Sandboxes for Minimal {
        async fn create(&self, _: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
            Ok(Handle("one".into()))
        }
        async fn connect(
            &self,
            h: &Handle,
            _: &SandboxServer,
            _: Duration,
        ) -> Result<SandboxConn, ProviderError> {
            Err(ProviderError::NotFound(h.0.clone()))
        }
        async fn status(&self, h: &Handle) -> Result<Status, ProviderError> {
            match h.0.as_str() {
                "one" => Ok(Status::Paused),
                other => Err(ProviderError::NotFound(other.into())),
            }
        }
        async fn destroy(&self, _: &Handle) -> Result<(), ProviderError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn what_a_driver_does_not_implement_is_refused_by_name() {
        let d: &dyn Driver = &Minimal;
        let h = d
            .create(&CreateSpec {
                harness: "claude",
                name: None,
                image: "img@sha256:aa",
                resources: &Resources::default(),
                mounts: &[],
                bootstrap: &Bootstrap {
                    run: "run-1".into(),
                    cert_pin: "ab".repeat(32),
                    token: "run-secret".into(),
                },
                labels: &RunLabels::default(),
                shape: Shape::Command,
            })
            .await
            .unwrap();
        assert_eq!(d.status(&h).await.unwrap(), Status::Paused);
        assert!(d.snapshots().is_none());
        assert!(d.evicted(&h).await.is_none());
        assert!(matches!(
            d.status(&Handle("gone".into())).await,
            Err(ProviderError::NotFound(_))
        ));
        let observed = d.observe(&h).await.unwrap();
        assert_eq!(observed.isolation.unwrap(), d.describe().capabilities);
        assert_eq!(
            observed.network.unwrap_err().to_string(),
            "podman does not support network"
        );
        d.destroy(&h).await.unwrap();
    }
}
