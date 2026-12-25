//! `[runtime.sprites]`: what Fly Sprites reads of its table beyond the
//! common keys (`config::runtimes::Common`). The API token is never here: it
//! is a node credential (`credential` names it), read from the broker each
//! time the driver calls the API.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::config::runtimes::{default_own, parse_own, Declared, Host, Retired, Table};
use crate::config::Config;
use crate::config_schema::{live, restart, KeySpec};

/// Where the Sprites API is when `api` is not set.
pub const DEFAULT_API: &str = "https://api.sprites.dev";

/// `image` naming Sprites' own image rather than one of the node's.
pub const SPRITES_IMAGE: &str = "sprites";

/// Sprites' own part of `[runtime.sprites]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SpritesRuntime {
    /// The node credential (kind `env`) whose `TOKEN` is the Sprites API
    /// token. Required: without it the runtime is not usable, and its check
    /// says so.
    pub credential: String,
    /// The API's base URL, for a stand-in. Empty: [`DEFAULT_API`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api: String,
    /// What every sprite runs: empty for the node's stock base (`[sandbox]
    /// base_image`), `"sprites"` for Sprites' own image (a token restricted
    /// to a name prefix may not choose one), or an image reference of a
    /// public registry with a tag or digest.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image: String,
    /// The most each sprite may spend in a month, in US dollars, set on it
    /// as it is made: a sprite that reaches it is stopped by Fly. A token
    /// that may not set it fails every create rather than running without.
    /// Unset: none of the node's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spend_limit_usd: Option<f64>,
    /// What one sprite is counted at toward `[spend] infra_usd_per_day`, in
    /// US dollars an hour, for as long as it exists. Unset: its size at
    /// Fly's listed rates ([`USD_PER_CPU_HOUR`], [`USD_PER_GB_HOUR`]), which
    /// is what it costs at most while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usd_per_hour: Option<f64>,
}

/// Fly's listed price of a running sprite's CPU, per CPU an hour
/// (fly.io/sprites, December 2026). Fly bills what is used, so this is a
/// ceiling.
pub const USD_PER_CPU_HOUR: f64 = 0.0385;
/// And of its memory, per GB an hour.
pub const USD_PER_GB_HOUR: f64 = 0.021875;

impl SpritesRuntime {
    pub fn api(&self) -> String {
        match self.api.trim() {
            "" => DEFAULT_API.to_string(),
            url => url.trim_end_matches('/').to_string(),
        }
    }

    /// The image every sprite runs, as the create names it: `None` for
    /// Sprites' own.
    pub fn image_for(&self, cfg: &Config) -> Option<String> {
        match self.image.trim() {
            "" => Some(cfg.sandbox.base_image_ref()),
            SPRITES_IMAGE => None,
            image => Some(image.to_string()),
        }
    }

    /// What a sprite of `cpus` and `ram_gb` is counted at an hour.
    pub fn price_per_hour(&self, cpus: u32, ram_gb: u32) -> f64 {
        self.usd_per_hour
            .filter(|usd| usd.is_finite() && *usd >= 0.0)
            .unwrap_or(cpus as f64 * USD_PER_CPU_HOUR + ram_gb as f64 * USD_PER_GB_HOUR)
    }

    /// `spend_limit_usd` in whole cents, as the API takes it.
    pub fn spend_limit_cents(&self) -> Option<u64> {
        self.spend_limit_usd
            .filter(|usd| usd.is_finite() && *usd > 0.0)
            .map(|usd| (usd * 100.0).round().max(1.0) as u64)
    }
}

/// `[runtime.sprites]` in `cfg` to change, declared if it is not: what a
/// test sets its keys through.
#[cfg(any(test, feature = "test-support"))]
pub fn settings_mut(cfg: &mut Config) -> &mut SpritesRuntime {
    cfg.runtime
        .table_mut("sprites")
        .own_mut::<SpritesRuntime>()
        .expect("the sprites driver's table")
}

