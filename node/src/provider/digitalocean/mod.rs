//! DigitalOcean's Harness Runtime as a sandbox provider: the elastic one,
//! which any node can turn on (`[placement] digitalocean`) and which runs
//! each sandbox as a microVM of DigitalOcean's.
//!
//! - **Create** starts a bare session (`harness: none`) from the node's
//!   template ([`templates`]) with `keep_warm` (the runtime would pause it
//!   15 minutes after its last exec otherwise) and an egress allowlist of
//!   exactly the way to the node ([`Reach`]): the node's address, which the
//!   runtime's proxy then lets the sandbox reach and nothing by name, or the
//!   hub's host name, which it lets the sandbox `CONNECT` to and nothing
//!   else. Then it delivers the run's bootstrap by one `exec`
//!   ([`bootstrap`]), so nothing of the run is in the manifest DigitalOcean
//!   stores.
//! - **Connect**: `tracon-sandbox`, a child of the runtime's own s6 init,
//!   dials the node with TLS pinned to the node: raw TLS to the node's
//!   address on 443 (directly, or through the hub relay's listener), or the
//!   same TLS inside a WebSocket to the hub's own URL through the runtime's
//!   proxy. The hub routes by SNI and never holds a key for it. HTTP/2
//!   pings every 20 seconds keep the runtime's proxy, which cuts a
//!   connection after an hour of silence, from ever seeing one. The node's
//!   one [`listener::DoListener`] hands each connection to the run whose
//!   token it proved.
//! - **Destroy** removes the session and the agent config its create left,
//!   which removing the session does not.
//! - **Isolation** is read back from DigitalOcean, never from inside: the
//!   session must be a bare one and its stored manifest's egress exactly the
//!   way to the node. DNS is DigitalOcean's resolver, open to any name
//!   (`dns: provider-open`), which is what keeps client work off it. Through
//!   the hub's URL the route is `unverified`: the sandbox reaches the hub's
//!   other public routes too, and the proxy admits the hub by the name in
//!   `CONNECT` alone, so behind a shared front (a CDN) it can reach whatever
//!   else that front serves.
//!
//! Nothing on this provider is mounted from the node: a session's trees go
//! over the files channel and its gateways through tunnels, as the node's
//! own sandboxes' do over the protocol (Podman, Apple or Kubernetes). The
//! sandbox is otherwise the same as a local one: the supervisor becomes the
//! stock base's user before it starts anything ([`bootstrap::RunAs`]), every
//! process gets the environment a local sandbox's image or container would
//! give it (`runtime::DoRuntime::sandbox_env`), and the catalogue's service
//! bundles, baked into the template, run under the supervisor.

pub mod bootstrap;
pub mod images;
pub mod listener;
pub mod meter;
pub mod peers;
pub mod portable;
pub mod runtime;
pub mod shared;
pub mod templates;
pub mod upkeep;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use super::{
    Bootstrap, Capacity, CreateSpec, Handle, ImageIdentity, Network, ProviderError, ProviderKind,
    Resources, SandboxProvider, SnapshotId, Status,
};
use crate::do_harness::{
    Client, DoError, Egress, ExecRequest, Manifest, Session, SessionFilter, SessionStatus,
};
use listener::DoListener;
use templates::Templates;

/// `[digitalocean]`: how this node reaches DigitalOcean's Harness Runtime.
/// Nothing runs there unless `[placement] digitalocean` is `overflow` or
/// `prefer` and `credential` is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The broker credential holding `DIGITALOCEAN_ACCESS_TOKEN`.
    pub credential: String,
    /// The region's API host (`api-<region>.digitalocean.com`), which is
    /// where sessions are placed; empty for the default host.
    pub region: String,
    /// The API's base URL, for a stand-in; empty for DigitalOcean's.
    pub api_url: String,
    /// An image of the operator's that every session there runs in, by
    /// digest: one with the harness bundle at `/opt/tracon`, any service
    /// bundles at `/opt/tracon-services/<name>` (taken on trust), and the
    /// `tracon-sandbox` service (`containers/do-sandbox`). Or leave it out
    /// and name `registry`.
    pub image: String,
    /// Where the node pushes the template sources it builds itself: each of
    /// its own sandbox images (the pinned base, a repository's prepared
    /// snapshot) with the bundle it verified and the service bundles it
    /// holds. A Podman node pushes with the API token, which DigitalOcean's
    /// container registry takes; a Kubernetes node over the sandbox
    /// protocol builds on its BuildKit and pushes with the builder's
    /// credential, so it must be `[runtime.kubernetes.builder] registry`.
    pub registry: String,
    /// Keep each template source the node pushed to `registry`. Left off,
    /// one is removed once its template is ready: the runtime built its own
    /// image from it, and the registry bills for what it holds.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_sources: bool,
    /// The sandbox size slug; empty for the cheapest in the runtime's
    /// catalog with at least 2 GiB (`meter::DEFAULT_MIN_MB`). A
    /// `[placement]` `require.memory` floor raises either.
    pub size: String,
    /// The most sandboxes this node runs there at once. `limit` before
    /// #1282 (`config::limits::migrate`).
    pub max_sessions: u32,
    /// The least memory (`"4G"`, `config::limits::parse_size`) and the
    /// fewest vCPUs the size is chosen for; `[placement]` floors raise
    /// either.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub memory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    /// Refused when set: the size catalog says nothing of disk.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub disk: String,
    /// Where the node listens for its sandboxes, `ip:port`. What the public
    /// address forwards to (a load balancer's 443), or the hub relay's
    /// `[mesh.sandbox_relay] target`.
    pub listen: String,
    /// What sandboxes dial as raw TLS, `ip:port`: the node's public address,
    /// or the hub relay listener's. Empty with `relay`: they dial the hub's
    /// own URL (`[mesh] hub_url`) as a WebSocket instead.
    pub node_addr: String,
    /// The name sandboxes put in SNI. Empty: the hub relay's name for this
    /// node with `relay`, else `tracon-node`.
    pub server_name: String,
    /// Reach the node through the hub relay (`[mesh.sandbox_relay]`).
    pub relay: bool,
    /// Where templates come from and what they are built on
    /// (`[digitalocean.templates]`).
    pub templates: TemplateSettings,
}

/// `[digitalocean.templates]`: `templates`, `builder` and `base_template`
/// under `[digitalocean]` before #1282 (`config::limits::migrate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateSettings {
    /// `own` (this node's `image` or `registry`) or `peer`, made by a peer
    /// with `registry` that builds amd64 (Podman, or Kubernetes with
    /// BuildKit), which is all the runtime runs: for a node that cannot
    /// build them (Apple).
    pub source: TemplateSource,
    /// With `source = "peer"`, the one peer (by node name or id) to take
    /// templates from; empty for any that builds them. Left out of a saved
    /// file when empty, as `[runtime.kubernetes] builder` is.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub builder: String,
    /// The runtime's base template the image is rebased onto.
    pub base: String,
}

impl Default for TemplateSettings {
    fn default() -> Self {
        TemplateSettings {
            source: TemplateSource::Own,
            builder: String::new(),
            base: "coding-base".into(),
        }
    }
}

/// `[digitalocean.templates] source`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSource {
    #[default]
    Own,
    Peer,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            credential: String::new(),
            region: String::new(),
            api_url: String::new(),
            image: String::new(),
            registry: String::new(),
            keep_sources: false,
            size: String::new(),
            max_sessions: 4,
            memory: String::new(),
            cpu: None,
            disk: String::new(),
            listen: String::new(),
            node_addr: String::new(),
            server_name: String::new(),
            relay: false,
            templates: TemplateSettings::default(),
        }
    }
}

