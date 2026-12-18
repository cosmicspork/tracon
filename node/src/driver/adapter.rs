//! A driver as the sandbox provider the protocol runner, the preparer and
//! the probe still drive, for one harness. It goes once every runtime is a
//! driver and those take a driver themselves.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{CreateSpec, Driver};
use crate::provider::{
    Capabilities, Capacity, Handle, ImageIdentity, Network, ProviderError, ProviderKind,
    SandboxProvider, SnapshotId, Status,
};

pub struct AsProvider {
    driver: Arc<dyn Driver>,
    harness: String,
}

impl AsProvider {
    pub fn new(driver: Arc<dyn Driver>, harness: &str) -> Self {
        Self {
            driver,
            harness: harness.to_string(),
        }
    }
}

#[async_trait]
impl SandboxProvider for AsProvider {
    fn kind(&self) -> ProviderKind {
        self.driver.describe().kind
    }

    async fn create(
        &self,
        spec: &crate::provider::CreateSpec<'_>,
    ) -> Result<Handle, ProviderError> {
        self.driver
            .create(&CreateSpec {
                harness: &self.harness,
                name: spec.name,
                image: spec.image,
                resources: spec.resources,
                mounts: spec.mounts,
                bootstrap: spec.bootstrap,
                labels: spec.labels,
                shape: spec.shape,
            })
            .await
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        self.driver.connect(handle, server, within).await
    }

    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        self.driver.reattach(handle, server, conn).await
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.driver.destroy(handle).await
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        self.driver.status(handle).await
    }

    async fn snapshot_as(
        &self,
        handle: &Handle,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        match self.driver.snapshots() {
            Some(snapshots) => snapshots.snapshot_as(handle, reference, labels).await,
            None => Err(self.unsupported("snapshot_as")),
        }
    }

    async fn snapshot_from(
        &self,
        handle: &Handle,
        conn: &SandboxConn,
        image: &str,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        match self.driver.snapshots() {
            Some(snapshots) => {
                snapshots
                    .snapshot_from(handle, conn, image, reference, labels)
                    .await
            }
            None => Err(self.unsupported("snapshot_as")),
        }
    }

    async fn image_identity(&self, handle: &Handle) -> Result<ImageIdentity, ProviderError> {
        Ok(self.driver.observe(handle).await?.image)
    }

    async fn network(&self, handle: &Handle) -> Result<Network, ProviderError> {
        Ok(self.driver.observe(handle).await?.network)
    }

    async fn verify_isolation(&self, handle: &Handle) -> Result<Capabilities, ProviderError> {
        self.driver.observe(handle).await?.isolation
    }

    fn capabilities(&self) -> Capabilities {
        self.driver.describe().capabilities
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        self.driver.capacity().await
    }
}
