//! Kubernetes sandboxes over the sandbox protocol: one pod per sandbox, on the
//! node's own machine, whose only process the node starts is
//! `tracon-sandbox`, which then runs the harness over the protocol.
//!
//! **Bundle.** The node's own (`[sandbox] bundle`, else the one it fetched
//! and checked for its release, `crate::bundle`). The node serves it as one
//! tar on the sandbox port, to the only pods that can reach that port; an init
//! container in the sandbox's own image fetches it, checks it against the
//! digest the node wrote into the pod spec, and unpacks it into an emptyDir the
//! sandbox mounts read-only at `/opt/tracon`. Image volumes would save the
//! copy, but a cluster on containerd 1.7 cannot mount them, and a bundle image
//! would be a second copy of what the node already holds and has checked.
//!
//! **Services.** A session's sandbox runs the catalogue's bundled services
//! under its supervisor, as on Podman and Apple. Each `[[service]]` bundle
//! is served the same way, at `/services/<name>.tar`, and fetched by an init
//! container of its own into an emptyDir the sandbox mounts read-only at
//! `/opt/tracon-services/<name>`, where Podman and Apple mount it. Only a
//! session's pod fetches them: nothing else starts a service.
//!
//! **Files.** Nothing of the state claim is mounted. Every directory a run
//! names is an emptyDir of the pod's own, filled and read back over the
//! protocol's files channel (`runner::sandbox_files`), so a sandbox pod never
//! holds a subPath of the node's ReadWriteOnce volume and needs no `nodeName`
//! to share it. It is kept beside the node pod by pod affinity instead: this
//! node's pod, by its role and its `tracon.dev/node` label (its `[boundary]
//! resource_prefix`), so a second node in the namespace is never mistaken
//! for it. Or, with `[runtime.kubernetes.pool]`, on the pool's nodes by its
//! node selector and tolerations; nothing below depends on sharing a
//! machine, and a pod the cluster's autoscaler is adding a node for waits
//! for it (`connect`).
//!
//! **Carrier.** The sandbox dials the node pod's address on `sandbox_port`
//! over TLS, pinned to the node's certificate. Its NetworkPolicy
//! (`tracon-sandbox`, prefixed per node, selecting this node's sandboxes by
//! the same label) allows that one destination and nothing else: no DNS, no
//! ingress. The MCP and model gateway and both
//! proxies are tunnels over the connection (`runner::tunnels::kube_tunnels`),
//! the gateway's name mapped to the pod's loopback.
//!
//! **Token.** The run's token is in the pod's environment, and no Secret is
//! made for it. What keeps it worth nothing to whoever reads the pod spec:
//! it is consumed by the first hello that presents it, accepted or not; the
//! node only hands a connection to the TLS handshake when it comes from the
//! address of the pod the token was issued to (any other is closed before a
//! byte of it is read, so it can neither use nor burn the token); and it is
//! revoked when the run ends or its sandbox fails to connect in time. Only a
//! `tracon-sandbox` pod may reach the port at all. After a dropped
//! connection the supervisor redials with the resume secret the node gave
//! it inside TLS, which binds the same way: taken only from that pod's
//! address, and only for its run.
//!
//! **Snapshots.** A pod cannot be committed. A repository's preparation runs
//! in one sandbox pod as on every provider (`sandbox_images::Held`); what it
//! left in `/cache` and `/work` is then read back over the files channel and
//! layered onto the image the pod ran, by the node's builder
//! (`[runtime.kubernetes.builder]`), which pushes it where the sandboxes'
//! pods pull from ([`KubeSandboxProvider::with_snapshots`]). The pod's other
//! storage (its home, `/tmp`) is its own and goes with it, as it does for a
//! session.
//!
//! Isolation is read back from the API (the admitted pod, the policies),
//! never from inside.

pub mod pod;
pub mod room;

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use k8s_openapi::api::core::v1::{
    Affinity, Capabilities as PodCapabilities, Container, EmptyDirVolumeSource, EnvVar, Event,
    HostAlias, Pod, PodAffinity, PodAffinityTerm, PodDNSConfig, PodSchedulingGate,
    PodSecurityContext, PodSpec, PodStatus, SeccompProfile, SecurityContext, Toleration, Volume,
    VolumeMount,
};
use k8s_openapi::api::networking::v1::NetworkPolicy;
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta};
use kube::api::{DeleteParams, ListParams, LogParams, PostParams};
use kube::Api;
use tokio::net::TcpStream;
use tracon_sandbox::node::{SandboxConn, SandboxError, SandboxServer};

use self::pod::{
    harness_status, normalize_image_id, pending_reason, pod_labels, quota_refused, refusal,
    refusal_error, sandbox_status, KubeSpec, Refusal, ScaleUp, Sizing, HARNESS_CONTAINER,
    NODE_LABEL, PROBE_GATE, ROLE_LABEL, SCRATCH_MOUNT, SESSION_LABEL, SHM_VOLUME,
};
use super::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use super::described::{size, Described, Figures, Fitting, Keys};
use super::{
    Capacity, CreateSpec, Handle, ImageIdentity, Network, ProviderError, ProviderKind,
    SandboxProvider, Shape, SnapshotId, Status,
};
use crate::runner::podman::BUNDLE_TARGET;
use crate::runner::RunnerError;
use crate::telemetry::{run_kind, telemetry};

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
    "Kubernetes runtime",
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
    figures,
);

