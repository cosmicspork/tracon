//! Fly Sprites: each sandbox a Firecracker microVM of Fly's, made through
//! the Sprites REST API, billed to the operator's Fly organization.
//!
//! Nothing is mounted. Each sprite runs `tracon-sandbox` as a sprite
//! service, and its network is a Fly network policy read back before the
//! run's token goes in. Which way their connection goes is `[runtime.sprites]
//! dial`:
//!
//! - `in` (the default): the policy denies everything. Running this
//!   release's own bundle, the sprite fetches the release's archive itself
//!   just before it is closed, and unpacks it only after, checked against
//!   the release's digest; otherwise, or where that fails, the node writes
//!   its own harness bundle in through the API (`deliver`). The supervisor
//!   listens on a socket in the sprite, and the node connects in through
//!   the API's WebSocket exec, which runs `tracon-sandbox relay` there
//!   (`opener`). Nothing of the node's is reachable from the sprite, and
//!   the node listens for nothing.
//! - `out`: the sprite fetches the release's bundle itself, then its
//!   policy allows one address, and the supervisor dials the node there
//!   (`bootstrap`): directly at `node_address`, or through the hub relay.
//!
//! Either way everything else (the gateway, the allowlist proxy, a
//! session's egress grant) reaches the sprite as tunnels over that one
//! connection, as on Apple.
//!
//! The node owns, there, only the sprites named with its resource prefix
//! and its own id (`<prefix>-<node8>-…`), which it lists through the API:
//! there is no local store, no image builder, no volume, no snapshot. A
//! repository's `prepare` runs in each session's sprite.
//!
//! A session put away is suspended (memory and disk kept, CPU and memory
//! freed): connecting in waits until it is resumed, and a supervisor that
//! dials redials once it is.

pub mod api;
pub mod bootstrap;
pub mod checks;
pub mod deliver;
pub mod listener;
pub mod opener;
#[cfg(any(test, feature = "test-support"))]
pub mod stub;
pub mod table;
pub mod token;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest as _, Sha256};
use tokio::sync::{oneshot, OnceCell};
use tracon_sandbox::node::{SandboxConn, SandboxServer};

use super::{CreateSpec, Ctx, Def, Driver, Frees, ImageRef, Kept, Observed, PutAway};
use crate::boundary::{BoundaryError, BoundaryReport};
use crate::config::Config;
use crate::provider::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};
use crate::provider::described::{size, Described, Facts, Figures, Fitting, Keys, Words};
use crate::provider::{
    Capacity, Handle, ImageIdentity, Network, ProviderError, ProviderKind, Status,
};
use crate::runner::sandbox_files::FilesStore;
use api::{Api, Create, Exec, PolicyRule, TokenSource};
use bootstrap::Reach;
use listener::Listener;
use opener::SpritesOpener;

/// Where the tunnels to the node listen in a sprite.
pub const GATEWAY_HOST: &str = "127.0.0.1";

/// What a sprite is given when nothing sizes it: whole vCPUs, and GB of
/// memory (Sprites bill reserved memory while a sprite runs).
pub const DEFAULT_CPUS: u32 = 2;
pub const DEFAULT_RAM_GB: u32 = 4;

/// The longest a bundle's fetch and unpack may take, as an exec allows.
const INSTALL_WITHIN: Duration = Duration::from_secs(600);
/// The longest a sprite the node connects in to may take to fetch the
/// release's bundle before the node writes its own in instead.
const FETCH_WITHIN: Duration = Duration::from_secs(180);
const EXEC_WITHIN: Duration = Duration::from_secs(60);

pub const DEF: Def = Def {
    name: "sprites",
    described: &DESCRIBED,
    build,
    table: &table::TABLE,
};

fn build(cfg: &Arc<Config>, _ctx: &Ctx) -> Arc<dyn Driver> {
    Arc::new(SpritesDriver::from_config(cfg))
}

pub static DESCRIBED: Described = Described::new(
    ProviderKind::Sprites,
    Capabilities {
        tier: Tier::Microvm,
        route: Route::NodeOnly,
        dns: Dns::None,
        privilege: Privilege::RootInVm,
        runtime_socket: RuntimeSocket::Absent,
        image_identity: ImageIdentityKind::Exact,
    },
    Words {
        title: "Fly Sprites",
        about: "Fly.io's microVMs, billed to your Fly organization: each sandbox a sprite of its \
                own, closed to everything but its one connection with this node.",
        noun: "Fly Sprites runtime",
    },
    Keys {
        memory: "runtime.sprites.memory",
        check_memory: "runtime.sprites.memory",
        cpu: "runtime.sprites.cpu",
    },
    Some(
        "run `tracon check-boundary` at the node for detail: the Sprites API token \
         (runtime.sprites.credential), the harness bundle the node gives its sprites, and \
         with dial = \"out\" how sprites reach the node (runtime.sprites.node_address, or \
         relay) are what this check reads",
    ),
    Facts {
        no_network: false,
        local_browser: true,
        always_on: false,
        state_in_runtime_volumes: false,
        units: &[],
        billed: true,
    },
    figures,
)
.configured_by(configured);

/// What `[runtime.sprites]` makes of the promise. A sprite runs the image
/// the node pinned, unless `image` names Sprites' own. Its route is the
/// node's alone where its policy denies everything (`dial = "in"`) or names
/// only the node's address; through the hub relay with no `node_address`,
/// the policy allows the hub's addresses, which a hub behind a CDN shares
/// with every other site there, so what else a sprite reaches is not shown.
fn configured(cfg: &Config, promised: Capabilities) -> Capabilities {
    let own = table::settings(cfg);
    Capabilities {
        image_identity: match own.image_for(cfg) {
            Some(_) => ImageIdentityKind::Exact,
            None => ImageIdentityKind::Provider,
        },
        route: match through_shared_addresses(own) {
            true => Route::Unverified,
            false => promised.route,
        },
        ..promised
    }
}

/// Whether a sprite's policy allows the hub's addresses rather than the
/// node's own: dialling out through the relay, with no `node_address` of
/// the node's.
pub(crate) fn through_shared_addresses(own: &table::SpritesRuntime) -> bool {
    !own.dials_in() && own.relay && own.node_address.trim().is_empty()
}

/// What a session reports it runs in on a node whose sprites run Sprites'
/// own image: that image, by the name `node.toml` gives it.
pub const SPRITES_IMAGE_SOURCE: &str = "runtime's own image";