/// `[runtime.sprites]` as `cfg` has it, or a table that sets nothing on a
/// node that does not run Sprites.
pub fn settings(cfg: &Config) -> &SpritesRuntime {
    static NONE: LazyLock<SpritesRuntime> = LazyLock::new(SpritesRuntime::default);
    cfg.runtime.own::<SpritesRuntime>().unwrap_or(&NONE)
}

const KEYS: &[KeySpec] = &[
    restart("runtime.sprites.credential"),
    restart("runtime.sprites.api"),
    restart("runtime.sprites.image"),
    restart("runtime.sprites.spend_limit_usd"),
    restart("runtime.sprites.usd_per_hour"),
    restart("runtime.sprites.memory"),
    restart("runtime.sprites.cpu"),
    live("runtime.sprites.max_sessions"),
];

/// Sprites' table, as shared config code reads it.
pub static TABLE: Table = Table {
    keys: KEYS,
    shapes: crate::config_schema::walk::<SpritesRuntime>,
    parse: parse_own::<SpritesRuntime>,
    default: default_own::<SpritesRuntime>,
    settle,
    host,
    guarded: &[],
    paths: |_| Vec::new(),
    mount: None,
    host_only: &[],
    ports: |_| Vec::new(),
    retired,
    rename: |_| Vec::new(),
    edited: |_, _| Ok(()),
};

/// What only a sprite that dialled the node read.
const DIAL_OUT_KEYS: [&str; 4] = ["listen", "node_address", "server_name", "relay"];

/// The keys that chose which way a sprite and the node connect: the node
/// always connects in now. `dial = "out"` asked for what is gone, so it is
/// refused rather than read as `"in"`; the rest configured nothing else.
fn retired(table: &toml::Table, out: &mut Retired) {
    match table.get("dial").map(|dial| dial.as_str()) {
        None => {}
        Some(Some("in")) => out.ignored.push(
            "[runtime.sprites] dial is ignored; the node always connects in to its sprites \
             now, so the line can go"
                .into(),
        ),
        Some(dial) => {
            let dial = dial.unwrap_or("out");
            out.refused = Some(format!(
                "[runtime.sprites] dial = {dial:?} is no longer supported: the node connects in \
                 to each sprite through the Sprites API, and a sprite's network allows nothing. \
                 Remove the key, and listen, node_address, server_name and relay beside it, which \
                 nothing reads any more. A sprite left from before is removed when the node next \
                 takes its session back"
            ));
            return;
        }
    }
    for key in DIAL_OUT_KEYS {
        if table.get(key).is_some() {
            out.ignored.push(format!(
                "runtime.sprites.{key} configured sprites that dialled the node, which were \
                 removed; it is ignored, and the line can go"
            ));
        }
    }
}

/// Refuse what no sprite could run with. An unset `credential` loads, and
/// the runtime's check says what to set: the node still serves everything
/// else.
fn settle(runtime: &mut Declared) -> Result<(), String> {
    if let Some(cpu) = runtime.common.cpu {
        if !(1.0..=16.0).contains(&cpu) || cpu.fract() != 0.0 {
            return Err(format!(
                "runtime.sprites.cpu = {cpu}: a sprite takes whole vCPUs, 1 to 16"
            ));
        }
    }
    let own = runtime
        .own::<SpritesRuntime>()
        .ok_or("[runtime.sprites] is not Sprites'")?;
    if let Some(usd) = own.spend_limit_usd {
        if !usd.is_finite() || usd <= 0.0 || usd > 1_000_000.0 {
            return Err(format!(
                "runtime.sprites.spend_limit_usd = {usd}: give US dollars above 0 (at most \
                 1000000), or leave it out"
            ));
        }
    }
    if let Some(usd) = own.usd_per_hour {
        if !usd.is_finite() || !(0.0..=1000.0).contains(&usd) {
            return Err(format!(
                "runtime.sprites.usd_per_hour = {usd}: give US dollars from 0 to 1000, or \
                 leave it out to count each sprite at its size"
            ));
        }
    }
    let api = own.api();
    match url::Url::parse(&api) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => {}
        _ => return Err(format!("runtime.sprites.api {api:?} is not an http(s) URL")),
    }
    let image = own.image.trim();
    if !image.is_empty() && image != SPRITES_IMAGE && image.ends_with(":latest") {
        return Err(format!(
            "runtime.sprites.image {image:?}: Sprites refuses `latest`; name a tag or a digest"
        ));
    }
    Ok(())
}

