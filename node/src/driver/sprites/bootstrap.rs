//! How a sprite comes to run `tracon-sandbox`, with no mount and nothing of
//! the node's but what is sent.
//!
//! A sprite the node connects in to (`dial = "in"`, `SpritesDriver::make_in`)
//! is closed before anything secret goes in: its policy denies every
//! domain, read back as exactly that. Where the node gives its sprites this
//! release's own bundle, the sprite first fetches the release's archive
//! itself ([`FETCH`], [`INSTALL`]'s first half), while its network is still
//! Fly's default and nothing of the node's is in it; nothing in the archive
//! is unpacked or run until the policy reads back. Then [`SOCKETS`], the
//! archive checked against the node's digest again and unpacked
//! ([`UNPACK`]), or else the node's bundle written in (`deliver`),
//! [`PREPARE`], and the supervisor as a service listening on a socket
//! ([`listening_service`]), which the node connects in to (`opener`).
//!
//! A sprite that dials the node (`dial = "out"`):
//!
//! 1. [`INSTALL`], as root while the sprite's network is still Fly's
//!    default: the release's linux/amd64 harness bundle fetched from the
//!    release URL and checked against the digest the node read from the
//!    release's `.sha256`, unpacked to `/opt/tracon`. Nothing secret is in
//!    the sprite yet.
//! 2. The network policy: address rules allowing the node ([`Reach`]) and
//!    nothing else, read back before anything secret goes in.
//! 3. [`PREPARE`], as root: the harness's directories made for the image's
//!    user, the hub's name pinned in `/etc/hosts` where it is dialled
//!    through the relay (the sprite has no resolver), no container
//!    runtime's socket, and this run's token written where only that user
//!    reads it.
//! 4. The `tracon-sandbox` service: the supervisor with its dial, pin and
//!    the token's path, and the environment every process it starts
//!    inherits (the harness's home, its proxies and `NO_PROXY`), none of
//!    them secret. A service, not an exec: an exec ends after ten minutes.

use std::net::{Ipv4Addr, SocketAddrV4};

use serde_json::{json, Value};

use super::api::AddressRule;
use super::table::{SpritesRuntime, DEFAULT_SERVER_NAME};
use crate::config::Config;

/// The service the supervisor runs as.
pub const SERVICE: &str = "tracon-sandbox";
/// Where `PREPARE` leaves the token; the supervisor removes it once read.
pub const TOKEN_FILE: &str = "/run/tracon/token";
/// The supervisor, as `INSTALL` leaves it.
pub const SUPERVISOR: &str = "/opt/tracon/bin/tracon-sandbox";
/// What a sprite's bundle is built for: Sprites run linux/amd64 whatever
/// the node runs on.
pub const ARCH: &str = "amd64";
/// The home the harness's environment names (`sandbox_images::HOME`).
const HOME: &str = crate::sandbox_images::HOME;

/// Where [`FETCH`] leaves the release's archive for [`UNPACK`]: a
/// directory only root reads.
pub const FETCHED: &str = "/var/tmp/tracon-fetch";

/// The release's archive fetched into [`FETCHED`] and checked against the
/// node's digest; removed if it does not match. Nothing in it is unpacked
/// or run.
macro_rules! fetch {
    () => {
        r#"f=/var/tmp/tracon-fetch
rm -rf "$f"
mkdir -m 700 "$f"
trap 'rm -rf "$f"' EXIT
if command -v curl >/dev/null 2>&1; then
  curl -fsSL --retry 3 -o "$f/bundle.tar.gz" "$TRACON_BUNDLE_URL"
else
  wget -q -O "$f/bundle.tar.gz" "$TRACON_BUNDLE_URL"
fi
if ! echo "$TRACON_BUNDLE_SHA256  $f/bundle.tar.gz" | sha256sum -c - >/dev/null 2>&1; then
  echo "the bundle fetched from $TRACON_BUNDLE_URL does not match its digest" >&2
  exit 5
fi
"#
    };
}

