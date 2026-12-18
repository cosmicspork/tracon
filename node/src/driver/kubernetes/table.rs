//! `[runtime.kubernetes]`: what the pod-hosted runtime reads of its table
//! beyond the common keys (`config::runtimes::Common`): where its sandbox
//! pods run, how each kind is sized, what builds a repository's image, and
//! how its sandboxes reach the node.

use std::path::PathBuf;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::config::runtimes::{
    default_own, parse_own, Declared, Guarded, Host, HostOnly, Retired, Table,
};
use crate::config::Config;
use crate::config_schema::{live, restart, KeySpec, PathKind, HOST_ONLY_REASON};

/// `[runtime.kubernetes]` in `cfg` to change, declared if it is not: what a
/// test sets its keys through.
#[cfg(any(test, feature = "test-support"))]
pub fn settings_mut(cfg: &mut Config) -> &mut Kubernetes {
    cfg.runtime
        .table_mut("kubernetes")
        .own_mut::<Kubernetes>()
        .expect("the kubernetes driver's table")
}

/// `[runtime.kubernetes]` as `cfg` has it, or a table that sets nothing on a
/// node that does not run on a cluster.
pub fn settings(cfg: &Config) -> &Kubernetes {
    static NONE: LazyLock<Kubernetes> = LazyLock::new(Kubernetes::default);
    cfg.runtime.own::<Kubernetes>().unwrap_or(&NONE)
}

const KEYS: &[KeySpec] = &[
    restart("runtime.kubernetes.namespace"),
    restart("runtime.kubernetes.state_mount")
        .path(PathKind::Mount)
        .host_only(),
    restart("runtime.kubernetes.gateway_host"),
    restart("runtime.kubernetes.start_timeout_secs"),
    restart("runtime.kubernetes.unschedulable_grace_secs"),
    restart("runtime.kubernetes.image_pull_secrets"),
    restart("runtime.kubernetes.internal_cidrs"),
    restart("runtime.kubernetes.sandbox_port"),
    restart("runtime.kubernetes.memory"),
    restart("runtime.kubernetes.cpu"),
    restart("runtime.kubernetes.disk"),
    live("runtime.kubernetes.max_sessions"),
    // [runtime.kubernetes.builder]
    restart("runtime.kubernetes.builder.addr"),
    restart("runtime.kubernetes.builder.tls_dir").path(PathKind::SecretDir),
    restart("runtime.kubernetes.builder.registry"),
    restart("runtime.kubernetes.builder.docker_config").path(PathKind::SecretDir),
    restart("runtime.kubernetes.builder.timeout_secs"),
    restart("runtime.kubernetes.builder.buildctl").exec(),
    restart("runtime.kubernetes.builder.no_cache"),
    restart("runtime.kubernetes.shm_size"),
    restart("runtime.kubernetes.resources.session.cpu_request"),
    restart("runtime.kubernetes.resources.session.cpu_limit"),
    restart("runtime.kubernetes.resources.session.memory_request"),
    restart("runtime.kubernetes.resources.session.memory_limit"),
    restart("runtime.kubernetes.resources.command.cpu_request"),
    restart("runtime.kubernetes.resources.command.cpu_limit"),
    restart("runtime.kubernetes.resources.command.memory_request"),
    restart("runtime.kubernetes.resources.command.memory_limit"),
    restart("runtime.kubernetes.resources.probe.cpu_request"),
    restart("runtime.kubernetes.resources.probe.cpu_limit"),
    restart("runtime.kubernetes.resources.probe.memory_request"),
    restart("runtime.kubernetes.resources.probe.memory_limit"),
    // [runtime.kubernetes.pool]
    restart("runtime.kubernetes.pool.node_selector.*"),
    restart("runtime.kubernetes.pool.tolerations.key"),
    restart("runtime.kubernetes.pool.tolerations.operator"),
    restart("runtime.kubernetes.pool.tolerations.value"),
    restart("runtime.kubernetes.pool.tolerations.effect"),
    restart("runtime.kubernetes.pool.scale_up_grace_secs"),
];

/// Kubernetes's table, as shared config code reads it.
pub static TABLE: Table = Table {
    keys: KEYS,
    shapes: crate::config_schema::walk::<Kubernetes>,
    parse: parse_own::<Kubernetes>,
    default: default_own::<Kubernetes>,
    settle,
    host,
    guarded: &[
        Guarded {
            key: "runtime.kubernetes.builder.buildctl",
            kind: PathKind::Executable,
            programs: &["buildctl"],
            fallback: None,
        },
        Guarded {
            key: "runtime.kubernetes.builder.tls_dir",
            kind: PathKind::SecretDir,
            programs: &[],
            fallback: None,
        },
        Guarded {
            key: "runtime.kubernetes.builder.docker_config",
            kind: PathKind::SecretDir,
            programs: &[],
            fallback: None,
        },
        Guarded {
            key: "runtime.kubernetes.state_mount",
            kind: PathKind::Mount,
            programs: &[],
            fallback: None,
        },
    ],
    paths,
    mount: Some(("runtime.kubernetes.state_mount", state_mount)),
    host_only: &[HostOnly {
        key: "runtime.kubernetes.state_mount",
        reason: HOST_ONLY_REASON,
        at_node: false,
    }],
    ports,
    retired,
    rename,
    edited,
};

fn own(runtime: &Declared) -> &Kubernetes {
    static NONE: LazyLock<Kubernetes> = LazyLock::new(Kubernetes::default);
    runtime.own::<Kubernetes>().unwrap_or(&NONE)
}