/// Anywhere: it runs nothing on this machine. Never a machine's own, so
/// `tracon setup` never declares it.
fn host(_: &Host) -> Result<bool, String> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Result<Config, String> {
        Config::from_toml(text, std::path::Path::new("node.toml")).map_err(|e| e.to_string())
    }

    #[test]
    fn the_table_holds_what_it_is_given() {
        let c = load(
            "[runtime.sprites]\ncredential = \"sprites\"\nspend_limit_usd = 2.5\n\
             memory = \"2G\"\ncpu = 2\nmax_sessions = 3\n",
        )
        .unwrap();
        let s = settings(&c);
        assert_eq!(s.credential, "sprites");
        assert_eq!(s.api(), DEFAULT_API);
        assert_eq!(s.spend_limit_cents(), Some(250));
        // 2 CPUs and 4 GB at Fly's listed rates.
        assert!((s.price_per_hour(2, 4) - 0.1645).abs() < 1e-9);
        assert_eq!(c.runtime.common_of("sprites").max_sessions, Some(3));
        assert!(c.runtime.ports().is_empty());
        // The node's base, Sprites' own, or one named.
        assert_eq!(s.image_for(&c), Some(c.sandbox.base_image_ref()));
        let own = SpritesRuntime {
            image: "sprites".into(),
            ..s.clone()
        };
        assert_eq!(own.image_for(&c), None);
    }

    #[test]
    fn a_table_no_sprite_could_run_with_is_refused() {
        for (text, says) in [
            ("cpu = 0.5", "whole vCPUs"),
            ("cpu = 32", "whole vCPUs"),
            ("spend_limit_usd = 0", "spend_limit_usd"),
            ("spend_limit_usd = -1", "spend_limit_usd"),
            ("usd_per_hour = -0.5", "usd_per_hour"),
            ("api = \"ftp://x\"", "not an http(s) URL"),
            ("image = \"ubuntu:latest\"", "refuses `latest`"),
            ("max_sessions = 0", "leave it out"),
        ] {
            let error = load(&format!("[runtime.sprites]\n{text}\n")).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
    }

    /// `dial = "out"` is refused, naming the key and what to do; it is never
    /// read as `"in"`.
    #[test]
    fn dialling_out_is_refused_at_load() {
        for text in [
            "dial = \"out\"",
            "dial = \"out\"\nnode_address = \"203.0.113.7:443\"\nrelay = true",
        ] {
            let error = load(&format!(
                "[runtime.sprites]\ncredential = \"sprites\"\n{text}\n"
            ))
            .unwrap_err();
            for says in ["dial = \"out\"", "connects in", "Remove the key"] {
                assert!(error.contains(says), "{text}: {error}");
            }
        }
        assert!(load("[runtime.sprites]\ndial = \"sideways\"\n").is_err());
    }

    /// Every other key of that shape loads, changes nothing, and is named in
    /// the log.
    #[test]
    fn the_other_dialling_keys_are_ignored_and_named() {
        let plain = load("[runtime.sprites]\ncredential = \"sprites\"\n").unwrap();
        for (key, value) in [
            ("dial", "\"in\""),
            ("listen", "\"127.0.0.1:7443\""),
            ("node_address", "\"203.0.113.7:443\""),
            ("server_name", "\"tracon-node\""),
            ("relay", "true"),
        ] {
            let line = format!("{key} = {value}\n");
            let c = load(&format!(
                "[runtime.sprites]\ncredential = \"sprites\"\n{line}"
            ))
            .unwrap();
            assert_eq!(settings(&c), settings(&plain), "{key}");
            assert!(c.runtime.ports().is_empty(), "{key}");
            let mut found = Retired::default();
            retired(&toml::from_str(&line).unwrap(), &mut found);
            assert!(found.refused.is_none(), "{key}");
            assert_eq!(found.ignored.len(), 1, "{key}");
            assert!(found.ignored[0].contains(key), "{:?}", found.ignored);
        }
    }
}