/// `[runtime.kubernetes]`: the session pod's and the check pod's specs
/// (`limits::apply` writes `memory`, `cpu` and `disk` into the session
/// pod's). The cluster says when it has no room, so checks are not counted.
fn figures(cfg: &crate::config::Config) -> Figures {
    let resources = &cfg.runtime.kubernetes.resources;
    let session = resources.session();
    let command = resources.command();
    let millis = room::millis(&session.cpu_request);
    Figures {
        max_sessions: cfg
            .runtime
            .kubernetes
            .max_sessions
            .or(cfg.placement.local_limit),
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

/// The role a sandbox pod carries (`tracon.dev/role`), which its own
/// NetworkPolicy selects. Not `harness`, the role of the pods an older node
/// ran, whose policy opened the node pod's forward and proxy ports: a
/// sandbox reaches those only through its tunnels.
pub const SANDBOX_ROLE: &str = "sandbox";
/// Where on the sandbox port the node serves its bundle.
pub const BUNDLE_PATH: &str = "/bundle.tar";
/// Where on the sandbox port the node serves the catalogue service `name`'s
/// bundle.
pub fn service_bundle_path(name: &str) -> String {
    format!("/services/{name}.tar")
}
/// What each init container runs: a bundle fetched from the node, checked
/// against the digest in its environment, unpacked where the sandbox mounts
/// it. Any image with a shell, `curl` or `wget`, `sha256sum` and `tar`.
const FETCH_BUNDLE: &str = "set -eu; f=\"$TRACON_BUNDLE_DIR/.bundle.tar\"; \
if command -v curl >/dev/null 2>&1; then curl -fsS --noproxy '*' -o \"$f\" \"$TRACON_BUNDLE_URL\"; \
else wget -q -O \"$f\" \"$TRACON_BUNDLE_URL\"; fi; \
echo \"$TRACON_BUNDLE_SHA256  $f\" | sha256sum -c - >/dev/null; \
tar -xf \"$f\" -C \"$TRACON_BUNDLE_DIR\"; rm -f \"$f\"";
pub const BUNDLE_VOLUME: &str = "bundle";
/// The harness's state directory under the home. Only it is a volume: the
/// rest of the home is the image's, in the container's writable layer, as
/// on Podman and Apple, so what a recipe installed there is kept.
pub const STATE_VOLUME: &str = "harness-state";
/// The init container that copies the bundle in.
pub const BUNDLE_CONTAINER: &str = "bundle";
/// The init container, and the volume, that a catalogue service's bundle is
/// copied in by and into: `svc-<name>`. A service's name is 1-32 lowercase
/// letters, digits or '-', so this is a DNS label.
pub fn service_bundle_volume(name: &str) -> String {
    format!("svc-{name}")
}
const SUPERVISOR: &str = "/opt/tracon/bin/tracon-sandbox";

/// How often a pod on its way up is read.
const POLL: Duration = Duration::from_millis(500);
/// How long `image_identity` re-reads a pod whose status does not name its
/// container's image digest yet: the kubelet posts it shortly after start.
const IMAGE_ID_WAIT: Duration = Duration::from_secs(30);
/// How often an unschedulable pod in a pool has its events read for what
/// the cluster's autoscaler said of it.
const SCALE_UP_POLL: Duration = Duration::from_secs(5);
/// Reads in a row that may fail before a start is given up.
const READ_FAILURES: u32 = 10;
/// How long a connection from an address no sandbox is expected at yet is
/// kept, for the node to learn the pod address it was made for: a
/// supervisor can dial before the pod's status has been read.
const HOLD: Duration = Duration::from_secs(15);
/// Most connections held at once.
const HOLD_MAX: usize = 64;

/// What a prepared snapshot carries of its sandbox, and where its image
/// puts each: `(directory in the build's context, path in the sandbox)`. The
/// dependency cache, and what `prepare` left in `/work` beside the tracked
/// files it removed first.
pub const SNAPSHOT_TREES: [(&str, &str); 2] = [
    ("cache", "/cache"),
    ("work", crate::sandbox_images::PREPARED_TREE),
];

/// The Containerfile a snapshot is built from: the image the preparation ran
/// in, which keeps its user, home, directory and environment, and `trees`
/// read back from it, owned by the sandbox's user as they were.
pub fn snapshot_containerfile(image: &str, trees: &[(String, String)]) -> String {
    let mut out = format!("FROM {image}\n");
    for (dir, target) in trees {
        out.push_str(&format!(
            "COPY --chown={} {dir}/ {target}/\n",
            crate::sandbox_images::USER
        ));
    }
    out
}

const MIB: u64 = 1024 * 1024;

/// What a snapshot's trees may take together while they are staged.
pub const SNAPSHOT_MAX_BYTES: u64 = crate::runner::sandbox_files::PREPARED_LIMITS.max_bytes;

/// What staging a snapshot leaves free on the state volume, for the node's
/// database and everything else it keeps there.
pub const SNAPSHOT_FREE_MARGIN: u64 = 2 * 1024 * MIB;

/// The least a snapshot's trees may be given before staging is refused.
const SNAPSHOT_MIN_BYTES: u64 = 256 * MIB;

/// Free bytes where `path` is, for an unprivileged writer; `None` when it
/// cannot be asked.
fn free_bytes(path: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// What a snapshot's two trees may take together, given `free` bytes where
/// they are staged: [`SNAPSHOT_MAX_BYTES`], or less where the volume cannot
/// spare that and keep [`SNAPSHOT_FREE_MARGIN`] free; refused when that
/// leaves too little to stage anything worth building.
pub fn snapshot_budget(free: Option<u64>) -> Result<u64, String> {
    let Some(free) = free else {
        return Ok(SNAPSHOT_MAX_BYTES);
    };
    let spare = free.saturating_sub(SNAPSHOT_FREE_MARGIN);
    if spare < SNAPSHOT_MIN_BYTES {
        return Err(format!(
            "the state volume has {} MiB free, and staging a snapshot keeps {} MiB of it free; \
             make room on it (or grow it) and prepare again",
            free / MIB,
            SNAPSHOT_FREE_MARGIN / MIB
        ));
    }
    Ok(spare.min(SNAPSHOT_MAX_BYTES))
}

/// What builds a sandbox's snapshot here: the node's builder, which pushes it
/// to the registry the sandboxes' pods pull from, how long one build may
/// take, and which of the sandbox's trees it carries.
#[derive(Clone)]
pub struct Snapshots {
    pub builder: Arc<dyn crate::boundary::ImageBuilder>,
    pub timeout: Duration,
    /// `(directory in the build's context, path in the sandbox)`:
    /// [`SNAPSHOT_TREES`].
    pub trees: Vec<(String, String)>,
}

impl Snapshots {
    pub fn new(builder: Arc<dyn crate::boundary::ImageBuilder>, timeout: Duration) -> Self {
        Snapshots {
            builder,
            timeout,
            trees: SNAPSHOT_TREES
                .iter()
                .map(|(dir, target)| (dir.to_string(), target.to_string()))
                .collect(),
        }
    }
}

/// The NetworkPolicy a sandbox pod is selected by: `<prefix>-sandbox`.
pub fn sandbox_policy() -> String {
    crate::config::resource_name("sandbox")
}

/// What this node's own pod carries, and is selected by: its role and which
/// node it is (`[boundary] resource_prefix`). A sandbox's affinity and its
/// NetworkPolicy's one route name both, so a second node in the namespace is
/// neither where a sandbox is placed nor what it can reach.
pub fn node_pod_labels() -> BTreeMap<String, String> {
    BTreeMap::from([
        (ROLE_LABEL.to_string(), "node".to_string()),
        (
            NODE_LABEL.to_string(),
            crate::config::resource_prefix().to_string(),
        ),
    ])
}

/// What every sandbox pod of this node carries, and its policy selects.
pub fn sandbox_pod_labels() -> BTreeMap<String, String> {
    BTreeMap::from([
        (ROLE_LABEL.to_string(), SANDBOX_ROLE.to_string()),
        (
            NODE_LABEL.to_string(),
            crate::config::resource_prefix().to_string(),
        ),
    ])
}

/// What is missing from the labels of the node's own pod for its sandboxes
/// to find it, in a sentence naming what to add; `None` when nothing is.
pub fn node_pod_unlabelled(labels: &BTreeMap<String, String>) -> Option<String> {
    let missing: Vec<String> = node_pod_labels()
        .into_iter()
        .filter(|(key, value)| labels.get(key) != Some(value))
        .map(|(key, value)| format!("{key}: {value}"))
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "the node's own pod is not labelled {}; its sandboxes are placed beside it, and \
             reach it, by those labels: add them to the Deployment's pod template \
             (deploy/kubernetes/base/deployment.yaml)",
            missing.join(", ")
        )
    })
}

/// Whether `selector` selects a pod labelled `labels`: every `matchLabels`
/// entry and every `matchExpressions` term holds. An empty selector selects
/// every pod; an operator this cannot read selects it too, so a policy it
/// does not understand is never taken for one that leaves the pod alone.
pub fn selects(selector: &LabelSelector, labels: &BTreeMap<String, String>) -> bool {
    let matched = selector
        .match_labels
        .iter()
        .flatten()
        .all(|(key, value)| labels.get(key) == Some(value));
    matched
        && selector.match_expressions.iter().flatten().all(|term| {
            let value = labels.get(&term.key);
            let values = term.values.as_deref().unwrap_or_default();
            match term.operator.as_str() {
                "In" => value.is_some_and(|v| values.contains(v)),
                "NotIn" => value.is_none_or(|v| !values.contains(v)),
                "Exists" => value.is_some(),
                "DoesNotExist" => value.is_none(),
                _ => true,
            }
        })
}

/// The policies besides `own` (the sandbox's `<prefix>-sandbox`) that select
/// a pod labelled `labels` and allow it anything: an ingress or egress rule
/// of their own. NetworkPolicies add up, so any of them widens the one route
/// `own` allows (an older node's `role: sandbox` policy, say). One with no
/// rules only denies, and leaves the route as it is.
pub fn widening_policies(
    policies: &[NetworkPolicy],
    own: &str,
    labels: &BTreeMap<String, String>,
) -> Vec<String> {
    policies
        .iter()
        .filter(|policy| policy.metadata.name.as_deref() != Some(own))
        .filter(|policy| {
            policy.spec.as_ref().is_some_and(|spec| {
                selects(&spec.pod_selector.clone().unwrap_or_default(), labels)
                    && (spec.ingress.as_ref().is_some_and(|rules| !rules.is_empty())
                        || spec.egress.as_ref().is_some_and(|rules| !rules.is_empty()))
            })
        })
        .map(|policy| policy.metadata.name.clone().unwrap_or_default())
        .collect()
}

/// What the provider is configured with.
#[derive(Debug, Clone)]
pub struct KubeSandboxOptions {
    /// What every sandbox pod shares: namespace, uid, home, gateway name and
    /// proxy port, the node pod's facts, sizing, pull secrets, stop and start
    /// timeouts. Its image is the default for a create that names none; its
    /// `extra_mounts` are not used.
    pub spec: KubeSpec,
    /// The bundle directory every sandbox gets, holding `bin/tracon-sandbox`.
    pub bundle: PathBuf,
    /// Each catalogue service's bundle directory, by the service's name:
    /// what every session's sandbox gets at
    /// `<config::SERVICE_BUNDLES_TARGET>/<name>`.
    pub service_bundles: Vec<(String, PathBuf)>,
    /// Where the node keeps the tar of it that it serves.
    pub served_dir: PathBuf,
    /// Where the node takes its sandboxes' connections.
    pub listen: SocketAddr,
    /// The namespace of the node's own pod, which affinity keeps every
    /// sandbox beside.
    pub node_namespace: String,
    /// How long the supervisor keeps dialling once started.
    pub connect_timeout: Duration,
}

impl KubeSandboxOptions {
    pub fn from_config(cfg: &crate::config::Config, spec: KubeSpec) -> Self {
        let k = &cfg.runtime.kubernetes;
        KubeSandboxOptions {
            node_namespace: pod::PodEnv::own_namespace()
                .unwrap_or_else(|| spec.env.namespace.clone()),
            spec,
            bundle: crate::bundle::effective(cfg).unwrap_or_default(),
            service_bundles: crate::service_bundle::named(cfg),
            served_dir: crate::config::Config::state_dir().join(crate::bundle::DIR),
            listen: SocketAddr::from(([0, 0, 0, 0], k.sandbox_port)),
            connect_timeout: crate::runner::protocol::CONNECT_WITHIN,
        }
    }
}

/// One listener per address for every sandbox this process makes, handing
/// each connection to the run expected at its peer's address.
pub struct Dispatcher {
    local: SocketAddr,
    state: Mutex<DispatchState>,
    accepting: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// What an init container is handed for a `GET`, by its path:
    /// [`BUNDLE_PATH`] and each [`service_bundle_path`].
    served: Mutex<HashMap<String, Arc<ServedBundle>>>,
}

