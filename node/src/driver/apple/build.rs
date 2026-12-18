//! A repository's image on a Mac: `container build` for a Containerfile, in
//! BuildKit's builder VM, and a repository's `build` steps in a sandbox of
//! their own, committed. Also the builder VM's own upkeep, which `tracon gc`
//! measures and reclaims.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

use super::cli::{CliError, ContainerCli};
use super::AppleDriver;
use crate::boundary::{log_tail, BuildFailure, BuiltImage, ImageBuild, ImageBuilder, Presence};
use crate::driver::Driver;
use crate::runner::{Runner as _, RunnerCommand};

/// Where a build's steps reach their grant, on the build sandbox's loopback.
const BUILD_PROXY_PORT: u16 = 3128;

/// Who is using `container`'s builder VM. `container build` starts BuildKit's
/// builder (two CPUs and 2 GB, held for good) and leaves it running; the
/// builds that started it stop it when the last of them is over. A builder
/// that was running before them, someone else's, is left as it was.
///
/// It is also the gate a reclaim of the builder takes ([`reclaim_builder`]):
/// every build holds it shared, so a reclaim is refused while one runs and a
/// build asked for during a reclaim waits for it.
#[derive(Default)]
pub struct BuilderUse(std::sync::Mutex<BuilderState>, tokio::sync::RwLock<()>);

#[derive(Default)]
struct BuilderState {
    builds: usize,
    stop_after: bool,
}

/// Every build this process runs; a test holds a use of its own.
pub static BUILDER: BuilderUse = BuilderUse(
    std::sync::Mutex::new(BuilderState {
        builds: 0,
        stop_after: false,
    }),
    tokio::sync::RwLock::const_new(()),
);

/// One build's share of the builder: a build dropped before it finishes
/// leaves the builder to the next one to finish.
struct BuilderLease<'a>(&'a BuilderUse);

impl Drop for BuilderLease<'_> {
    fn drop(&mut self) {
        let mut state = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        state.builds = state.builds.saturating_sub(1);
    }
}

impl BuilderUse {
    /// Run `build`, a `container build`, and stop the builder after it when
    /// it is the last build and the builder was stopped when the first began.
    pub async fn building<T>(
        &self,
        cli: &dyn ContainerCli,
        build: impl std::future::Future<Output = T>,
    ) -> T {
        // Waits while the builder is being reclaimed.
        let _gate = self.1.read().await;
        // A build dropped before it finished (its deadline) leaves
        // `stop_after` to the next build, which stops what it started.
        let ask = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            state.builds += 1;
            state.builds == 1 && !state.stop_after
        };
        let lease = BuilderLease(self);
        if ask && !builder_running(cli).await {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).stop_after = true;
        }
        let out = build.await;
        let stop = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let last = state.builds == 1;
            let stop = last && std::mem::take(&mut state.stop_after);
            drop(state);
            stop
        };
        drop(lease);
        if stop {
            let args = ["builder".to_string(), "stop".to_string()];
            match cli.run(&args).await {
                Ok(_) => tracing::debug!("stopped container's builder after the build"),
                Err(error) => tracing::warn!(%error, "could not stop container's builder"),
            }
        }
        out
    }
}

/// The name `container` gives its one builder VM.
pub const BUILDER_NAME: &str = "buildkit";

/// Where `container` keeps the builder VM's disk, under its application
/// root. Taken from where #1410 found it on a Mac running `container` 1.7;
/// a release that moves it reads as "could not find its disk".
pub fn builder_disk() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Library/Application Support/com.apple.container/containers")
        .join(BUILDER_NAME)
        .join("rootfs.ext4")
}

/// The bytes a file holds on disk: its allocated blocks, not its length.
/// The builder's disk is sparse (513 GB long with 63 GB allocated, #1410).
pub fn allocated_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().map(|m| m.blocks() * 512)
}

/// The builder VM as `builder status` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuilderStatus {
    /// No builder: none was made, or it was deleted.
    Absent,
    Stopped,
    Running,
    /// Its status could not be read: treated as running.
    Unknown,
}

