//! What every sandbox pod is made of besides its own rendering
//! (`KubeSandboxProvider::render`): the labels it carries, the node pod's
//! own facts, its sizing, and how a pod that never started, or was refused,
//! is read back.

use std::time::Duration;

use k8s_openapi::api::core::v1::{
    ContainerStatus, LocalObjectReference, PodStatus, ResourceRequirements,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;

use crate::config::{Config, KubePool, KubeResources, PodSizing};
use crate::runner::{Mount, RunLabels, RunnerError};

pub const ROLE_LABEL: &str = "tracon.dev/role";
/// Which node a pod is, or was made by: its `[boundary] resource_prefix`.
/// The node's own pod carries it beside `tracon.dev/role: node`, and so does
/// every pod it makes, so two nodes in one namespace each select their own
/// (a sandbox's affinity and NetworkPolicy, a sweep) and never the other's.
pub const NODE_LABEL: &str = "tracon.dev/node";
pub const SESSION_LABEL: &str = "tracon.dev/session";
pub const PROBE_GATE: &str = "tracon.dev/probe";
/// What the pod is for: `RunKind`, else its sizing.
pub const KIND_LABEL: &str = "tracon.dev/kind";
/// Which `[runtime.kubernetes.resources.*]` table sized the pod.
pub const SIZING_LABEL: &str = "tracon.dev/sizing";
pub const REPO_LABEL: &str = "tracon.dev/repo";
pub const CHANNEL_LABEL: &str = "tracon.dev/channel";
pub const HARNESS_LABEL: &str = "tracon.dev/harness";
pub const PHASE_LABEL: &str = "tracon.dev/phase";

pub const SHM_VOLUME: &str = "shm";
pub const SCRATCH_VOLUME: &str = "scratch";
/// Where a sandbox pod's `TMPDIR` points: an emptyDir of its own, so a
/// repository image whose `/tmp` the harness uid cannot write still has
/// somewhere to put temporary files, and nothing there outlives the pod.
pub const SCRATCH_MOUNT: &str = "/tmp";

/// What the node learns about its own pod from the downward API. The
/// deployment sets these; a node without them is not running as a pod.
#[derive(Debug, Clone)]
pub struct PodEnv {
    pub namespace: String,
    pub pod_ip: String,
    pub node_name: String,
}

impl PodEnv {
    /// The namespace the node's own pod runs in, which sandbox pods may be
    /// configured away from (`[runtime.kubernetes] namespace`).
    pub fn own_namespace() -> Option<String> {
        std::env::var("TRACON_NAMESPACE")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                std::fs::read_to_string("/var/run/secrets/kubernetes.io/serviceaccount/namespace")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }

    /// The node's own pod's name: `TRACON_POD_NAME` (downward API
    /// `metadata.name`), else `HOSTNAME`, which a pod's hostname is unless
    /// its spec sets another.
    pub fn own_pod_name() -> Option<String> {
        ["TRACON_POD_NAME", "HOSTNAME"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
    }

    pub fn detect(cfg: &Config) -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let namespace = if cfg.runtime.kubernetes.namespace.is_empty() {
            var("TRACON_NAMESPACE")
                .or_else(|| {
                    std::fs::read_to_string(
                        "/var/run/secrets/kubernetes.io/serviceaccount/namespace",
                    )
                    .ok()
                    .map(|s| s.trim().to_string())
                })
                .ok_or(
                    "namespace unknown: set TRACON_NAMESPACE or [runtime.kubernetes] namespace",
                )?
        } else {
            cfg.runtime.kubernetes.namespace.clone()
        };
        Ok(Self {
            namespace,
            pod_ip: var("TRACON_POD_IP")
                .ok_or("TRACON_POD_IP unset (downward API status.podIP)")?,
            node_name: var("TRACON_NODE_NAME")
                .ok_or("TRACON_NODE_NAME unset (downward API spec.nodeName)")?,
        })
    }
}

/// Which of `KubeResources`' sizings a pod was rendered with. Each is one
/// `[runtime.kubernetes.resources.*]` table, so the `tracon.dev/sizing` label
/// names the knob a change to that pod's size turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sizing {
    /// `resources.session`: a session's harness, and the boundary's probe pod.
    Session,
    /// `resources.command`: a captured command, a check or a preparation.
    Command,
    /// `resources.probe`.
    Probe,
}

impl Sizing {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Command => "command",
            Self::Probe => "probe",
        }
    }

    pub(crate) fn sized(self, resources: &KubeResources) -> PodSizing {
        match self {
            Self::Session => resources.session(),
            Self::Command => resources.command(),
            Self::Probe => resources.probe(),
        }
    }
}

/// `value` as a Kubernetes label value, or `None` when nothing of it is left:
/// at most 63 characters, alphanumeric at both ends, `[-_.A-Za-z0-9]` between.
/// Lowercased, with any other character (`/`, `@`, a space, anything not
/// ASCII) made a `-` and runs of `-` collapsed. Two long names that differ only
/// past the 63rd character share a value, which a label can live with.
pub fn label_value(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let c = c.to_ascii_lowercase();
        let c = if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            c
        } else {
            '-'
        };
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    out.truncate(63);
    let trimmed = out.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The labels a sandbox pod carries: the three every selector reads (its
/// role, which node made it, its name), then what it is for. A value with
/// nothing left once sanitized is left out rather than rendered empty.
pub(crate) fn pod_labels(
    name: &str,
    labels: &RunLabels,
    sizing: Sizing,
) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    out.insert(ROLE_LABEL.to_string(), super::SANDBOX_ROLE.to_string());
    out.insert(
        NODE_LABEL.to_string(),
        crate::config::resource_prefix().to_string(),
    );
    out.insert(SESSION_LABEL.to_string(), name.to_string());
    out.insert(
        KIND_LABEL.to_string(),
        labels
            .kind
            .map(crate::runner::RunKind::as_str)
            .unwrap_or(sizing.as_str())
            .to_string(),
    );
    out.insert(SIZING_LABEL.to_string(), sizing.as_str().to_string());
    if let Some(phase) = labels.phase {
        out.insert(PHASE_LABEL.to_string(), phase.to_string());
    }
    for (key, value) in [
        (REPO_LABEL, &labels.repo),
        (CHANNEL_LABEL, &labels.channel),
        (HARNESS_LABEL, &labels.harness),
    ] {
        if let Some(value) = value.as_deref().and_then(label_value) {
            out.insert(key.to_string(), value);
        }
    }
    out
}

