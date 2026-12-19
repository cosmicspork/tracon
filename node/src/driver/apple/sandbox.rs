//! Apple Containerization: one lightweight VM per sandbox, made with Apple's
//! `container` CLI on a macOS host.
//!
//! **Route.** A sandbox runs with `--network none` and no resolver, so it has
//! only `lo`. Its one way out is a unix socket published with
//! `--publish-socket`, which `container` relays over vsock from a listener
//! inside the VM to a socket file on the host. The relay runs only that way
//! round, so `tracon-sandbox` listens (`TRACON_SANDBOX_LISTEN`) and the
//! node connects in at [`AppleDriver::node_socket`];
//! TLS, the pin and the token are as on every other provider. The
//! supervisor listens for the whole run, and when the connection drops the
//! node connects in again with nothing new: the sandbox proves its run's
//! resume secret. A process in the VM that connects to the socket is not the
//! node (its certificate does not match the pin) and is dropped without
//! ending the run. A node listening on the host's vmnet
//! address is no alternative: the application firewall or an endpoint
//! agent's network extension may hold an unsigned binary's traffic there,
//! and an `--internal` network exposes every host service listening on all
//! interfaces.
//!
//! **Bundle.** The harness bundle is mounted read-only at `/opt/tracon`, and
//! the sandbox's entrypoint is the `tracon-sandbox` in it, so the image needs
//! nothing of ours.
//!
//! **Token.** The bootstrap reaches the CLI in an env file the node removes
//! as soon as the container starts, keeping it out of every process's argv.
//! `container` keeps the environment in the container's configuration until
//! the sandbox is destroyed; the token in it is spent once the sandbox has
//! connected.
//!
//! **Snapshots** are `container commit`: an image of the filesystem, not of
//! the processes, which a fork starts afresh with its own bootstrap. A
//! commit keeps the run's environment and takes no changes, so a prepared
//! snapshot ([`crate::driver::Snapshots`]) is the commit built over once
//! more with a configuration of its own; the layers are shared.
//!
//! Isolation is read back from `container inspect`, never from inside.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{AppleDriver, DESCRIBED};
use crate::driver::{CreateSpec, Observed, BUNDLE_TARGET};
use crate::provider::capabilities::{Capabilities, Dns, Route};
use crate::provider::{
    Bootstrap, Capacity, Handle, ImageIdentity, Network, ProviderError, Resources, SnapshotId,
    Status,
};
use crate::runner::Mount;

/// The supervisor, inside the bundle.
pub const SANDBOX_BIN: &str = "/opt/tracon/bin/tracon-sandbox";
/// Where `tracon-sandbox` listens for the node, inside: somewhere the
/// image's own user may bind, which `/run` is not for the base's 65532.
pub const SOCKET_INSIDE: &str = "/tmp/tracon-node.sock";
/// Marks what this driver made, for its capacity.
const LABEL: &str = "tracon.provider=apple";
/// The runtime that gives every container a VM of its own.
const RUNTIME_HANDLER: &str = "container-runtime-linux";
/// How long each step of configuring a commit as a snapshot may take:
/// rewriting its saved archive, and loading it back.
const SNAPSHOT_CONFIGURE_WITHIN: Duration = Duration::from_secs(900);
/// macOS's `sun_path`, including the terminating NUL.
const SUN_PATH_MAX: usize = 104;

/// Run as root in a sandbox before it is committed (see `densify`): every
/// regular file on the root filesystem that holds fewer blocks than its size
/// is copied densely over itself, keeping owner, mode and times. `-xdev` keeps
/// to what a commit takes, so mounts (the bundle, a cache volume) are left
/// alone. Paths travel NUL-separated; only the two leading numbers are split
/// off, so any name survives. A hard link becomes a file of its own.
pub(crate) const DENSIFY: &str = r#"n=0 failed=0
while IFS= read -r -d '' line; do
  blocks=${line%% *}; rest=${line#* }; size=${rest%% *}; path=${rest#* }
  [ "$((blocks * 512))" -lt "$size" ] || continue
  tmp="$path.tracon-dense"
  if cp -p --sparse=never -- "$path" "$tmp" && mv -f -- "$tmp" "$path"; then
    n=$((n + 1))
  else
    rm -f -- "$tmp"; failed=$((failed + 1))
  fi
done < <(find / -xdev -type f -size +4k -printf '%b %s %p\0' 2>/dev/null)
echo "densified $n failed $failed""#;

/// `DENSIFY`'s last word: files rewritten and files that could not be.
fn parse_densified(out: &str) -> Option<(u64, u64)> {
    let line = out.lines().rev().find(|l| l.starts_with("densified "))?;
    match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["densified", n, "failed", f] => Some((n.parse().ok()?, f.parse().ok()?)),
        _ => None,
    }
}

/// What the provider is configured with.
#[derive(Debug, Clone, Default)]
pub struct AppleOptions {
    /// The `container` CLI; empty for where Apple's installer puts it.
    pub bin: String,
    /// The bundle for `linux/arm64`, holding `bin/tracon-sandbox`.
    pub bundle: PathBuf,
    /// Where the published sockets go on the host. Short, because a socket
    /// path longer than 103 bytes cannot be bound, and private to the node.
    pub socket_dir: PathBuf,
    /// Most sandboxes at once; `None` for no limit of the provider's own.
    pub limit: Option<u32>,
    /// Where a harness's proxy listens on the sandbox's loopback. With it,
    /// each sandbox gets its harness's environment (its home, its proxies,
    /// where it keeps state) ahead of `env`; without it (a repository's build
    /// steps), only `env`.
    pub proxy_port: Option<u16>,
    /// Every sandbox's environment besides its bootstrap and its harness's.
    /// Never a secret: `container` keeps it in the sandbox's configuration.
    pub env: Vec<(String, String)>,
    /// What a sandbox gets when its spec says nothing: CPUs, and memory as
    /// `container` takes it (`4G`).
    pub cpus: Option<u32>,
    pub memory: String,
    /// Each catalogue service's bundle and where it is mounted, read-only,
    /// for services run under the sandbox's supervisor.
    pub service_bundles: Vec<(PathBuf, String)>,
    /// Who the supervisor, and so every command, runs as, when not the
    /// image's own user: root for a repository's build steps.
    pub user: Option<String>,
}

impl AppleOptions {
    /// A socket directory for this user under `/tmp`, which is short on every
    /// Mac, unlike `$TMPDIR`.
    pub fn default_socket_dir() -> PathBuf {
        PathBuf::from(format!("/tmp/tracon-{}", unsafe { libc::getuid() }))
    }
}

impl AppleDriver {
    pub fn options(&self) -> &AppleOptions {
        &self.options
    }

    /// Every sandbox's environment for `harness_id`: what a harness image
    /// would have set, its proxy at the tunnel, and where it keeps state.
    pub(super) fn sandbox_env(&self, harness_id: &str) -> Vec<(String, String)> {
        match self.options.proxy_port {
            Some(port) => crate::sandbox_images::harness_env(super::GATEWAY_HOST, port, harness_id)
                .into_iter()
                .chain(self.options.env.iter().cloned())
                .collect(),
            None => self.options.env.clone(),
        }
    }

    /// Where the node connects to reach the sandbox `handle` names.
    pub fn node_socket(&self, handle: &Handle) -> PathBuf {
        self.options.socket_dir.join(format!("{}.sock", handle.0))
    }