/// `[runtime.sprites]`'s `memory` and `cpu`, a sprite's own; the machine
/// the node runs on has nothing to give.
fn figures(cfg: &Config) -> Figures {
    let common = cfg.runtime.common_of("sprites");
    Figures {
        max_sessions: common.max_sessions,
        max_checks: None,
        memory: size(&common.memory),
        check_memory: size(&common.memory),
        fitting: Fitting::Capped,
        cpu: common.cpu,
        disk_bytes: None,
        check_sizing: None,
    }
}

/// What a driver is built with beside `[runtime.sprites]`: where its token
/// comes from, and for a test, where the API and the release are.
pub struct Options {
    pub token: Arc<dyn TokenSource>,
    /// The API's base URL.
    pub api: String,
    /// Where releases are downloaded from (`[sandbox] release_url`).
    pub release_url: String,
    /// The release whose bundle a sprite fetches.
    pub version: String,
    /// This build is the published release `version` names, so that
    /// release's bundle is the one the node would give a sprite it connects
    /// in to, which the sprite may then fetch itself. An unreleased build
    /// carries the version of the release before it (`build_info`).
    pub published: bool,
    /// The node's id, which names its sprites; `None` reads it when needed.
    pub node_id: Option<String>,
    /// The first wait before a request is sent again.
    pub backoff: Duration,
    /// Where each sprite's life is recorded; `None` is the node's
    /// (`metrics::meter`).
    pub meter: Option<Arc<crate::store::Store>>,
}

/// The Sprites runtime. Cheap to clone.
#[derive(Clone)]
pub struct SpritesDriver(Arc<State>);

struct State {
    cfg: Arc<Config>,
    api: Api,
    http: reqwest::Client,
    release_url: String,
    version: String,
    published: bool,
    node_id: Option<String>,
    listener: OnceCell<Arc<Listener>>,
    /// The digest of this release's linux/amd64 bundle, read once.
    digest: OnceCell<String>,
    /// The bundle written into each sprite the node connects in to, and
    /// its version, checked once.
    given: OnceCell<(std::path::PathBuf, String)>,
    /// That bundle packed, once.
    packed: OnceCell<Arc<deliver::Packed>>,
    /// Each sprite made in this process and not yet connected or removed.
    made: Mutex<HashMap<String, Made>>,
    /// How the node connects in to each sprite it does, by its name.
    openers: Mutex<HashMap<String, SpritesOpener>>,
    meter: Option<Arc<crate::store::Store>>,
}

struct Made {
    run: String,
    /// Its supervisor's connection, for a sprite that dials the node; `None`
    /// once taken, or for one the node connects in to.
    arrival: Option<oneshot::Receiver<SandboxConn>>,
    uid: u32,
    rules: Vec<PolicyRule>,
    image: Option<String>,
}

impl SpritesDriver {
    pub fn from_config(cfg: &Arc<Config>) -> Self {
        let own = table::settings(cfg);
        Self::with(
            cfg,
            Options {
                token: Arc::new(token::BrokerToken {
                    credential: own.credential.clone(),
                }),
                api: own.api(),
                release_url: cfg.sandbox.release_url(),
                version: env!("CARGO_PKG_VERSION").into(),
                published: crate::build_info::build().is_none(),
                node_id: None,
                backoff: Duration::from_secs(1),
                meter: None,
            },
        )
    }