/// The archive [`FETCHED`] holds moved into a directory of this script's
/// own, checked against the node's digest again, and only then unpacked to
/// `/opt/tracon`, owned by root and read-only to everyone else.
macro_rules! unpack {
    () => {
        r#"d=$(mktemp -d /var/tmp/tracon-bundle.XXXXXX)
trap 'rm -rf "$d" /var/tmp/tracon-fetch' EXIT
mv /var/tmp/tracon-fetch/bundle.tar.gz "$d/bundle.tar.gz"
echo "$TRACON_BUNDLE_SHA256  $d/bundle.tar.gz" | sha256sum -c - >/dev/null
mkdir "$d/x"
tar -xzf "$d/bundle.tar.gz" -C "$d/x"
rm -rf /opt/tracon
mkdir -p /opt
mv "$d/x/$TRACON_BUNDLE_VERSION/amd64" /opt/tracon
chown -R 0:0 /opt/tracon
chmod -R go-w,a+rX /opt/tracon
test -x /opt/tracon/bin/tracon-sandbox
"#
    };
}

/// Fetch, check and unpack the bundle, in one exec: a sprite that dials
/// the node, before its policy is set. Its environment:
/// `TRACON_BUNDLE_URL`, `TRACON_BUNDLE_SHA256`, `TRACON_BUNDLE_VERSION`.
pub const INSTALL: &str = concat!("set -eu\n", fetch!(), unpack!(), "echo installed");

/// [`INSTALL`]'s first half alone: a sprite the node connects in to fetches
/// the release's archive while its network is still Fly's default, and
/// nothing secret is in it. Its environment: `TRACON_BUNDLE_URL`,
/// `TRACON_BUNDLE_SHA256`. Exits 5 on a digest that does not match.
pub const FETCH: &str = concat!("set -eu\n", fetch!(), "trap - EXIT\necho fetched");

/// [`INSTALL`]'s second half alone, run once the sprite's network is closed
/// and read back. Its environment: `TRACON_BUNDLE_SHA256`,
/// `TRACON_BUNDLE_VERSION`.
pub const UNPACK: &str = concat!("set -eu\n", unpack!(), "echo installed");

/// Fail where a container runtime's socket is in the sprite: what a harness
/// could reach the sprite's own machine through.
pub const SOCKETS: &str = r#"set -eu
for s in /var/run/docker.sock /run/docker.sock /run/podman/podman.sock /run/containerd/containerd.sock; do
  if [ -S "$s" ]; then echo "a container runtime's socket is at $s" >&2; exit 3; fi
done
echo none"#;

/// Make the harness's directories, check for runtime sockets, pin the
/// hub's name, and write the token. Its environment: `TRACON_UID`,
/// `TRACON_GID`, `TRACON_DIRS` (one a line), `TRACON_HOSTS` (an
/// `/etc/hosts` line, or empty), `TRACON_TOKEN`.
pub const PREPARE: &str = r#"set -eu
for s in /var/run/docker.sock /run/docker.sock /run/podman/podman.sock /run/containerd/containerd.sock; do
  if [ -S "$s" ]; then echo "a container runtime's socket is at $s" >&2; exit 3; fi
done
printf '%s\n' "$TRACON_DIRS" | while IFS= read -r dir; do
  [ -n "$dir" ] || continue
  mkdir -p "$dir"
  chown "$TRACON_UID:$TRACON_GID" "$dir"
done
if [ -n "${TRACON_HOSTS:-}" ]; then
  printf '%s\n' "$TRACON_HOSTS" >> /etc/hosts
fi
mkdir -p /run/tracon
chown "$TRACON_UID:$TRACON_GID" /run/tracon
chmod 700 /run/tracon
umask 077
printf '%s' "$TRACON_TOKEN" > /run/tracon/token.new
chown "$TRACON_UID:$TRACON_GID" /run/tracon/token.new
mv /run/tracon/token.new /run/tracon/token
echo prepared"#;

/// The image's user, as `uid gid` on two lines.
pub const WHO: &str = "id -u; id -g";

/// The directories a run's sandbox needs its user to own: its home, its
/// working directory, and every directory the run's trees are sent into.
pub fn dirs(mounts: &[crate::runner::Mount], workdir: &str) -> Vec<String> {
    let mut out = vec![HOME.to_string(), workdir.to_string()];
    for mount in mounts {
        let target = mount.target.as_str();
        let safe = target.starts_with('/')
            && !target.split('/').any(|part| part == "..")
            && !target.contains(['\n', '\r', '\0'])
            && target != super::super::BUNDLE_TARGET
            && !target.starts_with("/opt/tracon/");
        if safe && !out.iter().any(|d| d == target) {
            out.push(target.to_string());
        }
    }
    out
}