/// What a sandbox sends in SNI when nothing else names the node.
pub const DEFAULT_SERVER_NAME: &str = "tracon-node";

/// What a create refused because its template is gone from DigitalOcean is
/// classified as (`ProviderError::Refused::reason`): the template is
/// forgotten, so a session's start chooses its image again, once, and the
/// template is registered anew for the sessions after it.
pub const TEMPLATE_GONE: &str = "template_gone";

/// How a sandbox there reaches the node, and so the one destination its
/// egress admits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Raw TLS to `node_addr`; the egress admits that address.
    Addr(SocketAddr),
    /// TLS inside a WebSocket to the hub's relay URL, through the runtime's
    /// proxy; the egress admits the hub's host.
    HubUrl { url: String, host: String },
}

impl Reach {
    /// The egress that admits this and nothing else: addresses, then names.
    pub fn egress(&self) -> (Vec<String>, Vec<String>) {
        match self {
            Reach::Addr(addr) => (vec![addr.ip().to_string()], Vec::new()),
            Reach::HubUrl { host, .. } => match host.parse::<IpAddr>() {
                Ok(ip) => (vec![ip.to_string()], Vec::new()),
                Err(_) => (Vec::new(), vec![host.clone()]),
            },
        }
    }
}

/// The tracon-hub release that first serves `/v0/relay/connect`.
pub const HUB_WITH_CONNECT: &str = "0.49.0";

/// Whether a hub's `/v0/info` says it serves the relay's WebSocket. One
/// from before it, or with no relay, would answer every sandbox with a 401
/// or a 404 the operator never sees.
pub fn hub_serves_connect(hub_url: &str, info: &serde_json::Value) -> Result<(), String> {
    let relay = &info["sandbox_relay"];
    if relay.is_null() {
        return Err(format!(
            "the hub at {hub_url} runs no sandbox relay: set TRACON_HUB_RELAY_DOMAIN there"
        ));
    }
    if relay["connect"].as_str() != Some(proto::relay::CONNECT_PATH) {
        return Err(format!(
            "the hub at {hub_url} does not serve {}: it needs tracon-hub {HUB_WITH_CONNECT} or \
             later, or set digitalocean.node_addr to its relay listener's address",
            proto::relay::CONNECT_PATH
        ));
    }
    Ok(())
}

/// The hub relay's WebSocket URL under `hub_url`, and the host a sandbox's
/// egress must admit to reach it.
pub fn relay_url(hub_url: &str) -> Result<(String, String), String> {
    let mut url = url::Url::parse(hub_url).map_err(|e| format!("{hub_url:?}: {e}"))?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => return Err(format!("{hub_url:?} is {other}://, not http(s)://")),
    };
    let host = match url.host() {
        // A fully qualified name's trailing dot is no part of the name the
        // runtime's proxy admits, the sandbox's SNI or the hub's Host.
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
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(format!("{hub_url:?} names no host")),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{hub_url:?} carries credentials"));
    }
    url.set_scheme(scheme)
        .map_err(|_| format!("{hub_url:?} cannot be a WebSocket URL"))?;
    let base = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{base}{}", proto::relay::CONNECT_PATH));
    url.set_query(None);
    url.set_fragment(None);
    Ok((url.to_string(), host))
}

impl Settings {
    pub fn is_configured(&self) -> bool {
        !self.credential.trim().is_empty()
    }

    /// How sandboxes reach the node: `node_addr` when it is set, else the
    /// hub's own URL with `relay`. `hub_url` is the mesh's public hub
    /// (`Mesh::public_hub`): `[mesh] hub_url`, or a home node's `home_url`.
    pub fn reach(&self, hub_url: Option<&str>) -> Result<Reach, String> {
        if !self.node_addr.is_empty() {
            return self.node_addr.parse().map(Reach::Addr).map_err(|_| {
                format!(
                    "digitalocean.node_addr {:?} is not ip:port; the runtime's egress admits \
                     addresses, not names. Leave it empty with relay = true to reach the node \
                     through the hub's own URL",
                    self.node_addr
                )
            });
        }
        if !self.relay {
            return Err(
                "digitalocean.node_addr is empty: set it to the ip:port sandboxes dial, or set \
                 relay = true to reach the node through the hub's own URL"
                    .into(),
            );
        }
        let hub_url = hub_url.ok_or(
            "digitalocean.relay with no node_addr dials the hub's own URL, and [mesh] hub_url is not set",
        )?;
        let (url, host) = relay_url(hub_url).map_err(|e| format!("[mesh] hub_url {e}"))?;
        Ok(Reach::HubUrl { url, host })
    }

    pub fn listen_addr(&self) -> Result<SocketAddr, String> {
        self.listen
            .parse()
            .map_err(|_| format!("digitalocean.listen {:?} is not ip:port", self.listen))
    }

    pub fn client(&self, token: &str) -> Result<Client, DoError> {
        match (self.api_url.trim(), self.region.trim()) {
            ("", region) => Client::regional(region, token),
            (url, _) => Client::with_base_url(url, token),
        }
    }
}

/// What builds the template sources `[digitalocean] registry` names, on a
/// node of this runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceBuilder {
    /// The node's own Podman, pushing with the API token.
    Podman,
    /// A Kubernetes node's BuildKit (`[runtime.kubernetes.builder]`),
    /// pushing to its own registry, named here without a trailing slash.
    BuildKit(String),
    /// Nothing here can, and why.
    None(String),
}

impl SourceBuilder {
    pub fn of(cfg: &crate::config::Config) -> Self {
        use crate::config::RuntimeKind;
        match cfg.runtime.kind {
            RuntimeKind::Podman => SourceBuilder::Podman,
            RuntimeKind::Apple => SourceBuilder::None(
                "an Apple node cannot build amd64: take templates from a peer \
                 (digitalocean.templates.source = \"peer\")"
                    .into(),
            ),
            RuntimeKind::Kubernetes => match &cfg.runtime.kubernetes.builder {
                Some(builder) => SourceBuilder::BuildKit(
                    builder.registry.trim().trim_end_matches('/').to_string(),
                ),
                None => SourceBuilder::None(
                    "a Kubernetes node builds them on its BuildKit, and \
                     [runtime.kubernetes.builder] is not configured"
                        .into(),
                ),
            },
        }
    }
}