    /// Rewrites the sandbox's sparse files densely, just before a commit.
    ///
    /// `container commit` (1.6.1) drops a file's holes rather than keeping
    /// them: the file keeps its size but every byte after a hole moves up, so
    /// a linker's or `install`'s sparse output (PECL's `oci8.so`) comes back
    /// corrupt from the image. That is apple/container's bug; remove this
    /// once a release keeps holes. A failure is logged, not fatal: the
    /// commit is what it was before this pass.
    async fn densify(&self, handle: &Handle) {
        let args = [
            "exec",
            "--user",
            "0:0",
            &handle.0,
            "/bin/bash",
            "-c",
            DENSIFY,
        ];
        match self.container(&args).await {
            Ok(out) => match parse_densified(&out) {
                Some((0, 0)) => {}
                Some((rewrote, 0)) => {
                    tracing::info!(sandbox = %handle.0, rewrote, "rewrote sparse files densely before a commit")
                }
                Some((rewrote, failed)) => tracing::warn!(
                    sandbox = %handle.0, rewrote, failed,
                    "some sparse files could not be rewritten before a commit; they may be corrupt in the image"
                ),
                None => {
                    tracing::warn!(sandbox = %handle.0, output = %out.trim(), "sparse-file pass before a commit said nothing usable")
                }
            },
            Err(error) => tracing::warn!(
                sandbox = %handle.0, %error,
                "could not rewrite sparse files before a commit; any in the sandbox may be corrupt in the image"
            ),
        }
    }

    async fn inspect(&self, handle: &Handle) -> Result<Inspected, ProviderError> {
        let text = match self.container(&["inspect", &handle.0]).await {
            Ok(text) => text,
            Err(error) if error.not_found() => {
                return Err(ProviderError::NotFound(handle.0.clone()))
            }
            Err(error) => return Err(error.into()),
        };
        let mut all: Vec<Inspected> = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Failed(format!("container inspect: {e}")))?;
        match all.len() {
            1 => Ok(all.remove(0)),
            0 => Err(ProviderError::NotFound(handle.0.clone())),
            n => Err(ProviderError::Failed(format!(
                "container inspect {} returned {n} containers",
                handle.0
            ))),
        }
    }

    /// An image's digest and its `linux/arm64` configuration (`Env`, `User`,
    /// `Entrypoint` and the rest, as OCI has them).
    async fn image_config(
        &self,
        image: &str,
    ) -> Result<(String, serde_json::Value), ProviderError> {
        let text = match self.container(&["image", "inspect", image]).await {
            Ok(text) => text,
            Err(error) if error.not_found() => {
                return Err(ProviderError::NotFound(image.to_string()))
            }
            Err(error) => return Err(error.into()),
        };
        let all: Vec<serde_json::Value> = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Failed(format!("container image inspect: {e}")))?;
        let first = all
            .into_iter()
            .next()
            .ok_or_else(|| ProviderError::NotFound(image.to_string()))?;
        let digest = first["configuration"]["descriptor"]["digest"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !digest.starts_with("sha256:") {
            return Err(ProviderError::Failed(format!("{image} has no digest")));
        }
        let config = first["variants"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["platform"]["os"] == "linux" && v["platform"]["architecture"] == "arm64")
            .map(|v| v["config"]["config"].clone())
            .unwrap_or_default();
        Ok((digest, config))
    }

    /// `image` named by its digest as well, which is the only way
    /// `container` runs an image it built by digest: any reference its store
    /// does not hold is asked of the registry. The pinned reference.
    async fn pin(&self, image: &str, digest: &str) -> Result<String, ProviderError> {
        let pinned = format!("{}@{digest}", super::setup::image_name(image));
        self.container(&["image", "tag", image, &pinned]).await?;
        Ok(pinned)
    }

    /// The commit `committed` reconfigured as `reference`: configured as
    /// `parent` was, with `labels`, and every variable the run added gone.
    /// Saved, its config rewritten ([`super::oci_layout`]) and loaded again,
    /// so `container`'s builder never sees it: a build `FROM` the commit made
    /// the builder keep a copy of every snapshot (#1410). The temporary space
    /// is one archive of the image; it is removed whatever happens.
    async fn configure(
        &self,
        committed: &str,
        parent: &serde_json::Value,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<String, ProviderError> {
        let from_name = super::setup::image_name(committed).to_string();
        let to_name = super::setup::image_name(reference).to_string();
        let scratch = tempfile::tempdir()
            .map_err(|e| ProviderError::Failed(format!("snapshot scratch: {e}")))?;
        let archive = scratch.path().join("snapshot.tar");
        let saved = self
            .cli
            .save(committed)
            .map_err(|e| ProviderError::Failed(format!("save {committed}: {e}")))?;
        let (parent, labels, out, reference_owned) = (
            parent.clone(),
            labels.to_vec(),
            archive.clone(),
            reference.to_string(),
        );
        let created = jiff::Timestamp::now()
            .round(jiff::Unit::Second)
            .map(|t| t.to_string())
            .unwrap_or_default();
        let rewritten = tokio::time::timeout(
            SNAPSHOT_CONFIGURE_WITHIN,
            tokio::task::spawn_blocking(move || {
                let file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
                let how = super::oci_layout::Reconfigure {
                    parent: &parent,
                    labels: &labels,
                    from_name: &from_name,
                    to_name: &to_name,
                    reference: &reference_owned,
                    created: &created,
                };
                super::oci_layout::reconfigure(
                    std::io::BufReader::new(saved),
                    std::io::BufWriter::new(file),
                    &how,
                )
            }),
        )
        .await;
        match rewritten {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(why))) => {
                return Err(ProviderError::Failed(format!(
                    "configure {reference}: {why}"
                )))
            }
            Ok(Err(join)) => {
                return Err(ProviderError::Failed(format!(
                    "configure {reference}: {join}"
                )))
            }
            Err(_) => {
                return Err(ProviderError::Failed(format!(
                    "configure {reference}: no result within {}s",
                    SNAPSHOT_CONFIGURE_WITHIN.as_secs()
                )))
            }
        }
        // A load over a name already taken is untested: the name goes first.
        let _ = self.container(&["image", "delete", reference]).await;
        let file = archive.to_string_lossy();
        let loaded = tokio::time::timeout(
            SNAPSHOT_CONFIGURE_WITHIN,
            self.container(&["image", "load", "-i", &file]),
        )
        .await;
        match loaded {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(ProviderError::Failed(format!("load {reference}: {e}"))),
            Err(_) => {
                return Err(ProviderError::Failed(format!(
                    "load {reference}: no result within {}s",
                    SNAPSHOT_CONFIGURE_WITHIN.as_secs()
                )))
            }
        }
        drop(scratch);
        let (digest, _) = self.image_config(reference).await.map_err(|e| match e {
            ProviderError::NotFound(_) => ProviderError::Failed(format!(
                "load {reference}: the loaded image is not named {reference}"
            )),
            other => other,
        })?;
        self.pin(reference, &digest).await
    }

    /// A private, short directory for the published sockets.
    fn prepare_socket_dir(&self) -> Result<(), ProviderError> {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
        let dir = &self.options.socket_dir;
        let failed = |what: &str, e: std::io::Error| {
            ProviderError::Failed(format!("{what} {}: {e}", dir.display()))
        };
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed("create", e)),
        }
        let meta = std::fs::symlink_metadata(dir).map_err(|e| failed("read", e))?;
        // Under /tmp anyone could have made it first.
        if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
            return Err(ProviderError::Failed(format!(
                "{} is not a directory this user owns",
                dir.display()
            )));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| failed("restrict", e))?;
        }
        Ok(())
    }

    /// `container run` for a new sandbox from `image`.
    fn run_args(
        &self,
        name: &str,
        image: &str,
        resources: &Resources,
        mounts: &[Mount],
        env_file: &Path,
    ) -> Result<Vec<String>, ProviderError> {
        let socket = self.node_socket(&Handle(name.into()));
        let mut args: Vec<String> = [
            "run",
            "--detach",
            "--name",
            name,
            "--label",
            LABEL,
            "--network",
            "none",
            "--no-dns",
        ]
        .map(String::from)
        .into();
        args.push("--publish-socket".into());
        args.push(format!("{}:{SOCKET_INSIDE}", socket.display()));
        args.push("--mount".into());
        args.push(bind_mount(&self.options.bundle, BUNDLE_TARGET, true)?);
        for (source, target) in &self.options.service_bundles {
            args.push("--mount".into());
            args.push(bind_mount(source, target, true)?);
        }
        for mount in mounts {
            if mount.target == BUNDLE_TARGET || mount.target.starts_with("/opt/tracon/") {
                return Err(ProviderError::Failed(format!(
                    "{} is the bundle's",
                    mount.target
                )));
            }
            // A tree the files channel fills, or a volume no sandbox is
            // handed (the harness state every session once shared): the
            // VM's own disk, empty, as a runtime's fresh volume would be.
            let source = Path::new(&mount.volume);
            if mount.is_local() || !source.is_absolute() {
                continue;
            }
            let source = match mount.sub_path.is_empty() {
                true => source.to_path_buf(),
                false => source.join(&mount.sub_path),
            };
            args.push("--mount".into());
            args.push(bind_mount(&source, &mount.target, mount.read_only)?);
        }
        match (resources.cpu_millis, self.options.cpus) {
            (Some(millis), _) => {
                args.push("--cpus".into());
                args.push(millis.div_ceil(1000).max(1).to_string());
            }
            (None, Some(cpus)) => {
                args.push("--cpus".into());
                args.push(cpus.to_string());
            }
            (None, None) => {}
        }
        match (resources.memory_bytes, self.options.memory.as_str()) {
            (Some(bytes), _) => {
                args.push("--memory".into());
                args.push(format!("{}M", bytes.div_ceil(1 << 20).max(1)));
            }
            (None, "") => {}
            (None, memory) => {
                args.push("--memory".into());
                args.push(memory.into());
            }
        }
        args.push("--env-file".into());
        args.push(env_file.to_string_lossy().into_owned());
        if let Some(user) = &self.options.user {
            args.push("--user".into());
            args.push(user.clone());
        }
        args.push("--entrypoint".into());
        args.push(SANDBOX_BIN.into());
        args.push(image.into());
        Ok(args)
    }

    /// The name a sandbox is made under: the node's, where `container` and
    /// the socket directory can take it, so a node that restarts finds what
    /// it left by name; else one of the provider's own.
    fn name_for(&self, asked: Option<&str>) -> String {
        let fits = |name: &str| {
            let socket = self.options.socket_dir.join(format!("{name}.sock"));
            !name.is_empty()
                && name.len() <= 63
                && name.as_bytes()[0].is_ascii_alphanumeric()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && socket.as_os_str().len() < SUN_PATH_MAX
        };
        match asked.filter(|name| fits(name)) {
            Some(name) => name.to_string(),
            None => format!(
                "tracon-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..12]
            ),
        }
    }

    async fn start(
        &self,
        name: Option<&str>,
        image: &str,
        resources: &Resources,
        mounts: &[Mount],
        bootstrap: &Bootstrap,
        env: &[(String, String)],
    ) -> Result<Handle, ProviderError> {
        self.prepare_socket_dir()?;
        // `container` asks a registry for any image its store lacks, and
        // for a localhost/ one that is nowhere: tens of seconds, then a
        // refused connection.
        if crate::boundary::local_only(image) {
            match self.container(&["image", "inspect", image]).await {
                Ok(_) => {}
                Err(error) if error.not_found() => {
                    return Err(ProviderError::Failed(format!(
                        "{image} is no longer in container's image store: a rebuild of its \
                         tag replaced it, or it was removed. No registry holds a localhost/ \
                         image, so it is not pulled; start again to use the image that \
                         stands now"
                    )))
                }
                Err(error) => return Err(error.into()),
            }
        }
        let name = self.name_for(name);
        let handle = Handle(name.clone());
        let socket = self.node_socket(&handle);
        if socket.as_os_str().len() >= SUN_PATH_MAX {
            return Err(ProviderError::Failed(format!(
                "socket path {} is longer than macOS allows; choose a shorter socket directory",
                socket.display()
            )));
        }
        let env_path = tempfile::Builder::new()
            .prefix(".env-")
            .tempfile_in(&self.options.socket_dir)
            .map_err(|e| ProviderError::Failed(format!("env file: {e}")))?;
        std::fs::write(env_path.path(), env_file(env, bootstrap)?)
            .map_err(|e| ProviderError::Failed(format!("env file: {e}")))?;
        let args = self.run_args(&name, image, resources, mounts, env_path.path())?;
        // One the node left under this name (a run it lost on a restart) is
        // over: the name is this run's now.
        self.destroy_sandbox(&handle).await?;
        let started = self.cli.run(&args).await;
        drop(env_path);
        match started {
            Ok(_) => Ok(handle),
            Err(error) => {
                // A failed run can still leave the container behind.
                let _ = self.destroy_sandbox(&handle).await;
                Err(error.into())
            }
        }
    }
}