fn state_mount(runtime: &Declared) -> PathBuf {
    own(runtime).state_mount.clone()
}

fn paths(runtime: &Declared) -> Vec<(&'static str, String)> {
    let shown = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let k = own(runtime);
    let mut out = vec![("runtime.kubernetes.state_mount", shown(&k.state_mount))];
    if let Some(builder) = &k.builder {
        out.push((
            "runtime.kubernetes.builder.buildctl",
            builder.buildctl.clone(),
        ));
        out.push((
            "runtime.kubernetes.builder.tls_dir",
            shown(&builder.tls_dir),
        ));
        out.push((
            "runtime.kubernetes.builder.docker_config",
            shown(&builder.docker_config),
        ));
    }
    out
}

fn ports(runtime: &Declared) -> Vec<(&'static str, u16)> {
    vec![("runtime.kubernetes.sandbox_port", own(runtime).sandbox_port)]
}

/// A pod's own runtime: the node runs in a cluster.
fn host(host: &Host) -> Result<bool, String> {
    Ok(host.pod)
}

/// Refuse sizing the cluster would refuse, and write what the common keys
/// size into the session pod's: `memory` over
/// `resources.session.memory_limit` (with the request lowered to it when it
/// was left to its default and is above it), `cpu` over `cpu_request`, and
/// `disk` as the ephemeral-storage limit.
fn settle(runtime: &mut Declared) -> Result<(), String> {
    use crate::config::limits::{memory, millis, quantity};
    let common = runtime.common.clone();
    let k = runtime
        .own_mut::<Kubernetes>()
        .ok_or("[runtime.kubernetes] is not Kubernetes's")?;
    let session = &mut k.resources.session;
    if let Some(bytes) = memory("runtime.kubernetes.memory", &common.memory)? {
        if session.memory_limit.is_some() {
            return Err(
                "runtime.kubernetes.memory and [runtime.kubernetes.resources.session] \
                 memory_limit both size a session's memory; keep memory"
                    .into(),
            );
        }
        session.memory_limit = Some(quantity(bytes));
        let default_request = 1u64 << 30;
        if session.memory_request.is_none() && bytes < default_request {
            session.memory_request = Some(quantity(bytes));
        }
    }
    if let Some(cpu) = common.cpu {
        let millis = millis("runtime.kubernetes.cpu", cpu)?;
        if session.cpu_request.is_some() {
            return Err(
                "runtime.kubernetes.cpu and [runtime.kubernetes.resources.session] \
                 cpu_request both size a session's CPU; keep cpu"
                    .into(),
            );
        }
        session.cpu_request = Some(format!("{millis}m"));
    }
    k.resources.session_disk = memory("runtime.kubernetes.disk", &k.disk)?.map(quantity);
    k.validate()
}

/// A builder the node cannot use is reported at start rather than fatal
/// there, so a node keeps running with one; but an edit that writes the
/// table is held to it.
fn edited(runtime: &Declared, changed: &[String]) -> Result<(), String> {
    let builder = "runtime.kubernetes.builder";
    if !changed
        .iter()
        .any(|key| key == builder || key.starts_with("runtime.kubernetes.builder."))
    {
        return Ok(());
    }
    match &own(runtime).builder {
        Some(settings) => super::build::validate_settings(settings)
            .map(drop)
            .map_err(|why| format!("[runtime.kubernetes.builder]: {why}")),
        None => Ok(()),
    }
}

/// The keys only harness pods read: their image, the claim they mounted, and
/// the uid and home a repository's image was layered for (every sandbox runs
/// as the stock base's own user now). Ignored, and worth one line in the log
/// rather than silence.
pub const RETIRED_KEYS: [&str; 4] = ["harness_image", "state_claim", "uid", "harness_home"];

/// `sandbox_protocol = false` is refused: the harness pods it kept are gone,
/// and running sandboxes instead would change what the operator asked for
/// without saying so, against manifests that may not admit them. Set `true`,
/// it asks for what always happens.
fn retired(table: &toml::Table, out: &mut Retired) {
    match table.get("sandbox_protocol").and_then(toml::Value::as_bool) {
        Some(false) => {
            out.refused = Some(
                "[runtime.kubernetes] sandbox_protocol = false is no longer supported: Kubernetes runs \
                 every harness, check and preparation in a sandbox pod over the sandbox protocol, on \
                 the stock base with the harnesses from the bundle, and the harness pods, harness \
                 images and run Secrets that setting kept are gone. Apply the shipped manifests \
                 (deploy/kubernetes/base: the node's Role, its NetworkPolicies and the \
                 `tracon-sandbox` policy), delete the line, and run `tracon check-boundary --deep` in \
                 the node pod; a [[repo]] entry with `image =`, or a Dockerfile not on \
                 `FROM ${TRACON_SANDBOX_BASE}`, moves to `build` steps (docs/guides/sessions.md, \"Repository recipes on the stock base\")"
                    .into(),
            );
            return;
        }
        Some(true) => out.ignored.push(
            "[runtime.kubernetes] sandbox_protocol is ignored; Kubernetes always runs that way \
             now, so the line can go"
                .into(),
        ),
        None => {}
    }
    for key in RETIRED_KEYS {
        if table.get(key).is_some() {
            out.ignored.push(format!(
                "runtime.kubernetes.{key} configured the harness pods, which were removed; it is \
                 ignored, and the line can go"
            ));
        }
    }
    if table
        .get("builder")
        .and_then(|builder| builder.get("do_token_file"))
        .is_some()
    {
        out.ignored.push(
            "[runtime.kubernetes.builder] do_token_file is ignored; DigitalOcean sandboxes were \
             removed, so the line can go"
                .into(),
        );
    }
}