/// A bundle as the one tar its sandboxes' init containers fetch.
#[derive(Debug)]
pub struct ServedBundle {
    pub path: PathBuf,
    pub sha256: String,
    pub len: u64,
}

/// The digests of the bundles a pod's init containers fetch: the node's
/// own, and each catalogue service's by its name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundleDigests {
    pub harness: String,
    pub services: Vec<(String, String)>,
}

impl BundleDigests {
    /// Only the node's own bundle, with digest `harness`.
    pub fn harness(harness: impl Into<String>) -> Self {
        BundleDigests {
            harness: harness.into(),
            services: Vec::new(),
        }
    }
}

/// The tar of the harness bundle at `dir`, made once per process under
/// `served`: entries in name order, no times or owners, so the same bundle
/// is the same bytes.
pub async fn served_bundle(dir: &Path, served: &Path) -> Result<Arc<ServedBundle>, ProviderError> {
    if !dir.join("bin/tracon-sandbox").is_file() {
        return Err(failed(format!(
            "{} has no bin/tracon-sandbox; set [sandbox] bundle to a harness bundle, or let \
             the node fetch its release's",
            dir.display()
        )));
    }
    packed(dir, served).await
}

/// The tar of the catalogue service `name`'s bundle at `dir`, made as the
/// harness bundle's is. What is in it was checked when the node fetched it
/// (`service_bundle`), or is the operator's own directory.
pub async fn served_service_bundle(
    name: &str,
    dir: &Path,
    served: &Path,
) -> Result<Arc<ServedBundle>, ProviderError> {
    if !dir.is_dir() {
        return Err(failed(format!(
            "service {name}: its bundle {} is not a directory",
            dir.display()
        )));
    }
    packed(dir, served).await
}

/// The file name, under the served directory, of the tar of the bundle at
/// `dir`: keyed by the directory's path, so each release's bundle directory
/// gets its own and `crate::gc` can tell which ones are still served.
pub fn served_tar_name(dir: &Path) -> String {
    use sha2::Digest as _;
    let key = hex::encode(sha2::Sha256::digest(dir.as_os_str().as_encoded_bytes()));
    format!("served-{}.tar", &key[..16])
}

async fn packed(dir: &Path, served: &Path) -> Result<Arc<ServedBundle>, ProviderError> {
    static MADE: OnceLock<tokio::sync::Mutex<HashMap<PathBuf, Arc<ServedBundle>>>> =
        OnceLock::new();
    let mut made = MADE.get_or_init(Default::default).lock().await;
    if let Some(bundle) = made.get(dir) {
        if bundle.path.is_file() {
            return Ok(bundle.clone());
        }
    }
    let path = served.join(served_tar_name(dir));
    let (from, to) = (dir.to_path_buf(), path.clone());
    let bundle = tokio::task::spawn_blocking(move || write_tar(&from, &to))
        .await
        .map_err(|e| failed(e.to_string()))?
        .map_err(|e| failed(format!("pack the bundle {}: {e}", dir.display())))?;
    let bundle = Arc::new(bundle);
    made.insert(dir.to_path_buf(), bundle.clone());
    Ok(bundle)
}

fn write_tar(dir: &Path, to: &Path) -> std::io::Result<ServedBundle> {
    use sha2::Digest as _;
    use std::io::Read as _;
    fn add(
        builder: &mut tar::Builder<std::fs::File>,
        root: &Path,
        at: &Path,
    ) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(root.join(at))?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let rel = at.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path())?;
            let mut header = tar::Header::new_ustar();
            header.set_mtime(0);
            header.set_uid(0);
            header.set_gid(0);
            if meta.is_dir() {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                builder.append_data(&mut header, &rel, std::io::empty())?;
                add(builder, root, &rel)?;
            } else if meta.is_file() {
                use std::os::unix::fs::PermissionsExt as _;
                header.set_entry_type(tar::EntryType::Regular);
                header.set_mode(meta.permissions().mode() & 0o755);
                header.set_size(meta.len());
                builder.append_data(&mut header, &rel, std::fs::File::open(entry.path())?)?;
            }
            // Anything else is no part of a bundle and is left out.
        }
        Ok(())
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = to.with_extension("tar.partial");
    let mut builder = tar::Builder::new(std::fs::File::create(&staging)?);
    add(&mut builder, dir, Path::new(""))?;
    builder.into_inner()?.sync_all()?;
    std::fs::rename(&staging, to)?;
    let mut file = std::fs::File::open(to)?;
    let mut hash = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hash.update(&buf[..n]);
    }
    Ok(ServedBundle {
        path: to.to_path_buf(),
        sha256: hex::encode(hash.finalize()),
        len,
    })
}

/// The first byte of a TLS handshake record: a supervisor's hello. Anything
/// else on the sandbox port is an init container asking for a bundle.
const TLS_HANDSHAKE: u8 = 0x16;

/// Answer one plain HTTP request on the sandbox port: a bundle the node
/// serves, for a `GET` of its path, and nothing else.
async fn serve_bundle(mut stream: TcpStream, dispatcher: Arc<Dispatcher>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut request = Vec::with_capacity(512);
    let mut buf = [0u8; 512];
    let read = tokio::time::timeout(Duration::from_secs(10), async {
        while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 8192 {
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
        }
        Ok::<_, std::io::Error>(())
    })
    .await;
    if !matches!(read, Ok(Ok(()))) {
        return;
    }
    let line = String::from_utf8_lossy(&request);
    let line = line.lines().next().unwrap_or_default();
    let mut parts = line.split(' ');
    let bundle = match (parts.next(), parts.next()) {
        (Some("GET"), Some(path)) => dispatcher.served.lock().unwrap().get(path).cloned(),
        _ => None,
    };
    let Some(bundle) = bundle else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let Ok(mut file) = tokio::fs::File::open(&bundle.path).await else {
        let _ = stream
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-tar\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bundle.len
    );
    if stream.write_all(head.as_bytes()).await.is_ok() {
        let _ = tokio::io::copy(&mut file, &mut stream).await;
        let _ = stream.shutdown().await;
    }
}

#[derive(Default)]
struct DispatchState {
    waiting: HashMap<IpAddr, tokio::sync::mpsc::UnboundedSender<TcpStream>>,
    held: Vec<(IpAddr, Instant, TcpStream)>,
}

impl Dispatcher {
    /// The process's dispatcher on `listen`, bound and accepting on first
    /// use. Port 0 asks for any free port, so each such bind is a listener
    /// of its own: one kept under it would be handed to callers on other
    /// runtimes (tests sharing a process), whose listener dies with the
    /// runtime that bound it.
    pub async fn bind(listen: SocketAddr) -> std::io::Result<Arc<Dispatcher>> {
        static BOUND: OnceLock<tokio::sync::Mutex<HashMap<SocketAddr, Arc<Dispatcher>>>> =
            OnceLock::new();
        let mut bound = BOUND.get_or_init(Default::default).lock().await;
        // One whose accepting task has ended (its runtime is gone) is bound
        // again.
        if let Some(dispatcher) = bound.get(&listen) {
            let live = dispatcher
                .accepting
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|task| !task.is_finished());
            if live {
                return Ok(dispatcher.clone());
            }
        }
        bound.remove(&listen);
        let listener = tokio::net::TcpListener::bind(listen).await?;
        let dispatcher = Arc::new(Dispatcher {
            local: listener.local_addr()?,
            state: Mutex::default(),
            accepting: Mutex::new(None),
            served: Mutex::default(),
        });
        tracing::info!(listen = %dispatcher.local, "sandbox listener");
        let accepting = Arc::downgrade(&dispatcher);
        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let Some(dispatcher) = accepting.upgrade() else {
                            return;
                        };
                        tokio::spawn(async move {
                            let mut first = [0u8; 1];
                            let peeked = tokio::time::timeout(
                                Duration::from_secs(10),
                                stream.peek(&mut first),
                            )
                            .await;
                            match peeked {
                                Ok(Ok(1)) if first[0] == TLS_HANDSHAKE => {
                                    dispatcher.arrive(peer.ip(), stream)
                                }
                                Ok(Ok(1)) => serve_bundle(stream, dispatcher).await,
                                _ => {}
                            }
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "sandbox listener");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        });
        *dispatcher.accepting.lock().unwrap() = Some(task);
        if listen.port() != 0 {
            bound.insert(listen, dispatcher.clone());
        }
        Ok(dispatcher)
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Hand `bundle` to the init containers that ask for the harness's.
    pub fn serve(&self, bundle: Arc<ServedBundle>) {
        self.serve_at(BUNDLE_PATH, bundle);
    }

    /// Hand `bundle` to the init containers that ask for `path`.
    pub fn serve_at(&self, path: &str, bundle: Arc<ServedBundle>) {
        self.served.lock().unwrap().insert(path.to_string(), bundle);
    }

    /// A connection from `peer`: to the run expected there, else held a
    /// while for one that is about to be.
    fn arrive(&self, peer: IpAddr, stream: TcpStream) {
        let peer = peer.to_canonical();
        let mut state = self.state.lock().unwrap();
        let stream = match state.waiting.get(&peer) {
            Some(waiting) => match waiting.send(stream) {
                Ok(()) => return,
                Err(returned) => {
                    state.waiting.remove(&peer);
                    returned.0
                }
            },
            None => stream,
        };
        state.held.retain(|(_, at, _)| at.elapsed() < HOLD);
        if state.held.len() >= HOLD_MAX {
            tracing::warn!(%peer, "closed a connection to the sandbox listener: too many held");
            return;
        }
        tracing::debug!(%peer, "holding a connection no sandbox is expected at yet");
        state.held.push((peer, Instant::now(), stream));
    }

    /// Expect a sandbox at `addresses`: every connection from one of them,
    /// held or arriving, until the expectation is dropped.
    pub fn expect(self: &Arc<Self>, addresses: &[IpAddr]) -> Expected {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        let addresses: Vec<IpAddr> = addresses.iter().map(IpAddr::to_canonical).collect();
        let mut state = self.state.lock().unwrap();
        state.held.retain(|(_, at, _)| at.elapsed() < HOLD);
        let held = std::mem::take(&mut state.held);
        for (peer, at, stream) in held {
            match addresses.contains(&peer) {
                true => {
                    let _ = send.send(stream);
                }
                false => state.held.push((peer, at, stream)),
            }
        }
        for address in &addresses {
            state.waiting.insert(*address, send.clone());
        }
        Expected {
            dispatcher: self.clone(),
            addresses,
            receive,
        }
    }
}