fn bind_mount(source: &Path, target: &str, read_only: bool) -> Result<String, ProviderError> {
    let source = source.to_string_lossy();
    for part in [source.as_ref(), target] {
        if part.contains(',') || part.contains('=') {
            return Err(ProviderError::Failed(format!(
                "mount path {part:?} contains ',' or '='"
            )));
        }
    }
    let mut spec = format!("type=bind,source={source},target={target}");
    if read_only {
        spec.push_str(",readonly");
    }
    Ok(spec)
}

/// The sandbox's environment and then its bootstrap, as `--env-file` reads
/// it. A bootstrap name in `env` is refused rather than overridden.
fn env_file(env: &[(String, String)], bootstrap: &Bootstrap) -> Result<String, ProviderError> {
    let lines = [
        ("TRACON_SANDBOX_LISTEN", SOCKET_INSIDE),
        ("TRACON_SANDBOX_PIN", bootstrap.cert_pin.as_str()),
        ("TRACON_SANDBOX_TOKEN", bootstrap.token.as_str()),
    ];
    let mut text = String::new();
    for (key, value) in env {
        let named = !key.is_empty()
            && !key.starts_with("TRACON_SANDBOX_")
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !named || value.contains(['\n', '\r', '\0']) {
            return Err(ProviderError::Failed(format!(
                "{key:?} cannot go in a sandbox's environment"
            )));
        }
        text.push_str(&format!("{key}={value}\n"));
    }
    for (key, value) in lines {
        if value.is_empty() || value.contains(['\n', '\r', '\0']) {
            return Err(ProviderError::Failed(format!("{key} must be one line")));
        }
        text.push_str(&format!("{key}={value}\n"));
    }
    Ok(text)
}