/// A session pod's memory limit and CPU request, when whole binary units and
/// whole millicores say them exactly, moved to `memory` and `cpu` (#1282). A
/// value the new key cannot hold as written (a quantity in decimal units) is
/// left where it is, under its old name, which is still read.
fn rename(table: &mut toml_edit::Table) -> Vec<(String, String)> {
    fn session(table: &mut toml_edit::Table) -> Option<&mut toml_edit::Table> {
        table
            .get_mut("resources")?
            .as_table_mut()?
            .get_mut("session")?
            .as_table_mut()
    }
    let mut moved = Vec::new();
    let read = |table: &mut toml_edit::Table, key: &str| {
        session(table)?
            .get(key)
            .and_then(toml_edit::Item::as_str)
            .map(str::to_string)
    };
    if let Some(size) = read(table, "memory_limit")
        .as_deref()
        .and_then(binary_quantity)
    {
        session(table).map(|t| t.remove("memory_limit"));
        table.insert("memory", toml_edit::value(size));
        moved.push(("resources.session.memory_limit".into(), "memory".into()));
    }
    if let Some(cpu) = read(table, "cpu_request").as_deref().and_then(cpu_count) {
        session(table).map(|t| t.remove("cpu_request"));
        let value = match cpu.fract() == 0.0 {
            true => toml_edit::value(cpu as i64),
            false => toml_edit::value(cpu),
        };
        table.insert("cpu", value);
        moved.push(("resources.session.cpu_request".into(), "cpu".into()));
    }
    moved
}

/// A Kubernetes quantity in whole binary units (`4Gi`) as a size (`4G`).
fn binary_quantity(value: &str) -> Option<String> {
    let (number, unit) = value.trim().split_at(value.trim().len().checked_sub(2)?);
    if !matches!(unit, "Ki" | "Mi" | "Gi" | "Ti") || number.is_empty() {
        return None;
    }
    number.parse::<u64>().ok()?;
    Some(format!("{number}{}", &unit[..1]))
}

/// A CPU quantity (`250m`, `2`, `1.5`) as a count, when it is one.
fn cpu_count(value: &str) -> Option<f64> {
    let value = value.trim();
    let count = match value.strip_suffix('m') {
        Some(millis) => millis.parse::<u32>().ok()? as f64 / 1000.0,
        None => value.parse::<f64>().ok()?,
    };
    (count.is_finite() && count > 0.0).then_some(count)
}

/// The pod-hosted boundary: one sandbox pod per harness, check and
/// preparation, created by the node through the API and run over the sandbox
/// protocol (`driver::kubernetes`), isolated by the NetworkPolicies the
/// deployment carries (`deploy/kubernetes/base`). The node's state claim is
/// its own: no sandbox mounts it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Kubernetes {
    /// Namespace for sandbox pods. Empty: the node pod's own.
    pub namespace: String,
    /// Where the node's own state claim is mounted in its pod: where it keeps
    /// the volumes it sends its sandboxes over the files channel, and its
    /// builder's scratch space.
    pub state_mount: PathBuf,
    /// The name a sandbox resolves to its own loopback, where its tunnels to
    /// the node listen.
    pub gateway_host: String,
    /// What builds a repository's image here, `[runtime.kubernetes.builder]`.
    /// Left out, the node builds nothing, so a `[[repo]]` entry with `build`
    /// steps or a `prepare` has no image of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builder: Option<KubeBuilder>,
    /// How long a sandbox pod may take to start (scheduling, pulling its
    /// image, mounting) before the run is given up with the reason it was
    /// still waiting. Only the start is bounded here: a started command runs
    /// until it ends or its caller stops it, as it does under Podman.
    pub start_timeout_secs: u64,
    /// How long a sandbox pod may stay unschedulable (its `PodScheduled`
    /// condition `False`, reason `Unschedulable`) before the node acts: a
    /// session's pod is deleted and placed again with this runtime counted
    /// full, and a check's or a preparation's fails with the scheduler's
    /// message. Bounded by `start_timeout_secs`, which still applies.
    pub unschedulable_grace_secs: u64,
    /// Requests and limits for sandbox pods, `[runtime.kubernetes.resources]`.
    pub resources: KubeResources,
    /// Which of the cluster's nodes sandbox pods run on,
    /// `[runtime.kubernetes.pool]`. Left out, every sandbox pod sits on the
    /// node pod's own machine.
    pub pool: KubePool,
    /// Secrets a sandbox pod pulls its image with. Empty leaves the pod
    /// without any, so the namespace's `default` service account supplies
    /// its own (a registry integration that patches that account works
    /// unchanged). Naming any replaces that account's list for these pods.
    pub image_pull_secrets: Vec<String>,
    /// Size of the memory-backed `/dev/shm` every sandbox pod gets. Chromium
    /// keeps its renderers' shared memory there, and the 64 MiB a container
    /// runtime gives by default crashes a browser test. It counts against
    /// the pod's memory limit, so it must fit within both limits.
    pub shm_size: String,
    /// Address blocks the per-client egress proxy refuses besides the
    /// private ones (RFC 1918, 100.64.0.0/10, fc00::/7), which it always
    /// refuses here: a cluster whose pod or service range, or whose nodes'
    /// network, is publicly routable names it, so a grant cannot reach it.
    /// So does one whose network translates IPv6 to IPv4 (NAT64,
    /// `64:ff9b::/96`; 6to4, `2002::/16`): an IPv4 address carried inside
    /// such an IPv6 one is not decoded, so the block itself must be named.
    pub internal_cidrs: Vec<String>,
    /// The port the node listens on, on its pod address, for its sandboxes'
    /// connections: `tracon-sandbox` from the harness bundle, copied in by an
    /// init container that fetches it from the same port, dials it over TLS,
    /// and the harness's process, stdio, files and its routes to the MCP
    /// gateway, the model gateway and the proxies all travel over that one
    /// connection. The `tracon-sandbox` NetworkPolicy allows nothing else.
    pub sandbox_port: u16,
    /// A session pod's ephemeral-storage limit, as `limits::parse_size`
    /// reads a size. Its memory limit and CPU request are the common
    /// `memory` and `cpu`, written over `resources.session`'s `memory_limit`
    /// and `cpu_request` at load ([`settle`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub disk: String,
}

