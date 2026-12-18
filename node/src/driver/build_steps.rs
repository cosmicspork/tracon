//! A repository's `[[repo]] build` steps made into its image, and the one
//! place that decides how, from what the driver declares:
//!
//! - a builder that builds them itself ([`ImageBuilder::builds_steps`]:
//!   Podman's `podman build`, a cluster's BuildKit) gets the Containerfile
//!   written from them, and keeps its own cache of each step;
//! - otherwise a driver that can start a sandbox as root
//!   ([`Driver::as_root`]) and snapshot it ([`Driver::snapshots`]) runs them
//!   there and saves the sandbox, the way `prepare` is made into a snapshot
//!   (Apple's, whose builder VM has a network nothing here can hold to a
//!   list). Every step runs again whenever any changes;
//! - a driver with neither cannot build them, and says what it lacks.
//!
//! In the sandbox, made from the pinned stock base as root with none of the
//! node's environment, the one way out is a tunnel to a listener of this
//! build's own on the node's loopback, serving a grant of the node's egress
//! proxy for exactly the steps' hosts ([`BuildEgress`]). Each step runs in
//! turn as `sh -ec`, in `/work` with root's own home, as a `RUN` of the
//! Containerfile a builder is given (`repo_image::steps_containerfile`)
//! runs; the first that fails stops the rest. The snapshot is configured as
//! the base is, so the image ends as the base's user, home and directory.

use std::sync::Arc;

use super::Driver;
use crate::boundary::{
    log_tail, BuildEgress, BuildFailure, BuiltImage, ImageBuild, ImageBuilder, ImageStore,
    StepsBuild, BUILD_PROXY_VARS,
};
use crate::runner::{Runner as _, RunnerCommand};
use crate::sandbox_images::Held;

/// Where a build's steps reach their grant, on the build sandbox's loopback.
const BUILD_PROXY_PORT: u16 = 3128;

/// The home every step runs with, as the Containerfile's `ENV HOME=/root`:
/// a tool that writes under `$HOME` leaves nothing root owns in the
/// harness's.
const STEPS_HOME: &str = "/root";

/// How a driver's runtime makes `build` steps into an image.
pub(crate) enum Way<'a> {
    /// Its builder builds them.
    Builder(&'a dyn ImageBuilder),
    /// They run in this root sandbox, which is then snapshotted into
    /// `store`.
    Sandbox {
        root: Arc<dyn Driver>,
        store: &'a dyn ImageStore,
    },
    /// Neither: what the runtime lacks for them.
    Lacking(String),
}

/// How `driver` makes `build` steps into an image.
pub(crate) fn way(driver: &dyn Driver) -> Way<'_> {
    if let Some(builder) = driver.builder().filter(|builder| builder.builds_steps()) {
        return Way::Builder(builder);
    }
    let kind = driver.describe().kind.as_str();
    let Some(store) = driver.image_store() else {
        return Way::Lacking(format!("the {kind} runtime cannot build images"));
    };
    match (driver.as_root(), driver.snapshots()) {
        (Some(root), Some(_)) => Way::Sandbox { root, store },
        _ => Way::Lacking(format!(
            "the {kind} runtime cannot build `build` steps: it has no image builder that builds \
             them, and no sandbox it can run as root and snapshot"
        )),
    }
}

/// Make `steps` into the image `build.tag`, labelled `build.labels`, the
/// [`way`] `driver` does. `grants` serves a sandbox's steps their hosts;
/// `harness` is the node's, whose layout a sandbox is made for.
pub(crate) async fn build_steps(
    driver: &dyn Driver,
    grants: &crate::gateway::proxy::Grants,
    harness: &str,
    build: ImageBuild<'_>,
    steps: &StepsBuild<'_>,
) -> Result<BuiltImage, BuildFailure> {
    match way(driver) {
        Way::Builder(builder) => builder.build_steps(build, steps).await,
        Way::Sandbox { root, store } => {
            if let Some(why) = store.unavailable().await {
                return Err(BuildFailure::transient(why));
            }
            in_sandbox(
                root,
                store,
                grants,
                driver.egress_refusal(),
                harness,
                build,
                steps,
            )
            .await
        }
        Way::Lacking(why) => Err(BuildFailure {
            error: why,
            ..Default::default()
        }),
    }
}