    pub fn with(cfg: &Arc<Config>, options: Options) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .expect("http client");
        Self(Arc::new(State {
            cfg: cfg.clone(),
            api: Api::new(&options.api, options.token).with_backoff(options.backoff),
            http,
            release_url: options.release_url.trim_end_matches('/').to_string(),
            version: options.version,
            published: options.published,
            node_id: options.node_id,
            listener: OnceCell::new(),
            digest: OnceCell::new(),
            given: OnceCell::new(),
            packed: OnceCell::new(),
            made: Mutex::new(HashMap::new()),
            openers: Mutex::new(HashMap::new()),
            meter: options.meter,
        }))
    }

    pub fn api(&self) -> &Api {
        &self.0.api
    }

    /// Where the node's sprite listener is bound, once it is.
    #[cfg(test)]
    pub(crate) fn listening_on(&self) -> Option<std::net::SocketAddr> {
        self.0.listener.get().map(|listener| listener.local_addr())
    }

    /// Where this driver records each sprite's life.
    pub fn meter(&self) -> Option<Arc<crate::store::Store>> {
        self.0.meter.clone().or_else(crate::metrics::meter::store)
    }

    /// Note sprite `name` made for `spec` (asked for as `asked`), counted
    /// toward `[spend] infra_usd_per_day` at its size's price until it is
    /// removed or found gone.
    fn metered(&self, spec: &CreateSpec<'_>, asked: &str, name: &str) {
        let Some(store) = self.meter() else { return };
        let (cpus, ram_gb) = self.size(spec);
        let node = self
            .0
            .node_id
            .clone()
            .or_else(|| crate::image_gc::node_id().map(|id| id.to_string()));
        let session = node.and_then(|node| store.session_by_container(&node, asked).ok().flatten());
        let started_ms = crate::store::now_ms();
        let usage = crate::store::SandboxUsage {
            sandbox_id: format!("{name}@{started_ms}"),
            provider: DEF.name.into(),
            name: Some(name.to_string()),
            kind: spec
                .labels
                .kind
                .map_or("session", crate::runner::RunKind::as_str)
                .into(),
            session_id: session.as_ref().map(|s| s.id.clone()),
            channel: session
                .map(|s| s.channel)
                .or_else(|| spec.labels.channel.clone()),
            size: Some(format!("{cpus}cpu-{ram_gb}gb")),
            price_per_hour_usd: Some(self.own().price_per_hour(cpus, ram_gb)),
            started_ms,
            ended_ms: None,
            end_reason: None,
        };
        if let Err(error) = store.sandbox_started(&usage) {
            tracing::warn!(sprite = %name, %error, "sprite's life not recorded");
        }
    }

    /// Note sprite `name` gone, for `reason`.
    fn unmetered(&self, name: &str, reason: &str) {
        let Some(store) = self.meter() else { return };
        if let Err(error) =
            store.sandbox_ended_named(DEF.name, name, crate::store::now_ms(), reason)
        {
            tracing::warn!(sprite = %name, %error, "sprite's end not recorded");
        }
    }

    /// End each sprite recorded as running that `listed` (this node's, as
    /// the API listed them, asked for at `listed_ms`) no longer holds. One
    /// recorded after the list was asked for may be missing only because
    /// it is new, and is left.
    fn settle_meter(&self, listed: &[api::Sprite], listed_ms: i64) {
        let Some(store) = self.meter() else { return };
        let Ok(running) = store.running_sandboxes(DEF.name) else {
            return;
        };
        let Ok(prefix) = self.own_prefix() else {
            return;
        };
        for row in running {
            let Some(name) = row.name.as_deref() else {
                continue;
            };
            if row.started_ms < listed_ms
                && name.starts_with(&prefix)
                && !listed
                    .iter()
                    .any(|s| s.name == name && s.status != "deleting")
            {
                self.unmetered(name, "gone");
            }
        }
    }

    fn own(&self) -> &table::SpritesRuntime {
        table::settings(&self.0.cfg)
    }

    /// The first eight hex digits of the node's id, which keep its sprites
    /// apart from another node's in the same organization.
    fn tag(&self) -> Result<String, ProviderError> {
        let id = match (&self.0.node_id, crate::image_gc::node_id()) {
            (Some(id), _) => id.clone(),
            (None, Some(id)) => id.to_string(),
            (None, None) => crate::mesh::identity::load()
                .ok()
                .flatten()
                .map(|identity| identity.node_id())
                .ok_or_else(|| {
                    failed("the node has no identity yet, so its sprites have no name")
                })?,
        };
        Ok(id.chars().take(8).collect::<String>().to_ascii_lowercase())
    }

    /// What every sprite of this node's is named with.
    pub fn own_prefix(&self) -> Result<String, ProviderError> {
        Ok(format!(
            "{}-{}-",
            crate::config::resource_prefix(),
            self.tag()?
        ))
    }

    /// The sprite the node's name `name` is: this node's prefix, then the
    /// name after the resource prefix, or a digest of it where that would
    /// not be a sprite's name.
    pub fn sprite_name(&self, name: &str) -> Result<String, ProviderError> {
        let prefix = self.own_prefix()?;
        let rest = name
            .strip_prefix(&format!("{}-", crate::config::resource_prefix()))
            .unwrap_or(name)
            .to_ascii_lowercase();
        let candidate = format!("{prefix}{rest}");
        let fits = candidate.len() <= 64
            && !candidate.contains("--")
            && !rest.is_empty()
            && candidate
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
        Ok(match fits {
            true => candidate,
            false => format!(
                "{prefix}x{}",
                &hex::encode(Sha256::digest(name.as_bytes()))[..16]
            ),
        })
    }

    /// The handle's sprite: a handle this driver gave is one already.
    fn named(&self, handle: &Handle) -> Result<String, ProviderError> {
        let prefix = self.own_prefix()?;
        match handle.0.starts_with(&prefix) {
            true => Ok(handle.0.clone()),
            false => self.sprite_name(&handle.0),
        }
    }

    /// The listener, bound on first use: a session's sprite, or one coming
    /// back after the node restarted, dials it.
    async fn listener(&self) -> Result<Arc<Listener>, ProviderError> {
        let own = self.own();
        let addr: SocketAddr = own.listen_addr().map_err(failed)?;
        self.0
            .listener
            .get_or_try_init(|| async {
                let server =
                    crate::runner::protocol::node_server().map_err(|e| failed(e.to_string()))?;
                let listener = Listener::bind(addr, server)
                    .await
                    .map_err(|e| failed(format!("runtime.sprites.listen {addr}: {e}")))?;
                tracing::info!(listen = %listener.local_addr(), "listening for sprites");
                Ok(listener)
            })
            .await
            .cloned()
    }

    /// This release's linux/amd64 bundle's URL and digest, as its
    /// `.sha256` names it.
    async fn bundle(&self) -> Result<(String, String), ProviderError> {
        let version = &self.0.version;
        let name = format!("tracon-bundle-{version}-{}.tar.gz", bootstrap::ARCH);
        let url = format!("{}/v{version}/{name}", self.0.release_url);
        let digest = self
            .0
            .digest
            .get_or_try_init(|| async {
                let sums = self
                    .0
                    .http
                    .get(format!("{url}.sha256"))
                    .send()
                    .await
                    .and_then(|r| r.error_for_status())
                    .map_err(|e| failed(format!("the {version} bundle's .sha256: {e}")))?
                    .text()
                    .await
                    .map_err(|e| failed(format!("the {version} bundle's .sha256: {e}")))?;
                crate::bundle::expected_digest(&sums, &name)
                    .map_err(|e| failed(format!("the {version} bundle's .sha256: {e}")))
            })
            .await?;
        Ok((url, digest.clone()))
    }

    /// The image a sprite is made from for a run that names `asked`.
    fn image(&self, asked: &str) -> Result<Option<String>, ProviderError> {
        let own = self.own();
        match own.image.trim() {
            table::SPRITES_IMAGE => Ok(None),
            "" => {
                if crate::boundary::local_only(asked) {
                    return Err(ProviderError::Refused {
                        reason: "unsuitable",
                        message: format!(
                            "{asked} is in this node's image store only; a sprite is made from \
                             an image a registry serves"
                        ),
                    });
                }
                Ok(Some(asked.to_string()))
            }
            image => Ok(Some(image.to_string())),
        }
    }

    fn size(&self, spec: &CreateSpec<'_>) -> (u32, u32) {
        let common = self.0.cfg.runtime.common_of("sprites");
        let cpus = spec
            .resources
            .cpu_millis
            .map(|m| m.div_ceil(1000))
            .or(common.cpu.map(|c| c as u32))
            .unwrap_or(DEFAULT_CPUS)
            .clamp(1, 16);
        let gib = 1u64 << 30;
        let ram = spec
            .resources
            .memory_bytes
            .or(size(&common.memory))
            .map(|bytes| bytes.div_ceil(gib) as u32)
            .unwrap_or(DEFAULT_RAM_GB)
            .max(1);
        (cpus, ram)
    }

    async fn run(
        &self,
        name: &str,
        script: &str,
        user: &str,
        env: Vec<(String, String)>,
        within: Duration,
        what: &str,
    ) -> Result<String, ProviderError> {
        let ran = self
            .0
            .api
            .exec(
                name,
                &Exec {
                    argv: vec!["sh".into(), "-c".into(), script.into()],
                    user: user.into(),
                    env,
                    timeout: within,
                },
            )
            .await
            .map_err(|e| failed(format!("{what} in sprite {name}: {e}")))?;
        if ran.exit_status != 0 {
            let tail: String = ran
                .stderr
                .trim()
                .chars()
                .rev()
                .take(400)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(failed(format!(
                "{what} in sprite {name} exited {}: {tail}",
                ran.exit_status
            )));
        }
        Ok(ran.stdout)
    }

    /// The bundle written into each sprite the node connects in to, with
    /// its version: fetched if it has to be, and checked, once.
    async fn given(&self) -> Result<(std::path::PathBuf, String), ProviderError> {
        self.0
            .given
            .get_or_try_init(|| async {
                deliver::bundle_dir(&self.0.cfg, &self.0.release_url, &self.0.version)
                    .await
                    .map_err(failed)
            })
            .await
            .cloned()
    }

    /// That bundle packed, once.
    async fn packed(&self) -> Result<Arc<deliver::Packed>, ProviderError> {
        self.0
            .packed
            .get_or_try_init(|| async {
                let (dir, _) = self.given().await?;
                deliver::packed(&dir).await.map_err(failed)
            })
            .await
            .cloned()
    }

    /// Make sprite `name` for `spec`, started, with the node's spend limit
    /// on it.
    async fn create_sprite(
        &self,
        spec: &CreateSpec<'_>,
        name: &str,
        image: &Option<String>,
    ) -> Result<(), ProviderError> {
        let api = &self.0.api;
        let (cpus, ram_gb) = self.size(spec);
        api.create(&Create {
            name: name.into(),
            image: image.clone(),
            cpus: Some(cpus),
            ram_gb: Some(ram_gb),
        })
        .await
        .map_err(|e| match e.status() {
            Some(403) if image.is_some() && e.to_string().contains("cannot choose") => {
                failed(format!(
                    "{e}: this token may not choose a sprite's image; set runtime.sprites.image = \
                 \"sprites\" to run Sprites' own, or use a token without a name prefix"
                ))
            }
            _ => failed(e),
        })?;
        if let Some(cents) = self.own().spend_limit_cents() {
            api.set_spend_limit(name, cents).await.map_err(|e| {
                failed(format!(
                    "{e}: runtime.sprites.spend_limit_usd could not be set on the sprite (Fly lets \
                     only an organization admin's or an unrestricted token change it); leave it \
                     out, or use such a token"
                ))
            })?;
        }
        Ok(())
    }

    /// The sprite's user, as `(uid, gid)`.
    async fn who(&self, name: &str) -> Result<(u32, u32), ProviderError> {
        let who = self
            .run(
                name,
                bootstrap::WHO,
                "",
                Vec::new(),
                EXEC_WITHIN,
                "reading its user",
            )
            .await?;
        let mut ids = who.lines().map(|l| l.trim().parse::<u32>());
        match (ids.next(), ids.next()) {
            (Some(Ok(uid)), Some(Ok(gid))) => Ok((uid, gid)),
            _ => Err(failed(format!(
                "sprite {name}'s user could not be read: {who:?}"
            ))),
        }
    }

    /// Close the sprite's network to `rules` and read it back: as written,
    /// or the sprite is not used. Then start it, which the first rules
    /// restart cold (a start is idempotent).
    async fn close(&self, name: &str, rules: &[PolicyRule]) -> Result<(), ProviderError> {
        let api = &self.0.api;
        api.set_policy(name, rules).await.map_err(failed)?;
        let back = api.policy(name).await.map_err(failed)?;
        let held: Vec<PolicyRule> = back.iter().filter_map(|r| r.clone().ok()).collect();
        if back.iter().any(Result::is_err) || !same_rules(&held, rules) {
            return Err(failed(format!(
                "sprite {name}'s network policy read back as {}, not {}",
                describe_policy(&back),
                rules
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        api.start(name).await.map_err(failed)
    }

    /// Make and start a sprite for `spec`, up to its supervisor's service.
    async fn make(&self, spec: &CreateSpec<'_>, name: &str) -> Result<Made, ProviderError> {
        match self.own().dials_in() {
            true => self.make_in(spec, name).await,
            false => self.make_out(spec, name).await,
        }
    }

    /// Why a sprite the node connects in to is not to fetch this release's
    /// bundle itself, from the configuration and the build alone: the node
    /// gives its sprites another bundle, or this build is not the release
    /// whose version it carries. `None` where it may.
    pub(crate) fn not_fetched(&self) -> Option<String> {
        if self.0.cfg.sandbox.bundle.is_some() {
            return Some("[sandbox] bundle is set, and that bundle is the one sprites run".into());
        }
        if !self.0.published {
            return Some(format!(
                "this is not the published {} build (an unreleased build carries the version of \
                 the release before it), so that release's bundle need not be this build's",
                self.0.version
            ));
        }
        None
    }

    /// Where a sprite the node connects in to gets its bundle: the
    /// release's archive, fetched by the sprite and checked against the
    /// digest the node read from the release's `.sha256`, where it may; else
    /// the node's own, written in, with a line saying why.
    async fn source(&self, name: &str) -> Option<(String, String)> {
        let why = match self.not_fetched() {
            Some(why) => why,
            None => match self.bundle().await {
                Ok(release) => return Some(release),
                Err(error) => format!("this release's bundle has no digest to check: {error}"),
            },
        };
        tracing::info!(sprite = %name, reason = %why, "the node writes the harness bundle into the sprite");
        None
    }

    /// Write the node's bundle into sprite `name` and install it, its
    /// digest checked inside before anything from it runs.
    async fn write_in(&self, name: &str) -> Result<(), ProviderError> {
        let packed = self.packed().await?;
        deliver::send(&self.0.api, name, &packed)
            .await
            .map_err(|e| {
                failed(format!(
                    "writing the harness bundle into sprite {name}: {e}"
                ))
            })?;
        self.run(
            name,
            deliver::INSTALL,
            "root",
            vec![
                ("TRACON_BUNDLE_SHA256".into(), packed.sha256.clone()),
                ("TRACON_BUNDLE_PARTS".into(), packed.parts().to_string()),
            ],
            INSTALL_WITHIN,
            "checking and installing the harness bundle",
        )
        .await
        .map(drop)
    }

    /// A sprite the node connects in to: closed to everything before
    /// anything secret goes in, and only then its bundle installed, checked
    /// inside, its token, and its supervisor, listening.
    ///
    /// Where it may (`source`), the sprite fetches the release's archive
    /// while its network is still Fly's default: the fetch alone runs then,
    /// as root, and nothing in the archive is unpacked or run. Once the deny
    /// rule reads back, the archive is checked against the node's digest
    /// again, so nothing the open network could have left running is relied
    /// on, and unpacked. A fetch that fails, or an archive that does not
    /// match then, is never unpacked: the node writes its own in instead.
    async fn make_in(&self, spec: &CreateSpec<'_>, name: &str) -> Result<Made, ProviderError> {
        let cfg = &self.0.cfg;
        let image = self.image(spec.image)?;
        let release = self.source(name).await;
        if release.is_none() {
            self.packed().await?;
        }
        self.create_sprite(spec, name, &image).await?;
        let fetched = match release {
            Some((url, digest)) => self
                .run(
                    name,
                    bootstrap::FETCH,
                    "root",
                    vec![
                        ("TRACON_BUNDLE_URL".into(), url),
                        ("TRACON_BUNDLE_SHA256".into(), digest.clone()),
                    ],
                    FETCH_WITHIN,
                    "fetching this release's harness bundle",
                )
                .await
                .inspect_err(|error| {
                    tracing::warn!(sprite = %name, %error, "the sprite could not fetch this release's harness bundle; the node writes its own in");
                })
                .ok()
                .map(|_| digest),
            None => None,
        };
        let rules = vec![PolicyRule::DenyAll];
        self.close(name, &rules).await?;
        let (uid, gid) = self.who(name).await?;
        self.run(
            name,
            bootstrap::SOCKETS,
            "root",
            Vec::new(),
            EXEC_WITHIN,
            "checking it for a container runtime's socket",
        )
        .await?;
        let unpacked = match fetched {
            Some(digest) => self
                .run(
                    name,
                    bootstrap::UNPACK,
                    "root",
                    vec![
                        ("TRACON_BUNDLE_SHA256".into(), digest),
                        ("TRACON_BUNDLE_VERSION".into(), self.0.version.clone()),
                    ],
                    INSTALL_WITHIN,
                    "checking and installing the release's harness bundle",
                )
                .await
                .inspect_err(|error| {
                    tracing::warn!(sprite = %name, %error, "the release's harness bundle the sprite fetched did not check out once it was closed; the node writes its own in");
                })
                .is_ok(),
            None => false,
        };
        if !unpacked {
            self.write_in(name).await?;
        }
        self.run(
            name,
            bootstrap::PREPARE,
            "root",
            vec![
                ("TRACON_UID".into(), uid.to_string()),
                ("TRACON_GID".into(), gid.to_string()),
                (
                    "TRACON_DIRS".into(),
                    bootstrap::dirs(spec.mounts, "/work").join("\n"),
                ),
                ("TRACON_HOSTS".into(), String::new()),
                ("TRACON_TOKEN".into(), spec.bootstrap.token.clone()),
            ],
            EXEC_WITHIN,
            "preparing it",
        )
        .await?;
        self.0
            .api
            .put_service(
                name,
                bootstrap::SERVICE,
                bootstrap::listening_service(
                    &spec.bootstrap.cert_pin,
                    &crate::sandbox_images::harness_env(
                        GATEWAY_HOST,
                        cfg.gateway.proxy_port,
                        spec.harness,
                    ),
                ),
            )
            .await
            .map_err(failed)?;
        Ok(Made {
            run: spec.bootstrap.run.clone(),
            arrival: None,
            uid,
            rules,
            image,
        })
    }

    /// A sprite that dials the node.
    async fn make_out(&self, spec: &CreateSpec<'_>, name: &str) -> Result<Made, ProviderError> {
        let cfg = &self.0.cfg;
        if cfg.sandbox.bundle.is_some() {
            return Err(failed(
                "[sandbox] bundle names a directory on this machine; a sprite that dials the \
                 node fetches the release's linux/amd64 bundle itself, so leave it out, or set \
                 runtime.sprites.dial = \"in\" to have the node write it in",
            ));
        }
        let reach = Reach::of(cfg, self.own()).map_err(|message| ProviderError::Refused {
            reason: "unhealthy",
            message,
        })?;
        let (addresses, hosts) = reach.resolve().await.map_err(failed)?;
        let rules: Vec<PolicyRule> = addresses.into_iter().map(PolicyRule::Allow).collect();
        let image = self.image(spec.image)?;
        let (bundle_url, digest) = self.bundle().await?;
        let listener = self.listener().await?;
        self.create_sprite(spec, name, &image).await?;
        let (uid, gid) = self.who(name).await?;
        self.run(
            name,
            bootstrap::INSTALL,
            "root",
            vec![
                ("TRACON_BUNDLE_URL".into(), bundle_url),
                ("TRACON_BUNDLE_SHA256".into(), digest),
                ("TRACON_BUNDLE_VERSION".into(), self.0.version.clone()),
            ],
            INSTALL_WITHIN,
            "fetching the harness bundle",
        )
        .await?;
        // The network closes before anything secret goes in, and is read
        // back as written: an address rule for the node and nothing else.
        self.close(name, &rules).await?;
        let dirs = bootstrap::dirs(spec.mounts, "/work").join("\n");
        let arrival = listener.expect(&spec.bootstrap.run);
        let prepared = self
            .run(
                name,
                bootstrap::PREPARE,
                "root",
                vec![
                    ("TRACON_UID".into(), uid.to_string()),
                    ("TRACON_GID".into(), gid.to_string()),
                    ("TRACON_DIRS".into(), dirs),
                    ("TRACON_HOSTS".into(), hosts.unwrap_or_default()),
                    ("TRACON_TOKEN".into(), spec.bootstrap.token.clone()),
                ],
                EXEC_WITHIN,
                "preparing it",
            )
            .await;
        if let Err(error) = prepared {
            listener.forget(&spec.bootstrap.run);
            return Err(error);
        }
        if let Err(error) = self
            .0
            .api
            .put_service(
                name,
                bootstrap::SERVICE,
                bootstrap::service(
                    &reach,
                    &spec.bootstrap.cert_pin,
                    &crate::sandbox_images::harness_env(
                        GATEWAY_HOST,
                        cfg.gateway.proxy_port,
                        spec.harness,
                    ),
                ),
            )
            .await
        {
            listener.forget(&spec.bootstrap.run);
            return Err(failed(error));
        }
        Ok(Made {
            run: spec.bootstrap.run.clone(),
            arrival: Some(arrival),
            uid,
            rules,
            image,
        })
    }

    /// How the node connects in to `handle`'s sprite, while it does.
    pub fn opener(&self, handle: &Handle) -> Option<SpritesOpener> {
        let name = self.named(handle).ok()?;
        self.0.openers.lock().unwrap().get(&name).cloned()
    }

    /// A fresh way in to sprite `name`, which the driver keeps to hold it
    /// shut while the sprite is put away.
    fn opener_for(&self, name: &str) -> SpritesOpener {
        let opener = SpritesOpener::new(self.0.api.clone(), name, bootstrap::SUPERVISOR);
        if let Some(old) = self
            .0
            .openers
            .lock()
            .unwrap()
            .insert(name.to_string(), opener.clone())
        {
            // A connection it carried is no run's any more.
            tokio::spawn(async move { old.close().await });
        }
        opener
    }

    /// Connect in to `handle`'s sprite, whose supervisor listens, and keep
    /// connecting in whenever the connection drops until the run ends.
    async fn connect_in(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        let uid = {
            let made = self.0.made.lock().unwrap();
            let entry = made
                .get(&handle.0)
                .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
            entry.uid
        };
        if self.0.openers.lock().unwrap().contains_key(&handle.0) {
            return Err(failed(format!("{} has connected already", handle.0)));
        }
        let opener = self.opener_for(&handle.0);
        let conn = server
            .connect_with(Arc::new(opener.clone()), within)
            .await
            .map_err(|e| {
                failed(format!(
                    "could not connect in to sprite {} within {} s: {e}",
                    handle.0,
                    within.as_secs()
                ))
            })?;
        let info = conn.info();
        if info.uid != Some(uid) {
            server.end_run(conn.run());
            return Err(failed(format!(
                "sprite {}'s supervisor runs as {}, not the image's user (uid {uid})",
                handle.0,
                info.uid
                    .map_or("a user it did not say".to_string(), |u| format!("uid {u}"))
            )));
        }
        server.keep_connecting_with(Arc::new(opener), &conn);
        Ok(conn)
    }

    /// Every sprite of this node's the API lists.
    pub async fn list_own(&self) -> Result<Vec<api::Sprite>, ProviderError> {
        let prefix = self.own_prefix()?;
        self.0.api.list(&prefix).await.map_err(failed)
    }
}

fn failed(error: impl ToString) -> ProviderError {
    ProviderError::Failed(error.to_string())
}

fn same_rules(a: &[PolicyRule], b: &[PolicyRule]) -> bool {
    let sorted = |rules: &[PolicyRule]| {
        let mut out: Vec<String> = rules.iter().map(ToString::to_string).collect();
        out.sort();
        out
    };
    sorted(a) == sorted(b)
}

fn describe_policy(rules: &[Result<PolicyRule, serde_json::Value>]) -> String {
    match rules.is_empty() {
        true => "no rules (open egress)".into(),
        false => rules
            .iter()
            .map(|r| match r {
                Ok(rule) => rule.to_string(),
                Err(json) => json.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// How the API's status reads as the node's.
pub fn status_of(sprite: &api::Sprite) -> Status {
    match sprite.status.as_str() {
        "running" => Status::Running,
        "starting" => Status::Starting,
        "warm" | "suspended" => Status::Paused,
        _ => Status::Lost,
    }
}

#[async_trait]
impl Driver for SpritesDriver {
    fn describe(&self) -> &'static Described {
        &DESCRIBED
    }

    async fn identify(&self, image: &ImageRef) -> Option<String> {
        let reference = image.reference();
        reference
            .contains("@sha256:")
            .then(|| reference.to_string())
    }

    async fn create(&self, spec: &CreateSpec<'_>) -> Result<Handle, ProviderError> {
        let asked = spec.name.map(str::to_string).unwrap_or_else(|| {
            crate::config::resource_name(&format!(
                "s-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..12]
            ))
        });
        let name = self.sprite_name(&asked)?;
        // One the node left under this name (a run it lost on a restart) is
        // over: the name is this run's now.
        self.0.api.delete(&name).await.map_err(failed)?;
        match self.make(spec, &name).await {
            Ok(made) => {
                self.0.made.lock().unwrap().insert(name.clone(), made);
                self.metered(spec, &asked, &name);
                Ok(Handle(name))
            }
            Err(error) => {
                if let Err(gone) = self.0.api.delete(&name).await {
                    tracing::warn!(sprite = %name, error = %gone, "could not remove a sprite whose start failed");
                }
                Err(error)
            }
        }
    }

    async fn connect(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        within: Duration,
    ) -> Result<SandboxConn, ProviderError> {
        if self.own().dials_in() {
            return self.connect_in(handle, server, within).await;
        }
        let listener = self.listener().await?;
        if server.pin() != listener.pin() {
            return Err(failed(
                "the node's sprite listener holds another identity than this run's",
            ));
        }
        let (run, arrival, uid) = {
            let mut made = self.0.made.lock().unwrap();
            let entry = made
                .get_mut(&handle.0)
                .ok_or_else(|| ProviderError::NotFound(handle.0.clone()))?;
            (entry.run.clone(), entry.arrival.take(), entry.uid)
        };
        let arrival =
            arrival.ok_or_else(|| failed(format!("{} has connected already", handle.0)))?;
        match tokio::time::timeout(within, arrival).await {
            Ok(Ok(conn)) => {
                let info = conn.info();
                if info.uid != Some(uid) {
                    listener.forget(&run);
                    return Err(failed(format!(
                        "sprite {}'s supervisor runs as {}, not the image's user (uid {uid})",
                        handle.0,
                        info.uid
                            .map_or("a user it did not say".to_string(), |u| format!("uid {u}"))
                    )));
                }
                Ok(conn)
            }
            Ok(Err(_)) | Err(_) => {
                listener.forget(&run);
                let dial = Reach::of(&self.0.cfg, self.own())
                    .map(|reach| match reach {
                        Reach::Addr { addr, .. } => addr.to_string(),
                        Reach::Relay { url, .. } => url,
                    })
                    .unwrap_or_default();
                Err(failed(format!(
                    "sprite {} did not connect to the node within {} s: it dials {dial}, which \
                     must reach this node's runtime.sprites.listen ({})",
                    handle.0,
                    within.as_secs(),
                    listener.local_addr()
                )))
            }
        }
    }

    /// Dialling in, the node connects in again, and its run's resume
    /// secret takes the sprite back; dialled, it listens again for the
    /// sprite's redial.
    async fn reattach(
        &self,
        handle: &Handle,
        server: &SandboxServer,
        conn: &SandboxConn,
    ) -> Result<(), ProviderError> {
        if self.own().dials_in() {
            let name = self.named(handle)?;
            let opener = self.opener_for(&name);
            server.keep_connecting_with(Arc::new(opener), conn);
            return Ok(());
        }
        let listener = self.listener().await?;
        if server.pin() != listener.pin() {
            return Err(failed(
                "the node's sprite listener holds another identity than this run's",
            ));
        }
        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<Status, ProviderError> {
        let name = self.named(handle)?;
        match self.0.api.get(&name).await.map_err(failed)? {
            Some(sprite) => Ok(status_of(&sprite)),
            None => Ok(Status::Lost),
        }
    }

    async fn evicted(&self, handle: &Handle) -> Option<String> {
        let name = self.named(handle).ok()?;
        let sprite = self.0.api.get(&name).await.ok()??;
        if sprite.spend_limit.as_ref().is_some_and(|s| s.reached) {
            return Some(format!(
                "Fly stopped sprite {name}: it reached its monthly spend limit"
            ));
        }
        let stopped = !matches!(sprite.status.as_str(), "running" | "starting");
        match sprite.stop_reason.and_then(|r| r.reason) {
            Some(reason) if stopped => Some(format!("Fly stopped sprite {name}: {reason}")),
            _ => None,
        }
    }

    async fn destroy(&self, handle: &Handle) -> Result<(), ProviderError> {
        let name = self.named(handle)?;
        if let Some(made) = self.0.made.lock().unwrap().remove(&name) {
            if let Some(listener) = self.0.listener.get() {
                listener.forget(&made.run);
            }
        }
        let opener = self.0.openers.lock().unwrap().remove(&name);
        if let Some(opener) = opener {
            opener.close().await;
        }
        self.0.api.delete(&name).await.map_err(failed)?;
        self.unmetered(&name, "destroyed");
        Ok(())
    }

    async fn observe(&self, handle: &Handle) -> Result<Observed, ProviderError> {
        let name = self.named(handle)?;
        let sprite = self
            .0
            .api
            .get(&name)
            .await
            .map_err(failed)?
            .ok_or_else(|| ProviderError::NotFound(name.clone()))?;
        let expected = self
            .0
            .made
            .lock()
            .unwrap()
            .get(&name)
            .map(|m| (Some(m.rules.clone()), m.image.clone()))
            // Dialling in, every sprite's policy is the one rule, whichever
            // process made it.
            .or_else(|| {
                self.own()
                    .dials_in()
                    .then(|| (Some(vec![PolicyRule::DenyAll]), None))
            });
        let policy = self.0.api.policy(&name).await.map_err(failed);
        let network = policy
            .as_ref()
            .map_err(|e| failed(e.to_string()))
            .map(|rules| {
                let open = rules.is_empty() || rules.iter().any(Result::is_err);
                Network {
                    destinations: match rules.as_slice() {
                        [] => vec!["anywhere: no network policy".into()],
                        [Ok(PolicyRule::DenyAll)] => Vec::new(),
                        rules => rules
                            .iter()
                            .map(|r| match r {
                                Ok(rule) => rule.to_string(),
                                Err(json) => json.to_string(),
                            })
                            .collect(),
                    },
                    dns: match open {
                        true => Dns::ProviderOpen,
                        false => Dns::None,
                    },
                }
            });
        let promised = DESCRIBED.capabilities_in(&self.0.cfg);
        let isolation = policy.map(|rules| {
            let held: Vec<PolicyRule> = rules.iter().filter_map(|r| r.clone().ok()).collect();
            let as_written = !rules.is_empty()
                && rules.iter().all(Result::is_ok)
                && expected
                    .as_ref()
                    .and_then(|(want, _)| want.as_ref())
                    .is_none_or(|want| same_rules(&held, want));
            Capabilities {
                // As written is no more than the configuration promises:
                // the hub's shared addresses are no route to the node alone.
                route: match as_written {
                    true => promised.route,
                    false => Route::Unverified,
                },
                dns: match as_written {
                    true => Dns::None,
                    false => Dns::ProviderOpen,
                },
                ..promised
            }
        });
        let image = sprite
            .config
            .as_ref()
            .and_then(|c| c["image_url"].as_str())
            .map(str::to_string)
            .or_else(|| expected.and_then(|(_, image)| image));
        let image = match image {
            Some(image) if image.contains("@sha256:") => Ok(ImageIdentity::Exact { digest: image }),
            Some(image) => Err(failed(format!(
                "sprite {name} runs {image}, which names no digest"
            ))),
            None if self.own().image_for(&self.0.cfg).is_none() => Ok(ImageIdentity::Provider {
                image: table::SPRITES_IMAGE.into(),
            }),
            None => Err(failed(format!(
                "sprite {name} runs Sprites' own image, not one the node named"
            ))),
        };
        Ok(Observed {
            isolation,
            network,
            image,
        })
    }

    async fn capacity(&self) -> Result<Capacity, ProviderError> {
        let listed_ms = crate::store::now_ms();
        let listed = self.list_own().await?;
        self.settle_meter(&listed, listed_ms);
        let running = listed.iter().filter(|s| s.status != "deleting").count() as u32;
        Ok(Capacity {
            running,
            limit: self.0.cfg.live().runtime.common_of("sprites").max_sessions,
        })
    }

    async fn reclaim(&self, names: &[String]) {
        for name in names {
            if let Err(error) = self.destroy(&Handle(name.clone())).await {
                tracing::warn!(%name, %error, "could not remove a leftover sprite");
            }
        }
    }

    /// Nothing to set up on this machine: what the runtime needs (a token,
    /// a way back to the node) its check reads. What it does is pin the
    /// stock base, by its linux/amd64 digest, where no other runtime of the
    /// node has: the node holds every runtime's sessions until the base is
    /// pinned, and a node whose only runtime is this one would otherwise
    /// never be. Where every sprite runs Sprites' own image the base is
    /// only what the node keys its sessions on, so it is pinned as
    /// configured, without asking its registry for an image no sprite runs.
    async fn converge(&self, _cfg: &Config, _rebuild: bool) -> Result<bool, BoundaryError> {
        if self.own().dials_in() {
            // What every sprite is given: fetched and checked now, and packed
            // meanwhile, so the first sprite need not wait for it and the
            // node's checks do not.
            self.given()
                .await
                .map_err(|e| BoundaryError::Other(e.to_string()))?;
            let packing = self.clone();
            tokio::spawn(async move {
                if let Err(error) = packing.packed().await {
                    tracing::warn!(%error, "could not pack the harness bundle for sprites");
                }
            });
        }
        if crate::sandbox_images::active_base().is_some() {
            return Ok(false);
        }
        let configured = self.0.cfg.sandbox.base_image_ref();
        if self.own().image_for(&self.0.cfg).is_none() {
            tracing::info!(
                image = %configured,
                "sprites run Sprites' own image; the sandbox base is pinned as configured"
            );
            crate::sandbox_images::pin(&configured, &configured);
            return Ok(true);
        }
        let registry = crate::boundary::registry::Registry::new(None);
        let pinned = crate::sandbox_images::resolve_base(&registry, &configured, bootstrap::ARCH)
            .await
            .map_err(|error| {
                BoundaryError::Other(format!("pin the sandbox base {configured}: {error}"))
            })?
            .ok_or_else(|| {
                BoundaryError::Other(format!(
                    "the sandbox base {configured} is only in a local image store, which no \
                     sprite pulls from: set [sandbox] base_image to an image in a registry, or \
                     runtime.sprites.image = \"sprites\""
                ))
            })?;
        tracing::info!(image = %pinned, "pinned the sandbox base for linux/amd64");
        crate::sandbox_images::pin(&configured, &pinned);
        Ok(true)
    }

    /// Dialling in, the node's own linux/amd64 bundle is what every sprite
    /// is given; dialled, a sprite fetches its own.
    fn definitions(&self, cfg: &Config) -> Option<String> {
        self.own()
            .dials_in()
            .then(|| crate::boundary::release_definitions(cfg))
    }

    async fn check(&self, cfg: &Config, deep: bool) -> BoundaryReport {
        checks::check_all(self, cfg, deep).await
    }

    fn harness_host(&self) -> String {
        GATEWAY_HOST.into()
    }

    fn checked_by_serving_node(&self) -> Option<String> {
        let own = self.own();
        (!own.dials_in() && own.relay).then(|| {
            "runtime.sprites.relay: sprites dial this node through its hub relay stream \
             ([mesh.sandbox_relay]), which only the serving node (`tracon serve`) holds"
                .to_string()
        })
    }

    /// Dialling in, the probe connects in as the node would, with the
    /// bundle it is given; a sprite that dials can reach only the serving
    /// node.
    fn probe_refused(&self) -> Option<String> {
        (!self.own().dials_in()).then(|| {
            "with dial = \"out\" a sprite fetches this release's harness bundle itself and \
             dials the serving node (runtime.sprites.listen, or its hub relay stream), which a \
             probe cannot stand in for: `tracon check-boundary --deep` asks the running node \
             to check Sprites, starting a probe sprite and removing it"
                .to_string()
        })
    }

    fn own_image(&self) -> Option<(String, &'static str)> {
        self.own()
            .image_for(&self.0.cfg)
            .is_none()
            .then(|| (table::SPRITES_IMAGE.to_string(), SPRITES_IMAGE_SOURCE))
    }

    /// As Apple's: the grant's proxy is the sprite's egress tunnel, which
    /// leads to the node's own egress listener.
    fn egress_server(&self) -> Result<String, BoundaryError> {
        if self.0.cfg.gateway.qa_proxy_port == 0 {
            return Err(BoundaryError::Other(
                "per-client egress is not configured (gateway.qa_proxy_port)".into(),
            ));
        }
        Ok(format!(
            "http://{GATEWAY_HOST}:{}",
            self.0.cfg.gateway.qa_proxy_port
        ))
    }

    fn tunnels(&self) -> Vec<crate::runner::tunnels::TunnelSpec> {
        crate::runner::tunnels::gateway_tunnels(&self.0.cfg)
    }

    /// Every volume a run names is the node's, sent in over the files
    /// channel; none is the shared harness state's.
    fn files(&self) -> FilesStore {
        FilesStore::for_node()
            .withholding(crate::session::materialize::harness_state_volume())
            .keeping_every_volume()
    }

    fn leftovers(&self) -> Option<&dyn super::Leftovers> {
        Some(self)
    }

    fn put_away(&self) -> Option<&dyn PutAway> {
        Some(self)
    }

    /// A sprite starts in about half a minute, and fetches its bundle, or
    /// is written the node's (a few hundred megabytes up from this
    /// machine).
    fn start_allowance(&self) -> Duration {
        match self.own().dials_in() {
            true => Duration::from_secs(300),
            false => Duration::from_secs(120),
        }
    }
}

#[async_trait]
impl PutAway for SpritesDriver {
    fn keeps(&self) -> Kept {
        Kept::Everything {
            frees: Frees::CpuAndMemory,
        }
    }

    /// Suspend: memory and disk kept. A sprite Fly stopped without keeping
    /// its memory is not put away, and the session releases it. Connecting
    /// in, nothing is opened to it from now until it is brought back (an
    /// exec would start it), and the session carrying its connection is
    /// ended first.
    async fn put_away(&self, handle: &Handle) -> Result<(), ProviderError> {
        let name = self.named(handle)?;
        let opener = self.0.openers.lock().unwrap().get(&name).cloned();
        if let Some(opener) = &opener {
            opener.suspend().await;
        }
        let stopped = self.0.api.suspend(&name).await.map_err(failed)?;
        match (stopped.mode.as_deref(), stopped.reason.as_deref()) {
            (Some("suspend"), None) => Ok(()),
            (mode, reason) => Err(failed(format!(
                "sprite {name} stopped without keeping its memory (mode {}, reason {})",
                mode.unwrap_or("none"),
                reason.unwrap_or("none given")
            ))),
        }
    }

    async fn bring_back(&self, handle: &Handle) -> Result<(), ProviderError> {
        let name = self.named(handle)?;
        if !self.own().dials_in() {
            // Its supervisor redials as soon as it runs again.
            self.listener().await?;
        }
        self.0.api.start(&name).await.map_err(failed)?;
        // Opens go ahead again; the run's hold, let go next, starts one at
        // once.
        let opener = self.0.openers.lock().unwrap().get(&name).cloned();
        if let Some(opener) = opener {
            opener.resume();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// This node's sprites, which outlive a node that lost track of them: each
/// is an open session's where its container name gives the sprite's name.
#[async_trait]
impl super::Leftovers for SpritesDriver {
    async fn held(
        &self,
        open: &std::collections::HashSet<String>,
        closed: &std::collections::HashSet<String>,
    ) -> Result<Vec<super::HeldSandbox>, String> {
        let listed = self.list_own().await.map_err(|e| e.to_string())?;
        let by_sprite =
            |containers: &std::collections::HashSet<String>| -> HashMap<String, String> {
                containers
                    .iter()
                    .filter_map(|container| {
                        Some((self.sprite_name(container).ok()?, container.clone()))
                    })
                    .collect()
            };
        let (open, closed) = (by_sprite(open), by_sprite(closed));
        Ok(listed
            .into_iter()
            .filter(|sprite| sprite.status != "deleting")
            .map(|sprite| super::HeldSandbox {
                for_session: open.get(&sprite.name).cloned(),
                closed_session: match open.contains_key(&sprite.name) {
                    true => None,
                    false => closed.get(&sprite.name).cloned(),
                },
                created_ms: sprite.created_at_ms,
                name: sprite.name,
            })
            .collect())
    }

    async fn remove(&self, name: &str) -> Result<(), String> {
        Driver::destroy(self, &Handle(name.to_string()))
            .await
            .map_err(|e| e.to_string())
    }
}