/// The port a pod-hosted node takes its sandboxes' connections on by
/// default.
pub const KUBE_SANDBOX_PORT: u16 = 7426;

/// The nodes every sandbox pod (a session's, a check's, a preparation's) is
/// placed on, in place of the node pod's own machine: those carrying every
/// `node_selector` label, whose taints `tolerations` let them onto. A pool
/// the cluster's autoscaler grows from zero is waited for, not taken as full
/// (`scale_up_grace_secs`). Left out (no `node_selector`), sandboxes keep
/// to the node pod's machine by pod affinity, as before.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KubePool {
    /// Labels a node must carry for a sandbox pod to run there (the pod's
    /// `nodeSelector`): a node pool's own label, say `workload =
    /// "tracon-sandbox"`. The node adds `kubernetes.io/arch` for the
    /// architecture its sandbox base is pinned for.
    pub node_selector: std::collections::BTreeMap<String, String>,
    /// Taints a sandbox pod tolerates, as Kubernetes spells a toleration:
    /// the pool's own `NoSchedule` taint, which keeps everything else off it.
    pub tolerations: Vec<KubeToleration>,
    /// How long a sandbox pod in the pool may stay unschedulable before the
    /// node gives it up, in place of `unschedulable_grace_secs`, counted
    /// from when it was first unschedulable: a new node takes minutes to
    /// boot and join, and an autoscaler may say nothing of the pod for a
    /// while. Only a `NotTriggerScaleUp` from the cluster autoscaler (no node
    /// it could add would take the pod) gives it up after
    /// `unschedulable_grace_secs` instead. Bounded by `start_timeout_secs`,
    /// which still applies.
    pub scale_up_grace_secs: u64,
}

impl Default for KubePool {
    fn default() -> Self {
        Self {
            node_selector: Default::default(),
            tolerations: Vec::new(),
            scale_up_grace_secs: 10 * 60,
        }
    }
}

/// One taint a sandbox pod tolerates: `key`, `operator` (`Equal`, the
/// default, or `Exists`), `value` and `effect` (`NoSchedule`,
/// `PreferNoSchedule`, `NoExecute`; empty for any).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KubeToleration {
    pub key: String,
    pub operator: String,
    pub value: String,
    pub effect: String,
}

impl KubeToleration {
    /// Whether it tolerates the taint `key=value:effect`, as the scheduler
    /// reads a toleration.
    pub fn tolerates(&self, key: &str, value: &str, effect: &str) -> bool {
        let effect_matches = self.effect.is_empty() || self.effect == effect;
        let key_matches = match self.operator.as_str() {
            "Exists" => self.key.is_empty() || self.key == key,
            _ => self.key == key && self.value == value,
        };
        effect_matches && key_matches
    }
}

/// A label's key as the API server checks it: an optional DNS-subdomain
/// prefix and `/`, then a name.
fn label_key(key: &str) -> bool {
    let (prefix, name) = match key.rsplit_once('/') {
        Some((prefix, name)) => (Some(prefix), name),
        None => (None, key),
    };
    prefix.is_none_or(dns_subdomain) && label_name(name)
}

/// A label's name, or a non-empty value: at most 63 characters,
/// alphanumeric at both ends, `-`, `_` and `.` between.
fn label_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl KubePool {
    /// Whether sandbox pods go to a pool rather than the node pod's machine.
    pub fn is_set(&self) -> bool {
        !self.node_selector.is_empty()
    }

    /// Refuse what the API server would reject at every pod create, and
    /// tolerations with no pool to keep them to, which would let sandboxes
    /// onto any node.
    fn validate(&self) -> Result<(), String> {
        const KEY: &str = "runtime.kubernetes.pool";
        if !self.tolerations.is_empty() && self.node_selector.is_empty() {
            return Err(format!(
                "{KEY}.tolerations without a node_selector would let sandbox pods onto any \
                 node; name the pool's label in {KEY}.node_selector"
            ));
        }
        for (key, value) in &self.node_selector {
            if !label_key(key) {
                return Err(format!("{KEY}.node_selector: {key:?} is not a label key"));
            }
            if !value.is_empty() && !label_name(value) {
                return Err(format!(
                    "{KEY}.node_selector: {value:?} ({key}) is not a label value"
                ));
            }
        }
        for toleration in &self.tolerations {
            let operator = toleration.operator.as_str();
            if !matches!(operator, "" | "Equal" | "Exists") {
                return Err(format!(
                    "{KEY}.tolerations: operator {operator:?} is neither Equal nor Exists"
                ));
            }
            if !matches!(
                toleration.effect.as_str(),
                "" | "NoSchedule" | "PreferNoSchedule" | "NoExecute"
            ) {
                return Err(format!(
                    "{KEY}.tolerations: effect {:?} is not NoSchedule, PreferNoSchedule or \
                     NoExecute",
                    toleration.effect
                ));
            }
            if operator == "Exists" && !toleration.value.is_empty() {
                return Err(format!(
                    "{KEY}.tolerations: {:?} names a value with operator Exists",
                    toleration.key
                ));
            }
            if operator != "Exists" && !label_key(&toleration.key) {
                return Err(format!(
                    "{KEY}.tolerations: {:?} is not a taint key (only Exists may leave it \
                     empty)",
                    toleration.key
                ));
            }
        }
        if self.scale_up_grace_secs == 0 {
            return Err(format!("{KEY}.scale_up_grace_secs must be at least 1"));
        }
        Ok(())
    }
}

