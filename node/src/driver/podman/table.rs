//! `[runtime.podman]`: what Podman reads of its table beyond the common keys
//! (`config::runtimes::Common`), which size and bound its sandboxes.
//!
//! Every harness, check and preparation runs under `tracon-sandbox` from the
//! harness bundle, over the sandbox protocol, on the stock base or a
//! repository's image built on it: with no network of its own, its trees on
//! its own disk and its routes to the node as tunnels. The `sandbox_*`
//! switches that once chose this over the gateway container, harness images
//! and mounted volumes are gone ([`RETIRED_SWITCHES`]).

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::config::runtimes::{default_own, parse_own, Declared, Guarded, Host, Retired, Table};
use crate::config::Config;
use crate::config_schema::{live, restart, KeySpec, PathKind};

/// Podman's own part of `[runtime.podman]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PodmanRuntime {
    /// The podman binary. Empty: resolved from PATH, then well-known install
    /// locations: a node launched from a desktop launcher inherits a minimal
    /// PATH.
    pub podman: String,
    /// The name a harness reaches the node's gateways by: in a sandbox, a
    /// hosts entry for its own loopback, where the tunnels listen. Once also
    /// the gateway container's name, which an upgraded node removes under it
    /// (`driver::podman::setup::retire_gateway`).
    pub gateway_name: String,
    /// Start `tracon-sandbox` under Podman's `--init` rather than as the
    /// container's PID 1.
    pub sandbox_init: bool,
    /// Refused when set: Podman cannot hold a container to a disk size on
    /// every storage driver.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub disk: String,
}

/// The name a harness reaches the node by when `gateway_name` is not set.
pub const DEFAULT_GATEWAY_NAME: &str = "tracon-gw";

impl Default for PodmanRuntime {
    fn default() -> Self {
        Self {
            podman: String::new(),
            gateway_name: DEFAULT_GATEWAY_NAME.into(),
            sandbox_init: false,
            disk: String::new(),
        }
    }
}

/// `[runtime.podman]` in `cfg` to change, declared if it is not: what a
/// test sets its keys through.
#[cfg(any(test, feature = "test-support"))]
pub fn settings_mut(cfg: &mut Config) -> &mut PodmanRuntime {
    cfg.runtime
        .table_mut("podman")
        .own_mut::<PodmanRuntime>()
        .expect("the podman driver's table")
}

/// `[runtime.podman]` as `cfg` has it, or a table that sets nothing on a
/// node that does not run Podman.
pub fn settings(cfg: &Config) -> &PodmanRuntime {
    static NONE: LazyLock<PodmanRuntime> = LazyLock::new(PodmanRuntime::default);
    cfg.runtime.own::<PodmanRuntime>().unwrap_or(&NONE)
}

/// What a Podman sandbox gets when its spec says nothing: `memory` and `cpu`.
pub fn resources(cfg: &Config) -> crate::provider::Resources {
    let common = cfg.runtime.common_of("podman");
    crate::provider::Resources {
        cpu_millis: common
            .cpu
            .and_then(|cpu| crate::config::limits::millis("runtime.podman.cpu", cpu).ok()),
        memory_bytes: crate::config::limits::parse_size(&common.memory).ok(),
        disk_bytes: None,
    }
}

const KEYS: &[KeySpec] = &[
    restart("runtime.podman.podman").exec(),
    restart("runtime.podman.gateway_name"),
    restart("runtime.podman.sandbox_init"),
    restart("runtime.podman.memory"),
    restart("runtime.podman.cpu"),
    restart("runtime.podman.disk"),
    live("runtime.podman.max_sessions"),
    live("runtime.podman.max_checks"),
    live("runtime.podman.min_memory"),
    live("runtime.podman.max_memory"),
];

/// Podman's table, as shared config code reads it.
pub static TABLE: Table = Table {
    keys: KEYS,
    shapes: crate::config_schema::walk::<PodmanRuntime>,
    parse: parse_own::<PodmanRuntime>,
    default: default_own::<PodmanRuntime>,
    settle,
    host,
    guarded: &[Guarded {
        key: "runtime.podman.podman",
        kind: PathKind::Executable,
        programs: &["podman", "podman-remote"],
        fallback: Some(fallback),
    }],
    paths,
    mount: None,
    host_only: &[],
    ports: |_| Vec::new(),
    retired,
    rename: |_| Vec::new(),
    edited: |_, _| Ok(()),
};

fn fallback() -> Vec<std::path::PathBuf> {
    super::cli::podman_candidates().to_vec()
}

fn paths(runtime: &Declared) -> Vec<(&'static str, String)> {
    let own = runtime.own::<PodmanRuntime>();
    vec![(
        "runtime.podman.podman",
        own.map(|own| own.podman.clone()).unwrap_or_default(),
    )]
}

fn settle(runtime: &mut Declared) -> Result<(), String> {
    let own = runtime
        .own::<PodmanRuntime>()
        .ok_or("[runtime.podman] is not Podman's")?;
    if !own.disk.trim().is_empty() {
        return Err(
            "runtime.podman.disk: Podman cannot hold a sandbox to a disk size on every \
             storage driver, so it is refused rather than ignored; leave it out"
                .into(),
        );
    }
    Ok(())
}

