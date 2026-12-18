//! `[runtime.apple]`: what Apple Containerization reads of its table beyond
//! the common keys (`config::runtimes::Common`). Every sandbox is a VM over
//! the sandbox protocol with no network of its own: its trees travel over
//! the files channel, its routes to the node are tunnels, and its harness
//! comes from the bundle on the stock base image (`[sandbox] base_image`) or
//! the repository's image, which `container build` makes.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::config::runtimes::{default_own, parse_own, Declared, Guarded, Host, Retired, Table};
use crate::config::Config;
use crate::config_schema::{live, restart, KeySpec, PathKind};

/// Apple's own part of `[runtime.apple]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppleRuntime {
    /// The `container` CLI. Empty: `/usr/local/bin/container`, where Apple's
    /// installer puts it.
    pub container: String,
    /// Refused when set: a VM's disk is the image's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub disk: String,
    /// How long one `container build` of a repository's image may take.
    pub build_timeout_secs: u64,
}

impl Default for AppleRuntime {
    fn default() -> Self {
        Self {
            container: String::new(),
            disk: String::new(),
            build_timeout_secs: 30 * 60,
        }
    }
}

/// `[runtime.apple]` in `cfg` to change, declared if it is not: what a
/// test sets its keys through.
#[cfg(any(test, feature = "test-support"))]
pub fn settings_mut(cfg: &mut Config) -> &mut AppleRuntime {
    cfg.runtime
        .table_mut("apple")
        .own_mut::<AppleRuntime>()
        .expect("the apple driver's table")
}

/// `[runtime.apple]` as `cfg` has it, or a table that sets nothing on a node
/// that does not run Apple.
pub fn settings(cfg: &Config) -> &AppleRuntime {
    static NONE: LazyLock<AppleRuntime> = LazyLock::new(AppleRuntime::default);
    cfg.runtime.own::<AppleRuntime>().unwrap_or(&NONE)
}

/// `[runtime.apple] memory` as `container` takes it (`2G`), or empty.
pub fn memory(cfg: &Config) -> String {
    crate::config::limits::parse_size(&cfg.runtime.common_of("apple").memory)
        .map(crate::config::limits::spell)
        .unwrap_or_default()
}

const KEYS: &[KeySpec] = &[
    restart("runtime.apple.container").exec(),
    restart("runtime.apple.max_sessions"),
    restart("runtime.apple.cpu"),
    restart("runtime.apple.memory"),
    restart("runtime.apple.disk"),
    restart("runtime.apple.build_timeout_secs"),
    live("runtime.apple.max_checks"),
    live("runtime.apple.min_memory"),
    live("runtime.apple.max_memory"),
];

/// Apple's table, as shared config code reads it.
pub static TABLE: Table = Table {
    keys: KEYS,
    shapes: crate::config_schema::walk::<AppleRuntime>,
    parse: parse_own::<AppleRuntime>,
    default: default_own::<AppleRuntime>,
    settle,
    host,
    guarded: &[Guarded {
        key: "runtime.apple.container",
        kind: PathKind::Executable,
        programs: &["container"],
        fallback: None,
    }],
    paths,
    mount: None,
    host_only: &[],
    ports: |_| Vec::new(),
    retired,
    rename,
    edited: |_, _| Ok(()),
};

fn paths(runtime: &Declared) -> Vec<(&'static str, String)> {
    let own = runtime.own::<AppleRuntime>();
    vec![(
        "runtime.apple.container",
        own.map(|own| own.container.clone()).unwrap_or_default(),
    )]
}

fn settle(runtime: &mut Declared) -> Result<(), String> {
    if let Some(cpu) = runtime.common.cpu {
        if cpu < 1.0 || cpu.fract() != 0.0 {
            return Err(format!(
                "runtime.apple.cpu = {cpu}: a VM takes whole CPUs, at least 1"
            ));
        }
    }
    let own = runtime
        .own::<AppleRuntime>()
        .ok_or("[runtime.apple] is not Apple's")?;
    if !own.disk.trim().is_empty() {
        return Err(
            "runtime.apple.disk: a sandbox VM's disk is its image's, so it is refused \
             rather than ignored; leave it out"
                .into(),
        );
    }
    Ok(())
}

/// A Mac's own runtime. Elsewhere it loads, and its checks say it needs a
/// Mac.
fn host(host: &Host) -> Result<bool, String> {
    Ok(host.mac)
}

fn retired(table: &toml::Table, out: &mut Retired) {
    if table.get("reserve_memory").is_some() {
        out.ignored
            .push(crate::driver::podman::table::RESERVE_MEMORY.replace("{table}", "apple"));
    }
}

/// `limit` and `cpus` before #1282.
fn rename(table: &mut toml_edit::Table) -> Vec<(String, String)> {
    [("limit", "max_sessions"), ("cpus", "cpu")]
        .into_iter()
        .filter(|(from, to)| crate::config::limits::rename(table, from, to))
        .map(|(from, to)| (from.to_string(), to.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_holds_what_it_is_given() {
        let path = std::path::Path::new("node.toml");
        let c = Config::from_toml("[runtime.apple]\nmemory = \"2048M\"\ncpu = 2\n", path).unwrap();
        assert_eq!(memory(&c), "2G");
        assert_eq!(c.runtime.common_of("apple").cpu, Some(2.0));
        assert_eq!(settings(&c).build_timeout_secs, 30 * 60);
        // Read by its own name, not by Podman's.
        assert_eq!(
            memory(&Config::from_toml("[runtime.podman]\nmemory = \"2G\"\n", path).unwrap()),
            ""
        );
    }
}