/// Refuse a `[digitalocean]` block the node could not run sessions with.
/// One with no credential is not in use and is not checked.
pub fn validate(
    settings: &Settings,
    mesh: &crate::config::Mesh,
    builder: &SourceBuilder,
) -> Result<(), String> {
    if !settings.is_configured() {
        return Ok(());
    }
    settings.reach(mesh.public_hub())?;
    settings.listen_addr()?;
    if settings.templates.source == TemplateSource::Peer {
        if !settings.image.is_empty() || !settings.registry.is_empty() {
            return Err(
                "digitalocean.templates.source = \"peer\" takes its templates from a peer: leave \
                 digitalocean.image and digitalocean.registry out"
                    .into(),
            );
        }
        if mesh.hub().is_none() {
            return Err(
                "digitalocean.templates.source = \"peer\" asks a peer over the mesh, and [mesh] \
                 hub_url is not set"
                    .into(),
            );
        }
    } else if !settings.templates.builder.is_empty() {
        return Err(
            "digitalocean.templates.builder names a peer only with source = \"peer\"".into(),
        );
    }
    match (settings.image.is_empty(), settings.registry.is_empty()) {
        _ if settings.templates.source == TemplateSource::Peer => {}
        (false, true) => {
            templates::digest_of(&settings.image)
                .map_err(|e| format!("digitalocean.image: {e}"))?;
        }
        (true, false) => match builder {
            SourceBuilder::Podman => {}
            SourceBuilder::BuildKit(pushes_to)
                if settings.registry.trim().trim_end_matches('/') == pushes_to => {}
            SourceBuilder::BuildKit(pushes_to) => {
                return Err(format!(
                    "digitalocean.registry {:?} is not [runtime.kubernetes.builder] registry \
                     {pushes_to:?}: this node's BuildKit builds the templates' sources and \
                     pushes them there, with its own credential",
                    settings.registry
                ))
            }
            SourceBuilder::None(why) => {
                return Err(format!(
                    "digitalocean.registry builds templates from the node's own sandbox \
                     images, and {why}"
                ))
            }
        },
        _ => {
            return Err(
                "name exactly one of digitalocean.image (an image of your own) and \
                 digitalocean.registry (where the node pushes the ones it builds)"
                    .into(),
            )
        }
    }
    if settings.templates.base.trim().is_empty() {
        return Err("digitalocean.templates.base is empty".into());
    }
    if settings.max_sessions == 0 {
        return Err("digitalocean.max_sessions is 0: leave [digitalocean] out, or set [placement] digitalocean = \"off\"".into());
    }
    if !settings.server_name.is_empty()
        && !settings
            .server_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(format!(
            "digitalocean.server_name {:?} is not a host name",
            settings.server_name
        ));
    }
    if settings.relay && !mesh.sandbox_relay.enabled {
        return Err("digitalocean.relay needs [mesh.sandbox_relay] enabled".into());
    }
    Ok(())
}

/// What is wrong with a stored manifest's `harness`, if anything. The runtime
/// leaves the field out when it holds its default, which is no harness, so
/// absent says the same as `"none"`; any other value is said as stored, so
/// one the runtime fills in differently can be read off the node's log.
fn manifest_harness_problem(manifest: &serde_json::Value) -> Option<String> {
    match manifest.get("harness") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(h)) if h == "none" => None,
        Some(other) => Some(format!("its manifest's harness is {other}, not \"none\"")),
    }
}

/// What the runtime promises of every sandbox, as the trials found it: a
/// VM of its own, egress limited to the node by the runtime's proxy, the
/// runtime's open resolver, root in the VM, no container runtime socket,
/// and an image the runtime rebuilt under a digest of its own.
pub fn capabilities() -> Capabilities {
    Capabilities {
        tier: Tier::Microvm,
        route: Route::NodeOnly,
        dns: Dns::ProviderOpen,
        privilege: Privilege::RootInVm,
        runtime_socket: RuntimeSocket::Absent,
        image_identity: ImageIdentityKind::Derived,
    }
}

/// A DigitalOcean client, made with the token as the broker holds it now.
pub type ClientSource = Arc<dyn Fn() -> Result<Client, String> + Send + Sync>;

/// The name the sandbox puts in SNI, read when each is made: the hub
/// relay's name for this node changes only when its stream is re-held.
pub type ServerName = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// What the provider knows of the hub relay: this node's name there, read
/// when each sandbox is made, and the hub's URL (`[mesh] hub_url`), which
/// sandboxes dial when `node_addr` is empty.
#[derive(Clone)]
pub struct HubRelay {
    pub host: ServerName,
    pub hub_url: Option<String>,
}

impl HubRelay {
    /// No hub: sandboxes reach the node at `node_addr` alone.
    pub fn none() -> Self {
        HubRelay {
            host: Arc::new(|| None),
            hub_url: None,
        }
    }
}

/// One sandbox this provider made, while it is the node's.
struct Made {
    run: String,
    /// The local image it runs (its template's source).
    image: String,
    /// The template it was made from: the image's current one, or while
    /// that builds the image's previous one.
    template: String,
    config_id: Option<String>,
    /// The size it was made at, which a fork of it is too; `None` for a
    /// fork of a sandbox this process did not make.
    size: Option<meter::Chosen>,
    /// Taken by the first `connect`.
    arrival: Option<oneshot::Receiver<SandboxConn>>,
}

#[derive(Clone)]
pub struct Options {
    pub settings: Settings,
    /// Names every session and config this node makes there: `<prefix>-…`
    /// and ending in `-n<node>`, so another node on the same team (whose
    /// prefix may well be the same default) is never counted or cleaned.
    pub owner: Owner,
    /// The gateway's name, which the harness's configuration uses and the
    /// sandbox resolves to loopback, where the tunnels listen.
    pub gateway_host: String,
    /// How sandboxes reach the node, settled at start.
    pub reach: Reach,
    /// How long a new session may take to become ready.
    pub ready_within: Duration,
    /// How often its status is read while it does.
    pub poll: Duration,
}

/// Which DigitalOcean names are this node's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub prefix: String,
    /// The first eight characters of the node's id.
    pub node: String,
}

impl Owner {
    pub fn new(prefix: &str, node_id: &str) -> Self {
        Owner {
            prefix: prefix.to_string(),
            node: node_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(8)
                .collect::<String>()
                .to_ascii_lowercase(),
        }
    }

    /// The session name for a sandbox the node calls `name`.
    pub fn session_name(&self, name: &str) -> String {
        format!("{name}-n{}", self.node)
    }

    /// The stem of this node's template names.
    pub fn template_stem(&self) -> String {
        format!("{}-t{}", self.prefix, self.node)
    }

    /// Whether a session or config named `name` is this node's.
    pub fn owns(&self, name: &str) -> bool {
        name.starts_with(&format!("{}-", self.prefix))
            && name.ends_with(&format!("-n{}", self.node))
    }
}

pub struct DoProvider {
    client: ClientSource,
    options: Options,
    listener: Arc<DoListener>,
    templates: Arc<Templates>,
    server_name: ServerName,
    made: Mutex<HashMap<String, Made>>,
    /// The uid a sandbox's supervisor must say it runs as, the stock base's
    /// ([`bootstrap::RunAs`]); `None` takes any.
    expect_uid: Mutex<Option<u32>>,
    /// What the last sandbox to connect said of itself.
    reported: Mutex<Option<tracon_sandbox::protocol::SandboxInfo>>,
    /// Each sandbox's lifetime and price, for infrastructure cost.
    meter: meter::Meter,
}

fn failed(error: impl std::fmt::Display) -> ProviderError {
    ProviderError::Failed(error.to_string())
}

/// What the runtime's status reads as: paused is kept, not lost; a status
/// this client does not know counts as running, as cleanup counts it live.
pub fn status_of(session: &Session) -> Status {
    match &session.status {
        SessionStatus::Provisioning => Status::Starting,
        SessionStatus::Ready | SessionStatus::Detached => Status::Running,
        SessionStatus::Paused => Status::Paused,
        SessionStatus::Destroying | SessionStatus::Destroyed | SessionStatus::Failed => {
            Status::Lost
        }
        SessionStatus::Other(_) => Status::Running,
    }
}

/// The egress a stored manifest gives, as addresses and hosts.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StoredEgress {
    pub allow_ips: Vec<String>,
    pub allow_hosts: Vec<String>,
    /// Anything else that would widen it: a VPC, a subnet, an unrestricted
    /// or missing egress, a field this reader does not know.
    pub other: Vec<String>,
}