/// Run `steps` in a sandbox of `root`'s on `steps.base`, held to
/// `steps.hosts` through `grants`, then snapshot it as `build.tag`. `store`
/// pins what the snapshot is named by, where the runtime does not name it by
/// digest itself.
async fn in_sandbox(
    root: Arc<dyn Driver>,
    store: &dyn ImageStore,
    grants: &crate::gateway::proxy::Grants,
    refusal: crate::gateway::proxy::Refusal,
    harness: &str,
    build: ImageBuild<'_>,
    steps: &StepsBuild<'_>,
) -> Result<BuiltImage, BuildFailure> {
    let failure = |error: String, log: &str| BuildFailure {
        error,
        log_tail: log_tail(log.as_bytes()),
        ..Default::default()
    };
    let serving = BuildEgress::serve(grants, refusal, steps.hosts).await?;
    let server = crate::runner::protocol::node_server()
        .map_err(|error| BuildFailure::transient(format!("build sandbox: {error}")))?;
    let id = uuid::Uuid::now_v7().simple().to_string();
    let name = crate::config::resource_name(&format!("b-{}", &id[id.len() - 12..]));
    let built = async {
        let held = Held::start(root, harness, None, server, &name, steps.base, &[])
            .await
            .map_err(|error| failure(error, ""))?;
        let tunnel = crate::runner::tunnels::TunnelSpec::loopback(
            "build-egress",
            BUILD_PROXY_PORT,
            tracon_sandbox::node::Endpoint::Tcp(format!("127.0.0.1:{}", serving.port)),
        );
        if let Err(error) = held.open_tunnels(&[tunnel]).await {
            held.finish().await;
            return Err(failure(format!("build egress tunnel: {error}"), ""));
        }
        let (log, failed) =
            run_steps(&held, steps.steps, &serving.proxy(BUILD_PROXY_PORT), &name).await;
        let image = match failed {
            Some(error) => Err(error),
            None => held.snapshot(build.tag, build.labels).await,
        };
        held.finish().await;
        let image = match image {
            Ok(image) if image.contains("@sha256:") => image,
            Ok(image) => store.identity(&image).await.ok_or_else(|| {
                failure(format!("the runtime reported no digest for {image}"), &log)
            })?,
            Err(error) => return Err(failure(error, &log)),
        };
        Ok(BuiltImage {
            image,
            log_tail: log_tail(log.as_bytes()),
        })
    };
    // The sandbox is removed when its future is dropped at the deadline.
    match tokio::time::timeout(build.timeout, built).await {
        Ok(built) => built,
        Err(_) => Err(failure(
            format!(
                "the build did not finish in {} minutes",
                build.timeout.as_secs() / 60
            ),
            "",
        )),
    }
}