/// How a sprite reaches the node, from `[runtime.sprites]` alone: a public
/// address, or the hub's relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Raw TLS to this address.
    Addr {
        addr: SocketAddrV4,
        server_name: String,
    },
    /// TLS inside a WebSocket to the hub's relay URL; `host` is resolved by
    /// the node and pinned in the sprite.
    Relay {
        url: String,
        host: String,
        port: u16,
        server_name: String,
    },
}

impl Reach {
    /// What `[runtime.sprites]` says; `Err` naming the key to set.
    pub fn of(cfg: &Config, own: &SpritesRuntime) -> Result<Reach, String> {
        if !own.node_address.trim().is_empty() {
            let addr = own.node_addr()?;
            let server_name = match own.server_name.trim() {
                "" if own.relay => crate::mesh::sandbox_relay::current_host().ok_or(
                    "runtime.sprites.relay: the node does not hold its hub relay stream yet \
                     ([mesh.sandbox_relay]), so it has no name there for SNI",
                )?,
                "" => DEFAULT_SERVER_NAME.to_string(),
                name => name.to_string(),
            };
            return Ok(Reach::Addr { addr, server_name });
        }
        if !own.relay {
            return Err(own.node_addr().unwrap_err());
        }
        let relay = &cfg.mesh.sandbox_relay;
        if !relay.enabled {
            return Err(
                "runtime.sprites.relay needs [mesh.sandbox_relay] enabled = true, with target = \
                 runtime.sprites.listen"
                    .into(),
            );
        }
        if relay.target.trim() != own.listen() {
            return Err(format!(
                "runtime.sprites.relay: [mesh.sandbox_relay] target ({:?}) is not \
                 runtime.sprites.listen ({:?}), so what the hub relays would not reach the \
                 sprites' listener",
                relay.target,
                own.listen()
            ));
        }
        let hub = cfg.mesh.public_hub().ok_or(
            "runtime.sprites.relay with no node_address dials the hub's own URL, and [mesh] \
             hub_url is not set",
        )?;
        let (url, host, port) = relay_url(hub).map_err(|e| format!("[mesh] hub_url {e}"))?;
        let server_name = match own.server_name.trim() {
            "" => crate::mesh::sandbox_relay::current_host().ok_or(
                "runtime.sprites.relay: the node does not hold its hub relay stream yet \
                 ([mesh.sandbox_relay]), so it has no name there for SNI",
            )?,
            name => name.to_string(),
        };
        Ok(Reach::Relay {
            url,
            host,
            port,
            server_name,
        })
    }

    /// The addresses a sprite may reach, as its policy allows them, and
    /// the `/etc/hosts` line that names the hub where it is dialled by
    /// name. A relay's host is looked up here; a sprite has no resolver.
    pub async fn resolve(&self) -> Result<(Vec<AddressRule>, Option<String>), String> {
        match self {
            Reach::Addr { addr, .. } => {
                public(*addr.ip())?;
                Ok((
                    vec![AddressRule::tcp(addr.ip().to_string(), addr.port())],
                    None,
                ))
            }
            Reach::Relay { host, port, .. } => {
                let ips: Vec<Ipv4Addr> = match host.parse::<Ipv4Addr>() {
                    Ok(ip) => vec![ip],
                    Err(_) => tokio::net::lookup_host((host.as_str(), *port))
                        .await
                        .map_err(|e| format!("look up the hub {host}: {e}"))?
                        .filter_map(|addr| match addr.ip() {
                            std::net::IpAddr::V4(ip) => Some(ip),
                            std::net::IpAddr::V6(_) => None,
                        })
                        .collect(),
                };
                let mut ips: Vec<Ipv4Addr> =
                    ips.into_iter().filter(|ip| public(*ip).is_ok()).collect();
                ips.sort();
                ips.dedup();
                let first = *ips
                    .first()
                    .ok_or_else(|| format!("the hub {host} has no public IPv4 address"))?;
                let hosts = host
                    .parse::<Ipv4Addr>()
                    .is_err()
                    .then(|| format!("{first} {host}"));
                Ok((
                    ips.iter()
                        .map(|ip| AddressRule::tcp(ip.to_string(), *port))
                        .collect(),
                    hosts,
                ))
            }
        }
    }