/// What a sandbox pod asks the scheduler for. Three kinds: a session (the
/// harness and whatever it runs while the operator works), a command run to
/// completion (a check, a preparation), which is where a test suite with a
/// bundler and a browser lands, and a probe (a version, a `command -v`, a
/// reachability check), which runs nothing a repository brings.
///
/// Every pod renders explicit requests and a memory limit. A namespace's
/// LimitRange otherwise fills in its own, and a request above its default
/// limit is refused at admission rather than defaulted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KubeResources {
    pub session: PodResources,
    pub command: PodResources,
    pub probe: PodResources,
    /// A session pod's ephemeral-storage limit, from `[runtime.kubernetes]
    /// disk` as a quantity ([`settle`]).
    #[serde(skip)]
    pub session_disk: Option<String>,
}

/// One kind of sandbox pod's requests and limits, as Kubernetes quantities
/// (`500m`, `2Gi`). An unset key takes the default for its kind
/// (`KubeResources::session`, `KubeResources::command`,
/// `KubeResources::probe`), so a table that changes one value keeps the rest.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PodResources {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_limit: Option<String>,
    /// Unset by default: a CPU limit throttles a build or a test run on a
    /// node that has idle cores, and buys nothing a request does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_limit: Option<String>,
}

/// A pod's resources with every default filled in: what is rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodSizing {
    pub cpu_request: String,
    pub memory_request: String,
    pub memory_limit: String,
    pub cpu_limit: Option<String>,
    /// The ephemeral-storage limit, a session's only (`[runtime.kubernetes]
    /// disk`).
    pub disk_limit: Option<String>,
}

impl PodResources {
    fn over(&self, base: PodSizing) -> PodSizing {
        PodSizing {
            cpu_request: self.cpu_request.clone().unwrap_or(base.cpu_request),
            memory_request: self.memory_request.clone().unwrap_or(base.memory_request),
            memory_limit: self.memory_limit.clone().unwrap_or(base.memory_limit),
            cpu_limit: self.cpu_limit.clone().or(base.cpu_limit),
            disk_limit: base.disk_limit,
        }
    }
}

impl KubeResources {
    /// A session's pod. The defaults suit one shared 4 vCPU / 8 GiB node: a
    /// harness idles near a few hundred MiB, but a session also runs the
    /// project's tests, so the limit leaves room for a browser.
    pub fn session(&self) -> PodSizing {
        self.session.over(PodSizing {
            cpu_request: "250m".into(),
            memory_request: "1Gi".into(),
            memory_limit: "4Gi".into(),
            cpu_limit: None,
            disk_limit: self.session_disk.clone(),
        })
    }

    /// A check's or a preparation's pod. A Laravel suite with Vite and
    /// Playwright peaks around 2 to 3 GiB, so that much is requested rather
    /// than hoped for.
    pub fn command(&self) -> PodSizing {
        self.command.over(PodSizing {
            cpu_request: "500m".into(),
            memory_request: "2Gi".into(),
            memory_limit: "4Gi".into(),
            cpu_limit: None,
            disk_limit: None,
        })
    }

    /// A probe's pod. Captured pods are pinned to the node's own Kubernetes
    /// node, so one the node cannot fit is refused outright rather than left
    /// pending; a `--version` sized as a test suite was refused on a node
    /// that still had room for a session.
    pub fn probe(&self) -> PodSizing {
        self.probe.over(PodSizing {
            cpu_request: "100m".into(),
            memory_request: "128Mi".into(),
            memory_limit: "512Mi".into(),
            cpu_limit: None,
            disk_limit: None,
        })
    }
}