/// Connections from one sandbox's addresses.
pub struct Expected {
    dispatcher: Arc<Dispatcher>,
    addresses: Vec<IpAddr>,
    receive: tokio::sync::mpsc::UnboundedReceiver<TcpStream>,
}

impl Expected {
    pub async fn next(&mut self) -> Option<TcpStream> {
        self.receive.recv().await
    }
}

/// Keep expecting the pod at its addresses once it has connected: its
/// supervisor redials after a dropped connection, from the same pod, with
/// its run's resume secret, which nothing from any other address can
/// present. Until the run ends.
fn take_back(server: SandboxServer, mut expected: Expected, conn: &SandboxConn) {
    if !conn.is_resumable() {
        return;
    }
    let run = conn.run().to_string();
    let ended = conn.ended();
    tokio::spawn(async move {
        tokio::pin!(ended);
        loop {
            let stream = tokio::select! {
                stream = expected.next() => match stream {
                    Some(stream) => stream,
                    None => return,
                },
                _ = &mut ended => return,
            };
            let accepted = tokio::select! {
                accepted = server.accept_for(stream, &run) => accepted,
                _ = &mut ended => return,
            };
            if let Err(error) = accepted {
                tracing::warn!(%run, %error, "refused a connection from a sandbox's address");
            }
        }
    });
}

impl Drop for Expected {
    fn drop(&mut self) {
        let mut state = self.dispatcher.state.lock().unwrap();
        for address in &self.addresses {
            state.waiting.remove(address);
        }
    }
}

/// A pod made and not yet connected: what its start is counted as.
struct Pending {
    kind: &'static str,
    sizing: Sizing,
    begun: Instant,
}

pub struct KubeSandboxProvider {
    client: kube::Client,
    options: KubeSandboxOptions,
    /// The provider's own listener, where `listen` asks for any port: its
    /// sandboxes dial the one their pods were told.
    any_port: tokio::sync::OnceCell<Arc<Dispatcher>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// How a sandbox is snapshotted, where the node can build images.
    snapshots: Option<Snapshots>,
}

/// Which `[runtime.kubernetes.resources.*]` table sizes each shape.
fn sizing(shape: Shape) -> Sizing {
    match shape {
        Shape::Session => Sizing::Session,
        Shape::Command => Sizing::Command,
        Shape::Probe => Sizing::Probe,
    }
}

/// A pod's sizing with its memory limit set to `memory` (a repository's own
/// figure, as `provider::memory::limit` gives it), and its request held to
/// no more than that. A probe, or a sandbox with no figure, keeps the pod
/// spec's.
fn figure_sized(
    mut pod: crate::config::PodSizing,
    memory: Option<u64>,
    shape: Shape,
) -> crate::config::PodSizing {
    let Some(bytes) = memory.filter(|_| shape != Shape::Probe) else {
        return pod;
    };
    pod.memory_limit = bytes.to_string();
    let request = self::room::bytes(&pod.memory_request);
    if request > bytes {
        pod.memory_request = bytes.to_string();
    }
    pod
}

/// `[runtime.kubernetes.pool] tolerations` entry as the pod spells it.
fn toleration(t: &crate::config::KubeToleration) -> Toleration {
    let set = |value: &str| (!value.is_empty()).then(|| value.to_string());
    Toleration {
        key: set(&t.key),
        operator: set(&t.operator),
        value: set(&t.value),
        effect: set(&t.effect),
        toleration_seconds: None,
    }
}

fn failed(what: impl std::fmt::Display) -> ProviderError {
    ProviderError::Failed(what.to_string())
}

fn refused(error: RunnerError) -> ProviderError {
    match error {
        RunnerError::Refused { reason, message } => ProviderError::Refused { reason, message },
        other => failed(other),
    }
}

/// What the scheduler says of a pod it has not placed: its `PodScheduled`
/// condition `False` with reason `Unschedulable`, for lack of room on the
/// node's machine (affinity binds it there) or in its pool, or for anything
/// else that keeps it off (a taint, a cordon). It waits rather than fails,
/// so `connect` gives it a grace before it says so (`unschedulable_grace`).
fn unschedulable(status: &PodStatus) -> Option<String> {
    let condition = status.conditions.as_deref()?.iter().find(|c| {
        c.type_ == "PodScheduled"
            && c.status == "False"
            && c.reason.as_deref() == Some("Unschedulable")
    })?;
    Some(condition.message.clone().unwrap_or_default())
}

/// How long `connect` lets a pod stay unschedulable, given what the cluster's
/// autoscaler has said of it (`scale_up`): `unschedulable_grace`, or for a
/// pod in a pool the pool's `scale_up_grace` from the start, since a pool at
/// zero needs minutes for a node and an autoscaler may say nothing of the pod
/// for a while (a managed cluster's has gone past a minute without a word). Only
/// its saying that no node it could add would take the pod
/// (`NotTriggerScaleUp`) cuts that back to `unschedulable_grace`.
fn unschedulable_grace(k: &KubeSpec, scale_up: &ScaleUp) -> Duration {
    match scale_up {
        ScaleUp::NotTriggered(_) => k.unschedulable_grace,
        _ if k.pool.is_set() => k.scale_up_grace().max(k.unschedulable_grace),
        _ => k.unschedulable_grace,
    }
}

impl KubeSandboxProvider {
    pub fn new(client: kube::Client, options: KubeSandboxOptions) -> Self {
        KubeSandboxProvider {
            client,
            options,
            any_port: tokio::sync::OnceCell::new(),
            pending: Mutex::new(HashMap::new()),
            snapshots: None,
        }
    }

    /// Snapshot sandboxes by building their prepared trees onto their image
    /// with `snapshots`' builder.
    pub fn with_snapshots(mut self, snapshots: Snapshots) -> Self {
        self.snapshots = Some(snapshots);
        self
    }

    pub fn options(&self) -> &KubeSandboxOptions {
        &self.options
    }

    pub fn client(&self) -> kube::Client {
        self.client.clone()
    }

    pub fn pods(&self) -> Api<Pod> {
        Api::namespaced(self.client.clone(), &self.options.spec.env.namespace)
    }

    pub fn policies(&self) -> Api<NetworkPolicy> {
        Api::namespaced(self.client.clone(), &self.options.spec.env.namespace)
    }

    /// The listener every sandbox dials, bound on first use.
    pub async fn dispatcher(&self) -> Result<Arc<Dispatcher>, ProviderError> {
        let bind = || async {
            Dispatcher::bind(self.options.listen).await.map_err(|e| {
                failed(format!(
                    "listen for sandboxes on {}: {e}",
                    self.options.listen
                ))
            })
        };
        if self.options.listen.port() != 0 {
            return bind().await;
        }
        self.any_port.get_or_try_init(bind).await.cloned()
    }

    /// The node's bundle, packed and served on the listener.
    pub async fn bundle(
        &self,
        dispatcher: &Dispatcher,
    ) -> Result<Arc<ServedBundle>, ProviderError> {
        let bundle = served_bundle(&self.options.bundle, &self.options.served_dir).await?;
        dispatcher.serve(bundle.clone());
        Ok(bundle)
    }

    /// What a pod of `shape` fetches, packed and served on the listener: the
    /// node's bundle, and for a session each catalogue service's, since
    /// only a session starts one.
    pub async fn bundles(
        &self,
        dispatcher: &Dispatcher,
        shape: Shape,
    ) -> Result<BundleDigests, ProviderError> {
        let mut digests = BundleDigests::harness(self.bundle(dispatcher).await?.sha256.clone());
        if shape != Shape::Session {
            return Ok(digests);
        }
        for (name, dir) in &self.options.service_bundles {
            let bundle = served_service_bundle(name, dir, &self.options.served_dir).await?;
            dispatcher.serve_at(&service_bundle_path(name), bundle.clone());
            digests.services.push((name.clone(), bundle.sha256.clone()));
        }
        Ok(digests)
    }