    /// The supervisor's dial, as its environment names it.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        match self {
            Reach::Addr { addr, server_name } => vec![
                ("TRACON_SANDBOX_ADDR", addr.to_string()),
                ("TRACON_SANDBOX_SERVER_NAME", server_name.clone()),
            ],
            Reach::Relay {
                url, server_name, ..
            } => vec![
                ("TRACON_SANDBOX_RELAY_URL", url.clone()),
                ("TRACON_SANDBOX_SERVER_NAME", server_name.clone()),
            ],
        }
    }
}

/// Fly's policy takes public addresses only: a private one is refused
/// there, and would mean nothing from a sprite.
fn public(ip: Ipv4Addr) -> Result<(), String> {
    let refused = ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64;
    match refused {
        true => Err(format!(
            "runtime.sprites.node_address {ip} is not a public IPv4 address, which a sprite \
             could reach and its network policy can name"
        )),
        false => Ok(()),
    }
}

/// The hub relay's WebSocket URL under `hub_url`, its host and port.
pub fn relay_url(hub_url: &str) -> Result<(String, String, u16), String> {
    let mut url = url::Url::parse(hub_url).map_err(|e| format!("{hub_url:?}: {e}"))?;
    let scheme = match url.scheme() {
        "https" => "wss",
        other => {
            return Err(format!(
                "{hub_url:?} is {other}://: a sprite reaches the hub over https only"
            ))
        }
    };
    let host = match url.host() {
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_string();
            if name.is_empty() {
                return Err(format!("{hub_url:?} names no host"));
            }
            url.set_host(Some(&name))
                .map_err(|e| format!("{hub_url:?}: {e}"))?;
            name
        }
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(_)) => {
            return Err(format!(
                "{hub_url:?}: a sprite's policy takes IPv4 addresses"
            ))
        }
        None => return Err(format!("{hub_url:?} names no host")),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{hub_url:?} carries credentials"));
    }
    let port = url.port_or_known_default().unwrap_or(443);
    url.set_scheme(scheme)
        .map_err(|_| format!("{hub_url:?} cannot be a WebSocket URL"))?;
    let base = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{base}{}", proto::relay::CONNECT_PATH));
    url.set_query(None);
    url.set_fragment(None);
    Ok((url.to_string(), host, port))
}

/// The service definition: the supervisor and its dial, and `sandbox_env`,
/// the environment every process in the sandbox inherits from it (the
/// harness's home and proxies, `sandbox_images::harness_env`); none of it
/// secret.
///
/// A sprite sets no environment of the node's own, so without
/// `sandbox_env` the harness ran in Sprites' (`HOME=/home/sprite`, no
/// `NO_PROXY`), and a session's egress grant, which sets only the proxy
/// variables, sent its calls to the gateway at loopback through the egress
/// proxy, which refuses them. The supervisor itself always dials directly
/// (`TRACON_SANDBOX_NO_PROXY`): the proxy those variables name is a tunnel
/// over the connection it is making.
pub fn service(reach: &Reach, pin: &str, sandbox_env: &[(String, String)]) -> Value {
    let mut env = serde_json::Map::new();
    for (key, value) in sandbox_env {
        env.insert(key.clone(), Value::String(value.clone()));
    }
    env.insert("TRACON_SANDBOX_NO_PROXY".into(), Value::String("*".into()));
    for (key, value) in reach.env() {
        env.insert(key.into(), Value::String(value));
    }
    env.insert("TRACON_SANDBOX_PIN".into(), Value::String(pin.into()));
    env.insert(
        "TRACON_SANDBOX_TOKEN_FILE".into(),
        Value::String(TOKEN_FILE.into()),
    );
    json!({
        "description": "tracon-sandbox: the Tracon node's supervisor for this sprite",
        "process": { "argv": [SUPERVISOR], "env": env, "cwd": "/" },
        "restart": "never",
        "desired_state": "running",
    })
}