/// A Secret's name: a DNS subdomain, as the API server checks it.
fn dns_subdomain(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

impl Kubernetes {
    /// Refuse sizing the API server would reject at every pod create, or that
    /// could never hold: a limit below its own request is refused by the
    /// API, and found at load it points at the line rather than at a
    /// session that will not start.
    fn validate(&self) -> Result<(), String> {
        for (kind, sizing, browser) in [
            ("session", self.resources.session(), true),
            ("command", self.resources.command(), true),
            ("probe", self.resources.probe(), false),
        ] {
            let key = |name: &str| format!("runtime.kubernetes.resources.{kind}.{name}");
            let parse = |name: &str, value: &str| {
                crate::config::kube_quantity(value)
                    .ok_or_else(|| format!("{}: {value:?} is not a quantity", key(name)))
            };
            let cpu_request = parse("cpu_request", &sizing.cpu_request)?;
            let memory_request = parse("memory_request", &sizing.memory_request)?;
            let memory_limit = parse("memory_limit", &sizing.memory_limit)?;
            if memory_limit < memory_request {
                return Err(format!(
                    "{} ({}) is below memory_request ({})",
                    key("memory_limit"),
                    sizing.memory_limit,
                    sizing.memory_request
                ));
            }
            if let Some(limit) = &sizing.cpu_limit {
                if parse("cpu_limit", limit)? < cpu_request {
                    return Err(format!(
                        "{} ({limit}) is below cpu_request ({})",
                        key("cpu_limit"),
                        sizing.cpu_request
                    ));
                }
            }
            let shm = crate::config::kube_quantity(&self.shm_size)
                .filter(|size| *size > 0.0)
                .ok_or_else(|| {
                    format!(
                        "runtime.kubernetes.shm_size: {:?} is not a positive quantity",
                        self.shm_size
                    )
                })?;
            // A probe's pod has no shared memory to hold.
            if browser && shm > memory_limit {
                return Err(format!(
                    "runtime.kubernetes.shm_size ({}) is larger than {} ({}): shared memory \
                     counts against the pod's memory limit",
                    self.shm_size,
                    key("memory_limit"),
                    sizing.memory_limit
                ));
            }
        }
        if let Some(name) = self
            .image_pull_secrets
            .iter()
            .find(|name| !dns_subdomain(name))
        {
            return Err(format!(
                "runtime.kubernetes.image_pull_secrets: {name:?} is not a Secret name"
            ));
        }
        // What the egress proxy refuses is part of the boundary, so a block
        // that does not parse is refused here, at load, rather than found at
        // the next boundary check with per-client egress already off.
        for block in &self.internal_cidrs {
            block
                .parse::<crate::gateway::proxy::Cidr>()
                .map_err(|error| format!("runtime.kubernetes.internal_cidrs: {error}"))?;
        }
        self.pool.validate()
    }
}

impl Default for Kubernetes {
    fn default() -> Self {
        Self {
            namespace: String::new(),
            state_mount: PathBuf::from("/state"),
            gateway_host: "tracon-gw".into(),
            builder: None,
            // A first pull of a repository image can be gigabytes.
            start_timeout_secs: 15 * 60,
            unschedulable_grace_secs: 60,
            resources: KubeResources::default(),
            pool: KubePool::default(),
            image_pull_secrets: Vec::new(),
            shm_size: "1Gi".into(),
            internal_cidrs: Vec::new(),
            sandbox_port: KUBE_SANDBOX_PORT,
            disk: String::new(),
        }
    }
}

/// A BuildKit daemon the node drives with `buildctl` over mutual TLS, and the
/// registry it pushes what it builds to
/// (`driver::kubernetes::build::BuildKitBuilder`). The push credential is
/// mounted in the node's pod, not the daemon's, but BuildKit's session auth
/// hands it to the daemon on request during a build, so it should be scoped
/// to the registry alone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KubeBuilder {
    /// `tcp://buildkitd.tracon-build.svc:1234`.
    pub addr: String,
    /// The client certificate: `ca.crt`, `tls.crt` and `tls.key`, as a
    /// cert-manager Secret mounts them.
    pub tls_dir: PathBuf,
    /// Where built images are pushed, as `host/namespace`:
    /// `registry.example.com/<namespace>`.
    pub registry: String,
    /// A directory holding a Docker `config.json` with a credential that may
    /// push to `registry`: what `DOCKER_CONFIG` names for `buildctl`, and what
    /// the node reads to look images up and remove them.
    pub docker_config: PathBuf,
    /// The longest one build may take. Left out, the node's own limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// The `buildctl` to run.
    pub buildctl: String,
    /// Build without BuildKit's cache (`--no-cache`). A daemon shared with
    /// anything else reuses a `RUN` it ran before on the same base for the
    /// same command, however that build reached the network, so a
    /// repository's `build` steps are held to their `egress` on a cache hit
    /// only when this node is the daemon's sole client, or with this on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_cache: bool,
}