/// What a Mac is told when its `node.toml` declares Podman.
pub const PODMAN_ON_MAC: &str = "Podman is not supported on macOS: a Mac runs its sandboxes \
    with Apple Containerization. Declare [runtime.apple] with driver = \"apple\" in its place, \
    install Apple's container package, and run `container system start \
    --enable-kernel-install` once (docs/guides/install.md, \"On a Mac with Apple \
    Containerization\")";

/// A Linux machine's own runtime, outside a pod; never a Mac's.
fn host(host: &Host) -> Result<bool, String> {
    match host.mac {
        true => Err(PODMAN_ON_MAC.into()),
        false => Ok(!host.pod),
    }
}

/// The `[runtime.podman]` switches that chose the sandbox protocol and its
/// parts over the paths it replaced, which are gone.
pub const RETIRED_SWITCHES: [&str; 5] = [
    "sandbox_protocol",
    "sandbox_files",
    "sandbox_tunnels",
    "sandbox_images",
    "sandbox_services",
];

/// A retired switch turned off is refused: the path it kept is gone, and
/// running the default instead would change what the operator asked for
/// without saying so. One set `true` asks for what always happens, and is
/// only worth a line in the log, as is `reserve_memory`, which kept memory
/// free for the machine when it was measured before each start (#1581).
fn retired(table: &toml::Table, out: &mut Retired) {
    let set: Vec<(&str, bool)> = RETIRED_SWITCHES
        .into_iter()
        .filter_map(|key| Some((key, table.get(key)?.as_bool()?)))
        .collect();
    let off: Vec<&str> = set
        .iter()
        .filter(|(_, on)| !on)
        .map(|(key, _)| *key)
        .collect();
    if !off.is_empty() {
        out.refused = Some(format!(
            "[runtime.podman] {} = false is no longer supported: Podman runs every sandbox over \
             the sandbox protocol, on the stock base with the harnesses from the bundle, with no \
             network but tunnels to the node, and the gateway container, harness images and \
             mounted volumes those switches kept are gone. Delete the line{} and run `tracon setup` \
             (it removes the old gateway); a [[repo]] entry with `image =`, or a Dockerfile not on \
             `FROM ${{TRACON_SANDBOX_BASE}}`, moves to `build` steps (docs/guides/sessions.md, \"Repository recipes on the stock base\"); \
             `tracon gc --legacy` removes the old harness images",
            off.join(" = false, "),
            if off.len() > 1 { "s" } else { "" },
        ));
        return;
    }
    for (key, _) in set {
        out.ignored.push(format!(
            "[runtime.podman] {key} is ignored; Podman always runs that way now, so the line \
             can go"
        ));
    }
    if table.get("reserve_memory").is_some() {
        out.ignored
            .push(RESERVE_MEMORY.replace("{table}", "podman"));
    }
}

/// What a retired `reserve_memory` is said to be, for `{table}`.
pub const RESERVE_MEMORY: &str = "[runtime.{table}] reserve_memory is ignored; this node's \
    machine is no longer measured, and sandboxes on this runtime are bounded by max_sessions \
    and max_checks, so the line can go";

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Result<Config, String> {
        Config::from_toml(text, std::path::Path::new("node.toml"))
    }

    #[test]
    fn podman_holds_what_it_is_given() {
        let c = load("[runtime.podman]\nmemory = \"2G\"\ncpu = 1.5\nmax_sessions = 3\n").unwrap();
        let r = resources(&c);
        assert_eq!(r.memory_bytes, Some(2 << 30));
        assert_eq!(r.cpu_millis, Some(1500));
        assert_eq!(c.local_max_sessions(), Some(3));
        assert_eq!(c.local_max_checks(), Some(2));
        let c = load("[runtime.podman]\nmax_checks = 1\npodman = \"/usr/bin/podman\"\ngateway_name = \"gw\"\n").unwrap();
        assert_eq!(c.local_max_checks(), Some(1));
        assert_eq!(settings(&c).podman, "/usr/bin/podman");
        assert_eq!(settings(&c).gateway_name, "gw");
        assert_eq!(
            settings(&Config::default()).gateway_name,
            DEFAULT_GATEWAY_NAME
        );
    }

    /// A retired switch turned off is refused, with the way over; one turned
    /// on is named and ignored; `reserve_memory` is named and ignored.
    #[test]
    fn a_retired_switch_turned_off_is_refused_with_the_way_over() {
        let off = "[runtime.podman]\nsandbox_protocol = false\nsandbox_files = false\n";
        let error = load(off).unwrap_err();
        assert!(
            error
                .contains("sandbox_protocol = false, sandbox_files = false is no longer supported"),
            "{error}"
        );
        assert!(error.contains("Delete the lines"), "{error}");
        let mut out = Retired::default();
        retired(
            &toml::from_str(
                "sandbox_init = true\nsandbox_images = true\nreserve_memory = \"1G\"\n",
            )
            .unwrap(),
            &mut out,
        );
        assert!(out.refused.is_none());
        assert_eq!(out.ignored.len(), 2, "{:?}", out.ignored);
        assert!(out.ignored[0].contains("[runtime.podman] sandbox_images is ignored"));
        assert!(out.ignored[1].contains("[runtime.podman] reserve_memory is ignored"));
        load("[runtime.podman]\nsandbox_images = true\nreserve_memory = \"1G\"\n").unwrap();
    }
}