/// Run `steps` in `held`, in turn, each with the grant's `proxy`; what they
/// printed, and the first that failed.
async fn run_steps(
    held: &Held,
    steps: &[String],
    proxy: &str,
    name: &str,
) -> (String, Option<String>) {
    let mut log = String::new();
    for (at, step) in steps.iter().enumerate() {
        let number = at + 1;
        log.push_str(&format!("#{number} RUN {step}\n"));
        let cmd = RunnerCommand {
            argv: vec!["/bin/sh".into(), "-ec".into(), step.clone()],
            env: vec![("HOME".into(), STEPS_HOME.into())],
            secret_env: crate::runner::SecretEnv::new(
                BUILD_PROXY_VARS
                    .iter()
                    .map(|var| (var.to_string(), proxy.to_string()))
                    .collect(),
            ),
            workdir: Some("/work".into()),
            name: format!("{name}-{number}"),
            ..Default::default()
        };
        match held.run_capture(cmd).await {
            Ok(out) => {
                log.push_str(&String::from_utf8_lossy(&out.stdout));
                log.push_str(&String::from_utf8_lossy(&out.stderr));
                if !out.status.success() {
                    let code = out.status.code().unwrap_or(-1);
                    return (
                        log,
                        Some(format!("build step {number} failed (exit {code})")),
                    );
                }
            }
            Err(error) => return (log, Some(format!("build step {number}: {error}"))),
        }
    }
    (log, None)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use tracon_sandbox::node::{SandboxConn, SandboxServer};

    use super::{way, Way};
    use crate::boundary::{
        Backend, BuildFailure, BuiltImage, ImageBuild, ImageBuilder, ImageStore, StepsBuild,
    };
    use crate::driver::testing::Sandboxes;
    use crate::driver::{CreateSpec, Driver, Handle, ProviderError, SnapshotId, Snapshots, Status};

    /// A runtime offering what it is told to. Its sandboxes are never made:
    /// each one asked for is recorded, with the image it would start from
    /// and whether it was asked of the root driver, and refused.
    #[derive(Clone, Default)]
    struct Offering {
        store: bool,
        root: bool,
        snapshots: bool,
        /// A builder, and whether it builds steps itself.
        builder: Option<bool>,
        is_root: bool,
        asked: Arc<Mutex<Vec<(String, String, bool)>>>,
    }

    #[async_trait]
    impl Sandboxes for Offering {
        async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
            let name = spec.name.unwrap_or_default().to_string();
            self.asked
                .lock()
                .unwrap()
                .push((name, spec.image.to_string(), self.is_root));
            Err(ProviderError::Failed("no sandbox here".into()))
        }
        async fn connect(
            &self,
            handle: &Handle,
            _: &SandboxServer,
            _: Duration,
        ) -> Result<SandboxConn, ProviderError> {
            Err(ProviderError::NotFound(handle.0.clone()))
        }
        async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
            Err(ProviderError::NotFound(handle.0.clone()))
        }
        async fn destroy(&self, _: &Handle) -> Result<(), ProviderError> {
            Ok(())
        }
        fn snapshots(&self) -> Option<&dyn Snapshots> {
            self.snapshots.then_some(self as &dyn Snapshots)
        }
        fn as_root(&self) -> Option<Arc<dyn Driver>> {
            self.root.then(|| {
                Arc::new(Offering {
                    is_root: true,
                    ..self.clone()
                }) as Arc<dyn Driver>
            })
        }
        fn image_store(&self) -> Option<&dyn ImageStore> {
            self.store.then_some(self as &dyn ImageStore)
        }
        fn builder(&self) -> Option<&dyn ImageBuilder> {
            self.builder.map(|_| self as &dyn ImageBuilder)
        }
    }

    #[async_trait]
    impl Snapshots for Offering {
        async fn snapshot_as(
            &self,
            _: &Handle,
            reference: &str,
            _: &[(String, String)],
        ) -> Result<SnapshotId, ProviderError> {
            Ok(SnapshotId(reference.into()))
        }
    }

    #[async_trait]
    impl ImageStore for Offering {
        async fn exists(&self, _: &str) -> bool {
            true
        }
        async fn identity(&self, image: &str) -> Option<String> {
            Some(image.into())
        }
        async fn remove(&self, _: &str) {}
    }

    #[async_trait]
    impl ImageBuilder for Offering {
        async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure> {
            Ok(BuiltImage {
                image: format!("{}@sha256:{}", build.tag, "b".repeat(64)),
                log_tail: "built by the builder".into(),
            })
        }
        fn builds_steps(&self) -> bool {
            self.builder == Some(true)
        }
    }

    fn boundary(offering: Offering) -> crate::driver::Boundary {
        crate::driver::Boundary::new(
            &Arc::new(crate::config::Config::default()),
            Arc::new(offering),
            &crate::driver::Ctx::default(),
        )
    }

    fn named(way: Way<'_>) -> String {
        match way {
            Way::Builder(_) => "builder".into(),
            Way::Sandbox { .. } => "sandbox".into(),
            Way::Lacking(why) => why,
        }
    }

    /// A builder that builds steps builds them; otherwise a root sandbox and
    /// a snapshot do, with or without a builder for Dockerfiles; otherwise
    /// the runtime says what it lacks.
    #[test]
    fn how_steps_are_built_is_what_the_driver_offers() {
        let sandboxed = Offering {
            store: true,
            root: true,
            snapshots: true,
            ..Default::default()
        };
        let cases = [
            (
                Offering {
                    store: true,
                    builder: Some(true),
                    ..Default::default()
                },
                "builder",
            ),
            (sandboxed.clone(), "sandbox"),
            (
                Offering {
                    builder: Some(false),
                    ..sandboxed.clone()
                },
                "sandbox",
            ),
            (
                Offering {
                    builder: Some(true),
                    ..sandboxed.clone()
                },
                "builder",
            ),
            (
                Offering {
                    store: true,
                    snapshots: true,
                    builder: Some(false),
                    ..Default::default()
                },
                "the podman runtime cannot build `build` steps: it has no image builder that \
                 builds them, and no sandbox it can run as root and snapshot",
            ),
            (
                Offering {
                    store: true,
                    root: true,
                    ..Default::default()
                },
                "the podman runtime cannot build `build` steps: it has no image builder that \
                 builds them, and no sandbox it can run as root and snapshot",
            ),
            (
                Offering {
                    root: true,
                    snapshots: true,
                    ..Default::default()
                },
                "the podman runtime cannot build images",
            ),
            (
                Offering::default(),
                "the podman runtime cannot build images",
            ),
        ];
        for (offering, said) in cases {
            let described = format!(
                "store {} root {} snapshots {} builder {:?}",
                offering.store, offering.root, offering.snapshots, offering.builder
            );
            assert_eq!(named(way(&offering)), said, "{described}");
        }
    }

    /// A runtime with a root sandbox, a snapshot and an image store and no
    /// builder serves a repository's `build` steps and its `prepare`: the
    /// steps go to a sandbox of the root driver's, made from the pinned
    /// base. One with none of them is refused, saying so.
    #[tokio::test]
    async fn a_runtime_with_no_builder_builds_steps_in_a_root_sandbox() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let backend = boundary(Offering {
            store: true,
            root: true,
            snapshots: true,
            asked: asked.clone(),
            ..Default::default()
        });
        let makers = crate::repo_image::Makers::of(&backend).expect("it keeps images");
        assert!(makers.builder.is_none());
        assert!(backend.preparer().is_some(), "a `prepare` is served");
        let stage = tempfile::tempdir().unwrap();
        let built = makers
            .steps
            .expect("build steps are served")
            .build_steps(
                ImageBuild {
                    tag: "localhost/scratch-repo-a:t",
                    containerfile: &stage.path().join("Steps.Containerfile"),
                    context: stage.path(),
                    labels: &[],
                    timeout: Duration::from_secs(30),
                },
                &StepsBuild {
                    base: "base@sha256:aa",
                    steps: &["true".into()],
                    hosts: &[],
                },
            )
            .await
            .unwrap_err();
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "{asked:?}");
        let (name, image, root) = &asked[0];
        assert!(name.contains("-b-"), "{name}");
        assert_eq!((image.as_str(), *root), ("base@sha256:aa", true));
        assert_eq!(
            built.error,
            format!("start sandbox {name}: no sandbox here"),
            "{built:?}"
        );

        let none = boundary(Offering::default());
        assert!(crate::repo_image::Makers::of(&none).is_none());
        assert_eq!(
            none.steps_builder().err().as_deref(),
            Some("the podman runtime cannot build images")
        );
        assert!(none.preparer().is_none());
    }
}