/// The parts of `container inspect` this provider reads.
#[derive(Debug, Deserialize)]
struct Inspected {
    configuration: Configuration,
    status: InspectedStatus,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Configuration {
    image: InspectedImage,
    #[serde(default)]
    mounts: Vec<InspectedMount>,
    #[serde(default)]
    networks: Vec<serde_json::Value>,
    #[serde(default)]
    published_ports: Vec<serde_json::Value>,
    #[serde(default)]
    published_sockets: Vec<PublishedSocket>,
    #[serde(default)]
    labels: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    ssh: bool,
    #[serde(default)]
    virtualization: bool,
    #[serde(default)]
    runtime_handler: String,
}

#[derive(Debug, Deserialize)]
struct InspectedImage {
    descriptor: Descriptor,
    /// What the sandbox was made from, as it was named.
    #[serde(default)]
    reference: String,
}

#[derive(Debug, Deserialize)]
struct Descriptor {
    digest: String,
}

#[derive(Debug, Deserialize)]
struct InspectedMount {
    destination: String,
    source: String,
    #[serde(default)]
    options: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PublishedSocket {
    container_path: String,
    host_path: String,
}

#[derive(Debug, Deserialize)]
struct InspectedStatus {
    state: String,
}

impl Inspected {
    fn has_network(&self) -> bool {
        !self.configuration.networks.is_empty()
    }

    fn dns(&self) -> Dns {
        // With no interface but `lo`, no resolver is reachable; with one,
        // vmnet's gateway answers any name.
        match self.has_network() {
            false => Dns::None,
            true => Dns::ProviderOpen,
        }
    }

    /// Whether the node's socket is the only way out.
    fn route(&self, node_socket: &Path) -> Route {
        let c = &self.configuration;
        let only_ours = c.published_sockets
            == [PublishedSocket {
                container_path: SOCKET_INSIDE.into(),
                host_path: node_socket.to_string_lossy().into_owned(),
            }];
        match !self.has_network() && c.published_ports.is_empty() && only_ours && !c.ssh {
            true => Route::NodeOnly,
            false => Route::Unverified,
        }
    }

    /// Problems that no capability expresses but break the boundary.
    fn breaches(&self, bundle: &Path) -> Vec<String> {
        let c = &self.configuration;
        let mut found = Vec::new();
        if c.runtime_handler != RUNTIME_HANDLER {
            found.push(format!(
                "runtime handler is {:?}, not {RUNTIME_HANDLER}",
                c.runtime_handler
            ));
        }
        if c.virtualization {
            found.push("nested virtualization is on".into());
        }
        match c.mounts.iter().find(|m| m.destination == BUNDLE_TARGET) {
            None => found.push(format!("the bundle is not mounted at {BUNDLE_TARGET}")),
            Some(m) => {
                if Path::new(&m.source) != bundle {
                    found.push(format!("{BUNDLE_TARGET} is {}, not the bundle", m.source));
                }
                if !m.options.iter().any(|o| o == "ro") {
                    found.push("the bundle is mounted writable".into());
                }
            }
        }
        found
    }
}

#[derive(Debug, Deserialize)]
struct Listed {
    configuration: ListedConfiguration,
    status: InspectedStatus,
}

#[derive(Debug, Deserialize)]
struct ListedConfiguration {
    #[serde(default)]
    labels: std::collections::BTreeMap<String, String>,
}

fn ours(labels: &std::collections::BTreeMap<String, String>) -> bool {
    let (key, value) = LABEL.split_once('=').expect("label is key=value");
    labels.get(key).map(String::as_str) == Some(value)
}

impl AppleDriver {
    pub(super) async fn create_sandbox(
        &self,
        spec: &CreateSpec<'_>,
    ) -> Result<Handle, ProviderError> {
        self.start(
            spec.name,
            spec.image,
            spec.resources,
            spec.mounts,
            spec.bootstrap,
            &self.sandbox_env(spec.harness),
        )
        .await
    }

    pub(super) async fn connect_sandbox(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        let socket = self.node_socket(handle);
        let conn = server
            .connect_to(&socket, within)
            .await
            .map_err(|e| ProviderError::Failed(format!("connect to {}: {e}", handle.0)))?;
        // Its supervisor listens for the whole run, and the relay carries
        // only node-to-VM connections, so the node connects in again
        // whenever the connection drops, until the run ends.
        server.keep_connecting(socket, &conn);
        Ok(conn)
    }

    /// Its supervisor is still listening, so connecting in is all there
    /// is.
    pub(super) fn reattach_sandbox(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) {
        server.keep_connecting(self.node_socket(handle), conn);
    }

    pub(super) async fn destroy_sandbox(&self, handle: &Handle) -> Result<(), ProviderError> {
        match self.container(&["delete", "--force", &handle.0]).await {
            Ok(_) => {}
            Err(error) if error.not_found() => {}
            Err(error) => return Err(error.into()),
        }
        match std::fs::remove_file(self.node_socket(handle)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ProviderError::Failed(
                format!("remove {}: {e}", self.node_socket(handle).display()),
            )),
            _ => Ok(()),
        }
    }

    pub(super) async fn sandbox_status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        let inspected = match self.inspect(handle).await {
            Err(ProviderError::NotFound(_)) => return Ok(Status::Lost),
            other => other?,
        };
        Ok(match inspected.status.state.as_str() {
            "running" | "stopping" => Status::Running,
            // `container` keeps no exit code; the node has it from the
            // sandbox's connection when there was one.
            "stopped" => Status::Exited {
                code: -1,
                oom_killed: false,
            },
            _ => Status::Lost,
        })
    }

    /// The commit, built over with the configuration of the image the
    /// sandbox was made from and `labels`; the snapshot is named by its
    /// digest as well, so it runs by the reference the node records.
    pub(super) async fn snapshot_sandbox(
        &self,
        handle: &Handle,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        let parent = self.inspect(handle).await?.configuration.image.reference;
        let (_, parent) = self.image_config(&parent).await?;
        // In a repository of its own, so neither its tag nor its digest
        // name is ever taken for a snapshot.
        let name = super::setup::image_name(reference);
        let tag = reference
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(':'))
            .unwrap_or("latest");
        let committed = format!("{name}-commit:{tag}");
        self.densify(handle).await;
        self.container(&["commit", &handle.0, &committed])
            .await
            .map_err(|e| ProviderError::Failed(format!("commit {}: {e}", handle.0)))?;
        let configured = self.configure(&committed, &parent, reference, labels).await;
        // The commit's own name; its layer is the snapshot's.
        if let Err(error) = self.container(&["image", "delete", &committed]).await {
            tracing::warn!(image = %committed, %error, "could not remove a snapshot's commit");
        }
        configured.map(SnapshotId)
    }

    /// Its isolation, network and image, from one `container inspect`.
    pub(super) async fn observe_sandbox(&self, handle: &Handle) -> Result<Observed, ProviderError> {
        let inspected = self.inspect(handle).await?;
        let isolation = self.isolation_of(&inspected, handle);
        let network = network_of(&inspected);
        let image = self.image_of(inspected.configuration.image).await;
        Ok(Observed {
            isolation,
            network: Ok(network),
            image: Ok(image),
        })
    }

    /// Exact, or derived from another by a snapshot (its label names which).
    async fn image_of(&self, image: InspectedImage) -> ImageIdentity {
        let digest = image.descriptor.digest;
        let from = match image.reference.is_empty() {
            true => None,
            false => self
                .image_config(&image.reference)
                .await
                .ok()
                .and_then(|(_, c)| {
                    c["Labels"][crate::sandbox_images::FROM_LABEL]
                        .as_str()
                        .map(str::to_string)
                }),
        };
        match from {
            Some(from) => ImageIdentity::Derived {
                from,
                actual: digest,
            },
            None => ImageIdentity::Exact { digest },
        }
    }

    fn isolation_of(
        &self,
        inspected: &Inspected,
        handle: &Handle,
    ) -> Result<Capabilities, ProviderError> {
        if !ours(&inspected.configuration.labels) {
            return Err(ProviderError::Failed(format!(
                "{} was not made by this provider",
                handle.0
            )));
        }
        let breaches = inspected.breaches(&self.options.bundle);
        if !breaches.is_empty() {
            return Err(ProviderError::Failed(breaches.join("; ")));
        }
        Ok(Capabilities {
            route: inspected.route(&self.node_socket(handle)),
            dns: inspected.dns(),
            ..DESCRIBED.capabilities
        })
    }

    pub(super) async fn count_sandboxes(&self) -> Result<Capacity, ProviderError> {
        let text = self.container(&["list", "--format", "json"]).await?;
        let listed: Vec<Listed> = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Failed(format!("container list: {e}")))?;
        let running = listed
            .iter()
            .filter(|c| ours(&c.configuration.labels) && c.status.state == "running")
            .count();
        Ok(Capacity {
            running: running as u32,
            limit: self.options.limit,
        })
    }
}