/// The builder's state, from `container builder status --format json`.
pub async fn builder_state(cli: &dyn ContainerCli) -> BuilderStatus {
    let args: Vec<String> = ["builder", "status", "--format", "json"]
        .iter()
        .map(|a| a.to_string())
        .collect();
    match cli.run(&args).await {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(status) => {
                let builders: Vec<_> = status.as_array().into_iter().flatten().collect();
                if builders.is_empty() {
                    BuilderStatus::Absent
                } else if builders.iter().any(|b| b["status"]["state"] != "stopped") {
                    BuilderStatus::Running
                } else {
                    BuilderStatus::Stopped
                }
            }
            Err(_) => BuilderStatus::Unknown,
        },
        Err(CliError::Failed(text)) if text.contains("not found") => BuilderStatus::Absent,
        Err(_) => BuilderStatus::Unknown,
    }
}

/// What the builder's cache holds, as `tracon gc` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderCache {
    pub state: BuilderStatus,
    /// Its disk's allocated size on the host, when its disk was found.
    pub on_disk: Option<u64>,
    /// What BuildKit inside counts (`buildctl du`), read only when the
    /// builder is already running: a measure never starts it.
    pub in_buildkit: Option<String>,
}

/// Measure the builder without changing it: never started, stopped or
/// pruned.
pub async fn measure_builder(cli: &dyn ContainerCli, disk: &Path) -> BuilderCache {
    let state = builder_state(cli).await;
    let in_buildkit = match state {
        BuilderStatus::Running => {
            let args: Vec<String> = ["exec", BUILDER_NAME, "buildctl", "du"]
                .iter()
                .map(|a| a.to_string())
                .collect();
            cli.run(&args)
                .await
                .ok()
                .and_then(|out| buildctl_total(&out))
        }
        _ => None,
    };
    BuilderCache {
        state,
        on_disk: allocated_bytes(disk),
        in_buildkit,
    }
}

/// The `Total:` line of `buildctl du`, as BuildKit wrote it (`31.4GB`).
pub fn buildctl_total(out: &str) -> Option<String> {
    out.lines()
        .find_map(|line| line.trim().strip_prefix("Total:"))
        .map(|total| total.trim().to_string())
        .filter(|total| !total.is_empty())
}

/// Delete the builder VM and its cache, and say how many bytes of host disk
/// that returned. Only a stopped builder is deleted: one running while this
/// node builds is in use, and one running while it does not is someone
/// else's (their own `container build`, another node's), as is one whose
/// status cannot be read. Builds this node asks for meanwhile wait.
/// `container` makes the builder again at the next build.
pub async fn reclaim_builder(
    using: &BuilderUse,
    cli: &dyn ContainerCli,
    disk: &Path,
) -> Result<u64, String> {
    let Ok(_gate) = using.1.try_write() else {
        return Err("this node is building an image; ask again once its builds are over".into());
    };
    match builder_state(cli).await {
        BuilderStatus::Absent => return Ok(0),
        BuilderStatus::Stopped => {}
        BuilderStatus::Running => {
            return Err(
                "the builder is running and this node is not building, so someone \
                 else's build is using it; once it is idle, `container builder stop` and ask again"
                    .into(),
            )
        }
        BuilderStatus::Unknown => {
            return Err("the builder's status could not be read, so it is taken as running".into())
        }
    }
    let before = allocated_bytes(disk).unwrap_or(0);
    let args: Vec<String> = ["builder", "delete"]
        .iter()
        .map(|a| a.to_string())
        .collect();
    cli.run(&args)
        .await
        .map_err(|e| format!("container builder delete: {e}"))?;
    let after = allocated_bytes(disk).unwrap_or(0);
    Ok(before.saturating_sub(after))
}

/// Whether `container`'s builder VM is running. One that cannot be read is
/// taken as running, so it is never stopped on a guess.
async fn builder_running(cli: &dyn ContainerCli) -> bool {
    !matches!(
        builder_state(cli).await,
        BuilderStatus::Absent | BuilderStatus::Stopped
    )
}

impl AppleDriver {
    /// The driver a repository's build steps run with: as root, with no
    /// environment of the node's (the steps get the base's own, and the
    /// grant's proxy per command), and no service bundles.
    pub(super) fn build_driver(&self) -> AppleDriver {
        let options = super::AppleOptions {
            limit: None,
            proxy_port: None,
            env: Vec::new(),
            service_bundles: Vec::new(),
            user: Some("0:0".into()),
            ..self.options.clone()
        };
        AppleDriver {
            options,
            ..self.clone()
        }
    }