/// Why the cluster refused a sandbox pod for lack of capacity: one that does
/// not fit beside the node's own pod is failed by the kubelet's admission
/// (`OutOfcpu`, `OutOfmemory`, ...) with no container ever started, or a
/// namespace's ResourceQuota or LimitRange refuses it at create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    OutOfCpu,
    OutOfMemory,
    OutOfPods,
    OutOfEphemeralStorage,
    /// Another `OutOf*`: an extended resource, a device.
    OutOfOther,
    /// A ResourceQuota or LimitRange refused the create.
    Quota,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OutOfCpu => "out_of_cpu",
            Self::OutOfMemory => "out_of_memory",
            Self::OutOfPods => "out_of_pods",
            Self::OutOfEphemeralStorage => "out_of_ephemeral_storage",
            Self::OutOfOther => "out_of_other",
            Self::Quota => "quota",
        }
    }

    /// The kubelet's admission reason, read: `OutOf` and the resource it ran
    /// out of.
    pub(crate) fn from_reason(reason: &str) -> Option<Self> {
        Some(match reason.strip_prefix("OutOf")? {
            "cpu" => Self::OutOfCpu,
            "memory" => Self::OutOfMemory,
            "pods" => Self::OutOfPods,
            "ephemeral-storage" => Self::OutOfEphemeralStorage,
            _ => Self::OutOfOther,
        })
    }
}

/// The capacity refusal a pod's status reports, if that is how it ended: phase
/// Failed, an `OutOf*` reason, and no container that ever ran. A pod whose
/// container ran and ended is a command's own result, whatever its phase.
pub(crate) fn refusal(status: &PodStatus) -> Option<Refusal> {
    if status.phase.as_deref() != Some("Failed") {
        return None;
    }
    let ran = status.container_statuses.iter().flatten().any(|c| {
        [c.state.as_ref(), c.last_state.as_ref()]
            .into_iter()
            .flatten()
            .any(|s| s.running.is_some() || s.terminated.is_some())
    });
    if ran {
        return None;
    }
    Refusal::from_reason(status.reason.as_deref()?)
}