fn network_of(inspected: &Inspected) -> Network {
    let c = &inspected.configuration;
    let mut destinations: Vec<String> = c
        .published_sockets
        .iter()
        .map(|s| format!("unix:{}", s.host_path))
        .collect();
    destinations.extend(c.networks.iter().map(|n| match n.get("network") {
        Some(serde_json::Value::String(name)) => format!("network:{name}"),
        _ => format!("network:{n}"),
    }));
    destinations.extend(c.published_ports.iter().map(|p| format!("port:{p}")));
    if c.ssh {
        destinations.push("ssh-agent".into());
    }
    Network {
        destinations,
        dns: inspected.dns(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::build::tests::builder_status;
    use super::super::cli::{CliError, ContainerCli, SystemCli};
    use super::super::Snapshots as _;
    use super::*;
    use crate::driver::Driver as _;
    use crate::provider::capabilities::Tier;
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    /// Answers `container` from a script and records every call.
    #[derive(Clone, Default)]
    struct Fake {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        inspect: Arc<Mutex<Option<String>>>,
        env_seen: Arc<Mutex<Option<String>>>,
        fail_run: bool,
        /// `container exec` fails, as it does for a sandbox that is not running.
        fail_exec: bool,
        /// The Containerfile each build was given.
        built: Arc<Mutex<Vec<String>>>,
        /// Images the store does not hold.
        missing: Arc<Mutex<Vec<String>>>,
        /// Each image saved, and each archive loaded.
        saved: Arc<Mutex<Vec<String>>>,
        loaded: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    /// `container image inspect` of `image`: the parent as the base has it,
    /// a commit with the run's environment in it, and a snapshot labelled
    /// with what it came from.
    fn image_json(image: &str) -> String {
        let (digest, env, labels) = match image {
            i if i.contains("-commit:") || i.contains("-commit@") => (
                "sha256:c0",
                serde_json::json!([
                    "PATH=/usr/bin",
                    "HOME=/home/harness",
                    "TRACON_SANDBOX_TOKEN=t"
                ]),
                serde_json::json!({}),
            ),
            i if i.starts_with("localhost/snap") => (
                "sha256:5a",
                serde_json::json!([
                    "PATH=/usr/bin",
                    "HOME=/home/harness",
                    "TRACON_SANDBOX_TOKEN="
                ]),
                serde_json::json!({(crate::sandbox_images::FROM_LABEL): "sha256:fe81"}),
            ),
            _ => (
                "sha256:fe81",
                serde_json::json!(["PATH=/usr/bin", "HOME=/home/harness"]),
                serde_json::json!({}),
            ),
        };
        serde_json::json!([{
            "configuration": {"descriptor": {"digest": digest}, "name": image},
            "variants": [
                {"platform": {"os": "linux", "architecture": "amd64"}, "config": {"config": {}}},
                {"platform": {"os": "linux", "architecture": "arm64"}, "config": {"config": {
                    "Env": env, "Labels": labels, "User": "65532:65532", "WorkingDir": "/work"
                }}}
            ]
        }])
        .to_string()
    }

    #[async_trait]
    impl ContainerCli for Fake {
        fn save(&self, image: &str) -> Result<Box<dyn std::io::Read + Send>, CliError> {
            self.saved.lock().unwrap().push(image.to_string());
            let name = super::super::setup::image_name(image);
            Ok(Box::new(std::io::Cursor::new(
                super::super::oci_layout::tests::saved_commit(name),
            )))
        }

        async fn run(&self, args: &[String]) -> Result<String, CliError> {
            self.calls.lock().unwrap().push(args.to_vec());
            match args[0].as_str() {
                "run" => {
                    let at = args.iter().position(|a| a == "--env-file").unwrap();
                    *self.env_seen.lock().unwrap() =
                        Some(std::fs::read_to_string(&args[at + 1]).unwrap());
                    match self.fail_run {
                        true => Err(CliError::Failed("no such image".into())),
                        false => Ok(format!("{}\n", args[3])),
                    }
                }
                "inspect" => match self.inspect.lock().unwrap().clone() {
                    Some(text) => Ok(text),
                    None => Err(CliError::Failed(format!(
                        "Error: container not found: {}",
                        args[1]
                    ))),
                },
                "delete" => Err(CliError::Failed("Error: container not found: x".into())),
                "commit" => Ok(String::new()),
                "exec" => match self.fail_exec {
                    true => Err(CliError::Failed("Error: container is not running".into())),
                    false => Ok("densified 1 failed 0\n".into()),
                },
                "image" => match args[1].as_str() {
                    "inspect" if self.missing.lock().unwrap().contains(&args[2]) => Err(
                        CliError::Failed(format!("Error: image not found: {}", args[2])),
                    ),
                    "inspect" => Ok(image_json(&args[2])),
                    "tag" | "delete" => Ok(String::new()),
                    "load" => {
                        self.loaded
                            .lock()
                            .unwrap()
                            .push(std::fs::read(&args[3]).unwrap());
                        Ok(String::new())
                    }
                    other => panic!("unexpected container image {other}"),
                },
                "build" => {
                    let at = args.iter().position(|a| a == "-f").unwrap();
                    self.built
                        .lock()
                        .unwrap()
                        .push(std::fs::read_to_string(&args[at + 1]).unwrap());
                    Ok("#4 DONE 0.1s\n".into())
                }
                "builder" => Ok(builder_status(args, "running")),
                "list" => Ok(serde_json::json!([
                    {"configuration": {"labels": {"tracon.provider": "apple"}}, "status": {"state": "running"}},
                    {"configuration": {"labels": {"tracon.provider": "apple"}}, "status": {"state": "stopped"}},
                    {"configuration": {"labels": {}}, "status": {"state": "running"}},
                ])
                .to_string()),
                other => panic!("unexpected container {other}"),
            }
        }
    }

    struct Setup {
        provider: AppleDriver,
        fake: Fake,
        _dir: tempfile::TempDir,
        bundle: PathBuf,
    }

    fn setup(fake: Fake) -> Setup {
        let dir = tempfile::Builder::new()
            .prefix("ap")
            .tempdir_in("/tmp")
            .unwrap();
        let bundle = dir.path().join("bundle");
        std::fs::create_dir(&bundle).unwrap();
        let provider = AppleDriver::with_cli(
            AppleOptions {
                bundle: bundle.clone(),
                socket_dir: dir.path().join("s"),
                limit: Some(4),
                ..AppleOptions::default()
            },
            Box::new(fake.clone()),
        );
        Setup {
            provider,
            fake,
            _dir: dir,
            bundle,
        }
    }

    impl AppleDriver {
        async fn create_with(
            &self,
            image: &str,
            resources: &Resources,
            mounts: &[Mount],
            bootstrap: &Bootstrap,
        ) -> Result<Handle, ProviderError> {
            self.create(&CreateSpec {
                harness: "claude",
                name: None,
                image,
                resources,
                mounts,
                bootstrap,
                labels: &crate::runner::RunLabels::default(),
                shape: crate::provider::Shape::Session,
            })
            .await
        }

        async fn verify_isolation(&self, handle: &Handle) -> Result<Capabilities, ProviderError> {
            self.observe(handle).await?.isolation
        }

        async fn network(&self, handle: &Handle) -> Result<Network, ProviderError> {
            self.observe(handle).await?.network
        }

        async fn image_identity(&self, handle: &Handle) -> Result<ImageIdentity, ProviderError> {
            self.observe(handle).await?.image
        }

        fn capabilities(&self) -> Capabilities {
            DESCRIBED.capabilities
        }
    }

    fn bootstrap() -> Bootstrap {
        Bootstrap {
            run: "run-1".into(),
            cert_pin: "ab".repeat(32),
            token: "run-secret".into(),
        }
    }

    /// `container inspect` of a sandbox as `create` makes it, as 1.6.1
    /// prints it.
    fn inspected(s: &Setup, handle: &Handle) -> serde_json::Value {
        serde_json::json!([{
            "configuration": {
                "id": handle.0,
                "image": {"descriptor": {"digest": "sha256:fe81", "size": 6688}, "reference": "docker.io/library/ubuntu:24.04"},
                "labels": {"tracon.provider": "apple"},
                "mounts": [{"destination": "/opt/tracon", "options": ["ro"], "source": s.bundle, "type": {"virtiofs": {}}}],
                "networks": [],
                "publishedPorts": [],
                "publishedSockets": [{"containerPath": SOCKET_INSIDE, "hostPath": s.provider.node_socket(handle)}],
                "runtimeHandler": "container-runtime-linux",
                "ssh": false,
                "virtualization": false,
            },
            "id": handle.0,
            "status": {"networks": [], "state": "running"}
        }])
    }

    #[tokio::test]
    async fn a_missing_local_image_is_refused_without_asking_a_registry() {
        let gone = "localhost/tracon-repo-gone@sha256:0a";
        let fake = Fake::default();
        fake.missing.lock().unwrap().push(gone.into());
        let s = setup(fake);
        let error = s
            .provider
            .create_with(gone, &Resources::default(), &[], &bootstrap())
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no longer in container's image store"),
            "{error}"
        );
        assert!(!s.fake.calls.lock().unwrap().iter().any(|c| c[0] == "run"));
    }

    #[tokio::test]
    async fn only_a_provider_given_a_user_runs_its_sandboxes_as_that_user() {
        let s = setup(Fake::default());
        s.provider
            .create_with("ubuntu:24.04", &Resources::default(), &[], &bootstrap())
            .await
            .unwrap();
        let mut options = s.provider.options().clone();
        options.user = Some("0:0".into());
        let root = AppleDriver::with_cli(options, Box::new(s.fake.clone()));
        root.create_with("ubuntu:24.04", &Resources::default(), &[], &bootstrap())
            .await
            .unwrap();
        let runs: Vec<Vec<String>> = s
            .fake
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c[0] == "run")
            .cloned()
            .collect();
        assert!(!runs[0].contains(&"--user".to_string()), "{:?}", runs[0]);
        let at = runs[1].iter().position(|a| a == "--user").unwrap();
        assert_eq!(runs[1][at + 1], "0:0");
        assert_eq!(runs[1].last().unwrap(), "ubuntu:24.04");
    }

    #[tokio::test]
    async fn create_runs_a_vm_with_no_network_and_the_bundle_read_only() {
        let s = setup(Fake::default());
        let work = s._dir.path().join("work");
        let handle = s
            .provider
            .create_with(
                "ubuntu:24.04",
                &Resources {
                    cpu_millis: Some(1500),
                    memory_bytes: Some(3 << 29),
                    disk_bytes: None,
                },
                &[Mount::at(work.to_string_lossy(), "repo", "/work", false)],
                &bootstrap(),
            )
            .await
            .unwrap();
        let calls = s.fake.calls.lock().unwrap().clone();
        // Anything left under the name goes first.
        assert_eq!(calls[0], ["delete", "--force", handle.0.as_str()]);
        let run = &calls[1];
        let joined = run.join(" ");
        assert!(handle.0.starts_with("tracon-"), "{handle:?}");
        for expected in [
            "--network none",
            "--no-dns",
            &format!("--label {LABEL}"),
            &format!(
                "--publish-socket {}:{SOCKET_INSIDE}",
                s.provider.node_socket(&handle).display()
            ),
            &format!(
                "--mount type=bind,source={},target=/opt/tracon,readonly",
                s.bundle.display()
            ),
            &format!(
                "--mount type=bind,source={}/repo,target=/work --cpus",
                work.display()
            ),
            "--cpus 2 --memory 1536M",
            &format!("--entrypoint {SANDBOX_BIN} ubuntu:24.04"),
        ] {
            assert!(joined.contains(expected), "{expected:?} not in {joined}");
        }
        assert!(
            !joined.contains("run-secret"),
            "the token stays out of argv"
        );
        let env = s.fake.env_seen.lock().unwrap().clone().unwrap();
        assert_eq!(
            env,
            format!(
                "TRACON_SANDBOX_LISTEN={SOCKET_INSIDE}\nTRACON_SANDBOX_PIN={}\nTRACON_SANDBOX_TOKEN=run-secret\n",
                "ab".repeat(32)
            )
        );
        let env_path = &run[run.iter().position(|a| a == "--env-file").unwrap() + 1];
        assert!(!Path::new(env_path).exists(), "the env file is removed");
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&s.provider.options.socket_dir)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// The node's name where it fits, so a restarted node finds it; the
    /// sandbox's environment, then its bootstrap; the configured size where
    /// the spec names none.
    #[tokio::test]
    async fn create_takes_the_nodes_name_environment_and_size() {
        let mut s = setup(Fake::default());
        s.provider.options.env = vec![
            ("HOME".into(), "/home/harness".into()),
            ("HTTPS_PROXY".into(), "http://127.0.0.1:8888".into()),
        ];
        s.provider.options.cpus = Some(3);
        s.provider.options.memory = "6G".into();
        s.provider.options.service_bundles = vec![(
            PathBuf::from("/srv/browser"),
            "/opt/services/browser".into(),
        )];
        let (resources, boot, labels) = (
            Resources::default(),
            bootstrap(),
            crate::runner::RunLabels::default(),
        );
        let spec = |name| CreateSpec {
            harness: "claude",
            name,
            image: "img",
            resources: &resources,
            mounts: &[],
            bootstrap: &boot,
            labels: &labels,
            shape: crate::provider::Shape::Session,
        };
        let handle = s
            .provider
            .create(&spec(Some("tracon-h-abc")))
            .await
            .unwrap();
        assert_eq!(handle.0, "tracon-h-abc");
        let run = s.fake.calls.lock().unwrap()[1].join(" ");
        assert!(run.contains("--name tracon-h-abc"), "{run}");
        assert!(run.contains("--cpus 3 --memory 6G"), "{run}");
        assert!(
            run.contains("type=bind,source=/srv/browser,target=/opt/services/browser,readonly"),
            "{run}"
        );
        let env = s.fake.env_seen.lock().unwrap().clone().unwrap();
        assert!(
            env.starts_with(
                "HOME=/home/harness\nHTTPS_PROXY=http://127.0.0.1:8888\nTRACON_SANDBOX_LISTEN="
            ),
            "{env}"
        );
        let long = "x".repeat(80);
        for refused in ["bad name", "", long.as_str()] {
            let handle = s.provider.create(&spec(Some(refused))).await.unwrap();
            assert!(handle.0.starts_with("tracon-") && handle.0 != refused);
        }
        s.provider.options.env = vec![("TRACON_SANDBOX_TOKEN".into(), "mine".into())];
        assert!(s.provider.create(&spec(None)).await.is_err());
    }

    #[tokio::test]
    async fn create_refuses_what_it_cannot_mount() {
        let s = setup(Fake::default());
        for mount in [
            Mount::volume("/tmp/x", "/opt/tracon/bin", false),
            Mount::volume("/tmp/a,b", "/work", false),
        ] {
            assert!(
                s.provider
                    .create_with(
                        "img",
                        &Resources::default(),
                        std::slice::from_ref(&mount),
                        &bootstrap()
                    )
                    .await
                    .is_err(),
                "{mount:?}"
            );
        }
        assert!(s.fake.calls.lock().unwrap().is_empty());
    }

    /// What the files channel fills and what no sandbox is handed are the
    /// VM's own disk: nothing of the node's is mounted there.
    #[tokio::test]
    async fn local_and_withheld_volumes_are_the_vms_own_disk() {
        let s = setup(Fake::default());
        s.provider
            .create_with(
                "img",
                &Resources::default(),
                &[
                    Mount::local("/work"),
                    Mount::volume("tracon-harness-state", "/home/harness/.claude", false),
                ],
                &bootstrap(),
            )
            .await
            .unwrap();
        let run = s.fake.calls.lock().unwrap()[1].join(" ");
        assert!(!run.contains("target=/work"), "{run}");
        assert!(!run.contains("harness-state"), "{run}");
        assert_eq!(run.matches("--mount").count(), 1, "only the bundle: {run}");
    }

    #[tokio::test]
    async fn a_failed_run_is_cleaned_up() {
        let s = setup(Fake {
            fail_run: true,
            ..Fake::default()
        });
        let error = s
            .provider
            .create_with("nope", &Resources::default(), &[], &bootstrap())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no such image"), "{error}");
        let calls = s.fake.calls.lock().unwrap().clone();
        assert_eq!(calls[1][0], "run");
        assert_eq!(calls[2][..2], ["delete".to_string(), "--force".into()]);
    }

    #[tokio::test]
    async fn a_socket_path_too_long_for_macos_is_refused() {
        let mut s = setup(Fake::default());
        s.provider.options.socket_dir = s._dir.path().join("d".repeat(90));
        let error = s
            .provider
            .create_with("img", &Resources::default(), &[], &bootstrap())
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("longer than macOS allows"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn verify_reads_back_a_node_only_microvm() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-abc".into());
        *s.fake.inspect.lock().unwrap() = Some(inspected(&s, &handle).to_string());
        let caps = s.provider.verify_isolation(&handle).await.unwrap();
        assert_eq!(caps, s.provider.capabilities());
        assert_eq!(caps.tier, Tier::Microvm);
        assert_eq!(caps.route, Route::NodeOnly);
        assert_eq!(caps.dns, Dns::None);
        let network = s.provider.network(&handle).await.unwrap();
        assert_eq!(
            network.destinations,
            [format!(
                "unix:{}",
                s.provider.node_socket(&handle).display()
            )]
        );
        assert_eq!(
            s.provider.image_identity(&handle).await.unwrap(),
            ImageIdentity::Exact {
                digest: "sha256:fe81".into()
            }
        );
        assert_eq!(s.provider.status(&handle).await.unwrap(), Status::Running);
    }

    #[tokio::test]
    async fn verify_reports_any_other_way_out() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-abc".into());
        let cases: [(&str, serde_json::Value); 4] = [
            ("networks", serde_json::json!([{"network": "default"}])),
            ("publishedPorts", serde_json::json!([{"hostPort": 8080}])),
            (
                "publishedSockets",
                serde_json::json!([
                    {"containerPath": SOCKET_INSIDE, "hostPath": s.provider.node_socket(&handle)},
                    {"containerPath": "/run/other.sock", "hostPath": "/tmp/other.sock"}
                ]),
            ),
            ("ssh", serde_json::json!(true)),
        ];
        for (field, value) in cases {
            let mut doc = inspected(&s, &handle);
            doc[0]["configuration"][field] = value;
            *s.fake.inspect.lock().unwrap() = Some(doc.to_string());
            let caps = s.provider.verify_isolation(&handle).await.unwrap();
            assert_eq!(caps.route, Route::Unverified, "{field}");
            if field == "networks" {
                assert_eq!(caps.dns, Dns::ProviderOpen);
                let network = s.provider.network(&handle).await.unwrap();
                assert!(network
                    .destinations
                    .contains(&"network:default".to_string()));
            }
        }
    }

    #[tokio::test]
    async fn verify_refuses_a_broken_boundary() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-abc".into());
        let cases: [(&str, serde_json::Value, &str); 5] = [
            (
                "mounts",
                serde_json::json!([{"destination": "/opt/tracon", "options": [], "source": s.bundle}]),
                "writable",
            ),
            ("mounts", serde_json::json!([]), "not mounted"),
            ("virtualization", serde_json::json!(true), "nested"),
            (
                "runtimeHandler",
                serde_json::json!("other"),
                "runtime handler",
            ),
            ("labels", serde_json::json!({}), "not made by this provider"),
        ];
        for (field, value, expect) in cases {
            let mut doc = inspected(&s, &handle);
            doc[0]["configuration"][field] = value;
            *s.fake.inspect.lock().unwrap() = Some(doc.to_string());
            let error = s.provider.verify_isolation(&handle).await.unwrap_err();
            assert!(error.to_string().contains(expect), "{field}: {error}");
        }
    }

    #[tokio::test]
    async fn a_gone_sandbox_is_lost_and_destroying_it_again_is_fine() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-gone".into());
        assert_eq!(s.provider.status(&handle).await.unwrap(), Status::Lost);
        assert!(matches!(
            s.provider.verify_isolation(&handle).await,
            Err(ProviderError::NotFound(_))
        ));
        s.provider.destroy(&handle).await.unwrap();
        s.provider.destroy(&handle).await.unwrap();
    }

    #[tokio::test]
    async fn stopped_is_exited_and_capacity_counts_only_running_sandboxes_of_ours() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-abc".into());
        let mut doc = inspected(&s, &handle);
        doc[0]["status"]["state"] = "stopped".into();
        *s.fake.inspect.lock().unwrap() = Some(doc.to_string());
        assert_eq!(
            s.provider.status(&handle).await.unwrap(),
            Status::Exited {
                code: -1,
                oom_killed: false
            }
        );
        assert_eq!(
            s.provider.capacity().await.unwrap(),
            Capacity {
                running: 1,
                limit: Some(4)
            }
        );
    }

    /// A prepared snapshot is the commit reconfigured without a build: saved,
    /// its config rewritten (the run's token gone, the base's entrypoint and
    /// user back, labelled), loaded under the snapshot's name and named by
    /// digest; the commit's own name is gone, and the builder never used.
    #[tokio::test]
    async fn a_prepared_snapshot_is_configured_as_its_parent_and_pinned() {
        let s = setup(Fake::default());
        let handle = Handle("tracon-w-1".into());
        *s.fake.inspect.lock().unwrap() = Some(inspected(&s, &handle).to_string());
        let labels = [(
            crate::sandbox_images::KEY_LABEL.to_string(),
            "k1".to_string(),
        )];
        let snapshot = s
            .provider
            .snapshot_as(&handle, "localhost/snap-app:k1", &labels)
            .await
            .unwrap();
        assert_eq!(snapshot.0, "localhost/snap-app@sha256:5a");
        assert!(s.fake.built.lock().unwrap().is_empty(), "nothing is built");
        assert_eq!(
            *s.fake.saved.lock().unwrap(),
            ["localhost/snap-app-commit:k1"]
        );
        let loaded = s.fake.loaded.lock().unwrap().clone();
        assert_eq!(loaded.len(), 1);
        let files = super::super::oci_layout::tests::files(&loaded[0]);
        let (top, config) = super::super::oci_layout::tests::config_of(&files);
        // What `container image load` names it by.
        assert_eq!(
            top["annotations"]["com.apple.containerization.image.name"],
            "localhost/snap-app:k1"
        );
        let inner = &config["config"];
        assert_eq!(
            inner["Env"],
            serde_json::json!(["PATH=/usr/bin", "HOME=/home/harness"])
        );
        assert_eq!(inner["User"], "65532:65532");
        assert_eq!(inner["WorkingDir"], "/work");
        assert_eq!(inner["Labels"]["io.tracon.snapshot.key"], "k1");

        let calls = s.fake.calls.lock().unwrap().clone();
        let has = |call: &[&str]| calls.iter().any(|c| c == call);
        let at = |call: &[&str]| calls.iter().position(|c| c == call).unwrap();
        let densify = [
            "exec",
            "--user",
            "0:0",
            "tracon-w-1",
            "/bin/bash",
            "-c",
            DENSIFY,
        ];
        let commit = ["commit", "tracon-w-1", "localhost/snap-app-commit:k1"];
        assert!(
            at(&densify) < at(&commit),
            "sparse files are rewritten before the commit"
        );
        assert!(has(&[
            "image",
            "tag",
            "localhost/snap-app:k1",
            "localhost/snap-app@sha256:5a"
        ]));
        assert!(
            !calls.iter().any(|c| c[0] == "build" || c[0] == "builder"),
            "the builder is never asked: {calls:?}"
        );
        let deleted: Vec<&str> = calls
            .iter()
            .filter(|c| c[..2] == ["image", "delete"])
            .map(|c| c[2].as_str())
            .collect();
        // The snapshot's name is cleared before the load; the commit's after.
        assert_eq!(
            deleted,
            ["localhost/snap-app:k1", "localhost/snap-app-commit:k1"]
        );
    }

    #[test]
    fn the_sparse_pass_reports_what_it_rewrote() {
        assert_eq!(parse_densified("densified 3 failed 0\n"), Some((3, 0)));
        assert_eq!(parse_densified("noise\ndensified 0 failed 2"), Some((0, 2)));
        assert_eq!(parse_densified(""), None);
        assert_eq!(parse_densified("densified x failed 0"), None);
    }

    #[test]
    fn the_sparse_pass_keeps_to_the_root_filesystem_and_any_name() {
        assert!(DENSIFY.contains("find / -xdev -type f"));
        assert!(DENSIFY.contains("\\0'"), "paths travel NUL-separated");
        assert!(DENSIFY.contains("read -r -d ''"));
        assert!(DENSIFY.contains("cp -p --sparse=never --"));
        assert!(DENSIFY.contains("mv -f --"));
    }

    #[tokio::test]
    async fn a_failed_sparse_pass_still_commits() {
        let s = setup(Fake {
            fail_exec: true,
            ..Fake::default()
        });
        let handle = Handle("tracon-p".into());
        *s.fake.inspect.lock().unwrap() = Some(inspected(&s, &handle).to_string());
        s.provider
            .snapshot_as(&handle, "localhost/snap-app:k1", &[])
            .await
            .unwrap();
        let calls = s.fake.calls.lock().unwrap().clone();
        let exec = calls.iter().position(|c| c[0] == "exec").unwrap();
        let commit = calls.iter().position(|c| c[0] == "commit").unwrap();
        assert!(exec < commit, "{calls:?}");
        assert_eq!(
            calls[commit],
            ["commit", "tracon-p", "localhost/snap-app-commit:k1"]
        );
    }

    /// Against a real `container`: a sparse file written in a running
    /// sandbox comes back byte for byte from its snapshot, where a bare
    /// `container commit` 1.6.1 shifts what follows the hole.
    #[tokio::test]
    #[ignore = "needs Apple's container and the release's sandbox base"]
    async fn a_sparse_file_survives_a_snapshot() {
        let cli = SystemCli::default();
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let cli = &cli;
            async move { cli.run(&args).await }
        };
        let base = crate::config::Sandbox::default().base_image_ref();
        let id = uuid::Uuid::now_v7().simple().to_string();
        let name = format!("tracon-sparse-e2e-{}", &id[id.len() - 8..]);
        run(&[
            "run",
            "-d",
            "--name",
            &name,
            "--user",
            "0:0",
            "--entrypoint",
            "sleep",
            &base,
            "infinity",
        ])
        .await
        .unwrap();
        let write = "head -c 100000 /dev/urandom > /tmp/a && head -c 65536 /dev/zero >> /tmp/a \
             && head -c 100000 /dev/urandom >> /tmp/a && cp --sparse=always /tmp/a '/opt/sparse file' \
             && [ \"$(( $(stat -c %b '/opt/sparse file') * 512 ))\" -lt 265536 ] \
             && sha256sum < /tmp/a";
        let want = run(&["exec", &name, "/bin/sh", "-c", write]).await;
        let provider =
            AppleDriver::with_cli(AppleOptions::default(), Box::new(SystemCli::default()));
        let snapshot = provider
            .snapshot_as(&Handle(name.clone()), &format!("localhost/{name}:1"), &[])
            .await;
        let _ = run(&["delete", "--force", &name]).await;
        let snapshot = snapshot.unwrap();
        let got = run(&[
            "run",
            "--rm",
            "--entrypoint",
            "/bin/sh",
            &snapshot.0,
            "-c",
            "sha256sum < '/opt/sparse file'",
        ])
        .await;
        let _ = run(&["image", "delete", &snapshot.0]).await;
        let want = want.expect("the sandbox wrote a sparse file");
        assert_eq!(got.unwrap().trim(), want.trim());
    }
}
