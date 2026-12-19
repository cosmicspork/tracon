//! `[runtime.sprites]`: what Fly Sprites reads of its table beyond the
//! common keys (`config::runtimes::Common`). The API token is never here: it
//! is a node credential (`credential` names it), read from the broker each
//! time the driver calls the API.

use std::net::{SocketAddr, SocketAddrV4};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::config::runtimes::{default_own, parse_own, Declared, Host, Retired, Table};
use crate::config::Config;
use crate::config_schema::{live, restart, KeySpec};

/// Where the Sprites API is when `api` is not set.
pub const DEFAULT_API: &str = "https://api.sprites.dev";

/// Where the node takes its sprites' connections when `listen` is not set
/// and they dial it (`dial = "out"`): its own loopback, which the hub
/// relay's bridge reaches; a node whose sprites dial it directly sets an
/// address its public one forwards to.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7443";

/// Which way a sandbox connection between the node and a sprite is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dial {
    /// The node opens it: a command run in the sprite through the Sprites
    /// API (`tracon-sandbox relay`) carries it to the supervisor, which
    /// listens on a socket inside. The sprite's network allows nothing.
    #[default]
    In,
    /// The sprite opens it: its supervisor dials the node at
    /// `node_address`, or through the hub relay, which its network allows.
    Out,
}

impl Dial {
    pub fn as_str(self) -> &'static str {
        match self {
            Dial::In => "in",
            Dial::Out => "out",
        }
    }
}

/// `image` naming Sprites' own image rather than one of the node's.
pub const SPRITES_IMAGE: &str = "sprites";

/// Sprites' own part of `[runtime.sprites]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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
    /// Which way the node and a sprite connect: `in` (the node opens it
    /// through the API; the sprite's network allows nothing) or `out` (the
    /// sprite dials the node, at `node_address` or through the relay).
    pub dial: Dial,
    /// Where the node listens for its sprites, `ip:port`, with `dial =
    /// "out"`: what `node_address` forwards to, or the hub relay's
    /// `[mesh.sandbox_relay] target`. Empty: [`DEFAULT_LISTEN`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub listen: String,
    /// What a sprite dials, as a public IPv4 `ip:port`: the node's public
    /// address, or the hub relay listener's with `relay`. Its network policy
    /// allows this one address and nothing else, so it is an address, never
    /// a name.
    pub node_address: String,
    /// The name a sprite puts in SNI. Empty: the hub relay's name for this
    /// node with `relay`, else `tracon-node`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub server_name: String,
    /// Reach the node through the hub relay (`[mesh.sandbox_relay]`):
    /// `node_address` is then the relay listener's, and SNI names this node
    /// there.
    pub relay: bool,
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

/// What a sprite sends in SNI when nothing else names the node.
pub const DEFAULT_SERVER_NAME: &str = "tracon-node";

impl Default for SpritesRuntime {
    fn default() -> Self {
        Self {
            credential: String::new(),
            api: String::new(),
            image: String::new(),
            dial: Dial::In,
            listen: String::new(),
            node_address: String::new(),
            server_name: String::new(),
            relay: false,
            spend_limit_usd: None,
            usd_per_hour: None,
        }
    }
}

impl SpritesRuntime {
    pub fn api(&self) -> String {
        match self.api.trim() {
            "" => DEFAULT_API.to_string(),
            url => url.trim_end_matches('/').to_string(),
        }
    }

    /// `listen`, or [`DEFAULT_LISTEN`] where it is not set.
    pub fn listen(&self) -> &str {
        match self.listen.trim() {
            "" => DEFAULT_LISTEN,
            listen => listen,
        }
    }

    /// [`Self::listen`], parsed.
    pub fn listen_addr(&self) -> Result<SocketAddr, String> {
        self.listen()
            .parse()
            .map_err(|_| format!("runtime.sprites.listen {:?} is not ip:port", self.listen))
    }

    /// The node opens each sprite's connection (`dial = "in"`).
    pub fn dials_in(&self) -> bool {
        self.dial == Dial::In
    }