/// What a refused pod is reported as: the resource it was refused for, what
/// it asked for, and the `[runtime.kubernetes.resources.*]` key that sizes
/// it, which is what an operator changes. `said` is the cluster's own words.
pub(crate) fn refusal_error(
    name: &str,
    refusal: Refusal,
    sizing: Sizing,
    resources: &KubeResources,
    said: &str,
) -> RunnerError {
    let sized = sizing.sized(resources);
    let table = format!("[runtime.kubernetes.resources.{}]", sizing.as_str());
    let what = match refusal {
        Refusal::OutOfCpu => format!(
            "pod {name} refused by the node: not enough cpu (requested {}); {table} cpu_request sizes it",
            sized.cpu_request
        ),
        Refusal::OutOfMemory => format!(
            "pod {name} refused by the node: not enough memory (requested {}); {table} memory_request sizes it",
            sized.memory_request
        ),
        Refusal::OutOfPods => {
            format!("pod {name} refused by the node: it already runs as many pods as it may")
        }
        Refusal::OutOfEphemeralStorage => {
            format!("pod {name} refused by the node: not enough ephemeral storage")
        }
        Refusal::OutOfOther => format!("pod {name} refused by the node: a resource ran out"),
        Refusal::Quota => match quota_unspecified(said).as_slice() {
            [] => format!(
                "pod {name} refused by the namespace's ResourceQuota or LimitRange; {table} sizes it"
            ),
            keys => format!(
                "pod {name} refused by the namespace's ResourceQuota: it requires every pod to set {}; set {} in {table}",
                keys.iter()
                    .map(|(resource, _)| *resource)
                    .collect::<Vec<_>>()
                    .join(", "),
                keys.iter()
                    .map(|(_, key)| *key)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        },
    };
    let message = match said.trim() {
        "" => what,
        said => format!("{what} ({said})"),
    };
    RunnerError::Refused {
        reason: refusal.as_str(),
        message,
    }
}

/// What a refusal for a pod the scheduler found no room for is classified
/// as (`RunnerError::Refused::reason`): a session's start is placed again on
/// it, and a check reports it as its result.
pub const UNSCHEDULABLE: &str = "unschedulable";

/// What a pod the scheduler kept unschedulable past its grace is reported
/// as: the scheduler's own words first, then, where it names a resource this
/// pod requests, the request and the `[runtime.kubernetes.resources.*]` key
/// that sizes it, then what the cluster's autoscaler said of it and the key
/// that set the grace: `[runtime.kubernetes.pool] scale_up_grace_secs` for a
/// pod in a pool (`pooled`) unless the autoscaler would add no node for it,
/// else `[runtime.kubernetes] unschedulable_grace_secs`.
pub(crate) fn unschedulable_error(
    name: &str,
    said: &str,
    sizing: Sizing,
    resources: &KubeResources,
    waited: Duration,
    scale_up: &ScaleUp,
    pooled: bool,
) -> RunnerError {
    let sized = sizing.sized(resources);
    let table = format!("[runtime.kubernetes.resources.{}]", sizing.as_str());
    let said = match said.trim() {
        "" => "the scheduler gave no reason",
        said => said,
    };
    let mut message = format!("could not be scheduled: {said}");
    if said.contains("Insufficient memory") {
        message.push_str(&format!(
            "; this pod requests {} of memory ({table} memory_request)",
            sized.memory_request
        ));
    } else if said.contains("Insufficient cpu") {
        message.push_str(&format!(
            "; this pod requests {} cpu ({table} cpu_request)",
            sized.cpu_request
        ));
    }
    let grace = match scale_up {
        ScaleUp::Triggered(added) => {
            message.push_str(&format!(
                "; the cluster autoscaler was adding a node for it ({}), which did not take it in \
                 time",
                added.trim()
            ));
            "[runtime.kubernetes.pool] scale_up_grace_secs"
        }
        ScaleUp::NotTriggered(why) => {
            message.push_str(&format!(
                "; the cluster autoscaler added no node for it: {}",
                why.trim()
            ));
            "[runtime.kubernetes] unschedulable_grace_secs"
        }
        ScaleUp::Unsaid if pooled => {
            message.push_str("; the cluster autoscaler reported no scale-up for it");
            "[runtime.kubernetes.pool] scale_up_grace_secs"
        }
        ScaleUp::Unsaid => "[runtime.kubernetes] unschedulable_grace_secs",
    };
    message.push_str(&format!(
        " (pod {name}, unschedulable for {}s; {grace})",
        waited.as_secs()
    ));
    RunnerError::Refused {
        reason: UNSCHEDULABLE,
        message,
    }
}

/// What a run whose pod the kubelet evicted is classified as
/// (`RunnerError::Refused::reason`): the machine ran short (of memory,
/// usually) and put the pod out, which says nothing about its command.
pub const EVICTED: &str = "evicted";

/// Why the kubelet put this pod out for lack of room on its machine, when it
/// did: an `Evicted` pod, or one marked for termination by the kubelet
/// (`DisruptionTarget`, `TerminationByKubelet`) before its phase says so. The
/// kubelet's own words, which name the resource and what the container used,
/// and the machine it ran on.
pub(crate) fn evicted(status: &PodStatus, machine: Option<&str>) -> Option<String> {
    let said = if status.reason.as_deref() == Some("Evicted") {
        status.message.clone().unwrap_or_default()
    } else {
        let condition = status.conditions.as_deref()?.iter().find(|c| {
            c.type_ == "DisruptionTarget"
                && c.status == "True"
                && c.reason.as_deref() == Some("TerminationByKubelet")
        })?;
        condition.message.clone().unwrap_or_default()
    };
    let on = machine.map(|m| format!(" from {m}")).unwrap_or_default();
    Some(match said.trim() {
        "" => format!("evicted{on}"),
        said => format!("evicted{on}: {said}"),
    })
}

/// Whether the API server refused a create for a ResourceQuota or a
/// LimitRange: a 403 whose message is the quota's (`exceeded quota`, or
/// `failed quota: <name>: must specify ...` when the quota covers a resource
/// the pod leaves unset) or the LimitRange's (`... per Container ...`,
/// `... per Pod ...`).
pub(crate) fn quota_refused(code: u16, message: &str) -> bool {
    code == 403
        && [
            "exceeded quota",
            "failed quota",
            "per Container",
            "per Pod",
            "LimitRange",
        ]
        .iter()
        .any(|said| message.contains(said))
}

/// The resources a quota's `must specify limits.cpu,limits.memory[ for: ...]`
/// says the pod left unset, each with the `[runtime.kubernetes.resources.*]`
/// key that sets it. Empty when the refusal is not that one, or names
/// nothing a key sets.
fn quota_unspecified(said: &str) -> Vec<(&'static str, &'static str)> {
    let Some((_, rest)) = said.split_once("must specify ") else {
        return Vec::new();
    };
    let listed = rest.split(" for:").next().unwrap_or_default();
    let mut keys = Vec::new();
    for resource in listed.split(',').map(str::trim) {
        let key = match resource {
            "limits.cpu" => ("limits.cpu", "cpu_limit"),
            "limits.memory" => ("limits.memory", "memory_limit"),
            "requests.cpu" | "cpu" => ("requests.cpu", "cpu_request"),
            "requests.memory" | "memory" => ("requests.memory", "memory_request"),
            _ => continue,
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// The uid every sandbox pod runs as: the stock base's own user
/// (`sandbox_images::USER`), which owns its home, `/work` and `/cache`.
pub const UID: i64 = 65532;

/// Everything that puts a harness inside a pod behind the boundary.
#[derive(Debug, Clone)]
pub struct KubeSpec {
    pub image: String,
    pub home: String,
    pub uid: i64,
    pub gateway_host: String,
    pub proxy_port: u16,
    pub env: PodEnv,
    pub extra_mounts: Vec<Mount>,
    pub workdir: String,
    /// See `RunSpec::state_env`: the harness names its own state directory.
    pub state_env: &'static str,
    pub state_dir: &'static str,
    /// Seconds between the SIGTERM the kubelet sends and the SIGKILL that
    /// follows. See `Boundary::stop_timeout_secs`.
    pub stop_timeout_secs: u16,
    /// How long a pod may stay unstarted (unscheduled, pulling, mounting)
    /// before the run is given up. `[runtime.kubernetes] start_timeout_secs`.
    pub start_timeout: Duration,
    /// How long a pod may stay unschedulable before its start is given up
    /// with the scheduler's message. `[runtime.kubernetes]
    /// unschedulable_grace_secs`.
    pub unschedulable_grace: Duration,
    /// `[runtime.kubernetes.resources]`: a session's pod and a captured
    /// command's are sized apart.
    pub resources: KubeResources,
    /// `[runtime.kubernetes] image_pull_secrets`.
    pub image_pull_secrets: Vec<String>,
    /// `[runtime.kubernetes] shm_size`.
    pub shm_size: String,
    /// `[runtime.kubernetes.pool]`: the nodes sandbox pods run on, when
    /// set, in place of the node pod's own machine.
    pub pool: KubePool,
}

impl KubeSpec {
    pub fn from_config(cfg: &Config, env: PodEnv) -> Self {
        Self::for_harness(cfg, &cfg.harness.id, env)
    }

    /// The spec for a named harness: the stock base, which the bundle
    /// completes with every harness, and the harness's layout.
    pub fn for_harness(cfg: &Config, harness_id: &str, env: PodEnv) -> Self {
        let k = &cfg.runtime.kubernetes;
        let layout = crate::adapter::layout(harness_id);
        Self {
            image: crate::sandbox_images::base_image(cfg),
            home: crate::sandbox_images::HOME.into(),
            uid: UID,
            gateway_host: k.gateway_host.clone(),
            proxy_port: cfg.gateway.proxy_port,
            env,
            extra_mounts: Vec::new(),
            workdir: "/work".into(),
            state_env: layout.env,
            state_dir: layout.dir,
            stop_timeout_secs: cfg.boundary.stop_timeout_secs,
            start_timeout: Duration::from_secs(k.start_timeout_secs),
            unschedulable_grace: Duration::from_secs(k.unschedulable_grace_secs),
            resources: k.resources.clone(),
            image_pull_secrets: k.image_pull_secrets.clone(),
            shm_size: k.shm_size.clone(),
            pool: k.pool.clone(),
        }
    }

    /// Explicit requests and a memory limit, always. A namespace's
    /// LimitRange fills in whatever a pod leaves out, and a request above
    /// its default limit is then refused at admission.
    pub(crate) fn requirements(sizing: &PodSizing) -> ResourceRequirements {
        let quantity = |value: &str| Quantity(value.to_string());
        let mut limits = std::collections::BTreeMap::from([(
            "memory".to_string(),
            quantity(&sizing.memory_limit),
        )]);
        if let Some(cpu) = &sizing.cpu_limit {
            limits.insert("cpu".into(), quantity(cpu));
        }
        if let Some(disk) = &sizing.disk_limit {
            limits.insert("ephemeral-storage".into(), quantity(disk));
        }
        ResourceRequirements {
            requests: Some(std::collections::BTreeMap::from([
                ("cpu".to_string(), quantity(&sizing.cpu_request)),
                ("memory".to_string(), quantity(&sizing.memory_request)),
            ])),
            limits: Some(limits),
            ..Default::default()
        }
    }

    /// `[runtime.kubernetes.pool] scale_up_grace_secs`.
    pub fn scale_up_grace(&self) -> Duration {
        Duration::from_secs(self.pool.scale_up_grace_secs)
    }

    pub(crate) fn pull_secrets(&self) -> Option<Vec<LocalObjectReference>> {
        (!self.image_pull_secrets.is_empty()).then(|| {
            self.image_pull_secrets
                .iter()
                .map(|name| LocalObjectReference { name: name.clone() })
                .collect()
        })
    }
}

pub(crate) const HARNESS_CONTAINER: &str = "harness";

/// The label every node carries naming its architecture.
pub const ARCH_LABEL: &str = "kubernetes.io/arch";
/// The label older nodes carry beside it, which a selector may still name.
const BETA_ARCH_LABEL: &str = "beta.kubernetes.io/arch";

/// The node selector a sandbox pod in `pool` carries: the pool's labels,
/// and the architecture its sandbox base is pinned for (`arch`), so a pod
/// never lands on a node that could not run it.
pub fn pool_selector(pool: &KubePool, arch: &str) -> std::collections::BTreeMap<String, String> {
    let mut selector = pool.node_selector.clone();
    selector
        .entry(ARCH_LABEL.to_string())
        .or_insert_with(|| arch.to_string());
    selector
}

/// Why sandbox pods cannot run in `pool` when its nodes, as `nodes` lists
/// them by its own labels, or its selector, name another architecture than
/// `arch`, the one the node pinned its sandbox base for: every pod there
/// would pull an image it cannot run. `None` when nothing says so; a pool
/// with no node yet is told by its selector alone, and its pods by their
/// own selector (`pool_selector`).
pub fn arch_refusal(
    pool: &KubePool,
    nodes: &[k8s_openapi::api::core::v1::Node],
    arch: &str,
) -> Option<String> {
    let advice = format!(
        "the sandbox base is pinned for {arch}, the node pod's own machine's architecture, so \
         every sandbox pod must run on {arch}: select a pool of {arch} nodes in \
         [runtime.kubernetes.pool] node_selector, or run the node itself on that architecture"
    );
    for label in [ARCH_LABEL, BETA_ARCH_LABEL] {
        if let Some(named) = pool.node_selector.get(label).filter(|named| *named != arch) {
            return Some(format!(
                "[runtime.kubernetes.pool] node_selector names {label}={named}; {advice}"
            ));
        }
    }
    let other: Vec<String> = nodes
        .iter()
        .filter_map(|node| {
            let labels = node.metadata.labels.as_ref()?;
            let theirs = labels
                .get(ARCH_LABEL)
                .or_else(|| labels.get(BETA_ARCH_LABEL))?;
            (theirs != arch).then(|| {
                format!(
                    "{} ({theirs})",
                    node.metadata.name.as_deref().unwrap_or("a node")
                )
            })
        })
        .collect();
    (!other.is_empty()).then(|| {
        format!(
            "the sandbox pool's nodes include {}; {advice}",
            other.join(", ")
        )
    })
}

/// What the cluster's autoscaler last said of a pod the scheduler had no
/// place for, read from the pod's events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScaleUp {
    /// Nothing yet: it has not looked, or there is no autoscaler.
    Unsaid,
    /// It is adding a node the pod fits on (`TriggeredScaleUp`), in its
    /// words. Taken over anything it said before or after: once a node is
    /// on its way, the pod waits for it.
    Triggered(String),
    /// No node it could add would take the pod (`NotTriggerScaleUp`): the
    /// pool is at its largest, or the pod fits none of its nodes. Its
    /// latest words.
    NotTriggered(String),
}

/// What `events` (a pod's) say of its scale-up.
pub fn scale_up(events: &[k8s_openapi::api::core::v1::Event]) -> ScaleUp {
    let said =
        |event: &k8s_openapi::api::core::v1::Event| event.message.clone().unwrap_or_default();
    if let Some(event) = events
        .iter()
        .find(|e| e.reason.as_deref() == Some("TriggeredScaleUp"))
    {
        return ScaleUp::Triggered(said(event));
    }
    let when = |event: &k8s_openapi::api::core::v1::Event| {
        event
            .last_timestamp
            .as_ref()
            .map(|t| t.0)
            .or(event.event_time.as_ref().map(|t| t.0))
            .or(event.first_timestamp.as_ref().map(|t| t.0))
    };
    match events
        .iter()
        .filter(|e| e.reason.as_deref() == Some("NotTriggerScaleUp"))
        .max_by_key(|e| when(e))
    {
        Some(event) => ScaleUp::NotTriggered(said(event)),
        None => ScaleUp::Unsaid,
    }
}

/// The status of the one container a sandbox pod runs, by name.
pub(crate) fn harness_status(status: &PodStatus) -> Option<&ContainerStatus> {
    let statuses = status.container_statuses.as_deref()?;
    statuses
        .iter()
        .find(|c| c.name == HARNESS_CONTAINER)
        .or_else(|| statuses.first())
}

/// Where a sandbox pod is in its life. One that ended keeps its harness
/// container's exit code and whether the kubelet says the OOM killer ended it
/// (`terminated.reason` `OOMKilled`), since the pod is never restarted
/// (`restartPolicy: Never`) and that is the only place it is said.
pub(crate) fn sandbox_status(status: &PodStatus) -> crate::provider::Status {
    use crate::provider::Status;
    match status.phase.as_deref().unwrap_or_default() {
        "Pending" | "" => Status::Starting,
        "Running" => Status::Running,
        "Succeeded" | "Failed" => {
            let terminated = harness_status(status)
                .and_then(|c| c.state.as_ref())
                .and_then(|s| s.terminated.as_ref());
            Status::Exited {
                code: terminated.map(|t| t.exit_code).unwrap_or(-1),
                oom_killed: terminated.and_then(|t| t.reason.as_deref()) == Some("OOMKilled"),
            }
        }
        _ => Status::Lost,
    }
}

/// Why a pod has not started, in the words an operator can act on. The pod
/// status has no "pulling" state: a pull shows as `ContainerCreating`, and the
/// pod's events (which a runner holds no right to read) say the rest.
pub(crate) fn pending_reason(status: &PodStatus) -> String {
    if let Some(waiting) = harness_status(status)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.waiting.as_ref())
    {
        let reason = waiting.reason.as_deref().unwrap_or("waiting");
        let detail = waiting.message.as_deref().unwrap_or_default();
        return match (reason, detail) {
            ("ContainerCreating", "") => {
                "ContainerCreating (the image is still pulling, or a volume is still mounting)"
                    .into()
            }
            (reason, "") => reason.to_string(),
            (reason, detail) => format!("{reason}: {detail}"),
        };
    }
    if let Some(condition) = status.conditions.as_deref().and_then(|cs| {
        cs.iter()
            .find(|c| c.type_ == "PodScheduled" && c.status == "False")
    }) {
        return format!(
            "not scheduled: {}",
            [condition.reason.as_deref(), condition.message.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(": ")
        );
    }
    format!(
        "phase {}",
        status
            .phase
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or("Pending")
    )
}

/// Whether a reference names its content: `repo[:tag]@sha256:` and 64 hex
/// digits, the shape `review::checks` keys evidence on.
fn digest_pinned(image: &str) -> bool {
    image.split_once("@sha256:").is_some_and(|(repo, digest)| {
        !repo.is_empty() && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// The image identity of a sandbox pod's command, which is all a
/// `ProtocolRunner` hands on here: it runs nothing itself.
///
/// A reference pinned by digest is its own answer: the kubelet pulls by that
/// digest and runs nothing else under it, so a runner made fresh for an
/// approval answers without having run anything. A tag has no confirmed
/// identity: evidence must never invent a pin.
pub struct DigestIdentity;

#[async_trait::async_trait]
impl crate::runner::Runner for DigestIdentity {
    async fn spawn(
        &self,
        _cmd: crate::runner::RunnerCommand,
    ) -> Result<crate::runner::Spawned, RunnerError> {
        Err(RunnerError::Other(
            "a sandbox pod's command runs over the sandbox protocol".into(),
        ))
    }

    async fn run_capture(
        &self,
        _cmd: crate::runner::RunnerCommand,
    ) -> Result<std::process::Output, RunnerError> {
        Err(RunnerError::Other(
            "a sandbox pod's command runs over the sandbox protocol".into(),
        ))
    }

    async fn kill(&self, _name: &str) -> Result<(), RunnerError> {
        Ok(())
    }

    async fn resolved_image(&self, image: Option<&str>) -> Option<String> {
        image
            .filter(|image| digest_pinned(image))
            .map(str::to_string)
    }
}

/// Strip a container-runtime scheme prefix (`docker-pullable://`,
/// `containerd://`, ...) from an `imageID` and keep only a value that is
/// actually digest-shaped (`repo@sha256:hex`); a bare `sha256:hex` with no
/// repository, or anything else, is not something `immutable_image_identity`
/// can parse and must not be returned as if it were.
pub(crate) fn normalize_image_id(raw: &str) -> Option<String> {
    let stripped = raw.split_once("://").map(|(_, rest)| rest).unwrap_or(raw);
    stripped.contains("@sha256:").then(|| stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Runner;

    fn spec() -> KubeSpec {
        KubeSpec::from_config(
            &Config::default(),
            PodEnv {
                namespace: "tracon-lab".into(),
                pod_ip: "10.244.0.9".into(),
                node_name: "general-1".into(),
            },
        )
    }

    /// Every sandbox runs the stock base as its own user, whatever the
    /// harness, and only a digest-pinned reference is an identity.
    #[tokio::test]
    async fn a_sandbox_runs_the_base_and_only_a_digest_is_its_identity() {
        let spec = spec();
        assert_eq!(
            spec.image,
            crate::sandbox_images::base_image(&Config::default())
        );
        assert_eq!(spec.uid, UID);
        assert_eq!(spec.home, crate::sandbox_images::HOME);
        assert_eq!(spec.start_timeout, Duration::from_secs(15 * 60));
        let hex = "0123456789abcdef".repeat(4);
        let pinned = format!("ghcr.io/o/i@sha256:{hex}");
        assert_eq!(
            DigestIdentity.resolved_image(Some(&pinned)).await,
            Some(pinned)
        );
        assert_eq!(
            DigestIdentity.resolved_image(Some("ghcr.io/o/i:1")).await,
            None
        );
        assert_eq!(DigestIdentity.resolved_image(None).await, None);
    }

    #[test]
    fn every_pod_says_what_it_is_for_and_how_it_was_sized() {
        let labels = pod_labels(
            "tracon-h-1",
            &RunLabels {
                kind: Some(crate::runner::RunKind::Session),
                repo: Some("Cosmic Spork/Repo".into()),
                channel: Some("---".into()),
                harness: Some("claude".into()),
                phase: Some("plan"),
                memory: None,
            },
            Sizing::Session,
        );
        assert_eq!(labels[ROLE_LABEL], super::super::SANDBOX_ROLE);
        assert_eq!(labels[NODE_LABEL], crate::config::resource_prefix());
        assert_eq!(labels[SESSION_LABEL], "tracon-h-1");
        assert_eq!(labels[KIND_LABEL], "session");
        assert_eq!(labels[SIZING_LABEL], "session");
        assert_eq!(labels[REPO_LABEL], "cosmic-spork-repo");
        assert_eq!(labels[HARNESS_LABEL], "claude");
        assert_eq!(labels[PHASE_LABEL], "plan");
        // Nothing left once sanitized: left out.
        assert!(!labels.contains_key(CHANNEL_LABEL), "{labels:?}");
        // A caller that named no kind still leaves no pod unlabelled.
        let labels = pod_labels("tracon-x-1", &RunLabels::default(), Sizing::Command);
        assert_eq!(labels[KIND_LABEL], "command");
        assert_eq!(labels[SIZING_LABEL], "command");
    }

    #[test]
    fn only_a_full_digest_counts_as_pinned() {
        let hex = "0123456789abcdef".repeat(4);
        assert!(digest_pinned(&format!("ghcr.io/o/i@sha256:{hex}")));
        assert!(digest_pinned(&format!("ghcr.io/o/i:1.2@sha256:{hex}")));
        assert!(!digest_pinned("ghcr.io/o/i:1.2"));
        assert!(!digest_pinned(&format!("@sha256:{hex}")));
        assert!(!digest_pinned("ghcr.io/o/i@sha256:abc"));
        assert!(!digest_pinned(&format!(
            "ghcr.io/o/i@sha256:{}",
            "z".repeat(64)
        )));
    }

    #[test]
    fn a_pod_that_has_not_started_says_why() {
        use k8s_openapi::api::core::v1::{ContainerState, ContainerStateWaiting, PodCondition};
        let waiting = |reason: &str, message: Option<&str>| PodStatus {
            phase: Some("Pending".into()),
            container_statuses: Some(vec![ContainerStatus {
                name: HARNESS_CONTAINER.into(),
                state: Some(ContainerState {
                    waiting: Some(ContainerStateWaiting {
                        reason: Some(reason.into()),
                        message: message.map(str::to_string),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert!(pending_reason(&waiting("ContainerCreating", None)).contains("pulling"));
        assert_eq!(
            pending_reason(&waiting("CreateContainerError", Some("no such file"))),
            "CreateContainerError: no such file"
        );
        let unscheduled = PodStatus {
            phase: Some("Pending".into()),
            conditions: Some(vec![PodCondition {
                type_: "PodScheduled".into(),
                status: "False".into(),
                reason: Some("Unschedulable".into()),
                message: Some("0/1 nodes are available".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert_eq!(
            pending_reason(&unscheduled),
            "not scheduled: Unschedulable: 0/1 nodes are available"
        );
        assert_eq!(pending_reason(&PodStatus::default()), "phase Pending");
    }

    /// Every value fits a Kubernetes label: at most 63 characters,
    /// alphanumeric at both ends, `[-_.A-Za-z0-9]` between.
    #[test]
    fn label_values_are_sanitized_to_what_kubernetes_accepts() {
        let valid = |value: &str| {
            value.len() <= 63
                && value.starts_with(|c: char| c.is_ascii_alphanumeric())
                && value.ends_with(|c: char| c.is_ascii_alphanumeric())
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        assert_eq!(label_value("personal").as_deref(), Some("personal"));
        assert_eq!(label_value("@ops").as_deref(), Some("ops"));
        assert_eq!(
            label_value("Cosmic Spork/Repo").as_deref(),
            Some("cosmic-spork-repo")
        );
        assert_eq!(label_value("café au lait").as_deref(), Some("caf-au-lait"));
        let long = label_value(&format!("{}-{}", "a".repeat(62), "b".repeat(37))).unwrap();
        assert!(long.len() <= 63, "{long}");
        assert!(
            long.ends_with(|c: char| c.is_ascii_alphanumeric()),
            "{long}"
        );
        assert_eq!(label_value("---"), None);
        assert_eq!(label_value(""), None);
        for input in [
            "personal",
            "@ops",
            "Cosmic Spork/Repo",
            "café",
            "a.b_c-d",
            "_x_",
            &"z/".repeat(80),
        ] {
            if let Some(value) = label_value(input) {
                assert!(valid(&value), "{input:?} -> {value:?}");
            }
        }
    }

    /// A pod the kubelet refuses at admission never ran: it is a refusal
    /// naming the resource and the key that sizes it, not a command that
    /// ended without an exit code.
    #[test]
    fn a_pod_refused_for_capacity_is_classified() {
        use k8s_openapi::api::core::v1::{ContainerState, ContainerStateTerminated};
        let failed = |reason: &str| PodStatus {
            phase: Some("Failed".into()),
            reason: Some(reason.into()),
            message: Some("Pod was rejected: Node didn't have enough resource".into()),
            ..Default::default()
        };
        assert_eq!(refusal(&failed("OutOfmemory")), Some(Refusal::OutOfMemory));
        assert_eq!(refusal(&failed("OutOfcpu")), Some(Refusal::OutOfCpu));
        assert_eq!(refusal(&failed("OutOfpods")), Some(Refusal::OutOfPods));
        assert_eq!(
            refusal(&failed("OutOfephemeral-storage")),
            Some(Refusal::OutOfEphemeralStorage)
        );
        assert_eq!(
            refusal(&failed("OutOfnvidia.com/gpu")),
            Some(Refusal::OutOfOther)
        );
        assert_eq!(refusal(&failed("Evicted")), None);
        let mut pending = failed("OutOfmemory");
        pending.phase = Some("Pending".into());
        assert_eq!(refusal(&pending), None);

        // A container that ran and ended is the command's own result.
        let mut ended = failed("OutOfmemory");
        ended.container_statuses = Some(vec![ContainerStatus {
            name: HARNESS_CONTAINER.into(),
            state: Some(ContainerState {
                terminated: Some(ContainerStateTerminated {
                    exit_code: 1,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }]);
        assert_eq!(refusal(&ended), None);

        let resources = spec().resources;
        let error = refusal_error(
            "tracon-c-1",
            Refusal::OutOfMemory,
            Sizing::Command,
            &resources,
            "Node didn't have enough resource: memory",
        );
        let RunnerError::Refused { reason, message } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(*reason, "out_of_memory");
        assert!(
            message.contains("not enough memory (requested 2Gi)"),
            "{message}"
        );
        assert!(
            message.contains("[runtime.kubernetes.resources.command] memory_request"),
            "{message}"
        );
        let error = refusal_error(
            "tracon-h-1",
            Refusal::OutOfCpu,
            Sizing::Session,
            &resources,
            "",
        );
        assert!(
            error.to_string().contains("not enough cpu (requested 250m); [runtime.kubernetes.resources.session] cpu_request"),
            "{error}"
        );
    }

    /// A pod the kubelet put out for memory pressure is an eviction, in the
    /// kubelet's words and naming the machine; one that failed otherwise is
    /// not.
    #[test]
    fn an_evicted_pod_is_told_apart_from_one_that_failed() {
        use k8s_openapi::api::core::v1::PodCondition;
        let said = "The node was low on resource: memory. Threshold quantity: 100Mi, available: \
                    52Ki. Container harness was using 3929028Ki, request is 2Gi.";
        let status = PodStatus {
            phase: Some("Failed".into()),
            reason: Some("Evicted".into()),
            message: Some(said.into()),
            ..Default::default()
        };
        assert_eq!(
            evicted(&status, Some("pool-1")).as_deref(),
            Some(format!("evicted from pool-1: {said}").as_str())
        );
        // Marked by the kubelet before its phase caught up.
        let marked = PodStatus {
            phase: Some("Running".into()),
            conditions: Some(vec![PodCondition {
                type_: "DisruptionTarget".into(),
                status: "True".into(),
                reason: Some("TerminationByKubelet".into()),
                message: Some(said.into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert!(evicted(&marked, None)
            .unwrap()
            .starts_with("evicted: The node was low"));
        let failed = PodStatus {
            phase: Some("Failed".into()),
            reason: Some("OutOfmemory".into()),
            ..Default::default()
        };
        assert_eq!(evicted(&failed, None), None);
        assert_eq!(evicted(&PodStatus::default(), None), None);
    }

    /// A node the autoscaler is adding is waited for whatever it said
    /// besides; otherwise its latest refusal stands; with neither, nothing
    /// was said.
    #[test]
    fn what_the_autoscaler_said_is_read_from_the_pods_events() {
        use k8s_openapi::api::core::v1::Event;
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
        let event = |reason: &str, message: &str, at: &str| Event {
            reason: Some(reason.into()),
            message: Some(message.into()),
            last_timestamp: Some(Time(at.parse().unwrap())),
            ..Default::default()
        };
        let earlier = event(
            "NotTriggerScaleUp",
            "pod didn't trigger scale-up: 1 node(s) had untolerated taint(s)",
            "2026-11-20T10:00:00Z",
        );
        let later = event(
            "NotTriggerScaleUp",
            "pod didn't trigger scale-up: 1 max node group size reached",
            "2026-11-20T10:01:00Z",
        );
        let triggered = event(
            "TriggeredScaleUp",
            "pod triggered scale-up: [{pool 0->1 (max: 1)}]",
            "2026-11-20T10:00:30Z",
        );
        assert_eq!(scale_up(&[]), ScaleUp::Unsaid);
        assert_eq!(
            scale_up(&[event("Scheduled", "", "2026-11-20T10:00:00Z")]),
            ScaleUp::Unsaid
        );
        assert_eq!(
            scale_up(&[later.clone(), earlier.clone()]),
            ScaleUp::NotTriggered(
                "pod didn't trigger scale-up: 1 max node group size reached".into()
            )
        );
        assert_eq!(
            scale_up(&[earlier, triggered, later]),
            ScaleUp::Triggered("pod triggered scale-up: [{pool 0->1 (max: 1)}]".into())
        );
    }

    /// A pool of another architecture than the base is pinned for is
    /// refused, whether its selector or one of its nodes says so; one with
    /// no node yet, or of the same architecture, is not.
    #[test]
    fn a_pool_of_another_architecture_is_refused() {
        use k8s_openapi::api::core::v1::Node;
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
        let node = |name: &str, arch: &str| Node {
            metadata: ObjectMeta {
                name: Some(name.into()),
                labels: Some(std::collections::BTreeMap::from([(
                    ARCH_LABEL.to_string(),
                    arch.to_string(),
                )])),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pool = KubePool {
            node_selector: [("workload".to_string(), "tracon-sandbox".to_string())].into(),
            ..Default::default()
        };
        assert_eq!(arch_refusal(&pool, &[], "amd64"), None);
        assert_eq!(
            arch_refusal(&pool, &[node("pool-a", "amd64")], "amd64"),
            None
        );
        let why = arch_refusal(
            &pool,
            &[node("pool-a", "amd64"), node("pool-b", "arm64")],
            "amd64",
        )
        .unwrap();
        assert!(
            why.starts_with(
                "the sandbox pool's nodes include pool-b (arm64); the sandbox base \
                             is pinned for amd64"
            ),
            "{why}"
        );
        assert!(
            why.contains("[runtime.kubernetes.pool] node_selector"),
            "{why}"
        );
        pool.node_selector
            .insert(BETA_ARCH_LABEL.into(), "arm64".into());
        let why = arch_refusal(&pool, &[], "amd64").unwrap();
        assert!(
            why.starts_with(
                "[runtime.kubernetes.pool] node_selector names beta.kubernetes.io/arch=arm64"
            ),
            "{why}"
        );
        assert_eq!(arch_refusal(&pool, &[], "arm64"), None);
    }

    #[test]
    fn a_create_a_quota_refuses_is_told_apart_from_other_failures() {
        assert!(quota_refused(
            403,
            "pods \"tracon-c-1\" is forbidden: exceeded quota: compute, requested: requests.memory=2Gi"
        ));
        assert!(quota_refused(
            403,
            "pods \"tracon-c-1\" is forbidden: maximum memory usage per Container is 1Gi, but limit is 4Gi"
        ));
        assert!(!quota_refused(
            403,
            "pods is forbidden: User cannot create resource"
        ));
        // The quota plugin's other refusal: the namespace's quota covers
        // limits.cpu, which a pod renders only when cpu_limit is set.
        let unset = "pods \"tracon-h-1\" is forbidden: failed quota: compute: must specify limits.cpu for: harness";
        assert!(quota_refused(403, unset));
        assert!(!quota_refused(409, "exceeded quota"));
        let error = refusal_error(
            "tracon-h-1",
            Refusal::Quota,
            Sizing::Session,
            &spec().resources,
            unset,
        );
        let RunnerError::Refused { reason, message } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(*reason, "quota");
        assert!(
            message.contains("requires every pod to set limits.cpu; set cpu_limit in [runtime.kubernetes.resources.session]"),
            "{message}"
        );
        assert_eq!(
            quota_unspecified(
                "failed quota: q: must specify limits.cpu,limits.memory,requests.memory"
            ),
            vec![
                ("limits.cpu", "cpu_limit"),
                ("limits.memory", "memory_limit"),
                ("requests.memory", "memory_request"),
            ]
        );
        assert!(quota_unspecified("exceeded quota: compute").is_empty());
    }
}