/// Read a stored manifest's egress back: what the sandbox can reach, as
/// the runtime holds it.
pub fn stored_egress(manifest: &serde_json::Value) -> StoredEgress {
    let mut out = StoredEgress::default();
    let strings = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    match manifest.get("egress") {
        None | Some(serde_json::Value::Null) => {
            out.other.push("no egress rule (unrestricted)".into())
        }
        Some(serde_json::Value::String(s)) => out.other.push(format!("egress {s:?}")),
        Some(serde_json::Value::Array(hosts)) => {
            out.allow_hosts = strings(&serde_json::Value::Array(hosts.clone()))
        }
        Some(serde_json::Value::Object(rules)) => {
            for (key, value) in rules {
                match key.as_str() {
                    "allow_ips" => out.allow_ips = strings(value),
                    "allow_hosts" => out.allow_hosts = strings(value),
                    _ if value.is_null() => {}
                    other => out.other.push(format!("egress.{other}")),
                }
            }
        }
        Some(other) => out.other.push(format!("egress {other}")),
    }
    out
}

impl DoProvider {
    pub fn new(
        client: ClientSource,
        options: Options,
        listener: Arc<DoListener>,
        templates: Arc<Templates>,
        server_name: ServerName,
    ) -> Self {
        DoProvider {
            client,
            options,
            listener,
            templates,
            server_name,
            made: Mutex::new(HashMap::new()),
            expect_uid: Mutex::new(
                bootstrap::RunAs::SANDBOX
                    .user
                    .parse::<tracon_sandbox::inside::user::User>()
                    .ok()
                    .map(|user| user.uid),
            ),
            reported: Mutex::new(None),
            meter: meter::Meter::default(),
        }
    }

    pub fn meter(&self) -> &meter::Meter {
        &self.meter
    }

    /// Note a sandbox just made at `size`, then start its run; a run that
    /// fails to start removes it, and so ends it.
    async fn metered_run(
        &self,
        client: &Client,
        session: Session,
        (image, template, size): (&str, &str, Option<meter::Chosen>),
        bootstrap: &Bootstrap,
        (name, kind, channel, started_ms): (Option<&str>, &str, Option<&str>, i64),
    ) -> Result<Handle, ProviderError> {
        let (slug, price) = match &size {
            Some(size) => (Some(size.slug.clone()), size.price_per_hour_usd),
            None => (None, None),
        };
        let id = session.session_id.clone();
        self.meter.started(crate::store::SandboxUsage {
            sandbox_id: id.clone(),
            provider: meter::PROVIDER.into(),
            name: name.map(str::to_string),
            kind: kind.into(),
            session_id: None,
            channel: channel.map(str::to_string),
            size: slug,
            price_per_hour_usd: price,
            started_ms,
            ended_ms: None,
            end_reason: None,
        });
        let run = self
            .start_run(client, session, (image, template, size), bootstrap)
            .await;
        if run.is_err() {
            self.meter.ended(&id, "failed");
        }
        run
    }