impl Default for KubeBuilder {
    fn default() -> Self {
        Self {
            addr: "tcp://buildkitd.tracon-build.svc:1234".into(),
            tls_dir: PathBuf::from("/etc/tracon/buildkit"),
            registry: String::new(),
            docker_config: PathBuf::from("/etc/tracon/registry"),
            timeout_secs: None,
            buildctl: "buildctl".into(),
            no_cache: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Result<Config, String> {
        Config::from_toml(text, std::path::Path::new("node.toml"))
    }

    /// Every sandbox pod renders explicit requests and a memory limit, so a
    /// namespace's LimitRange never fills in a default the node did not
    /// choose; a check gets more than a session because a test suite with a
    /// browser needs it.
    #[test]
    fn an_internal_block_that_does_not_parse_is_refused_at_load() {
        let mut k = Kubernetes {
            internal_cidrs: vec!["203.0.113.0/24".into(), "64:ff9b::/96".into()],
            ..Kubernetes::default()
        };
        k.validate().unwrap();
        k.internal_cidrs.push("10.0.0.0/33".into());
        let why = k.validate().unwrap_err();
        assert!(
            why.starts_with("runtime.kubernetes.internal_cidrs:"),
            "{why}"
        );
        assert!(why.contains("10.0.0.0/33"), "{why}");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.toml");
        std::fs::write(
            &path,
            "[runtime.kubernetes]\ninternal_cidrs = [\"public-pods\"]\n",
        )
        .unwrap();
        let why = Config::try_load_from(&path).unwrap_err();
        assert!(why.contains("internal_cidrs"), "{why}");
    }

    #[test]
    fn kubernetes_pods_are_sized_by_default() {
        let k = Kubernetes::default();
        k.validate().unwrap();
        let session = k.resources.session();
        assert_eq!(session.cpu_request, "250m");
        assert_eq!(session.memory_request, "1Gi");
        assert_eq!(session.memory_limit, "4Gi");
        assert_eq!(session.cpu_limit, None);
        let command = k.resources.command();
        assert_eq!(command.cpu_request, "500m");
        assert_eq!(command.memory_request, "2Gi");
        assert_eq!(command.memory_limit, "4Gi");
        assert_eq!(command.cpu_limit, None);
        let probe = k.resources.probe();
        assert_eq!(probe.cpu_request, "100m");
        assert_eq!(probe.memory_request, "128Mi");
        assert_eq!(probe.memory_limit, "512Mi");
        assert_eq!(probe.cpu_limit, None);
        assert!(k.image_pull_secrets.is_empty());
        assert_eq!(k.shm_size, "1Gi");
    }

    /// A table that changes one value keeps its own kind's defaults for the
    /// rest, not the other kind's.
    #[test]
    fn a_partial_resources_table_keeps_its_kinds_defaults() {
        let cfg: Config = toml::from_str(
            r#"
            [runtime.kubernetes]
            image_pull_secrets = ["registry-tracon"]
            shm_size = "512Mi"
            [runtime.kubernetes.resources.command]
            memory_limit = "6Gi"
            cpu_limit = "3"
            "#,
        )
        .unwrap();
        let k = settings(&cfg);
        k.validate().unwrap();
        let command = k.resources.command();
        assert_eq!(command.memory_limit, "6Gi");
        assert_eq!(command.memory_request, "2Gi");
        assert_eq!(command.cpu_limit.as_deref(), Some("3"));
        assert_eq!(
            k.resources.session(),
            Kubernetes::default().resources.session()
        );
        assert_eq!(k.image_pull_secrets, ["registry-tracon"]);
        assert_eq!(k.shm_size, "512Mi");
    }

    #[test]
    fn kubernetes_sizing_the_api_would_refuse_is_refused_at_load() {
        let refused = |toml_text: &str, needle: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("node.toml");
            std::fs::write(&path, toml_text).unwrap();
            let error = Config::try_load_from(&path).unwrap_err();
            assert!(error.contains(needle), "{needle}: {error}");
        };
        refused(
            "[runtime.kubernetes.resources.session]\nmemory_request = \"6Gi\"\n",
            "runtime.kubernetes.resources.session.memory_limit (4Gi) is below memory_request (6Gi)",
        );
        refused(
            "[runtime.kubernetes.resources.command]\ncpu_request = \"2\"\ncpu_limit = \"1500m\"\n",
            "resources.command.cpu_limit (1500m) is below cpu_request (2)",
        );
        refused(
            "[runtime.kubernetes.resources.command]\nmemory_limit = \"4 GB\"\n",
            "resources.command.memory_limit: \"4 GB\" is not a quantity",
        );
        refused(
            "[runtime.kubernetes]\nshm_size = \"8Gi\"\n",
            "shm_size (8Gi) is larger than",
        );
        refused(
            "[runtime.kubernetes]\nshm_size = \"0\"\n",
            "not a positive quantity",
        );
        refused(
            "[runtime.kubernetes]\nimage_pull_secrets = [\"Registry_Creds\"]\n",
            "\"Registry_Creds\" is not a Secret name",
        );
        // Equal is allowed: a Guaranteed pod is a limit that meets its request.
        let mut k = Kubernetes::default();
        k.resources.command.memory_limit = Some("2048Mi".into());
        k.resources.command.cpu_limit = Some("0.5".into());
        k.validate().unwrap();
    }

    /// A pool is read as Kubernetes spells a node selector and its
    /// tolerations, and what the API server would refuse at every pod
    /// create is refused at load; left out, there is none.
    #[test]
    fn a_sandbox_pool_is_read_and_checked_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.toml");
        std::fs::write(
            &path,
            "[runtime.kubernetes.pool]\n\
             node_selector = { workload = \"tracon-sandbox\" }\n\
             tolerations = [{ key = \"workload\", value = \"tracon-sandbox\", effect = \"NoSchedule\" }]\n",
        )
        .unwrap();
        let loaded = Config::try_load_from(&path).unwrap();
        let pool = settings(&loaded).pool.clone();
        assert!(pool.is_set());
        assert_eq!(pool.node_selector["workload"], "tracon-sandbox");
        assert_eq!(pool.scale_up_grace_secs, 600);
        let toleration = &pool.tolerations[0];
        assert!(toleration.tolerates("workload", "tracon-sandbox", "NoSchedule"));
        assert!(!toleration.tolerates("workload", "minecraft", "NoSchedule"));
        assert!(!toleration.tolerates("workload", "tracon-sandbox", "NoExecute"));
        let any = KubeToleration {
            operator: "Exists".into(),
            ..Default::default()
        };
        assert!(any.tolerates("anything", "at-all", "NoExecute"));
        assert!(!Kubernetes::default().pool.is_set());

        let refused = |toml_text: &str, needle: &str| {
            std::fs::write(&path, toml_text).unwrap();
            let error = Config::try_load_from(&path).unwrap_err();
            assert!(error.contains(needle), "{needle}: {error}");
        };
        refused(
            "[runtime.kubernetes.pool]\ntolerations = [{ key = \"workload\", operator = \"Exists\" }]\n",
            "tolerations without a node_selector",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { \"a b\" = \"x\" }\n",
            "\"a b\" is not a label key",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"-x\" }\n",
            "\"-x\" (workload) is not a label value",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"x\" }\n\
             tolerations = [{ key = \"workload\", operator = \"Is\" }]\n",
            "operator \"Is\" is neither Equal nor Exists",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"x\" }\n\
             tolerations = [{ key = \"workload\", effect = \"NoRun\" }]\n",
            "effect \"NoRun\"",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"x\" }\n\
             tolerations = [{ key = \"workload\", operator = \"Exists\", value = \"x\" }]\n",
            "names a value with operator Exists",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"x\" }\n\
             tolerations = [{ value = \"x\" }]\n",
            "is not a taint key",
        );
        refused(
            "[runtime.kubernetes.pool]\nnode_selector = { workload = \"x\" }\nscale_up_grace_secs = 0\n",
            "scale_up_grace_secs must be at least 1",
        );
    }

    /// `sandbox_protocol = false` is refused with the way over; `true` asks
    /// for what always happens. The keys only harness pods read still load,
    /// and are named, as is a builder's DigitalOcean token.
    #[test]
    fn kubernetes_without_the_protocol_is_refused_with_the_way_over() {
        let kube = "[runtime.kubernetes]\n";
        let error = load(&format!("{kube}sandbox_protocol = false\n")).unwrap_err();
        assert!(error.contains("node.toml"), "{error}");
        assert!(
            error.contains("sandbox_protocol = false is no longer supported"),
            "{error}"
        );
        assert!(error.contains("deploy/kubernetes/base"), "{error}");
        assert!(error.contains("`build` steps"), "{error}");

        let text = format!(
            "{kube}sandbox_protocol = true\nharness_image = \"ghcr.io/o/h:1\"\n\
             state_claim = \"tracon-state\"\nuid = 1000\nharness_home = \"/home/agent\"\n\
             [runtime.kubernetes.builder]\ndo_token_file = \"/t\"\n"
        );
        let cfg = load(&text).unwrap();
        assert_eq!(
            cfg.runtime.kind(),
            Some(crate::provider::ProviderKind::Kubernetes)
        );
        let mut out = Retired::default();
        retired(
            toml::from_str::<toml::Table>(&text).unwrap()["runtime"]["kubernetes"]
                .as_table()
                .unwrap(),
            &mut out,
        );
        assert!(out.refused.is_none());
        let named: Vec<&str> = out
            .ignored
            .iter()
            .map(|line| line.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(
            named,
            [
                "[runtime.kubernetes]",
                "runtime.kubernetes.harness_image",
                "runtime.kubernetes.state_claim",
                "runtime.kubernetes.uid",
                "runtime.kubernetes.harness_home",
                "[runtime.kubernetes.builder]",
            ]
        );
    }

    /// The common keys size a session pod: `memory` its limit (and its
    /// request, when that is left to a default above it), `cpu` its
    /// request, `disk` its ephemeral storage. Each refuses the old key that
    /// sizes the same thing beside it.
    #[test]
    fn the_common_keys_size_a_session_pod() {
        let cfg = load(
            "[runtime.kubernetes]\nmemory = \"512M\"\ncpu = 2\ndisk = \"20G\"\nmax_sessions = 6\nshm_size = \"256Mi\"\n",
        )
        .unwrap();
        let k = settings(&cfg);
        let session = k.resources.session();
        assert_eq!(session.memory_limit, "512Mi");
        assert_eq!(session.memory_request, "512Mi");
        assert_eq!(session.cpu_request, "2000m");
        assert_eq!(k.resources.session_disk.as_deref(), Some("20Gi"));
        assert_eq!(session.disk_limit.as_deref(), Some("20Gi"));
        assert_eq!(k.resources.command().disk_limit, None);
        assert_eq!(cfg.local_max_sessions(), Some(6));
        let both = load(
            "[runtime.kubernetes]\nmemory = \"2G\"\n\
             [runtime.kubernetes.resources.session]\nmemory_limit = \"3Gi\"\n",
        )
        .unwrap_err();
        assert!(
            both.contains("both size a session's memory; keep memory"),
            "{both}"
        );
    }

    /// An older table's session limit and CPU request move to `memory` and
    /// `cpu` when the new keys hold them as written, and stay put when not.
    #[test]
    fn the_old_session_sizing_moves_to_the_common_keys() {
        let mut doc: toml_edit::DocumentMut = "[runtime.kubernetes.resources.session]\nmemory_limit = \"4Gi\" # four\ncpu_request = \"500m\"\n"
            .parse()
            .unwrap();
        let table = doc["runtime"]["kubernetes"].as_table_mut().unwrap();
        let moved = rename(table);
        assert_eq!(moved.len(), 2, "{moved:?}");
        let out = doc.to_string();
        assert!(out.contains("memory = \"4G\""), "{out}");
        assert!(out.contains("cpu = 0.5"), "{out}");
        let mut doc: toml_edit::DocumentMut =
            "[runtime.kubernetes.resources.session]\nmemory_limit = \"4G\"\n"
                .parse()
                .unwrap();
        assert!(rename(doc["runtime"]["kubernetes"].as_table_mut().unwrap()).is_empty());
    }
}