    /// `node_address`, parsed; `Err` naming the key while it is unset.
    pub fn node_addr(&self) -> Result<SocketAddrV4, String> {
        let given = self.node_address.trim();
        if given.is_empty() {
            return Err(
                "runtime.sprites.node_address is not set: a sprite dials the node at a public \
                 IPv4 ip:port (the node's own, or the hub relay listener's with relay = true), \
                 and its network policy allows that address alone"
                    .into(),
            );
        }
        given.parse().map_err(|_| {
            format!(
                "runtime.sprites.node_address {given:?} is not an IPv4 ip:port; a sprite's \
                 network policy allows addresses, not names"
            )
        })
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
    restart("runtime.sprites.dial"),
    restart("runtime.sprites.listen"),
    restart("runtime.sprites.node_address"),
    restart("runtime.sprites.server_name"),
    restart("runtime.sprites.relay"),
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
    ports,
    retired: |_: &toml::Table, _: &mut Retired| {},
    rename: |_| Vec::new(),
    edited: |_, _| Ok(()),
};

/// The listener's port, where it is on this machine: only sprites that dial
/// the node have one.
fn ports(runtime: &Declared) -> Vec<(&'static str, u16)> {
    runtime
        .own::<SpritesRuntime>()
        .filter(|own| !own.dials_in())
        .and_then(|own| own.listen_addr().ok())
        .map(|addr| vec![("runtime.sprites.listen", addr.port())])
        .unwrap_or_default()
}

/// What only sprites that dial the node read: refused with `dial = "in"`,
/// where the node opens every connection and a sprite reaches nothing, so
/// none of them would do anything.
const DIAL_OUT_ONLY: &str = "listen, node_address, server_name and relay are for sprites that \
                             dial the node; with dial = \"in\" (the default) the node opens \
                             each sprite's connection and a sprite reaches nothing: leave them \
                             out, or set dial = \"out\"";

/// Refuse what no sprite could run with. An unset `credential` or
/// `node_address` loads, and the runtime's check says what to set: the
/// node still serves everything else.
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
    if own.dials_in() {
        for (key, set) in [
            ("listen", !own.listen.trim().is_empty()),
            ("node_address", !own.node_address.trim().is_empty()),
            ("server_name", !own.server_name.trim().is_empty()),
            ("relay", own.relay),
        ] {
            if set {
                return Err(format!("runtime.sprites.{key} is set: {DIAL_OUT_ONLY}"));
            }
        }
    }
    own.listen_addr()?;
    if !own.node_address.trim().is_empty() {
        own.node_addr()?;
    }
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
    if !own.server_name.is_empty()
        && !own
            .server_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(format!(
            "runtime.sprites.server_name {:?} is not a host name",
            own.server_name
        ));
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
            "[runtime.sprites]\ncredential = \"sprites\"\ndial = \"out\"\n\
             node_address = \"203.0.113.7:443\"\nlisten = \"0.0.0.0:7443\"\nspend_limit_usd = 2.5\nmemory = \"2G\"\ncpu = 2\n\
             max_sessions = 3\n",
        )
        .unwrap();
        let s = settings(&c);
        assert_eq!(s.credential, "sprites");
        assert_eq!(s.api(), DEFAULT_API);
        assert_eq!(s.node_addr().unwrap().to_string(), "203.0.113.7:443");
        assert_eq!(s.spend_limit_cents(), Some(250));
        // 2 CPUs and 4 GB at Fly's listed rates.
        assert!((s.price_per_hour(2, 4) - 0.1645).abs() < 1e-9);
        assert_eq!(c.runtime.common_of("sprites").max_sessions, Some(3));
        assert_eq!(c.runtime.ports(), vec![("runtime.sprites.listen", 7443)]);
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
            (
                "node_address = \"tracon.example.com:443\"",
                "not an IPv4 ip:port",
            ),
            (
                "node_address = \"[2001:db8::1]:443\"",
                "not an IPv4 ip:port",
            ),
            ("listen = \"7443\"", "runtime.sprites.listen"),
            ("cpu = 0.5", "whole vCPUs"),
            ("cpu = 32", "whole vCPUs"),
            ("spend_limit_usd = 0", "spend_limit_usd"),
            ("spend_limit_usd = -1", "spend_limit_usd"),
            ("usd_per_hour = -0.5", "usd_per_hour"),
            ("server_name = \"a b\"", "not a host name"),
            ("api = \"ftp://x\"", "not an http(s) URL"),
            ("image = \"ubuntu:latest\"", "refuses `latest`"),
            ("max_sessions = 0", "leave it out"),
        ] {
            let error = load(&format!("[runtime.sprites]\ndial = \"out\"\n{text}\n")).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
    }

    /// The node opens every connection by default, so what only a sprite
    /// that dials the node reads is refused rather than quietly unused.
    #[test]
    fn what_only_dialling_out_reads_is_refused_dialling_in() {
        let c = load("[runtime.sprites]\ncredential = \"sprites\"\n").unwrap();
        assert_eq!(settings(&c).dial, Dial::In);
        assert!(c.runtime.ports().is_empty());
        for text in [
            "listen = \"127.0.0.1:7443\"",
            "node_address = \"203.0.113.7:443\"",
            "server_name = \"tracon-node\"",
            "relay = true",
        ] {
            for dial in ["", "dial = \"in\"\n"] {
                let error = load(&format!("[runtime.sprites]\n{dial}{text}\n")).unwrap_err();
                let key = text.split(' ').next().unwrap();
                assert!(
                    error.contains(&format!("runtime.sprites.{key} is set"))
                        && error.contains("dial = \"out\""),
                    "{text}: {error}"
                );
            }
        }
        assert!(load("[runtime.sprites]\ndial = \"sideways\"\n").is_err());
    }

    /// Unset, the runtime still loads: its check names what to set.
    #[test]
    fn an_unset_address_loads_and_names_its_key() {
        let c = load("[runtime.sprites]\ndial = \"out\"\n").unwrap();
        let why = settings(&c).node_addr().unwrap_err();
        assert!(
            why.starts_with("runtime.sprites.node_address is not set"),
            "{why}"
        );
        assert_eq!(settings(&c).listen(), DEFAULT_LISTEN);
        assert_eq!(c.runtime.ports(), vec![("runtime.sprites.listen", 7443)]);
    }
}