    /// Where a sandbox dials: the node pod's address, the listener's port.
    pub fn advertise(&self, dispatcher: &Dispatcher) -> String {
        let ip = &self.options.spec.env.pod_ip;
        let port = dispatcher.local_addr().port();
        match ip.parse::<IpAddr>() {
            Ok(IpAddr::V6(_)) => format!("[{ip}]:{port}"),
            _ => format!("{ip}:{port}"),
        }
    }

    /// The pod for one sandbox. `gated` adds a scheduling gate, so the pod is
    /// admitted (and mutated by whatever admission the cluster runs) but never
    /// scheduled: the boundary checks read it back and delete it. `dial` is
    /// where the supervisor meets the node, and where the init containers
    /// fetch the bundles whose tars have `bundles`' digests.
    pub fn render(
        &self,
        name: &str,
        spec: &CreateSpec<'_>,
        dial: &str,
        bundles: &BundleDigests,
        gated: bool,
    ) -> Result<Pod, ProviderError> {
        let k = &self.options.spec;
        let sizing = sizing(spec.shape);
        let mut labels = pod_labels(name, spec.labels, sizing);
        labels.extend(sandbox_pod_labels());
        let image = match spec.image.is_empty() {
            true => k.image.clone(),
            false => spec.image.to_string(),
        };
        let proxy = format!("http://{}:{}", k.gateway_host, k.proxy_port);
        let no_proxy = crate::runner::no_proxy(&k.gateway_host);
        let mut env: Vec<(&str, String)> = vec![
            ("HOME", k.home.clone()),
            ("HTTPS_PROXY", proxy.clone()),
            ("HTTP_PROXY", proxy),
            ("NO_PROXY", no_proxy.clone()),
            ("no_proxy", no_proxy),
            ("TMPDIR", SCRATCH_MOUNT.to_string()),
        ];
        if !k.state_env.is_empty() {
            env.push((k.state_env, format!("{}/{}", k.home, k.state_dir)));
        }
        // What a harness image set and the stock base does not.
        let sandbox_env = crate::sandbox_images::sandbox_env();
        env.extend(
            sandbox_env
                .iter()
                .map(|(name, value)| (name.as_str(), value.clone())),
        );
        env.extend([
            ("TRACON_SANDBOX_ADDR", dial.to_string()),
            ("TRACON_SANDBOX_PIN", spec.bootstrap.cert_pin.clone()),
            // Not a Secret: see the module's notes on what keeps it spent.
            ("TRACON_SANDBOX_TOKEN", spec.bootstrap.token.clone()),
            (
                "TRACON_SANDBOX_CONNECT_TIMEOUT_MS",
                self.options.connect_timeout.as_millis().to_string(),
            ),
        ]);
        let env: Vec<EnvVar> = env
            .into_iter()
            .map(|(name, value)| EnvVar {
                name: name.into(),
                value: Some(value),
                ..Default::default()
            })
            .collect();

        let empty = |name: &str| Volume {
            name: name.into(),
            empty_dir: Some(EmptyDirVolumeSource::default()),
            ..Default::default()
        };
        let mount = |name: &str, path: &str, read_only: Option<bool>| VolumeMount {
            name: name.into(),
            mount_path: path.into(),
            read_only,
            ..Default::default()
        };
        let mut volumes = vec![empty(BUNDLE_VOLUME)];
        let mut mounts = vec![mount(BUNDLE_VOLUME, BUNDLE_TARGET, Some(true))];
        // The harness's state directory, and nothing else of the home.
        let state = (!k.state_dir.is_empty()).then(|| format!("{}/{}", k.home, k.state_dir));
        if let Some(state) = &state {
            volumes.push(empty(STATE_VOLUME));
            mounts.push(mount(STATE_VOLUME, state, None));
        }
        // Each bundle an init container fetches: its volume (which names the
        // container too), where it is mounted, where it is served, its digest.
        let mut fetches = vec![(
            BUNDLE_VOLUME.to_string(),
            BUNDLE_TARGET.to_string(),
            BUNDLE_PATH.to_string(),
            bundles.harness.clone(),
        )];
        for (service, sha256) in &bundles.services {
            let volume = service_bundle_volume(service);
            let target = format!("{}/{service}", crate::config::SERVICE_BUNDLES_TARGET);
            volumes.push(empty(&volume));
            mounts.push(mount(&volume, &target, Some(true)));
            fetches.push((volume, target, service_bundle_path(service), sha256.clone()));
        }
        if spec.shape != Shape::Probe {
            volumes.push(Volume {
                name: SHM_VOLUME.into(),
                empty_dir: Some(EmptyDirVolumeSource {
                    medium: Some("Memory".into()),
                    size_limit: Some(Quantity(k.shm_size.clone())),
                }),
                ..Default::default()
            });
            mounts.push(mount(SHM_VOLUME, "/dev/shm", None));
        }
        volumes.push(empty(pod::SCRATCH_VOLUME));
        mounts.push(mount(pod::SCRATCH_VOLUME, SCRATCH_MOUNT, None));
        // Every directory the run names is storage of the pod's own: filled
        // over the files channel, or empty where nothing is sent.
        let mut targets: Vec<&str> = Vec::new();
        for m in spec.mounts {
            let target = m.target.as_str();
            if !target.starts_with('/')
                || target.split('/').any(|part| part == "..")
                || target == k.home
                || state.as_deref() == Some(target)
                || target == SCRATCH_MOUNT
                || fetches.iter().any(|(_, bundle, _, _)| bundle == target)
                || targets.contains(&target)
            {
                continue;
            }
            targets.push(target);
        }
        for (i, target) in targets.iter().enumerate() {
            let name = format!("files-{i}");
            volumes.push(empty(&name));
            mounts.push(mount(&name, target, None));
        }

        let requirements = KubeSpec::requirements(&figure_sized(
            sizing.sized(&k.resources),
            spec.resources.memory_bytes,
            spec.shape,
        ));
        let gate = SecurityContext {
            privileged: Some(false),
            allow_privilege_escalation: Some(false),
            capabilities: Some(PodCapabilities {
                drop: Some(vec!["ALL".into()]),
                add: None,
            }),
            run_as_non_root: Some(true),
            ..Default::default()
        };
        let (affinity, node_selector, tolerations) = match k.pool.is_set() {
            // On the pool's nodes of the base's architecture, whichever has
            // room, through the scheduler (and its autoscaler).
            true => (
                None,
                Some(pod::pool_selector(
                    &k.pool,
                    crate::boundary::registry::host_architecture(),
                )),
                Some(k.pool.tolerations.iter().map(toleration).collect()),
            ),
            // Beside the node pod, on its machine, through the scheduler
            // rather than around it. This node's pod, not any node's:
            // another in the namespace carries the role too.
            false => (
                Some(Affinity {
                    pod_affinity: Some(PodAffinity {
                        required_during_scheduling_ignored_during_execution: Some(vec![
                            PodAffinityTerm {
                                label_selector: Some(LabelSelector {
                                    match_labels: Some(node_pod_labels()),
                                    ..Default::default()
                                }),
                                namespaces: Some(vec![self.options.node_namespace.clone()]),
                                topology_key: "kubernetes.io/hostname".into(),
                                ..Default::default()
                            },
                        ]),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                None,
                None,
            ),
        };
        Ok(Pod {
            metadata: ObjectMeta {
                name: Some(name.into()),
                namespace: Some(k.env.namespace.clone()),
                labels: Some(labels),
                ..Default::default()
            },
            spec: Some(PodSpec {
                restart_policy: Some("Never".into()),
                termination_grace_period_seconds: Some(i64::from(k.stop_timeout_secs)),
                automount_service_account_token: Some(false),
                enable_service_links: Some(false),
                // No resolver: nothing to look up. The gateway's name is the
                // pod's own loopback, where the tunnels listen.
                dns_policy: Some("None".into()),
                dns_config: Some(PodDNSConfig {
                    nameservers: Some(vec!["127.0.0.1".into()]),
                    ..Default::default()
                }),
                host_aliases: Some(vec![HostAlias {
                    ip: "127.0.0.1".into(),
                    hostnames: Some(vec![k.gateway_host.clone()]),
                }]),
                affinity,
                node_selector,
                tolerations,
                scheduling_gates: gated.then(|| {
                    vec![PodSchedulingGate {
                        name: PROBE_GATE.into(),
                    }]
                }),
                security_context: Some(PodSecurityContext {
                    run_as_non_root: Some(true),
                    run_as_user: Some(k.uid),
                    run_as_group: Some(k.uid),
                    fs_group: Some(k.uid),
                    seccomp_profile: Some(SeccompProfile {
                        type_: "RuntimeDefault".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                volumes: Some(volumes),
                image_pull_secrets: k.pull_secrets(),
                init_containers: Some(
                    fetches
                        .into_iter()
                        .map(|(volume, target, path, sha256)| Container {
                            name: volume.clone(),
                            // The sandbox's own image: nothing else is
                            // pulled for it.
                            image: Some(image.clone()),
                            image_pull_policy: Some("IfNotPresent".into()),
                            command: Some(vec!["sh".into(), "-c".into(), FETCH_BUNDLE.into()]),
                            env: Some(
                                [
                                    ("TRACON_BUNDLE_URL", format!("http://{dial}{path}")),
                                    ("TRACON_BUNDLE_SHA256", sha256),
                                    ("TRACON_BUNDLE_DIR", target.clone()),
                                ]
                                .into_iter()
                                .map(|(name, value)| EnvVar {
                                    name: name.into(),
                                    value: Some(value),
                                    ..Default::default()
                                })
                                .collect(),
                            ),
                            volume_mounts: Some(vec![mount(&volume, &target, None)]),
                            // As much as the sandbox asks: a pod's request
                            // is the larger of the two, so this adds nothing
                            // to it.
                            resources: Some(requirements.clone()),
                            security_context: Some(gate.clone()),
                            ..Default::default()
                        })
                        .collect(),
                ),
                containers: vec![Container {
                    name: HARNESS_CONTAINER.into(),
                    image: Some(image),
                    image_pull_policy: Some("IfNotPresent".into()),
                    command: Some(vec![SUPERVISOR.into()]),
                    env: Some(env),
                    volume_mounts: Some(mounts),
                    resources: Some(requirements),
                    security_context: Some(gate),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    async fn logs(&self, name: &str) -> String {
        match self
            .pods()
            .logs(
                name,
                &LogParams {
                    container: Some(HARNESS_CONTAINER.into()),
                    tail_lines: Some(20),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
            Ok(_) => "it wrote nothing".into(),
            Err(error) => format!("its log could not be read: {error}"),
        }
    }

    /// What the cluster's autoscaler has said of the pod `name` (of `uid`,
    /// when known, so an earlier pod of the same name is not read), from
    /// its events. `None` when they cannot be read: the pod is then judged
    /// on what was last read, the pool's longer grace while nothing was.
    async fn scale_up_of(&self, name: &str, uid: Option<&str>) -> Option<ScaleUp> {
        let events: Api<Event> =
            Api::namespaced(self.client.clone(), &self.options.spec.env.namespace);
        let mut fields = format!("involvedObject.kind=Pod,involvedObject.name={name}");
        if let Some(uid) = uid {
            fields.push_str(&format!(",involvedObject.uid={uid}"));
        }
        match events.list(&ListParams::default().fields(&fields)).await {
            Ok(listed) => Some(pod::scale_up(&listed.items)),
            Err(error) => {
                tracing::warn!(sandbox = %name, %error, "could not read the pod's events for a scale-up (role.yaml grants list on events)");
                None
            }
        }
    }

    fn take_pending(&self, name: &str) -> Pending {
        self.pending
            .lock()
            .unwrap()
            .remove(name)
            .unwrap_or(Pending {
                kind: "session",
                sizing: Sizing::Session,
                begun: Instant::now(),
            })
    }
}

/// How a pod on its way up stands, read from its status.
enum Progress {
    Waiting,
    Started,
    /// The scheduler finds no place for it, in its words.
    Unschedulable(String),
    /// Ended before it connected.
    Ended(String),
    Failed(&'static str, ProviderError),
}

fn progress(name: &str, status: &PodStatus, sizing: Sizing, k: &KubeSpec) -> Progress {
    if let Some(refused) = refusal(status) {
        return Progress::Failed(
            refused.as_str(),
            self::refused(refusal_error(
                name,
                refused,
                sizing,
                &k.resources,
                status.message.as_deref().unwrap_or_default(),
            )),
        );
    }
    if let Some(said) = unschedulable(status) {
        return Progress::Unschedulable(said);
    }
    let waiting = |statuses: Option<&Vec<k8s_openapi::api::core::v1::ContainerStatus>>| {
        statuses
            .into_iter()
            .flatten()
            .filter_map(|c| c.state.as_ref()?.waiting.as_ref()?.reason.as_deref())
            .find_map(|reason| match reason {
                "ErrImagePull" | "ImagePullBackOff" | "InvalidImageName" => {
                    Some(("image_pull", reason.to_string()))
                }
                "CreateContainerConfigError" | "CreateContainerError" => {
                    Some(("config_error", reason.to_string()))
                }
                _ => None,
            })
    };
    if let Some((counted, reason)) = waiting(status.init_container_statuses.as_ref())
        .or_else(|| waiting(status.container_statuses.as_ref()))
    {
        return Progress::Failed(counted, failed(format!("pod {name}: {reason}")));
    }
    // A bundle's copy failing leaves the pod pending with its init
    // container terminated non-zero.
    if let Some((container, code)) = status
        .init_container_statuses
        .iter()
        .flatten()
        .filter_map(|c| Some((c.name.as_str(), c.state.as_ref()?.terminated.as_ref()?)))
        .map(|(container, t)| (container, t.exit_code))
        .find(|(_, code)| *code != 0)
    {
        let bundle = match container.strip_prefix(&service_bundle_volume("")) {
            Some(service) => format!("service {service}'s bundle"),
            None => "the harness bundle".to_string(),
        };
        return Progress::Failed(
            "bundle",
            failed(format!(
                "pod {name}: copying {bundle} in failed ({code}); is \
                 its image able to fetch it (sh, curl or wget, sha256sum and tar)?"
            )),
        );
    }
    match status.phase.as_deref().unwrap_or_default() {
        "Running" => Progress::Started,
        "Succeeded" | "Failed" => Progress::Ended(
            [status.reason.as_deref(), status.message.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(": "),
        ),
        _ => Progress::Waiting,
    }
}

/// The addresses a pod's status gives it.
fn pod_ips(status: &PodStatus) -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = status
        .pod_ips
        .iter()
        .flatten()
        .filter_map(|p| p.ip.parse().ok())
        .collect();
    if let Some(ip) = status.pod_ip.as_deref().and_then(|ip| ip.parse().ok()) {
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    ips
}

async fn next(expected: &mut Option<Expected>) -> Option<TcpStream> {
    match expected {
        Some(expected) => expected.next().await,
        None => std::future::pending().await,
    }
}

/// What the admitted pod shows of the boundary, as the checks read it: the
/// gate on every container, no host namespace or API token, nothing mounted
/// but the pod's own emptyDirs, no secret named, no resolver, the gateway's
/// name on loopback, and every bundle fetched in the sandbox's own image and
/// mounted read-only.
pub fn breaches(pod: &Pod, gateway_host: &str) -> Vec<String> {
    let mut found = Vec::new();
    let Some(spec) = &pod.spec else {
        return vec!["the pod has no spec".into()];
    };
    let psc = spec.security_context.clone().unwrap_or_default();
    if psc.run_as_non_root != Some(true) || psc.run_as_user.unwrap_or(0) == 0 {
        found.push("the pod may run as root".into());
    }
    if psc.seccomp_profile.as_ref().map(|s| s.type_.as_str()) != Some("RuntimeDefault") {
        found.push("the pod has no seccomp profile".into());
    }
    if spec.host_network.unwrap_or(false)
        || spec.host_pid.unwrap_or(false)
        || spec.host_ipc.unwrap_or(false)
    {
        found.push("the pod shares a host namespace".into());
    }
    if spec.automount_service_account_token != Some(false) {
        found.push("an API token is mounted".into());
    }
    if spec.share_process_namespace.unwrap_or(false) {
        found.push("the pod shares its process namespace".into());
    }
    for v in spec.volumes.iter().flatten() {
        if v.empty_dir.is_none()
            || v.host_path.is_some()
            || v.persistent_volume_claim.is_some()
            || v.secret.is_some()
            || v.projected.is_some()
            || v.config_map.is_some()
        {
            found.push(format!("volume {} is not an emptyDir of its own", v.name));
        }
    }
    let containers = spec
        .containers
        .iter()
        .chain(spec.init_containers.iter().flatten());
    for c in containers {
        let sc = c.security_context.clone().unwrap_or_default();
        if sc.privileged.unwrap_or(false) {
            found.push(format!("{} is privileged", c.name));
        }
        if sc.allow_privilege_escalation != Some(false) {
            found.push(format!("{} may escalate privileges", c.name));
        }
        let caps = sc.capabilities.unwrap_or_default();
        if caps.drop.as_deref().map(|d| d.iter().any(|x| x == "ALL")) != Some(true) {
            found.push(format!("{} keeps capabilities", c.name));
        }
        if caps.add.as_deref().is_some_and(|a| !a.is_empty()) {
            found.push(format!("{} adds capabilities", c.name));
        }
        for m in c.volume_mounts.iter().flatten() {
            if m.sub_path.is_some() || m.sub_path_expr.is_some() {
                found.push(format!("{} mounts a subPath at {}", c.name, m.mount_path));
            }
        }
        for e in c.env.iter().flatten() {
            if e.value_from.is_some() {
                found.push(format!("{} takes {} from elsewhere", c.name, e.name));
            }
        }
        if c.env_from.as_ref().is_some_and(|e| !e.is_empty()) {
            found.push(format!("{} takes its environment from elsewhere", c.name));
        }
    }
    match spec
        .init_containers
        .iter()
        .flatten()
        .find(|c| c.name == BUNDLE_CONTAINER)
    {
        Some(c)
            if c.image.is_some()
                && spec
                    .containers
                    .iter()
                    .any(|h| h.name == HARNESS_CONTAINER && h.image == c.image) => {}
        Some(_) => found.push("the bundle is fetched in another image than the sandbox's".into()),
        None => found.push("no init container copies the bundle in".into()),
    }
    let sandbox = spec.containers.iter().find(|c| c.name == HARNESS_CONTAINER);
    for init in spec.init_containers.iter().flatten() {
        if init.name != BUNDLE_CONTAINER && sandbox.is_none_or(|c| c.image != init.image) {
            found.push(format!(
                "init container {} runs another image than the sandbox's",
                init.name
            ));
        }
    }
    match sandbox {
        Some(c) => {
            let bundle = c
                .volume_mounts
                .iter()
                .flatten()
                .find(|m| m.mount_path == BUNDLE_TARGET);
            if bundle.is_none_or(|m| m.read_only != Some(true) || m.name != BUNDLE_VOLUME) {
                found.push(format!(
                    "the bundle is not mounted read-only at {BUNDLE_TARGET}"
                ));
            }
            let services = format!("{}/", crate::config::SERVICE_BUNDLES_TARGET);
            for m in c.volume_mounts.iter().flatten() {
                if m.mount_path.starts_with(&services) && m.read_only != Some(true) {
                    found.push(format!(
                        "the service bundle at {} is not mounted read-only",
                        m.mount_path
                    ));
                }
            }
        }
        None => found.push("the pod runs no sandbox".into()),
    }
    if spec.dns_policy.as_deref() != Some("None")
        || spec
            .dns_config
            .as_ref()
            .and_then(|d| d.nameservers.as_ref())
            .is_some_and(|n| n.iter().any(|ns| !loopback(ns)))
    {
        found.push("the pod has a resolver".into());
    }
    for alias in spec.host_aliases.iter().flatten() {
        if !loopback(&alias.ip) {
            found.push(format!("a name resolves to {}", alias.ip));
        }
    }
    let gateway_local = spec
        .host_aliases
        .iter()
        .flatten()
        .any(|a| loopback(&a.ip) && a.hostnames.iter().flatten().any(|h| h == gateway_host));
    if !gateway_local {
        found.push(format!("{gateway_host} is not the pod's loopback"));
    }
    found
}

fn loopback(ip: &str) -> bool {
    ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[async_trait]
impl SandboxProvider for KubeSandboxProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Kubernetes
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        let name = match spec.name {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => crate::config::resource_name(&format!(
                "s-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..12]
            )),
        };
        let sizing = sizing(spec.shape);
        let kind = run_kind(spec.labels.kind, sizing.as_str());
        let dispatcher = self.dispatcher().await?;
        let bundles = self.bundles(&dispatcher, spec.shape).await?;
        let pod = self.render(&name, spec, &self.advertise(&dispatcher), &bundles, false)?;
        let pods = self.pods();
        // Left by an earlier run of the same name.
        let _ = pods
            .delete(&name, &DeleteParams::default().grace_period(0))
            .await;
        let begun = Instant::now();
        if let Err(error) = pods.create(&PostParams::default(), &pod).await {
            let error = match &error {
                kube::Error::Api(status) if quota_refused(status.code, &status.message) => {
                    refused(refusal_error(
                        &name,
                        Refusal::Quota,
                        sizing,
                        &self.options.spec.resources,
                        &status.message,
                    ))
                }
                _ => failed(format!("create pod {name}: {error}")),
            };
            match &error {
                ProviderError::Refused { reason, .. } => {
                    telemetry().pod_refused(kind, sizing.as_str(), reason)
                }
                _ => telemetry().pod_start_failed(kind, sizing.as_str(), "create_error"),
            }
            return Err(error);
        }
        self.pending.lock().unwrap().insert(
            name.clone(),
            Pending {
                kind,
                sizing,
                begun,
            },
        );
        Ok(Handle(name))
    }

    /// Wait for the pod to start (bounded by `start_timeout_secs`, since a
    /// pull can take minutes), expecting its supervisor at the pod's own
    /// address from the moment the pod has one; then for its connection
    /// (bounded by `within`). A connection that fails its handshake is not
    /// the supervisor's, and the next is waited for.
    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        let name = handle.0.as_str();
        let pending = self.take_pending(name);
        let (kind, sizing_label) = (pending.kind, pending.sizing.as_str());
        let fail = |reason: &'static str, error: ProviderError| {
            match &error {
                ProviderError::Refused { reason, .. } => {
                    telemetry().pod_refused(kind, sizing_label, reason)
                }
                _ => telemetry().pod_start_failed(kind, sizing_label, reason),
            }
            error
        };
        let dispatcher = self.dispatcher().await?;
        let pods = self.pods();
        let start_deadline = tokio::time::Instant::now() + self.options.spec.start_timeout;
        let mut connect_deadline: Option<tokio::time::Instant> = None;
        // Since when the scheduler has said, without a break, that it has no
        // place for the pod.
        let mut unscheduled_since: Option<tokio::time::Instant> = None;
        let mut expected: Option<Expected> = None;
        // What the cluster's autoscaler has said of the pod, read from its
        // events while it is unschedulable, and when last; only for a pool,
        // which is what an autoscaler grows.
        let mut scale_up = ScaleUp::Unsaid;
        let mut scale_read: Option<tokio::time::Instant> = None;
        let mut failures = 0;
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                Some(stream) = next(&mut expected) => {
                    match server.accept(stream).await {
                        Ok(conn) => {
                            if connect_deadline.is_none() {
                                telemetry().pod_started(kind, sizing_label, pending.begun.elapsed());
                            }
                            if let Some(expected) = expected.take() {
                                take_back(server.clone(), expected, &conn);
                            }
                            return Ok(conn);
                        }
                        Err(
                            error @ (SandboxError::BadToken
                            | SandboxError::Handshake(_)
                            | SandboxError::Tls(_)
                            | SandboxError::Timeout
                            | SandboxError::Io(_)),
                        ) => {
                            tracing::warn!(sandbox = %name, %error, "refused a connection from a sandbox's address");
                        }
                        Err(error) => return Err(failed(format!("{name}: {error}"))),
                    }
                }
                _ = tick.tick() => {
                    let pod = match pods.get(name).await {
                        Ok(pod) => {
                            failures = 0;
                            pod
                        }
                        Err(kube::Error::Api(status)) if status.is_not_found() => {
                            return Err(fail("other", failed(format!("pod {name} was removed before it connected"))));
                        }
                        Err(error) => {
                            failures += 1;
                            if failures >= READ_FAILURES {
                                return Err(fail("other", failed(format!("get pod {name}: {error}"))));
                            }
                            continue;
                        }
                    };
                    let uid = pod.metadata.uid.clone();
                    let status = pod.status.unwrap_or_default();
                    if expected.is_none() {
                        let ips = pod_ips(&status);
                        if !ips.is_empty() {
                            expected = Some(dispatcher.expect(&ips));
                        }
                    }
                    let progressed = progress(name, &status, pending.sizing, &self.options.spec);
                    if !matches!(progressed, Progress::Unschedulable(_)) {
                        unscheduled_since = None;
                    }
                    match progressed {
                        Progress::Failed(reason, error) => return Err(fail(reason, error)),
                        Progress::Unschedulable(said) => {
                            let since = *unscheduled_since.get_or_insert_with(tokio::time::Instant::now);
                            let waited = since.elapsed();
                            let k = &self.options.spec;
                            // Read again every so often, and always before
                            // the grace gives the pod up, unless a node is
                            // already on its way.
                            let look = k.pool.is_set()
                                && !matches!(scale_up, ScaleUp::Triggered(_))
                                && (waited >= unschedulable_grace(k, &scale_up)
                                    || scale_read.is_none_or(|at| at.elapsed() >= SCALE_UP_POLL));
                            if look {
                                scale_read = Some(tokio::time::Instant::now());
                                if let Some(read) = self.scale_up_of(name, uid.as_deref()).await {
                                    if let ScaleUp::Triggered(added) = &read {
                                        tracing::info!(sandbox = %name, %added, "the cluster autoscaler is adding a node for this sandbox; waiting for it");
                                    }
                                    scale_up = read;
                                }
                            }
                            if waited >= unschedulable_grace(k, &scale_up) {
                                return Err(fail(
                                    pod::UNSCHEDULABLE,
                                    refused(pod::unschedulable_error(
                                        name,
                                        &said,
                                        pending.sizing,
                                        &k.resources,
                                        waited,
                                        &scale_up,
                                        k.pool.is_set(),
                                    )),
                                ));
                            }
                        }
                        Progress::Ended(why) => {
                            return Err(failed(format!(
                                "{name} stopped before connecting ({why}): {}",
                                self.logs(name).await
                            )));
                        }
                        Progress::Started if connect_deadline.is_none() => {
                            telemetry().pod_started(kind, sizing_label, pending.begun.elapsed());
                            connect_deadline = Some(tokio::time::Instant::now() + within);
                        }
                        Progress::Started | Progress::Waiting => {}
                    }
                    let now = tokio::time::Instant::now();
                    if connect_deadline.is_none() && now >= start_deadline {
                        return Err(fail("start_timeout", failed(format!(
                            "pod {name} did not start in {}s: {}; [runtime.kubernetes] \
                             start_timeout_secs sets how long a start may take",
                            self.options.spec.start_timeout.as_secs(),
                            pending_reason(&status)
                        ))));
                    }
                    if connect_deadline.is_some_and(|deadline| now >= deadline) {
                        return Err(failed(format!(
                            "{name} did not connect within {} s: {}",
                            within.as_secs(),
                            self.logs(name).await
                        )));
                    }
                }
            }
        }
    }

    /// Expect the pod at its addresses again, as `connect` did once it had
    /// connected: its resume secret is taken from there alone.
    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        let pod = self
            .pods()
            .get_opt(&handle.0)
            .await
            .map_err(|e| failed(format!("get pod {}: {e}", handle.0)))?
            .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
        let ips = pod_ips(&pod.status.unwrap_or_default());
        if ips.is_empty() {
            return Err(failed(format!("pod {} has no address", handle.0)));
        }
        let expected = self.dispatcher().await?.expect(&ips);
        take_back(server.clone(), expected, conn);
        Ok(())
    }

    /// What the preparation left in the pod ([`SNAPSHOT_TREES`]), read back
    /// over `conn` into the builder's scratch and built onto `image` as
    /// `reference`, labelled with `labels`, and pushed: the pinned image.
    async fn snapshot_from(
        &self,
        handle: &Handle,
        conn: &SandboxConn,
        image: &str,
        reference: &str,
        labels: &[(String, String)],
    ) -> Result<SnapshotId, ProviderError> {
        let Some(snapshots) = &self.snapshots else {
            return Err(self.unsupported("snapshot"));
        };
        let scratch = snapshots
            .builder
            .scratch_dir()
            .unwrap_or_else(std::env::temp_dir);
        let stage = std::fs::create_dir_all(&scratch)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix("snapshot-")
                    .tempdir_in(&scratch)
            })
            .map_err(|e| failed(format!("stage a snapshot in {}: {e}", scratch.display())))?;
        // Staged on the state volume beside the node's own database: the
        // trees together may take no more than it can spare. `stage` goes
        // with this call however it ends, and a refused export leaves
        // nothing behind it (`SandboxConn::export_tar`).
        let mut budget = snapshot_budget(free_bytes(stage.path()))
            .map_err(|why| failed(format!("{}: {why}", handle.0)))?;
        let context = stage.path().join("context");
        for (dir, target) in &snapshots.trees {
            let limits = tracon_sandbox::files::Limits {
                max_bytes: budget,
                ..crate::runner::sandbox_files::PREPARED_LIMITS
            };
            let read = conn
                .export_tar(
                    target.as_str(),
                    tracon_sandbox::protocol::Exclusions::None,
                    &context.join(dir),
                    limits,
                )
                .await
                .map_err(|e| {
                    failed(format!(
                        "{}: read {target} back (the snapshot's trees may take {} MiB here \
                         together): {e}",
                        handle.0,
                        budget / MIB
                    ))
                })?;
            budget = budget.saturating_sub(read.bytes);
        }
        let containerfile = stage.path().join("Snapshot.Containerfile");
        std::fs::write(
            &containerfile,
            snapshot_containerfile(image, &snapshots.trees),
        )
        .map_err(|e| failed(format!("stage a snapshot: {e}")))?;
        let built = snapshots
            .builder
            .build(crate::boundary::ImageBuild {
                tag: reference,
                containerfile: &containerfile,
                context: &context,
                labels,
                timeout: snapshots.timeout,
            })
            .await
            .map_err(|failure| {
                failed(match failure.log_tail.trim().is_empty() {
                    true => format!("build the snapshot {reference}: {}", failure.error),
                    false => format!(
                        "build the snapshot {reference}: {}\n{}",
                        failure.error,
                        failure.log_tail.trim()
                    ),
                })
            })?;
        Ok(SnapshotId(built.image))
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.pending.lock().unwrap().remove(&handle.0);
        match self
            .pods()
            .delete(&handle.0, &DeleteParams::default().grace_period(0))
            .await
        {
            Ok(_) => Ok(()),
            Err(kube::Error::Api(status)) if status.is_not_found() => Ok(()),
            Err(error) => Err(failed(format!("delete pod {}: {error}", handle.0))),
        }
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        let pod = match self.pods().get_opt(&handle.0).await {
            Ok(Some(pod)) => pod,
            Ok(None) => return Ok(Status::Lost),
            Err(error) => return Err(failed(format!("get pod {}: {error}", handle.0))),
        };
        Ok(sandbox_status(&pod.status.unwrap_or_default()))
    }

    async fn evicted(&self, handle: &Handle) -> Option<String> {
        let pod = self.pods().get_opt(&handle.0).await.ok()??;
        let machine = pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref());
        pod::evicted(pod.status.as_ref()?, machine)
    }

    async fn image_identity(&self, handle: &Handle) -> Result<ImageIdentity, ProviderError> {
        // The kubelet posts the running container's `imageID` a moment after
        // the container starts, so a sandbox can say hello before its pod's
        // status names the digest: re-read the pod for a bounded while.
        let deadline = tokio::time::Instant::now() + IMAGE_ID_WAIT;
        let id = loop {
            let pod = self
                .pods()
                .get_opt(&handle.0)
                .await
                .map_err(|e| failed(format!("get pod {}: {e}", handle.0)))?
                .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
            if let Some(id) = pod
                .status
                .as_ref()
                .and_then(harness_status)
                .and_then(|c| normalize_image_id(&c.image_id))
            {
                break id;
            }
            if tokio::time::Instant::now() + POLL > deadline {
                return Err(failed(format!(
                    "{} reports no image digest after {} s",
                    handle.0,
                    IMAGE_ID_WAIT.as_secs()
                )));
            }
            tokio::time::sleep(POLL).await;
        };
        let digest = id
            .split_once('@')
            .map(|(_, digest)| digest.to_string())
            .unwrap_or(id);
        Ok(ImageIdentity::Exact { digest })
    }

    async fn network(&self, handle: &Handle) -> Result<Network, ProviderError> {
        let pod = self
            .pods()
            .get_opt(&handle.0)
            .await
            .map_err(|e| failed(format!("get pod {}: {e}", handle.0)))?
            .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
        let dns = match pod.spec.as_ref().and_then(|s| s.dns_policy.as_deref()) {
            Some("None") => Dns::None,
            _ => Dns::ProviderOpen,
        };
        let dispatcher = self.dispatcher().await?;
        Ok(Network {
            destinations: vec![format!("tcp:{}", self.advertise(&dispatcher))],
            dns,
        })
    }

    async fn verify_isolation(&self, handle: &Handle) -> Result<Capabilities, ProviderError> {
        let pod = self
            .pods()
            .get_opt(&handle.0)
            .await
            .map_err(|e| failed(format!("get pod {}: {e}", handle.0)))?
            .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
        let labels = pod.metadata.labels.clone().unwrap_or_default();
        let ours = sandbox_pod_labels()
            .iter()
            .all(|(key, value)| labels.get(key) == Some(value));
        if !ours || labels.get(SESSION_LABEL) != Some(&handle.0) {
            return Err(failed(format!(
                "{} was not made by this provider",
                handle.0
            )));
        }
        let found = breaches(&pod, &self.options.spec.gateway_host);
        if !found.is_empty() {
            return Err(failed(found.join("; ")));
        }
        let port = i32::from(self.dispatcher().await?.local_addr().port());
        let route = match self.policies().get_opt(&sandbox_policy()).await {
            Ok(Some(policy)) => {
                match crate::boundary::kubernetes::checks::sandbox_policy_shape(&policy, port) {
                    Ok(()) => match self.policies().list(&ListParams::default()).await {
                        Ok(listed) => {
                            let wider =
                                widening_policies(&listed.items, &sandbox_policy(), &labels);
                            match wider.is_empty() {
                                true => Route::NodeOnly,
                                false => {
                                    tracing::warn!(
                                        sandbox = %handle.0,
                                        policies = %wider.join(", "),
                                        "other NetworkPolicies select this sandbox and widen its route"
                                    );
                                    Route::Unverified
                                }
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "could not list the NetworkPolicies that might widen the sandbox's route");
                            Route::Unverified
                        }
                    },
                    Err(why) => {
                        tracing::warn!(%why, "the sandbox policy does not hold");
                        Route::Unverified
                    }
                }
            }
            _ => Route::Unverified,
        };
        Ok(Capabilities {
            route,
            ..self.capabilities()
        })
    }

    fn capabilities(&self) -> Capabilities {
        DESCRIBED.capabilities
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        let selector = sandbox_pod_labels()
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(",");
        let listed = self
            .pods()
            .list(&ListParams::default().labels(&selector))
            .await
            .map_err(|e| failed(format!("list pods: {e}")))?;
        let own = format!("{}-", crate::config::resource_prefix());
        let running = listed
            .items
            .iter()
            .filter(|p| {
                p.metadata
                    .name
                    .as_deref()
                    .is_some_and(|n| n.starts_with(&own))
            })
            .filter(|p| {
                !matches!(
                    p.status.as_ref().and_then(|s| s.phase.as_deref()),
                    Some("Succeeded" | "Failed")
                )
            })
            .count() as u32;
        Ok(Capacity {
            running,
            limit: None,
        })
    }
}

#[cfg(test)]
mod tests;