    pub fn client(&self) -> Result<Client, ProviderError> {
        (self.client)().map_err(ProviderError::Failed)
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn templates(&self) -> &Arc<Templates> {
        &self.templates
    }

    pub fn listener(&self) -> &Arc<DoListener> {
        &self.listener
    }

    /// Hold every sandbox's supervisor to saying it runs as `uid` (`None`:
    /// any), for a stand-in whose supervisor runs as the test's own user.
    #[doc(hidden)]
    pub fn expect_uid(&self, uid: Option<u32>) {
        *self.expect_uid.lock().unwrap() = uid;
    }

    /// The uid every sandbox's supervisor must say it runs as.
    pub fn expected_uid(&self) -> Option<u32> {
        *self.expect_uid.lock().unwrap()
    }

    /// What the last sandbox to connect said of itself: its version, and
    /// the user it runs as. `None` until one has.
    pub fn reported(&self) -> Option<tracon_sandbox::protocol::SandboxInfo> {
        self.reported.lock().unwrap().clone()
    }

    /// The template the sandbox `handle` was made from, while it is this
    /// node process's.
    pub fn template_of(&self, handle: &Handle) -> Option<String> {
        self.made
            .lock()
            .unwrap()
            .get(&handle.0)
            .map(|m| m.template.clone())
    }

    fn server_name(&self) -> Result<String, ProviderError> {
        let settings = &self.options.settings;
        if !settings.server_name.is_empty() {
            return Ok(settings.server_name.clone());
        }
        match (settings.relay, (self.server_name)()) {
            (_, Some(name)) => Ok(name),
            (true, None) => Err(failed(
                "the hub relay is not holding this node's name yet, so a sandbox could not reach it",
            )),
            (false, None) => Ok(DEFAULT_SERVER_NAME.into()),
        }
    }

    /// The manifest of every sandbox: nothing of the run in it. `size` is
    /// the slug `meter::choose` chose: never left to the runtime.
    pub fn manifest(
        &self,
        name: &str,
        template: &str,
        size: &str,
    ) -> Result<Manifest, ProviderError> {
        Ok(Manifest {
            template: Some(template.to_string()),
            size: Some(size.to_string()),
            keep_warm: true,
            egress: Some({
                let (allow_ips, allow_hosts) = self.options.reach.egress();
                Egress::Rules {
                    allow_hosts,
                    allow_ips,
                    vpc_uuid: None,
                    subnet_uuid: None,
                }
            }),
            ..Manifest::bare(self.options.owner.session_name(name))
        })
    }

    /// Wait for a session to be ready; one that fails or goes is removed.
    async fn until_ready(&self, client: &Client, id: &str) -> Result<Session, ProviderError> {
        let deadline = tokio::time::Instant::now() + self.options.ready_within;
        loop {
            let session = client.get_session(id).await.map_err(failed)?;
            match status_of(&session) {
                Status::Running => return Ok(session),
                Status::Lost | Status::Exited { .. } => {
                    return Err(failed(format!(
                        "DigitalOcean session {id} is {} instead of ready",
                        session.status
                    )))
                }
                Status::Starting | Status::Paused => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(failed(format!(
                    "DigitalOcean session {id} was not ready within {} s",
                    self.options.ready_within.as_secs()
                )));
            }
            tokio::time::sleep(self.options.poll).await;
        }
    }

    /// Tell a ready session's template service how to meet the node.
    async fn deliver(
        &self,
        client: &Client,
        id: &str,
        bootstrap: &Bootstrap,
    ) -> Result<(), ProviderError> {
        let server_name = self.server_name()?;
        let dial = match &self.options.reach {
            Reach::Addr(_) => bootstrap::Dial::Addr(&self.options.settings.node_addr),
            Reach::HubUrl { url, .. } => bootstrap::Dial::RelayUrl(url),
        };
        let argv = bootstrap::Delivery {
            dial,
            pin: &bootstrap.cert_pin,
            server_name: &server_name,
            token: &bootstrap.token,
            gateway_host: &self.options.gateway_host,
            // The stock base's user, as on Podman and Apple.
            run_as: bootstrap::RunAs::SANDBOX,
        }
        .argv()
        .map_err(ProviderError::Failed)?;
        let out = client
            .exec(
                id,
                &ExecRequest {
                    argv,
                    workdir: None,
                    timeout_seconds: Some(60),
                },
            )
            .await
            .map_err(failed)?;
        if out.exit_code != 0 {
            return Err(failed(format!(
                "the bootstrap exited {} in DigitalOcean session {id}: {}",
                out.exit_code,
                out.stderr.trim()
            )));
        }
        Ok(())
    }

    /// Start a made session's run: ready, then told where to meet the node.
    /// On failure the session is removed.
    async fn start_run(
        &self,
        client: &Client,
        session: Session,
        (image, template, size): (&str, &str, Option<meter::Chosen>),
        bootstrap: &Bootstrap,
    ) -> Result<Handle, ProviderError> {
        let id = session.session_id.clone();
        let arrival = self.listener.expect(&bootstrap.run);
        let started = async {
            let ready = self.until_ready(client, &id).await?;
            self.deliver(client, &id, bootstrap).await?;
            Ok::<_, ProviderError>(ready)
        }
        .await;
        match started {
            Ok(ready) => {
                self.made.lock().unwrap().insert(
                    id.clone(),
                    Made {
                        run: bootstrap.run.clone(),
                        image: image.to_string(),
                        template: template.to_string(),
                        config_id: ready.config_id.or(session.config_id),
                        size,
                        arrival: Some(arrival),
                    },
                );
                Ok(Handle(id))
            }
            Err(error) => {
                self.listener.forget(&bootstrap.run);
                let _ = client.delete_session(&id).await;
                if let Some(config) = &session.config_id {
                    let _ = client.delete_config(config).await;
                }
                Err(error)
            }
        }
    }

    /// The config a session was made with: remembered, else read back.
    async fn config_of(&self, client: &Client, handle: &Handle) -> Result<String, ProviderError> {
        let known = self
            .made
            .lock()
            .unwrap()
            .get(&handle.0)
            .and_then(|m| m.config_id.clone());
        if let Some(config) = known {
            return Ok(config);
        }
        let session = client.get_session(&handle.0).await.map_err(|e| match e {
            e if e.is_not_found() => ProviderError::NotFound(handle.0.clone()),
            e => failed(e),
        })?;
        session
            .config_id
            .ok_or_else(|| failed(format!("DigitalOcean session {} names no config", handle.0)))
    }

    /// The session `handle` names: an id this provider made, else (a node
    /// process that did not make it, killing by name) the owned session of
    /// that name.
    async fn resolve(
        &self,
        client: &Client,
        handle: &Handle,
    ) -> Result<Option<Session>, ProviderError> {
        match client.get_session(&handle.0).await {
            Ok(session) => return Ok(Some(session)),
            Err(error) if error.is_not_found() => {}
            // A name is not an id: the API may refuse it as malformed.
            Err(DoError::Invalid(_)) | Err(DoError::Api { status: 400, .. }) => {}
            Err(error) => return Err(failed(error)),
        }
        let name = self.options.owner.session_name(&handle.0);
        client.find_session(&name).await.map_err(failed)
    }
}

#[async_trait]
impl SandboxProvider for DoProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::DigitalOcean
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        // The sandbox is a VM elsewhere: nothing of the node's is mounted.
        if let Some(mount) = spec.mounts.iter().find(|m| !m.is_local()) {
            return Err(failed(format!(
                "DigitalOcean mounts nothing from the node, and {} would be mounted at {}; \
                 its trees go over the files channel",
                mount.volume, mount.target
            )));
        }
        let template = self.templates.ready(spec.image).map_err(|why| {
            failed(format!(
                "DigitalOcean cannot start a sandbox in {} yet: {why}",
                spec.image
            ))
        })?;
        let name = spec
            .name
            .ok_or_else(|| failed("a DigitalOcean sandbox needs a name"))?;
        // Said before anything is made: a relay not held now would leave a
        // session nobody can reach.
        self.server_name()?;
        let client = self.client()?;
        // Decided once, before anything is made: the manifest, the usage
        // row and any fork of it carry this size. One that cannot be
        // chosen refuses the create rather than leave it to the runtime.
        // `[digitalocean] memory` and `cpu` raise it, as a placement floor
        // does.
        let floor = spec
            .resources
            .memory_bytes
            .max(crate::config::limits::parse_size(&self.options.settings.memory).ok())
            .map(meter::floor_mb);
        let vcpus = self
            .options
            .settings
            .cpu
            .map(|cpu| cpu.ceil().max(1.0) as u32);
        let size = self
            .meter
            .choose(&client, &self.options.settings.size, floor, vcpus)
            .await
            .map_err(|why| failed(format!("no DigitalOcean sandbox was made: {why}")))?;
        let manifest = self.manifest(name, &template, &size.slug)?;
        let started_ms = crate::store::now_ms();
        let session = match client.create_session(&manifest).await {
            Ok(session) => session,
            Err(error) if error.is_template_gone() => {
                tracing::warn!(%template, image = %spec.image, %error, "a DigitalOcean template this node saw ready is gone; forgetting it");
                self.templates.forget(std::slice::from_ref(&template));
                // A peer's word that it is ready is no longer true.
                peers::forget_template(&template);
                return Err(ProviderError::Refused {
                    reason: TEMPLATE_GONE,
                    message: format!(
                        "DigitalOcean no longer has template {template} for {}: {error}",
                        spec.image
                    ),
                });
            }
            Err(error) => return Err(failed(error)),
        };
        let kind = spec
            .labels
            .kind
            .map_or("session", crate::runner::RunKind::as_str);
        self.metered_run(
            &client,
            session,
            (spec.image, &template, Some(size)),
            spec.bootstrap,
            (Some(name), kind, spec.labels.channel.as_deref(), started_ms),
        )
        .await
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        if server.pin() != self.listener.pin() {
            return Err(failed(
                "the node's sandbox listener holds another identity than this run's",
            ));
        }
        let (run, arrival) = {
            let mut made = self.made.lock().unwrap();
            let entry = made
                .get_mut(&handle.0)
                .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
            (entry.run.clone(), entry.arrival.take())
        };
        let arrival =
            arrival.ok_or_else(|| failed(format!("{} has connected already", handle.0)))?;
        match tokio::time::timeout(within, arrival).await {
            Ok(Ok(conn)) => {
                let info = conn.info();
                *self.reported.lock().unwrap() = Some(info.clone());
                let want = *self.expect_uid.lock().unwrap();
                match want {
                    Some(uid) if info.uid != Some(uid) => {
                        // Before anything is sent into it: an older
                        // supervisor, or one whose drop did not happen,
                        // would run the harness as root.
                        self.listener.forget(&run);
                        Err(failed(format!(
                            "DigitalOcean session {}'s supervisor (tracon-sandbox {}) runs as {}, \
                             not uid {uid}: its template's image is older than this release's \
                             containers/do-sandbox, or did not let it become its user",
                            handle.0,
                            info.version,
                            info.uid
                                .map_or("a user it did not say".to_string(), |u| format!(
                                    "uid {u}"
                                ))
                        )))
                    }
                    _ => Ok(conn),
                }
            }
            Ok(Err(_)) | Err(_) => {
                self.listener.forget(&run);
                Err(failed(format!(
                    "DigitalOcean session {} did not connect to the node within {} s",
                    handle.0,
                    within.as_secs()
                )))
            }
        }
    }

    /// Its supervisor redials the node's one listener, which takes any live
    /// run's secret: nothing to set up beyond the identity being this one.
    async fn reattach(
        &self,
        _handle: &Handle,
        server: &SandboxServer,
        _conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        if server.pin() != self.listener.pin() {
            return Err(failed(
                "the node's sandbox listener holds another identity than this run's",
            ));
        }
        Ok(())
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        let client = self.client()?;
        let made = self.made.lock().unwrap().remove(&handle.0);
        if let Some(made) = &made {
            self.listener.forget(&made.run);
        }
        let (id, config) = match made {
            Some(made) => (handle.0.clone(), made.config_id),
            None => match self.resolve(&client, handle).await? {
                Some(session) => (session.session_id, session.config_id),
                None => return Ok(()),
            },
        };
        client.delete_session(&id).await.map_err(failed)?;
        self.meter.ended(&id, "destroyed");
        // Removing a session leaves the config its create stored.
        if let Some(config) = config {
            client.delete_config(&config).await.map_err(failed)?;
        }
        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        let client = self.client()?;
        match client.get_session(&handle.0).await {
            Ok(session) => {
                let status = status_of(&session);
                if status == Status::Lost {
                    self.meter.ended(&handle.0, "lost");
                }
                Ok(status)
            }
            Err(error) if error.is_not_found() => {
                self.meter.ended(&handle.0, "lost");
                Ok(Status::Lost)
            }
            Err(error) => Err(failed(error)),
        }
    }

    async fn pause(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.client()?
            .pause_session(&handle.0)
            .await
            .map_err(failed)
    }

    async fn resume(&self, handle: &Handle) -> Result<(), ProviderError> {
        self.client()?
            .resume_session(&handle.0)
            .await
            .map_err(failed)
    }

    async fn snapshot(&self, handle: &Handle) -> Result<SnapshotId, ProviderError> {
        let checkpoint = self
            .client()?
            .create_checkpoint(&handle.0, Some("tracon"))
            .await
            .map_err(failed)?;
        Ok(SnapshotId(format!(
            "{}/{}",
            handle.0, checkpoint.checkpoint_id
        )))
    }

    /// A child forked from a checkpoint, told its own bootstrap: it starts
    /// with its parent's memory, and so with a supervisor whose connection
    /// is gone, which ends; the template's service then waits for this one.
    /// It is its parent's size, and priced as it.
    async fn fork(
        &self,
        snapshot: &SnapshotId,
        _resources: &Resources,
        bootstrap: &Bootstrap,
    ) -> Result<Handle, ProviderError> {
        let (session, checkpoint) = snapshot
            .0
            .split_once('/')
            .ok_or_else(|| failed(format!("{} is not a DigitalOcean checkpoint", snapshot.0)))?;
        let (image, template, size) = self
            .made
            .lock()
            .unwrap()
            .get(session)
            .map(|m| (m.image.clone(), m.template.clone(), m.size.clone()))
            .unwrap_or_default();
        let client = self.client()?;
        let started_ms = crate::store::now_ms();
        let child = client
            .fork_session(session, Some(checkpoint), 1)
            .await
            .map_err(failed)?
            .into_iter()
            .next()
            .ok_or_else(|| failed("DigitalOcean forked no session"))?;
        self.metered_run(
            &client,
            child,
            (&image, &template, size),
            bootstrap,
            (None, meter::FORK, None, started_ms),
        )
        .await
    }

    /// Up to [`crate::do_harness::FORK_MAX_COUNT`] children in one fork of
    /// the checkpoint, each then told its own bootstrap: its own run and a
    /// token issued for that run alone, never its parent's or a sibling's.
    /// Each starts as [`Self::fork`]'s child does, and one that does not
    /// start is removed without taking the others with it.
    async fn fork_many(
        &self,
        snapshot: &SnapshotId,
        _resources: &Resources,
        bootstraps: &[Bootstrap],
    ) -> Result<Vec<Result<Handle, ProviderError>>, ProviderError> {
        let (session, checkpoint) = snapshot
            .0
            .split_once('/')
            .ok_or_else(|| failed(format!("{} is not a DigitalOcean checkpoint", snapshot.0)))?;
        let count = u8::try_from(bootstraps.len())
            .ok()
            .filter(|count| (1..=crate::do_harness::FORK_MAX_COUNT).contains(count))
            .ok_or_else(|| {
                failed(format!(
                    "a DigitalOcean fork makes 1 to {} sandboxes, not {}",
                    crate::do_harness::FORK_MAX_COUNT,
                    bootstraps.len()
                ))
            })?;
        let (image, template, size) = self
            .made
            .lock()
            .unwrap()
            .get(session)
            .map(|m| (m.image.clone(), m.template.clone(), m.size.clone()))
            .unwrap_or_default();
        let client = self.client()?;
        let started_ms = crate::store::now_ms();
        let mut children = client
            .fork_session(session, Some(checkpoint), count)
            .await
            .map_err(failed)?;
        // More than asked for is not this node's to run: removed at once.
        for extra in children.split_off(children.len().min(bootstraps.len())) {
            let _ = client.delete_session(&extra.session_id).await;
            if let Some(config) = &extra.config_id {
                let _ = client.delete_config(config).await;
            }
        }
        let made = children.len();
        let started = children
            .into_iter()
            .zip(bootstraps)
            .map(|(child, bootstrap)| {
                self.metered_run(
                    &client,
                    child,
                    (&image, &template, size.clone()),
                    bootstrap,
                    (None, meter::FORK, None, started_ms),
                )
            });
        let mut handles = futures_util::future::join_all(started).await;
        handles.extend((made..bootstraps.len()).map(|_| {
            Err(failed(format!(
                "DigitalOcean forked {made} of the {} sandboxes asked for",
                bootstraps.len()
            )))
        }));
        Ok(handles)
    }

    fn fork_batch(&self) -> usize {
        usize::from(crate::do_harness::FORK_MAX_COUNT)
    }

    /// The checkpoint goes; its session, if it is still there, stays.
    async fn forget_snapshot(&self, snapshot: &SnapshotId) -> Result<(), ProviderError> {
        let (session, checkpoint) = snapshot
            .0
            .split_once('/')
            .ok_or_else(|| failed(format!("{} is not a DigitalOcean checkpoint", snapshot.0)))?;
        self.client()?
            .delete_checkpoint(session, checkpoint)
            .await
            .map_err(failed)
    }

    /// Derived: the runtime rebuilt the image as its template, under a
    /// digest of its own that this API does not report, so the template
    /// stands for it.
    async fn image_identity(&self, handle: &Handle) -> Result<ImageIdentity, ProviderError> {
        let (image, template) = self
            .made
            .lock()
            .unwrap()
            .get(&handle.0)
            .map(|m| (m.image.clone(), m.template.clone()))
            .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
        Ok(ImageIdentity::Derived {
            from: templates::digest_of(&image)
                .map_err(ProviderError::Failed)?
                .to_string(),
            actual: format!("digitalocean-template:{template}"),
        })
    }

    async fn network(&self, handle: &Handle) -> Result<Network, ProviderError> {
        let client = self.client()?;
        let config = self.config_of(&client, handle).await?;
        let stored = client.get_config(&config).await.map_err(failed)?;
        let egress = stored_egress(&stored.manifest);
        Ok(Network {
            destinations: egress
                .allow_ips
                .into_iter()
                .chain(egress.allow_hosts)
                .chain(egress.other)
                .collect(),
            dns: Dns::ProviderOpen,
        })
    }

    /// Read back from DigitalOcean: a bare session (no managed agent in it)
    /// whose stored manifest lets it reach the way to the node and nothing
    /// else. Anything else reads as an unverified route.
    async fn verify_isolation(&self, handle: &Handle) -> Result<Capabilities, ProviderError> {
        let client = self.client()?;
        let session = client.get_session(&handle.0).await.map_err(|e| match e {
            e if e.is_not_found() => ProviderError::NotFound(handle.0.clone()),
            e => failed(e),
        })?;
        let config = match session.config_id.clone() {
            Some(config) => config,
            None => self.config_of(&client, handle).await?,
        };
        let stored = client.get_config(&config).await.map_err(failed)?;
        let egress = stored_egress(&stored.manifest);
        let mut wrong = Vec::new();
        if !matches!(session.agent_kind.as_str(), "AGENT_KIND_NONE" | "") {
            wrong.push(format!("runs a managed agent ({})", session.agent_kind));
        }
        wrong.extend(manifest_harness_problem(&stored.manifest));
        let (ips, hosts) = self.options.reach.egress();
        if egress.allow_ips != ips {
            wrong.push(format!(
                "its egress admits addresses {:?}, not exactly {ips:?}",
                egress.allow_ips
            ));
        }
        if egress.allow_hosts != hosts {
            wrong.push(format!(
                "its egress admits hosts {:?}, not exactly {hosts:?}",
                egress.allow_hosts
            ));
        }
        if !egress.other.is_empty() {
            wrong.push(format!("its egress also has {}", egress.other.join(", ")));
        }
        let mut caps = self.capabilities();
        if !wrong.is_empty() {
            tracing::warn!(session = %handle.0, why = %wrong.join("; "), "a DigitalOcean sandbox's route is not the node's alone");
            caps.route = Route::Unverified;
        }
        Ok(caps)
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = capabilities();
        if let Reach::HubUrl { .. } = self.options.reach {
            // The proxy admits the hub by the name in CONNECT alone, so what
            // shares the hub's front is reachable too.
            caps.route = Route::Unverified;
        }
        caps
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        let sessions = self
            .client()?
            .list_sessions(&SessionFilter::default())
            .await
            .map_err(failed)?;
        let running = sessions
            .iter()
            .filter(|s| self.options.owner.owns(&s.name) && !s.status.is_terminal())
            .count() as u32;
        Ok(Capacity {
            running,
            limit: Some(self.options.settings.max_sessions),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_this_nodes_alone() {
        let owner = Owner::new("tracon", "ABCD1234-5678");
        assert_eq!(owner.node, "abcd1234");
        let name = owner.session_name("tracon-h-abc");
        assert_eq!(name, "tracon-h-abc-nabcd1234");
        assert!(owner.owns(&name));
        assert!(!owner.owns("tracon-h-abc-nffff0000"));
        assert!(!owner.owns("spike-h-abc-nabcd1234"));
        assert!(!owner.owns("hand-made"));
        assert_eq!(owner.template_stem(), "tracon-tabcd1234");
    }

    #[test]
    fn paused_is_not_lost_and_the_unknown_is_live() {
        let with = |status: &str| Session {
            status: SessionStatus::from(status),
            ..Session::default()
        };
        assert_eq!(status_of(&with("SESSION_STATUS_PAUSED")), Status::Paused);
        assert_eq!(status_of(&with("SESSION_STATUS_READY")), Status::Running);
        assert_eq!(
            status_of(&with("SESSION_STATUS_PROVISIONING")),
            Status::Starting
        );
        assert_eq!(status_of(&with("SESSION_STATUS_DESTROYED")), Status::Lost);
        assert_eq!(status_of(&with("SESSION_STATUS_FAILED")), Status::Lost);
        assert_eq!(
            status_of(&with("SESSION_STATUS_NEW_THING")),
            Status::Running
        );
    }

    #[test]
    fn stored_egress_reads_every_widening() {
        let only = stored_egress(&serde_json::json!({"egress": {"allow_ips": ["203.0.113.7"]}}));
        assert_eq!(only.allow_ips, ["203.0.113.7"]);
        assert!(only.allow_hosts.is_empty() && only.other.is_empty());
        let open = stored_egress(&serde_json::json!({"harness": "none"}));
        assert_eq!(open.other, ["no egress rule (unrestricted)"]);
        let wide = stored_egress(&serde_json::json!({"egress": "unrestricted"}));
        assert!(!wide.other.is_empty());
        let vpc = stored_egress(
            &serde_json::json!({"egress": {"allow_ips": ["1.1.1.1"], "vpc_uuid": "v"}}),
        );
        assert_eq!(vpc.other, ["egress.vpc_uuid"]);
        let hosts = stored_egress(&serde_json::json!({"egress": ["pypi.org"]}));
        assert_eq!(hosts.allow_hosts, ["pypi.org"]);
    }

    fn settings() -> Settings {
        Settings {
            credential: "do".into(),
            image: format!("ghcr.io/x/y@sha256:{}", "a".repeat(64)),
            listen: "0.0.0.0:8443".into(),
            node_addr: "203.0.113.7:443".into(),
            ..Settings::default()
        }
    }

    fn mesh(relay: bool, hub_url: Option<&str>) -> crate::config::Mesh {
        let mut mesh = crate::config::Mesh::default();
        mesh.sandbox_relay.enabled = relay;
        mesh.hub_url = hub_url.map(str::to_string);
        mesh
    }

    #[test]
    fn settings_are_checked_only_when_in_use() {
        let standalone = mesh(false, None);
        let podman = SourceBuilder::Podman;
        let none = SourceBuilder::None("no".into());
        assert!(validate(&Settings::default(), &standalone, &none).is_ok());
        assert!(validate(&settings(), &standalone, &none).is_ok());
        for bad in [
            Settings {
                node_addr: "node.example.net:443".into(),
                ..settings()
            },
            Settings {
                node_addr: String::new(),
                ..settings()
            },
            Settings {
                listen: "8443".into(),
                ..settings()
            },
            Settings {
                image: "ghcr.io/x/y:latest".into(),
                ..settings()
            },
            Settings {
                max_sessions: 0,
                ..settings()
            },
            Settings {
                server_name: "bad name".into(),
                ..settings()
            },
        ] {
            assert!(validate(&bad, &standalone, &podman).is_err(), "{bad:?}");
        }
        let relayed = Settings {
            relay: true,
            ..settings()
        };
        assert!(validate(&relayed, &standalone, &none).is_err());
        assert!(validate(&relayed, &mesh(true, None), &none).is_ok());
        // Through the hub's own URL: the relay on, and a hub to dial.
        let over_hub = Settings {
            relay: true,
            node_addr: String::new(),
            ..settings()
        };
        let hub = Some("https://hub.example.net");
        assert!(validate(&over_hub, &mesh(true, hub), &none).is_ok());
        assert!(validate(&over_hub, &mesh(false, hub), &none).is_err());
        let no_hub = validate(&over_hub, &mesh(true, None), &none).unwrap_err();
        assert!(no_hub.contains("hub_url"), "{no_hub}");
        assert!(validate(&over_hub, &mesh(true, Some("ftp://hub")), &none).is_err());
        // The node builds its own templates only from its own sandbox
        // images, and only one source is named.
        let built = Settings {
            image: String::new(),
            registry: "registry.digitalocean.com/acme".into(),
            ..settings()
        };
        assert!(validate(&built, &standalone, &none).is_err());
        assert!(validate(&built, &standalone, &podman).is_ok());
        let both = Settings {
            registry: "registry.digitalocean.com/acme".into(),
            ..settings()
        };
        assert!(validate(&both, &standalone, &podman).is_err());
        let neither = Settings {
            image: String::new(),
            ..settings()
        };
        assert!(validate(&neither, &standalone, &podman).is_err());
        // From a peer: neither source of its own, any runtime, and a hub to
        // ask through.
        let peer = Settings {
            image: String::new(),
            templates: TemplateSettings {
                source: TemplateSource::Peer,
                builder: "amd64-box".into(),
                ..Default::default()
            },
            ..settings()
        };
        let hub = mesh(false, Some("https://hub.example.net"));
        assert!(validate(&peer, &hub, &none).is_ok());
        assert!(validate(&peer, &standalone, &none).is_err());
        assert!(validate(
            &Settings {
                registry: "registry.digitalocean.com/acme".into(),
                ..peer.clone()
            },
            &hub,
            &podman
        )
        .is_err());
        assert!(validate(
            &Settings {
                templates: TemplateSettings {
                    builder: "amd64-box".into(),
                    ..Default::default()
                },
                ..settings()
            },
            &hub,
            &podman
        )
        .is_err());
    }

    /// A home node relays over the address members reach home at, with no
    /// `hub_url`: as configured, and as move-home leaves node.toml (#1387).
    #[test]
    fn a_home_node_relays_over_its_home_url() {
        let none = SourceBuilder::None("no".into());
        let relayed = Settings {
            relay: true,
            node_addr: String::new(),
            ..settings()
        };
        let mut home = mesh(true, None);
        home.home = true;
        home.home_url = Some("https://mesh.example".into());
        assert!(validate(&relayed, &home, &none).is_ok());
        assert_eq!(
            relayed.reach(home.public_hub()).unwrap(),
            Reach::HubUrl {
                url: "wss://mesh.example/v0/relay/connect".into(),
                host: "mesh.example".into(),
            }
        );
        // hub_url, when set, still wins.
        home.hub_url = Some("https://hub.example".into());
        assert_eq!(home.public_hub(), Some("https://hub.example"));
        // Peer templates are asked over the home node's own mesh.
        home.hub_url = None;
        let peer = Settings {
            image: String::new(),
            templates: TemplateSettings {
                source: TemplateSource::Peer,
                builder: "amd64-box".into(),
                ..Default::default()
            },
            ..relayed.clone()
        };
        assert!(validate(&peer, &home, &none).is_ok());
        // Neither hub_url nor home: refused as before.
        let why = validate(&relayed, &mesh(true, None), &none).unwrap_err();
        assert_eq!(
            why,
            "digitalocean.relay with no node_addr dials the hub's own URL, and [mesh] hub_url is not set"
        );
    }

    /// A Kubernetes node builds templates on its BuildKit, over the sandbox
    /// protocol, into the builder's own registry; Podman as before, and
    /// Apple not at all.
    #[test]
    fn who_builds_the_templates_is_the_runtimes() {
        use crate::config::{Config, KubeBuilder, RuntimeKind};
        let built = Settings {
            image: String::new(),
            registry: "registry.digitalocean.com/cosmicspork/".into(),
            ..settings()
        };
        let standalone = mesh(false, None);
        let mut cfg = Config::default();
        assert_eq!(SourceBuilder::of(&cfg), SourceBuilder::Podman);
        assert!(validate(&built, &standalone, &SourceBuilder::of(&cfg)).is_ok());

        cfg.runtime.kind = RuntimeKind::Apple;
        let apple = validate(&built, &standalone, &SourceBuilder::of(&cfg)).unwrap_err();
        assert!(apple.contains("source = \"peer\""), "{apple}");
        // Its own image, or a peer's, on any runtime.
        assert!(validate(&settings(), &standalone, &SourceBuilder::of(&cfg)).is_ok());

        cfg.runtime.kind = RuntimeKind::Kubernetes;
        let unbuilt = validate(&built, &standalone, &SourceBuilder::of(&cfg)).unwrap_err();
        assert!(
            unbuilt.contains("[runtime.kubernetes.builder]"),
            "{unbuilt}"
        );
        cfg.runtime.kubernetes.builder = Some(KubeBuilder {
            registry: "registry.digitalocean.com/cosmicspork".into(),
            ..Default::default()
        });
        assert_eq!(
            SourceBuilder::of(&cfg),
            SourceBuilder::BuildKit("registry.digitalocean.com/cosmicspork".into())
        );
        assert!(validate(&built, &standalone, &SourceBuilder::of(&cfg)).is_ok());
        let elsewhere = Settings {
            registry: "registry.digitalocean.com/acme".into(),
            ..built.clone()
        };
        let mismatch = validate(&elsewhere, &standalone, &SourceBuilder::of(&cfg)).unwrap_err();
        assert!(
            mismatch.contains("is not [runtime.kubernetes.builder] registry"),
            "{mismatch}"
        );
    }

    #[test]
    fn a_sandbox_reaches_the_node_by_its_address_or_the_hubs_url() {
        let hub = Some("https://tracon-hub.0x69.xyz");
        // node_addr set: raw TLS to it, whatever else is configured.
        let addr = Settings {
            relay: true,
            ..settings()
        };
        let reach = addr.reach(hub).unwrap();
        assert_eq!(reach, Reach::Addr("203.0.113.7:443".parse().unwrap()));
        assert_eq!(reach.egress(), (vec!["203.0.113.7".into()], vec![]));

        let over_hub = Settings {
            relay: true,
            node_addr: String::new(),
            ..settings()
        };
        let reach = over_hub.reach(hub).unwrap();
        assert_eq!(
            reach,
            Reach::HubUrl {
                url: "wss://tracon-hub.0x69.xyz/v0/relay/connect".into(),
                host: "tracon-hub.0x69.xyz".into(),
            }
        );
        assert_eq!(reach.egress(), (vec![], vec!["tracon-hub.0x69.xyz".into()]));
        assert!(over_hub.reach(None).is_err());
        assert!(Settings {
            relay: false,
            ..over_hub.clone()
        }
        .reach(hub)
        .is_err());
    }

    #[test]
    fn a_hub_without_the_relay_websocket_is_named_as_such() {
        let hub = "https://hub.example.net";
        let new =
            serde_json::json!({"sandbox_relay": {"domain": "r", "connect": "/v0/relay/connect"}});
        assert!(hub_serves_connect(hub, &new).is_ok());
        let old = serde_json::json!({"sandbox_relay": {"domain": "r"}});
        let why = hub_serves_connect(hub, &old).unwrap_err();
        assert!(why.contains(HUB_WITH_CONNECT) && why.contains(hub), "{why}");
        let none = serde_json::json!({"sandbox_relay": null});
        assert!(hub_serves_connect(hub, &none)
            .unwrap_err()
            .contains("TRACON_HUB_RELAY_DOMAIN"));
    }

    #[test]
    fn the_relay_url_is_the_hubs_own() {
        for (hub, url, host) in [
            (
                "https://Hub.Example.net/",
                "wss://hub.example.net/v0/relay/connect",
                "hub.example.net",
            ),
            (
                "https://hub.example.net:8443/mesh/",
                "wss://hub.example.net:8443/mesh/v0/relay/connect",
                "hub.example.net",
            ),
            (
                "http://127.0.0.1:8080",
                "ws://127.0.0.1:8080/v0/relay/connect",
                "127.0.0.1",
            ),
            (
                "http://[::1]:8080",
                "ws://[::1]:8080/v0/relay/connect",
                "::1",
            ),
            (
                "https://Hub.Example.net.:8443",
                "wss://hub.example.net:8443/v0/relay/connect",
                "hub.example.net",
            ),
        ] {
            assert_eq!(relay_url(hub).unwrap(), (url.into(), host.into()), "{hub}");
        }
        let ip = Reach::HubUrl {
            url: "ws://127.0.0.1:8080/v0/relay/connect".into(),
            host: "127.0.0.1".into(),
        };
        assert_eq!(ip.egress(), (vec!["127.0.0.1".into()], vec![]));
        for bad in [
            "hub.example.net",
            "ftp://hub",
            "https://u:p@hub",
            "not a url",
        ] {
            assert!(relay_url(bad).is_err(), "{bad}");
        }
    }
    /// The runtime now leaves `harness` out of a stored manifest when it is
    /// the default: that is no harness, as `"none"` is. Anything else is
    /// named as stored.
    #[test]
    fn an_absent_manifest_harness_is_none() {
        use serde_json::json;
        assert_eq!(manifest_harness_problem(&json!({"name": "x"})), None);
        assert_eq!(manifest_harness_problem(&json!({"harness": null})), None);
        assert_eq!(manifest_harness_problem(&json!({"harness": "none"})), None);
        let why = manifest_harness_problem(&json!({"harness": "claude-code"})).unwrap();
        assert!(why.contains("\"claude-code\""), "{why}");
        assert!(manifest_harness_problem(&json!({"harness": 3})).is_some());
    }
}