    /// Run `steps` in `held`, in turn, each with the grant's `proxy`; what
    /// they printed, and the first that failed.
    async fn run_steps(
        held: &crate::sandbox_images::Held,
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
                secret_env: crate::runner::SecretEnv::new(
                    crate::boundary::BUILD_PROXY_VARS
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
}

#[async_trait]
impl ImageBuilder for AppleDriver {
    async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure> {
        let mut args: Vec<String> = vec!["build".into(), "--progress".into(), "plain".into()];
        for (name, value) in build.labels {
            args.push("--label".into());
            args.push(format!("{name}={value}"));
        }
        args.extend([
            "-f".into(),
            build.containerfile.to_string_lossy().into_owned(),
            "-t".into(),
            build.tag.to_string(),
            build.context.to_string_lossy().into_owned(),
        ]);
        let failure = |error: String, log: &str| BuildFailure {
            error,
            log_tail: log_tail(log.as_bytes()),
            ..Default::default()
        };
        // The CLI is killed when its future is dropped at the deadline.
        let run = tokio::time::timeout(build.timeout, self.cli.run(&args));
        let log = match BUILDER.building(self.cli.as_ref(), run).await {
            Ok(Ok(out)) => out,
            Ok(Err(CliError::Failed(log))) => {
                return Err(failure("container build failed".into(), &log))
            }
            Ok(Err(CliError::Spawn(error))) => {
                return Err(BuildFailure::transient(format!("container build: {error}")))
            }
            Err(_) => {
                return Err(failure(
                    format!(
                        "the build did not finish in {} minutes",
                        build.timeout.as_secs() / 60
                    ),
                    "",
                ))
            }
        };
        match self.pin_locally(build.tag).await {
            Some(image) => Ok(BuiltImage {
                image,
                log_tail: log_tail(log.as_bytes()),
            }),
            None => Err(failure(
                format!("container reported no digest for {}", build.tag),
                &log,
            )),
        }
    }

    /// `container build` runs in a builder VM with a network of its own,
    /// which nothing here can hold to a list. So the steps run instead in a
    /// sandbox from the base, as root, whose one way out is a tunnel to a
    /// listener of this build's own serving a grant of exactly the steps'
    /// hosts; the sandbox is then committed and configured as the base is.
    async fn build_steps(
        &self,
        build: ImageBuild<'_>,
        steps: &crate::boundary::StepsBuild<'_>,
    ) -> Result<BuiltImage, BuildFailure> {
        if let Some(why) = AppleDriver::unavailable(self).await {
            return Err(BuildFailure::transient(why));
        }
        let failure = |error: String, log: &str| BuildFailure {
            error,
            log_tail: log_tail(log.as_bytes()),
            ..Default::default()
        };
        let serving = crate::boundary::BuildEgress::serve(
            &self.grants,
            Driver::egress_refusal(self),
            steps.hosts,
        )
        .await?;
        let server = crate::runner::protocol::node_server()
            .map_err(|error| BuildFailure::transient(format!("build sandbox: {error}")))?;
        let id = uuid::Uuid::now_v7().simple().to_string();
        let name = crate::config::resource_name(&format!("b-{}", &id[id.len() - 12..]));
        let built = async {
            let held = crate::sandbox_images::Held::start(
                Arc::new(self.build_driver()),
                &self.cfg.harness.id,
                None,
                server,
                &name,
                steps.base,
                &[],
            )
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
                Self::run_steps(&held, steps.steps, &serving.proxy(BUILD_PROXY_PORT), &name).await;
            let image = match failed {
                Some(error) => Err(error),
                None => held.snapshot(build.tag, build.labels).await,
            };
            held.finish().await;
            image
                .map(|image| BuiltImage {
                    image,
                    log_tail: log_tail(log.as_bytes()),
                })
                .map_err(|error| failure(error, &log))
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

    async fn exists(&self, image: &str) -> bool {
        self.identity_of(image).await.is_some()
    }

    async fn identity(&self, image: &str) -> Option<String> {
        self.identity_of(image).await
    }

    /// `image`, and when it is pinned every other name the store holds it
    /// by: a pinned image here is also tagged, and the tag would keep it.
    async fn remove(&self, image: &str) {
        let mut names = vec![image.to_string()];
        if let Some((name, digest)) = image.split_once('@') {
            names.extend(
                self.references()
                    .await
                    .into_iter()
                    .filter(|(held, at)| at == digest && super::setup::image_name(held) == name)
                    .map(|(held, _)| held),
            );
        }
        names.sort();
        names.dedup();
        for name in names {
            let _ = self.container(&["image", "delete", &name]).await;
        }
    }

    async fn presence(&self, image: &str) -> Presence {
        if self.unavailable().await.is_some() {
            return Presence::Unknown;
        }
        match self.exists(image).await {
            true => Presence::Present,
            false => Presence::Absent,
        }
    }

    async fn unavailable(&self) -> Option<String> {
        AppleDriver::unavailable(self).await
    }
}

/// `container`'s builder VM as one item: its disk's allocated size, and
/// with `builder` and `apply`, deleted while it is stopped
/// ([`reclaim_builder`]).
pub async fn builder_item(
    cli: &dyn ContainerCli,
    disk: &Path,
    sweep: &crate::gc::Sweep,
) -> crate::gc::Item {
    let measured = measure_builder(cli, disk).await;
    let size = match (&measured.on_disk, measured.state) {
        (Some(bytes), _) => format!("{} on this Mac's disk", crate::gc_schedule::bytes(*bytes)),
        (None, BuilderStatus::Absent) => "no builder".to_string(),
        (None, _) => format!("could not measure it: no disk at {}", disk.display()),
    };
    let inside = measured
        .in_buildkit
        .as_ref()
        .map(|total| format!(", {total} counted inside BuildKit"))
        .unwrap_or_default();
    let shared = "container's one builder, shared with your own `container build` and \
                  anything else on this Mac that builds";
    let (remove, why) = match (measured.state, sweep.builder) {
        (BuilderStatus::Absent, _) => (false, "nothing to reclaim".to_string()),
        (_, false) => (
            false,
            "`tracon gc --builder --apply` deletes it while it is stopped".to_string(),
        ),
        (BuilderStatus::Stopped, true) => (
            true,
            "deleted while stopped; the next build makes it again with an empty cache, \
             which drops the cache of your own builds too"
                .to_string(),
        ),
        (BuilderStatus::Running, true) => (
            false,
            "kept: it is running, so a build is using it; ask again once it is stopped".to_string(),
        ),
        (BuilderStatus::Unknown, true) => (
            false,
            "kept: its status could not be read, so it is taken as running".to_string(),
        ),
    };
    let mut item = crate::gc::item(
        "builder",
        format!("container builder ({BUILDER_NAME})"),
        remove,
        format!("{size}{inside}; {shared}; {why}"),
    );
    item.size = measured.on_disk;
    if remove && sweep.apply {
        match reclaim_builder(&BUILDER, cli, disk).await {
            Ok(freed) => {
                item.removed = true;
                item.freed = Some(freed);
            }
            Err(error) => item.error = Some(error),
        }
    }
    item
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// `container` answering for a builder in `state`; `delete` removes
    /// its disk.
    struct AppleBuilder {
        state: Mutex<&'static str>,
        disk: PathBuf,
        deleted: Mutex<bool>,
    }

    #[async_trait::async_trait]
    impl ContainerCli for AppleBuilder {
        async fn run(&self, args: &[String]) -> Result<String, CliError> {
            match args[1].as_str() {
                "status" => Ok(serde_json::json!([
                    {"id": "buildkit", "status": {"state": *self.state.lock().unwrap()}}
                ])
                .to_string()),
                "delete" => {
                    *self.deleted.lock().unwrap() = true;
                    std::fs::remove_file(&self.disk).unwrap();
                    Ok(String::new())
                }
                _ => Ok(String::new()),
            }
        }
    }

    fn apple_builder_in(state: &'static str) -> (AppleBuilder, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().join("rootfs.ext4");
        std::fs::write(&disk, vec![1u8; 128 * 1024]).unwrap();
        (
            AppleBuilder {
                state: Mutex::new(state),
                disk,
                deleted: Mutex::new(false),
            },
            dir,
        )
    }

    /// The builder is always listed with its size, and nothing short of
    /// `--builder --apply` touches it.
    #[tokio::test]
    async fn the_builder_is_listed_and_only_reclaimed_when_asked() {
        let (cli, _dir) = apple_builder_in("stopped");
        let plain = crate::gc::Sweep {
            apply: true,
            caches: true,
            ..Default::default()
        };
        let listed = builder_item(&cli, &cli.disk, &plain).await;
        assert_eq!(listed.kind, "builder");
        assert!(!listed.remove && !listed.removed, "{listed:?}");
        assert!(listed.size.unwrap() > 0);
        assert!(listed.reason.contains("--builder"), "{}", listed.reason);
        assert!(listed.reason.contains("shared"), "{}", listed.reason);
        assert!(!*cli.deleted.lock().unwrap());

        let preview = crate::gc::Sweep {
            builder: true,
            ..Default::default()
        };
        let previewed = builder_item(&cli, &cli.disk, &preview).await;
        assert!(previewed.remove && !previewed.removed);
        assert!(!*cli.deleted.lock().unwrap(), "a preview deletes nothing");

        let asked = crate::gc::Sweep {
            builder: true,
            apply: true,
            ..Default::default()
        };
        let size = previewed.size;
        let reclaimed = builder_item(&cli, &cli.disk, &asked).await;
        assert!(reclaimed.removed, "{reclaimed:?}");
        assert_eq!(reclaimed.freed, size);
    }

    /// A running builder is kept with the reason, even when asked.
    #[tokio::test]
    async fn a_running_builder_is_kept_when_asked() {
        let (cli, _dir) = apple_builder_in("running");
        let asked = crate::gc::Sweep {
            builder: true,
            apply: true,
            ..Default::default()
        };
        let item = builder_item(&cli, &cli.disk, &asked).await;
        assert!(!item.remove && !item.removed, "{item:?}");
        assert!(item.reason.contains("running"), "{}", item.reason);
        assert!(!*cli.deleted.lock().unwrap());
    }

    /// `container builder status --format json` with the builder `state`, or
    /// nothing for `builder stop`.
    pub(crate) fn builder_status(args: &[String], state: &str) -> String {
        match args[1].as_str() {
            "status" => {
                serde_json::json!([{"id": "buildkit", "status": {"state": state}}]).to_string()
            }
            "stop" => String::new(),
            other => panic!("unexpected container builder {other}"),
        }
    }

    /// A builder whose state the builds change, as `container`'s does.
    #[derive(Default)]
    struct Builder {
        running: Mutex<bool>,
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ContainerCli for Builder {
        async fn run(&self, args: &[String]) -> Result<String, CliError> {
            self.calls.lock().unwrap().push(args[..2].join(" "));
            let state = match *self.running.lock().unwrap() {
                true => "running",
                false => "stopped",
            };
            if args[1] == "stop" {
                *self.running.lock().unwrap() = false;
            }
            Ok(builder_status(args, state))
        }
    }

    /// A builder in a given state, whose `delete` removes its disk.
    struct Kept {
        state: Mutex<&'static str>,
        disk: PathBuf,
        calls: Mutex<Vec<String>>,
    }

    impl Kept {
        fn new(state: &'static str) -> (Self, tempfile::TempDir) {
            let dir = tempfile::tempdir().unwrap();
            let disk = dir.path().join("rootfs.ext4");
            std::fs::write(&disk, vec![1u8; 256 * 1024]).unwrap();
            let kept = Kept {
                state: Mutex::new(state),
                disk,
                calls: Mutex::new(Vec::new()),
            };
            (kept, dir)
        }
    }

    #[async_trait]
    impl ContainerCli for Kept {
        async fn run(&self, args: &[String]) -> Result<String, CliError> {
            self.calls.lock().unwrap().push(args.join(" "));
            let state = *self.state.lock().unwrap();
            match (args[0].as_str(), args.get(1).map(String::as_str)) {
                ("builder", Some("status")) => match state {
                    "absent" => Ok("[]".into()),
                    "unreadable" => Ok("not json".into()),
                    state => Ok(builder_status(args, state)),
                },
                ("builder", Some("stop")) => Ok(String::new()),
                ("builder", Some("delete")) => {
                    std::fs::remove_file(&self.disk).unwrap();
                    *self.state.lock().unwrap() = "absent";
                    Ok(String::new())
                }
                ("exec", _) => Ok("ID\tRECLAIMABLE\tSIZE\nTotal:\t31.4GB\n".into()),
                other => panic!("unexpected container {other:?}"),
            }
        }
    }

    /// A stopped builder is deleted, and what its disk held on the host is
    /// what is reported freed.
    #[tokio::test]
    async fn a_stopped_builder_is_deleted_and_its_disk_counted_freed() {
        let (cli, _dir) = Kept::new("stopped");
        let using = BuilderUse::default();
        let on_disk = allocated_bytes(&cli.disk).unwrap();
        assert!(on_disk > 0);
        let freed = reclaim_builder(&using, &cli, &cli.disk).await.unwrap();
        assert_eq!(freed, on_disk);
        assert!(cli
            .calls
            .lock()
            .unwrap()
            .contains(&"builder delete".to_string()));
        // Gone: nothing more to do.
        assert_eq!(reclaim_builder(&using, &cli, &cli.disk).await, Ok(0));
    }

    /// A running builder is someone's build, this node's or another's, and
    /// one whose status cannot be read is taken as running: neither is
    /// touched.
    #[tokio::test]
    async fn a_running_or_unreadable_builder_is_refused_with_the_reason() {
        for state in ["running", "unreadable"] {
            let (cli, _dir) = Kept::new(state);
            let refused = reclaim_builder(&BuilderUse::default(), &cli, &cli.disk)
                .await
                .unwrap_err();
            assert!(refused.contains("running"), "{state}: {refused}");
            assert!(
                !cli.calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|c| c == "builder delete"),
                "{state}"
            );
        }
    }

    /// While this node builds, a reclaim is refused; while a reclaim runs,
    /// a build waits for it.
    #[tokio::test]
    async fn a_reclaim_and_this_nodes_builds_hold_each_other_off() {
        let (cli, _dir) = Kept::new("stopped");
        let using = BuilderUse::default();
        let building = using.1.read().await;
        let refused = reclaim_builder(&using, &cli, &cli.disk).await.unwrap_err();
        assert!(refused.contains("building"), "{refused}");
        drop(building);

        let reclaiming = using.1.write().await;
        let waited =
            tokio::time::timeout(Duration::from_millis(50), using.building(&cli, async { 1 }))
                .await;
        assert!(waited.is_err(), "a build waits for the reclaim");
        drop(reclaiming);
        assert_eq!(using.building(&cli, async { 1 }).await, 1);
    }

    /// Measuring never starts, stops or deletes the builder; BuildKit's own
    /// count is read only from one already running.
    #[tokio::test]
    async fn measuring_the_builder_changes_nothing() {
        let (cli, _dir) = Kept::new("running");
        let measured = measure_builder(&cli, &cli.disk).await;
        assert_eq!(measured.state, BuilderStatus::Running);
        assert_eq!(measured.in_buildkit.as_deref(), Some("31.4GB"));
        assert!(measured.on_disk.unwrap() > 0);
        let (stopped, _dir) = Kept::new("stopped");
        let measured = measure_builder(&stopped, &stopped.disk).await;
        assert_eq!(measured.in_buildkit, None);
        for calls in [&cli.calls, &stopped.calls] {
            assert!(
                calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|c| c.starts_with("builder status")
                        || c.starts_with("exec buildkit buildctl du")),
                "{calls:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_builds_that_started_the_builder_stop_it_and_leave_a_running_one() {
        let builder = Builder::default();
        let using = BuilderUse::default();
        // Two builds at once: the builder stops after the second, not the
        // first.
        let (first_done, first_go) = tokio::sync::oneshot::channel::<()>();
        let build = |wait: Option<tokio::sync::oneshot::Receiver<()>>| async {
            *builder.running.lock().unwrap() = true;
            if let Some(wait) = wait {
                wait.await.unwrap();
            }
        };
        let (second, ()) = tokio::join!(using.building(&builder, build(Some(first_go))), async {
            using.building(&builder, build(None)).await;
            assert!(
                !builder
                    .calls
                    .lock()
                    .unwrap()
                    .contains(&"builder stop".into()),
                "another build is still running"
            );
            first_done.send(()).unwrap();
        });
        let _: () = second;
        let calls = builder.calls.lock().unwrap().clone();
        assert_eq!(calls, ["builder status", "builder stop"], "{calls:?}");
        assert!(!*builder.running.lock().unwrap());

        // Running before: someone else's, left running.
        *builder.running.lock().unwrap() = true;
        builder.calls.lock().unwrap().clear();
        using.building(&builder, build(None)).await;
        assert_eq!(*builder.calls.lock().unwrap(), ["builder status"]);
        assert!(*builder.running.lock().unwrap());

        // A build dropped before it finished leaves no count behind.
        *builder.running.lock().unwrap() = false;
        builder.calls.lock().unwrap().clear();
        let (_never, wait) = tokio::sync::oneshot::channel::<()>();
        let dropped = using.building(&builder, build(Some(wait)));
        let _ = tokio::time::timeout(std::time::Duration::from_millis(20), dropped).await;
        using.building(&builder, build(None)).await;
        // The next build stops the builder the dropped one started.
        let calls = builder.calls.lock().unwrap().clone();
        assert_eq!(calls, ["builder status", "builder stop"], "{calls:?}");
        assert!(!*builder.running.lock().unwrap());
    }
}