/// The service definition for a sprite the node connects in to: the
/// supervisor listening on `opener::SOCKET` for the whole run, its pin and
/// the token's path, and `sandbox_env` as [`service`] has it. Nothing for a
/// proxy: a listening supervisor dials nothing, so the proxy variables the
/// harness's environment sets (tunnels over its own connection) are never
/// its way out.
pub fn listening_service(pin: &str, sandbox_env: &[(String, String)]) -> Value {
    let mut env = serde_json::Map::new();
    for (key, value) in sandbox_env {
        env.insert(key.clone(), Value::String(value.clone()));
    }
    env.insert(
        "TRACON_SANDBOX_LISTEN".into(),
        Value::String(super::opener::SOCKET.into()),
    );
    // Long enough for the node's first open after the service starts, and
    // its retries; a run that resumes is given its own window by the node.
    env.insert(
        "TRACON_SANDBOX_CONNECT_TIMEOUT_MS".into(),
        Value::String("120000".into()),
    );
    env.insert("TRACON_SANDBOX_PIN".into(), Value::String(pin.into()));
    env.insert(
        "TRACON_SANDBOX_TOKEN_FILE".into(),
        Value::String(TOKEN_FILE.into()),
    );
    json!({
        "description": "tracon-sandbox: the Tracon node's supervisor for this sprite",
        "process": { "argv": [SUPERVISOR], "env": env, "cwd": "/" },
        "restart": "never",
        "desired_state": "running",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh_n(script: &str) {
        let out = std::process::Command::new("sh")
            .args(["-n", "-c", script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn the_scripts_parse() {
        sh_n(INSTALL);
        sh_n(FETCH);
        sh_n(UNPACK);
        sh_n(SOCKETS);
        sh_n(super::super::deliver::INSTALL);
        sh_n(PREPARE);
        sh_n(WHO);
        sh_n(super::super::checks::EGRESS);
    }

    /// While the sprite's network is open the fetch only fetches: nothing
    /// in the archive is unpacked or run, and it reads nothing secret.
    #[test]
    fn the_fetch_runs_nothing_it_fetched() {
        for unrun in [
            "tar ",
            "/opt/tracon",
            "TRACON_TOKEN",
            "TRACON_BUNDLE_VERSION",
        ] {
            assert!(!FETCH.contains(unrun), "{unrun}");
        }
        assert!(FETCH.contains(FETCHED) && UNPACK.contains(FETCHED));
        assert!(!UNPACK.contains("TRACON_BUNDLE_URL") && !UNPACK.contains("curl"));
        // Dialling out, the same two halves in one exec.
        assert!(INSTALL.contains("curl -fsSL") && INSTALL.contains("tar -xzf"));
    }

    /// [`FETCH`] and [`UNPACK`] as a shell runs them, in a scratch directory
    /// rather than the sprite's `/var/tmp` and `/opt`, and as this user
    /// rather than root: an archive that matches the digest is kept and
    /// installed; one that does not is removed, and one changed after the
    /// fetch is never unpacked.
    #[test]
    fn a_fetched_archive_is_unpacked_only_while_it_matches() {
        use sha2::Digest as _;
        if std::process::Command::new("curl")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("no curl here; skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let release = root.join("release");
        let bundle = release.join("0.80.0/amd64/bin");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("tracon-sandbox"), "#!/bin/sh\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(bundle.join("tracon-sandbox"), mode).unwrap();
        let archive = root.join("bundle.tar.gz");
        let made = std::process::Command::new("tar")
            .args(["-czf", archive.to_str().unwrap(), "-C"])
            .arg(&release)
            .arg("0.80.0")
            .status()
            .unwrap();
        assert!(made.success());
        let digest = hex::encode(sha2::Sha256::digest(std::fs::read(&archive).unwrap()));
        let local = |script: &str| {
            script
                .replace(FETCHED, &root.join("fetch").display().to_string())
                .replace("/var/tmp/", &format!("{}/", root.display()))
                .replace(
                    "/opt/tracon",
                    &root.join("opt/tracon").display().to_string(),
                )
                .replace(
                    "mkdir -p /opt\n",
                    &format!("mkdir -p {}/opt\n", root.display()),
                )
                .replace("chown -R 0:0", "true")
        };
        let run = |script: &str, sha: &str| {
            std::process::Command::new("sh")
                .args(["-c", &local(script)])
                .env("TRACON_BUNDLE_URL", format!("file://{}", archive.display()))
                .env("TRACON_BUNDLE_SHA256", sha)
                .env("TRACON_BUNDLE_VERSION", "0.80.0")
                .output()
                .unwrap()
        };
        let fetched = root.join("fetch/bundle.tar.gz");
        let installed = root.join("opt/tracon/bin/tracon-sandbox");

        // Fetched against another digest: exit 5, and nothing left.
        let out = run(FETCH, &"ab".repeat(32));
        assert_eq!(out.status.code(), Some(5), "{out:?}");
        assert!(!root.join("fetch").exists());

        // Fetched, then changed before it is unpacked: never unpacked.
        let out = run(FETCH, &digest);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "fetched");
        assert!(fetched.is_file() && !installed.exists());
        std::fs::write(&fetched, b"something else").unwrap();
        let out = run(UNPACK, &digest);
        assert!(!out.status.success(), "{out:?}");
        assert!(!installed.exists() && !root.join("fetch").exists());

        // Fetched and unpacked as it was published.
        assert!(run(FETCH, &digest).status.success());
        let out = run(UNPACK, &digest);
        assert!(out.status.success(), "{out:?}");
        assert!(installed.is_file() && !root.join("fetch").exists());
        // Dialling out, both at once.
        std::fs::remove_dir_all(root.join("opt")).unwrap();
        assert!(run(INSTALL, &digest).status.success());
        assert!(installed.is_file());
    }

    /// The token reaches the sprite through `PREPARE`'s environment only:
    /// never the service definition, which the API keeps and shows.
    #[test]
    fn the_service_carries_no_token() {
        let reach = Reach::Addr {
            addr: "203.0.113.7:7443".parse().unwrap(),
            server_name: "tracon-node".into(),
        };
        let service = service(&reach, "sha256:abc", &[]);
        let env = &service["process"]["env"];
        assert_eq!(env["TRACON_SANDBOX_ADDR"], "203.0.113.7:7443");
        assert_eq!(env["TRACON_SANDBOX_TOKEN_FILE"], TOKEN_FILE);
        assert!(env.get("TRACON_SANDBOX_TOKEN").is_none());
        assert_eq!(service["restart"], "never");
    }

    #[tokio::test]
    async fn a_private_address_is_refused_for_the_policy() {
        for addr in [
            "10.0.0.1:443",
            "192.168.1.2:443",
            "127.0.0.1:443",
            "100.64.0.1:443",
        ] {
            let reach = Reach::Addr {
                addr: addr.parse().unwrap(),
                server_name: "n".into(),
            };
            assert!(reach.resolve().await.is_err(), "{addr}");
        }
        let reach = Reach::Addr {
            addr: "1.1.1.1:443".parse().unwrap(),
            server_name: "n".into(),
        };
        let (rules, hosts) = reach.resolve().await.unwrap();
        assert_eq!(rules, vec![AddressRule::tcp("1.1.1.1", 443)]);
        assert_eq!(hosts, None);
    }

    #[test]
    fn the_relay_url_is_the_hubs_connect_path() {
        let (url, host, port) = relay_url("https://tracon-mesh.example.com/").unwrap();
        assert_eq!(
            url,
            format!(
                "wss://tracon-mesh.example.com{}",
                proto::relay::CONNECT_PATH
            )
        );
        assert_eq!((host.as_str(), port), ("tracon-mesh.example.com", 443));
        assert!(relay_url("http://hub.example.com").is_err());
    }

    #[test]
    fn the_directories_are_the_home_the_work_and_each_tree() {
        let mounts = [
            crate::runner::Mount::at("v", "", "/cache", false),
            crate::runner::Mount::at("v", "", "/opt/tracon", true),
            crate::runner::Mount::at("v", "", "/x/../etc", false),
            crate::runner::Mount::at("v", "", "/work", false),
        ];
        assert_eq!(dirs(&mounts, "/work"), [HOME, "/work", "/cache"]);
    }
}
