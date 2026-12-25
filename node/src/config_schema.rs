//! What each `node.toml` key is, for the one path that edits the file
//! (`config::edit`): whether a change applies to the running node or waits
//! for a restart, whether writing it is an administrative act, whether it
//! names an executable the node runs or a host path it reads or writes, and
//! whether its value is a secret the audit log and any reader must not see.
//!
//! One line per key, written as the file spells it: tables by their dotted
//! path, a map's entries as `*`, an array of tables' fields under the array's
//! own name (`repo.path`, not `repo[0].path`). The test below walks the
//! `Config` structs themselves and fails on a key missing here, or on an
//! entry no struct has, so a new setting cannot arrive without saying what
//! it is.

use serde::Serialize;

/// When a change to a key takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Apply {
    /// The running node picks it up where it next reads it: the next
    /// session, turn, check, publication or push (`Config::live`).
    Live,
    /// The running node holds what it loaded; a restart applies it.
    Restart,
}

/// What a path-valued key names, which decides the rules
/// `config::path_guard` holds it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// A program the node runs on its host: an absolute path or a bare name
    /// found on the node's `PATH`, called exactly what its key runs. Its file
    /// and every directory above it (and above any link on the way) must be
    /// out of an agent's reach and owned and writable by nobody but root
    /// and, inside a package manager's prefix, the node's own user. Checked
    /// again just before every spawn.
    Executable,
    /// A file whose content the node reads as a credential and sends on.
    /// Only inside a directory set aside for the node's secrets
    /// (`<config dir>/secrets`, `/etc/tracon`); never one of the node's own
    /// secrets or an operator's credential store, and writable by nobody but
    /// root and the node's own user.
    SecretFile,
    /// A directory of credential files the node reads; as `SecretFile`.
    SecretDir,
    /// A directory the node writes files into: only the node's own export
    /// area, or a directory an operator marked for it on the host. Never a
    /// system directory, the configuration or state directory, a worktree
    /// root or a package manager's prefix.
    WriteDir,
    /// A directory under which worktrees are made or accepted. Never `/`, a
    /// system directory or a package manager's prefix, and never the state
    /// or configuration directory or a directory holding either.
    Root,
    /// Where the state volume is mounted. Never `/` or a system directory;
    /// it holds the state and configuration directories by design, and
    /// everything under it counts as a place an agent can write.
    Mount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KeySpec {
    pub key: &'static str,
    pub apply: Apply,
    /// Writing it is an administrative act. Every key is, today: what the
    /// node runs, trusts and reaches is all decided here.
    pub admin: bool,
    /// It names an executable the node runs on its host, or arguments that
    /// decide what that executable runs, so a writer that could choose it
    /// could choose what the node executes.
    pub exec_path: bool,
    /// It names a file or directory on the host that the node reads or
    /// writes (a credential file, a certificate directory, an export
    /// target), so a writer that could choose it could choose what the node
    /// reads, sends on or overwrites. The value is a path, not a secret.
    pub fs_path: bool,
    /// Which rules `config::path_guard` holds the value to, for a key that
    /// is `exec_path` or `fs_path`.
    pub path: Option<PathKind>,
    /// Its value is never shown: the audit log records that it changed, not
    /// what to, and `GET /api/config` sends a placeholder in its place. It
    /// can be written, never read back.
    pub secret: bool,
    /// Changed at the node only, never by an edit from elsewhere: the state
    /// mount (which decides what the path guard counts as a place an agent
    /// can write, so no edit changes it at all, `config::path_guard`), the
    /// gateway's harness socket path and the images the node runs with its
    /// own sockets, which the guard does not check (`host_only_reason`).
    /// Shown, not offered for editing remotely.
    pub host_only: bool,
}

pub const fn restart(key: &'static str) -> KeySpec {
    KeySpec {
        key,
        apply: Apply::Restart,
        admin: true,
        exec_path: false,
        fs_path: false,
        path: None,
        secret: false,
        host_only: false,
    }
}

pub const fn live(key: &'static str) -> KeySpec {
    KeySpec {
        apply: Apply::Live,
        ..restart(key)
    }
}

impl KeySpec {
    pub const fn exec(self) -> Self {
        KeySpec {
            exec_path: true,
            path: Some(PathKind::Executable),
            ..self
        }
    }

    pub const fn path(self, kind: PathKind) -> Self {
        KeySpec {
            fs_path: true,
            path: Some(kind),
            ..self
        }
    }

    #[allow(dead_code)]
    pub const fn secret(self) -> Self {
        KeySpec {
            secret: true,
            ..self
        }
    }

    pub const fn host_only(self) -> Self {
        KeySpec {
            host_only: true,
            ..self
        }
    }
}

/// Every key `node.toml` may hold outside the runtimes' tables, which each
/// driver lists for its own (`runtimes::Table::keys`).
const SHARED: &[KeySpec] = &[
    restart("node_name"),
    // [harness]
    restart("harness.id"),
    restart("harness.tools"),
    restart("harness.subagents"),
    restart("harness.subagent_limits.depth"),
    restart("harness.subagent_limits.parallel"),
    restart("harness.subagent_limits.requests"),
    restart("harness.subagent_limits.park_secs"),
    restart("harness.version"),
    restart("harness.experimental"),
    // [boundary]
    restart("boundary.stop_timeout_secs"),
    restart("boundary.auto_reconcile"),
    restart("boundary.resource_prefix").host_only(),
    // [gateway]
    restart("gateway.allow_hosts"),
    restart("gateway.proxy_port"),
    restart("gateway.qa_proxy_port"),
    restart("gateway.forward_port"),
    restart("gateway.egress_port"),
    restart("gateway.harness_listen").host_only(),
    // [session]
    live("session.budget_tokens"),
    live("session.permission_timeout_secs"),
    live("session.approval_expiry_secs"),
    live("session.harness_api_timeout_secs"),
    live("session.default_channel"),
    live("session.claim_grace_secs"),
    live("session.suspend_published_after_secs"),
    live("session.unattended_idle_secs"),
    live("session.auth_wait_secs"),
    restart("session.worktree_root").path(PathKind::Root),
    // [publish]
    live("publish.gh").exec(),
    live("publish.glab").exec(),
    live("publish.git").exec(),
    live("publish.forge_timeout_secs"),
    live("publish.commits"),
    live("publish.style.conventional"),
    live("publish.style.types"),
    live("publish.style.imperative"),
    live("publish.style.max_subject"),
    live("publish.style.kebab_branch"),
    live("publish.style.no_ticket_keys"),
    live("publish.warn_direct"),
    // [github]
    live("github.dispatch.*"),
    // [mesh]
    restart("mesh.hub_url"),
    restart("mesh.heartbeat_secs"),
    restart("mesh.poll_secs"),
    restart("mesh.command_timeout_secs"),
    restart("mesh.stream_open_timeout_secs"),
    restart("mesh.stream_idle_secs"),
    restart("mesh.stream_max_body_bytes"),
    restart("mesh.stream_max_response_bytes"),
    restart("mesh.stream_max_concurrent"),
    restart("mesh.renew_credentials"),
    // [mesh.sandbox_relay]
    restart("mesh.sandbox_relay.enabled"),
    restart("mesh.sandbox_relay.target"),
    restart("mesh.sandbox_relay.max_streams"),
    restart("mesh.home"),
    restart("mesh.home_listen"),
    restart("mesh.home_headers.*"),
    restart("mesh.home_relay_domain"),
    restart("mesh.home_relay_listen"),
    restart("mesh.home_retain_days"),
    live("mesh.home_url"),
    // [[repo]]: replaced whole when saved (`Config::repos`).
    live("repo.path"),
    live("repo.image"),
    live("repo.dockerfile"),
    live("repo.context"),
    live("repo.build"),
    live("repo.checks"),
    live("repo.timeout_secs"),
    live("repo.prepare"),
    live("repo.egress"),
    live("repo.session_egress"),
    live("repo.prepare_credentials"),
    live("repo.commits"),
    live("repo.style.conventional"),
    live("repo.style.types"),
    live("repo.style.imperative"),
    live("repo.style.max_subject"),
    live("repo.style.kebab_branch"),
    live("repo.style.no_ticket_keys"),
    live("repo.warn_direct"),
    live("repo.service_volumes"),
    live("repo.also_read"),
    live("repo.needs_memory"),
    live("repo.memory"),
    live("repo.needs_cpu"),
    // [[service]]
    restart("service.name"),
    restart("service.command"),
    restart("service.port"),
    restart("service.ready"),
    restart("service.timeout_secs"),
    restart("service.bundle").host_only(),
    restart("service.run"),
    restart("service.env.*"),
    restart("service.restart"),
    // [[mcp_server]]
    live("mcp_server.name"),
    live("mcp_server.url"),
    live("mcp_server.command").exec(),
    live("mcp_server.args"),
    live("mcp_server.idle_timeout_secs"),
    live("mcp_server.channels"),
    live("mcp_server.credential"),
    live("mcp_server.header"),
    live("mcp_server.allow"),
    live("mcp_server.ask"),
    live("mcp_server.deny"),
    live("mcp_server.timeout_secs"),
    live("mcp_server.remote"),
    // [[provider_cli]]
    live("provider_cli.name"),
    live("provider_cli.binary").exec(),
    live("provider_cli.credential"),
    live("provider_cli.channels"),
    live("provider_cli.allow"),
    live("provider_cli.timeout_secs"),
    live("provider_cli.args"),
    live("provider_cli.credential_files.*"),
    live("provider_cli.output_max_bytes"),
    live("provider_cli.deny_args"),
    // [plugins], [[plugin]]
    live("plugins.owners").host_only(),
    live("plugin.name"),
    live("plugin.idle_timeout_secs"),
    live("plugin.timeout_secs"),
    live("plugin.allow"),
    live("plugin.ask"),
    live("plugin.deny"),
    live("plugin.require_preview"),
    live("plugin.channels"),
    // [providers.<name>]
    restart("providers.*.credential"),
    restart("providers.*.upstream"),
    restart("providers.*.shape"),
    restart("providers.*.login"),
    live("providers.*.price.input_per_mtok"),
    live("providers.*.price.output_per_mtok"),
    // The declared models are read as they are when the probe runs and when
    // a session is wired, so a save re-probes and the pickers follow.
    live("providers.*.models.id"),
    live("providers.*.models.name"),
    live("providers.*.models.context"),
    live("providers.*.models.parallel_tools"),
    live("providers.*.models.reasoning_effort"),
    live("providers.*.models.hidden"),
    live("providers.*.models.min_similarity"),
    live("providers.*.models.embed_context_tokens"),
    live("providers.*.discover"),
    // [memory]
    live("memory.promote_at"),
    // [supervision]
    live("supervision.timeout_secs"),
    live("supervision.dependency_inputs.*"),
    live("supervision.max_snapshot_bytes"),
    // [review]
    live("review.max_diff_lines"),
    live("review.max_files"),
    live("review.generated_details"),
    // [notify]
    live("notify.contact"),
    // [embed]
    restart("embed.enabled"),
    restart("embed.base_url"),
    restart("embed.model"),
    restart("embed.dim"),
    restart("embed.api_key_file").path(PathKind::SecretFile),
    restart("embed.provider"),
    restart("embed.batch"),
    restart("embed.timeout_secs"),
    restart("embed.min_similarity"),
    restart("embed.context_tokens"),
    // [external]
    restart("external.enabled"),
    restart("external.idle_timeout_secs"),
    restart("external.repo_roots").path(PathKind::Root),
    restart("external.check_run"),
    restart("external.check_submissions"),
    // [remote], [[remote.gateway]]
    restart("remote.enabled"),
    restart("remote.listen"),
    restart("remote.gateway.name"),
    restart("remote.gateway.issuer"),
    restart("remote.gateway.audience"),
    restart("remote.gateway.public_key").path(PathKind::SecretFile),
    restart("remote.gateway.channels"),
    restart("remote.gateway.subjects"),
    restart("remote.gateway.max_ttl_secs"),
    // [docs]
    live("docs.export_dir").path(PathKind::WriteDir),
    live("docs.export_channel"),
    live("docs.export_every_secs"),
    restart("docs.preview_listen"),
    restart("docs.preview_url"),
    // [gc]
    live("gc.every_secs"),
    live("gc.archive_ended_after_secs"),
    live("gc.caches"),
    live("gc.builder"),
    // [[docs.kind]]
    live("docs.kind.prefix"),
    live("docs.kind.label"),
    live("docs.kind.description"),
    live("docs.kind.working_note"),
    // [metrics]
    restart("metrics.listen"),
    // [sandbox]
    restart("sandbox.bundle").host_only(),
    restart("sandbox.base_image").host_only(),
    restart("sandbox.release_url").host_only(),
    restart("sandbox.resume_within_secs"),
    live("sandbox.paused_secs"),
    live("sandbox.paused_min_secs"),
    live("sandbox.harness_memory"),
    live("sandbox.approved_images"),
    live("sandbox.build"),
    live("sandbox.egress"),
    // [work]
    live("work.default_priority"),
    // [[work.priority]]
    live("work.priority.name"),
    live("work.priority.value"),
    // [upstreams]
    live("upstreams.preparation"),
    // [[upstreams.host]]
    live("upstreams.host.host"),
    live("upstreams.host.credential"),
    live("upstreams.host.attach"),
    live("upstreams.host.header"),
    live("upstreams.host.value"),
    live("upstreams.host.username"),
    live("upstreams.host.password"),
    live("upstreams.host.sessions"),
    // [spend]: read where a session is placed, and before each search.
    live("spend.infra_usd_per_day"),
    // [search]: read as each session lists its tools and on each search.
    live("search.provider"),
    live("search.credential"),
    live("search.endpoint"),
    live("search.max_results"),
    live("search.timeout_secs"),
    live("search.usd_per_search"),
    // [placement]: read where a session is placed.
    live("placement.order"),
    live("placement.channel.*.order"),
    live("placement.channel.*.require.tier"),
    live("placement.channel.*.require.route"),
    live("placement.channel.*.require.dns"),
    live("placement.channel.*.require.privilege"),
    live("placement.channel.*.require.runtime_socket"),
    live("placement.channel.*.require.image_identity"),
    live("placement.channel.*.require.memory"),
    // [[placement.repo]]
    live("placement.repo.path"),
    live("placement.repo.order"),
    live("placement.repo.require.tier"),
    live("placement.repo.require.route"),
    live("placement.repo.require.dns"),
    live("placement.repo.require.privilege"),
    live("placement.repo.require.runtime_socket"),
    live("placement.repo.require.image_identity"),
    live("placement.repo.require.memory"),
    // [auth]
    restart("auth.public_origin"),
    restart("auth.trusted_proxies"),
];

/// Every key `node.toml` may hold: those outside the runtimes' tables, and
/// each driver's table's, with the `driver` every table may name.
pub static KEYS: std::sync::LazyLock<Vec<KeySpec>> = std::sync::LazyLock::new(|| {
    let mut runtimes = Vec::new();
    for def in crate::driver::registry::DRIVERS {
        let driver: &'static str =
            Box::leak(format!("runtime.{}.driver", def.name).into_boxed_str());
        runtimes.push(restart(driver));
        runtimes.extend_from_slice(def.table.keys);
    }
    // Where `[runtime]` sits in the reference, so a form lists it there.
    let at = SHARED
        .iter()
        .rposition(|spec| spec.key.starts_with("mesh."))
        .map_or(SHARED.len(), |last| last + 1);
    let mut keys = SHARED[..at].to_vec();
    keys.extend(runtimes);
    keys.extend_from_slice(&SHARED[at..]);
    keys
});

/// What is assumed of a key the schema does not know: one the node ignores
/// (a typo, a retired section). It is held to the strictest answer, so its
/// value stays out of the audit log.
const UNKNOWN: KeySpec = KeySpec {
    key: "",
    apply: Apply::Restart,
    admin: true,
    exec_path: false,
    fs_path: false,
    path: None,
    secret: true,
    host_only: false,
};

fn matches(pattern: &str, key: &[&str]) -> bool {
    let mut parts = pattern.split('.');
    key.iter()
        .all(|segment| parts.next().is_some_and(|p| p == "*" || p == *segment))
}

/// The entry for one key, given as its table segments with any array index
/// left out (`["repo", "egress"]`).
///
/// A key that is a whole table (`providers.openrouter`, added or removed in
/// one piece) answers for everything under it: live only if all of it is,
/// a secret or an executable if any of it is.
pub fn lookup(key: &[&str]) -> KeySpec {
    let depth = key.len();
    if let Some(spec) = KEYS
        .iter()
        .find(|spec| spec.key.split('.').count() == depth && matches(spec.key, key))
    {
        return *spec;
    }
    let under: Vec<&KeySpec> = KEYS
        .iter()
        .filter(|spec| spec.key.split('.').count() > depth && matches(spec.key, key))
        .collect();
    if under.is_empty() {
        return UNKNOWN;
    }
    KeySpec {
        key: "",
        apply: match under.iter().all(|spec| spec.apply == Apply::Live) {
            true => Apply::Live,
            false => Apply::Restart,
        },
        admin: under.iter().any(|spec| spec.admin),
        exec_path: under.iter().any(|spec| spec.exec_path),
        fs_path: under.iter().any(|spec| spec.fs_path),
        path: None,
        secret: under.iter().any(|spec| spec.secret),
        host_only: under.iter().any(|spec| spec.host_only),
    }
}

/// Whether `key` (table segments, any index left out) is one the node reads,
/// or a table holding some: what an edit may set. A key nobody reads is
/// only ever removed.
pub fn known(key: &[&str]) -> bool {
    !key.is_empty()
        && KEYS
            .iter()
            .any(|spec| spec.key.split('.').count() >= key.len() && matches(spec.key, key))
}

/// Why the state mount is not changed by an edit at all, in words for the
/// operator: the path guard refuses it everywhere.
pub const HOST_ONLY_REASON: &str =
    "decides where agents can write, so it is changed in node.toml on the host, not by an edit";

/// Why a host-only key is not edited from elsewhere, in words for the
/// operator. `key` is the schema's spelling (`KeySpec::key`).
pub fn host_only_reason(key: &str) -> &'static str {
    if let Some(spec) = driver_host_only(key) {
        return spec.reason;
    }
    match key {
        "plugins.owners" => {
            "decides whose releases the node may install and run as plugins, so it is changed at the node, not from elsewhere"
        }
        "sandbox.release_url" => {
            "is where the node downloads the binaries every sandbox runs, so it is changed at the node, not from elsewhere"
        }
        "service.bundle" => {
            "is a directory of binaries mounted into every sandbox (or `release`, the browser bundle the node fetches for its release), which Podman relabels for containers when it mounts it, so it is changed at the node, not from elsewhere"
        }
        "sandbox.bundle" => {
            "is the directory whose binaries every sandbox runs, which Podman relabels for containers when it mounts it, so it is changed at the node, not from elsewhere"
        }
        "boundary.resource_prefix" => {
            "names every volume this node mounts, the shared harness state among them, so a node set to another's would run on that node's state; it is changed at the node, not from elsewhere"
        }
        "gateway.harness_listen" => {
            "is the harness socket's path, whose directory the node creates and every sandbox's tunnel leads to, so it is changed at the node, not from elsewhere"
        }
        _ => {
            "is an image the node runs with its own sockets and credentials, which the path guard does not check, so it is changed at the node, not from elsewhere"
        }
    }
}

/// Whether a host-only key may still be changed by an edit made at the
/// node. The state mount may not: the path guard refuses any edit of it.
pub fn editable_at_node(key: &str) -> bool {
    driver_host_only(key).is_none_or(|spec| spec.at_node)
}

/// A driver's word on its host-only key `key`.
fn driver_host_only(key: &str) -> Option<&'static crate::config::runtimes::HostOnly> {
    crate::driver::registry::DRIVERS
        .iter()
        .flat_map(|def| def.table.host_only)
        .find(|spec| spec.key == key)
}

/// What kind of value a key holds, as the `Config` structs read it: what a
/// form needs to offer the right control for a key, and nothing a reader of
/// the file could not see in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Shape {
    /// `bool`, `integer`, `float`, `string`, `list`, `enum`, `map`,
    /// `table`, or `any` for a value read in its own way (an address that
    /// is either a socket or a path).
    pub kind: &'static str,
    /// For a `list`, what each element is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<&'static str>,
    /// For an `enum`, the values it takes, as the file spells them.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub choices: &'static [&'static str],
    /// The key may be left out with a meaning of its own (none, or "work
    /// it out"), rather than standing for a default value.
    pub optional: bool,
}

/// The shape of a key, or of a table or an array of tables holding some, by
/// its schema spelling (`KeySpec::key`, `repo`, `providers.*.models`). Traced once
/// from the `Config` structs' own `Deserialize`, so it cannot drift from
/// what the node reads.
pub fn shape(key: &str) -> Option<&'static Shape> {
    static SHAPES: std::sync::OnceLock<std::collections::BTreeMap<String, Shape>> =
        std::sync::OnceLock::new();
    SHAPES
        .get_or_init(|| traced().map(|traced| traced.shapes).unwrap_or_default())
        .get(key)
}

pub use trace::{walk, Traced};

/// What the `Config` structs read, with each runtime's table traced from its
/// driver's own type and the common keys it honours, in place of the
/// `[runtime]` map the structs hold them in.
fn traced() -> Result<Traced, String> {
    use crate::config::runtimes::{honours, Common};
    let table = || Shape {
        kind: "table",
        ..Shape::default()
    };
    let mut all = walk::<crate::config::Config>()?;
    all.keys.retain(|key| !key.starts_with("runtime."));
    all.shapes.retain(|key, _| !key.starts_with("runtime."));
    all.shapes.insert("runtime".into(), table());
    let common = walk::<Common>()?;
    for def in crate::driver::registry::DRIVERS {
        let name = format!("runtime.{}", def.name);
        all.shapes.insert(name.clone(), table());
        let own = (def.table.shapes)()?;
        let honoured = |key: &String| honours(def, key.split('.').next().unwrap_or(key));
        let keys = common
            .keys
            .iter()
            .filter(|key| honoured(key))
            .chain(&own.keys);
        all.keys.extend(keys.map(|key| format!("{name}.{key}")));
        let shapes = common
            .shapes
            .iter()
            .filter(|(key, _)| honoured(key))
            .chain(&own.shapes);
        all.shapes
            .extend(shapes.map(|(key, shape)| (format!("{name}.{key}"), shape.clone())));
    }
    Ok(all)
}

/// The array of tables a key is a field of, if it is one (`service` for
/// `service.port`, `providers.*.models` for `providers.*.models.id`): an
/// entry of it is added, removed or moved whole, and its fields are written
/// as `service[2].port`.
pub fn array_of(key: &str) -> Option<String> {
    let segs: Vec<&str> = key.split('.').collect();
    (1..segs.len())
        .rev()
        .map(|n| segs[..n].join("."))
        .find(|prefix| shape(prefix).is_some_and(|s| s.kind == "list" && s.item == Some("table")))
}

/// Records the key paths a type reads, and what each one holds, by
/// deserializing it from a deserializer that offers every field it asks for.
mod trace {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use serde::de::{self, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};

    use super::Shape;

    #[derive(Default)]
    struct Seen {
        keys: BTreeSet<String>,
        tables: BTreeSet<String>,
        shapes: BTreeMap<String, Shape>,
    }

    pub struct Traced {
        /// The leaf keys: every field path, less those that are themselves
        /// tables. A map's entries are `*`; an array's elements share the
        /// array's path.
        pub keys: BTreeSet<String>,
        /// What each key holds, tables and arrays of tables among them.
        pub shapes: BTreeMap<String, Shape>,
    }

    pub fn walk<T: de::DeserializeOwned>() -> Result<Traced, String> {
        let seen = RefCell::new(Seen::default());
        T::deserialize(Tracer {
            path: String::new(),
            seen: &seen,
            element: false,
        })
        .map_err(|e| e.to_string())?;
        let seen = seen.into_inner();
        let keys: BTreeSet<String> = seen.keys.difference(&seen.tables).cloned().collect();
        Ok(Traced {
            keys,
            shapes: seen.shapes,
        })
    }

    #[derive(Debug)]
    struct Error(String);

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl std::error::Error for Error {}
    impl de::Error for Error {
        fn custom<T: std::fmt::Display>(msg: T) -> Self {
            Error(msg.to_string())
        }
    }

    struct Tracer<'a> {
        path: String,
        seen: &'a RefCell<Seen>,
        /// An element of the sequence at `path`, whose kind is the list's
        /// `item` rather than the key's own.
        element: bool,
    }

    impl Tracer<'_> {
        fn note(&self, kind: &'static str, choices: &'static [&'static str]) {
            let mut seen = self.seen.borrow_mut();
            let shape = seen.shapes.entry(self.path.clone()).or_default();
            if self.element {
                shape.item.get_or_insert(kind);
            } else if shape.kind.is_empty() {
                shape.kind = kind;
                shape.choices = choices;
            }
        }
    }

    /// A string every string-shaped field accepts: a socket address
    /// parses from it, and a path or a name takes it as it is.
    const TEXT: &str = "127.0.0.1:1";

    impl<'de> de::Deserializer<'de> for Tracer<'_> {
        type Error = Error;

        fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("any", &[]);
            v.visit_str(TEXT)
        }
        fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("bool", &[]);
            v.visit_bool(false)
        }
        fn deserialize_i8<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_i64(0)
        }
        fn deserialize_i16<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_i64(0)
        }
        fn deserialize_i32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_i64(0)
        }
        fn deserialize_i64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_i64(0)
        }
        fn deserialize_u8<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_u64(0)
        }
        fn deserialize_u16<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_u64(0)
        }
        fn deserialize_u32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_u64(0)
        }
        fn deserialize_u64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("integer", &[]);
            v.visit_u64(0)
        }
        fn deserialize_f32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("float", &[]);
            v.visit_f64(0.0)
        }
        fn deserialize_f64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("float", &[]);
            v.visit_f64(0.0)
        }
        fn deserialize_char<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("string", &[]);
            v.visit_char('x')
        }
        fn deserialize_str<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("string", &[]);
            v.visit_str(TEXT)
        }
        fn deserialize_string<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("string", &[]);
            v.visit_str(TEXT)
        }
        fn deserialize_bytes<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("string", &[]);
            v.visit_bytes(b"")
        }
        fn deserialize_byte_buf<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("string", &[]);
            v.visit_bytes(b"")
        }
        fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            if !self.element {
                let mut seen = self.seen.borrow_mut();
                seen.shapes.entry(self.path.clone()).or_default().optional = true;
            }
            v.visit_some(self)
        }
        fn deserialize_unit<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            v.visit_unit()
        }
        fn deserialize_unit_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            v: V,
        ) -> Result<V::Value, Error> {
            v.visit_unit()
        }
        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            v: V,
        ) -> Result<V::Value, Error> {
            v.visit_newtype_struct(self)
        }
        fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("list", &[]);
            v.visit_seq(One(Some(self.into_element())))
        }
        fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, v: V) -> Result<V::Value, Error> {
            self.note("list", &[]);
            v.visit_seq(One(Some(self.into_element())))
        }
        fn deserialize_tuple_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            _: usize,
            v: V,
        ) -> Result<V::Value, Error> {
            self.note("list", &[]);
            v.visit_seq(One(Some(self.into_element())))
        }
        fn deserialize_map<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            self.note("map", &[]);
            self.seen.borrow_mut().tables.insert(self.path.clone());
            v.visit_map(Fields::new(self, &["*"]))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Error> {
            self.note("table", &[]);
            self.seen.borrow_mut().tables.insert(self.path.clone());
            v.visit_map(Fields::new(self, fields))
        }
        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _: &'static str,
            variants: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Error> {
            self.note("enum", variants);
            v.visit_enum(IntoDeserializer::<Error>::into_deserializer(variants[0]))
        }
        fn deserialize_identifier<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            v.visit_str(TEXT)
        }
        fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            v.visit_unit()
        }
    }

    impl<'a> Tracer<'a> {
        fn into_element(self) -> Tracer<'a> {
            Tracer {
                element: true,
                ..self
            }
        }
    }

    /// A sequence of one element, at the sequence's own path.
    struct One<'a>(Option<Tracer<'a>>);

    impl<'de> SeqAccess<'de> for One<'_> {
        type Error = Error;
        fn next_element_seed<T: DeserializeSeed<'de>>(
            &mut self,
            seed: T,
        ) -> Result<Option<T::Value>, Error> {
            self.0
                .take()
                .map(|tracer| seed.deserialize(tracer))
                .transpose()
        }
    }

    /// A table offering each of `fields`, and recording each one's path.
    struct Fields<'a> {
        path: String,
        seen: &'a RefCell<Seen>,
        fields: std::slice::Iter<'static, &'static str>,
        current: &'static str,
    }

    impl<'a> Fields<'a> {
        fn new(tracer: Tracer<'a>, fields: &'static [&'static str]) -> Self {
            Fields {
                path: tracer.path,
                seen: tracer.seen,
                fields: fields.iter(),
                current: "",
            }
        }

        fn child(&self) -> String {
            match self.path.is_empty() {
                true => self.current.to_string(),
                false => format!("{}.{}", self.path, self.current),
            }
        }
    }

    impl<'de> MapAccess<'de> for Fields<'_> {
        type Error = Error;
        fn next_key_seed<K: DeserializeSeed<'de>>(
            &mut self,
            seed: K,
        ) -> Result<Option<K::Value>, Error> {
            let Some(field) = self.fields.next() else {
                return Ok(None);
            };
            self.current = field;
            self.seen.borrow_mut().keys.insert(self.child());
            seed.deserialize(IntoDeserializer::<Error>::into_deserializer(*field))
                .map(Some)
        }
        fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
            seed.deserialize(Tracer {
                path: self.child(),
                seen: self.seen,
                element: false,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Every key the `Config` structs can read from the file has exactly one
    /// entry, and every entry is a key they read. The keys come from the
    /// structs' own `Deserialize`, not from a serialized value, so a field
    /// that is skipped when empty, an `Option` that is `None` by default, and
    /// the fields of an array or map entry nobody has written yet all count.
    #[test]
    fn every_config_key_has_a_schema_entry() {
        let traced = traced().unwrap().keys;
        let listed: BTreeSet<String> = KEYS.iter().map(|spec| spec.key.to_string()).collect();
        assert_eq!(
            listed.len(),
            KEYS.len(),
            "a key is listed twice in config_schema::KEYS"
        );
        let missing: Vec<_> = traced.difference(&listed).collect();
        let stale: Vec<_> = listed.difference(&traced).collect();
        assert!(
            missing.is_empty(),
            "node.toml keys with no entry in config_schema::KEYS (add one line each): {missing:?}"
        );
        assert!(
            stale.is_empty(),
            "config_schema::KEYS names keys no Config struct reads: {stale:?}"
        );
    }

    #[test]
    fn a_placement_memory_floor_applies_to_the_next_session_like_the_rest_of_require() {
        for require in [
            &["placement", "repo", "require"][..],
            &["placement", "channel", "acme", "require"][..],
        ] {
            for key in ["tier", "memory"] {
                let path: Vec<&str> = require.iter().copied().chain([key]).collect();
                assert_eq!(lookup(&path).apply, Apply::Live, "{path:?}");
            }
        }
        assert_eq!(
            lookup(&["placement", "repo", "require", "memory"]).key,
            "placement.repo.require.memory"
        );
        assert_eq!(
            lookup(&["placement", "channel", "acme", "require", "memory"]).key,
            "placement.channel.*.require.memory"
        );
    }

    #[test]
    fn a_key_is_found_through_its_table_and_entry() {
        assert_eq!(lookup(&["repo", "egress"]).apply, Apply::Live);
        assert_eq!(lookup(&["harness", "id"]).apply, Apply::Restart);
        assert!(lookup(&["publish", "gh"]).exec_path);
        assert!(!lookup(&["publish", "forge_timeout_secs"]).exec_path);
        let builder = |key: &str| lookup(&["runtime", "kubernetes", "builder", key]);
        assert!(builder("buildctl").exec_path);
        for key in ["tls_dir", "docker_config"] {
            let spec = builder(key);
            assert!(spec.fs_path && !spec.secret && !spec.exec_path, "{key}");
        }
        assert!(lookup(&["embed", "api_key_file"]).fs_path);
        assert_eq!(
            lookup(&["providers", "openrouter", "models", "id"]).key,
            "providers.*.models.id"
        );
        assert_eq!(
            lookup(&["github", "dispatch", "owner/name"]).key,
            "github.dispatch.*"
        );
        // A whole table answers for what is under it.
        assert_eq!(lookup(&["repo"]).apply, Apply::Live);
        assert_eq!(lookup(&["providers", "openrouter"]).apply, Apply::Restart);
        assert!(lookup(&["publish"]).exec_path);
        // A key nobody reads is kept out of the log.
        let unknown = lookup(&["qa", "browser"]);
        assert!(unknown.secret && unknown.admin);
        // So is one DigitalOcean's sandboxes read, now they are gone.
        let retired = lookup(&["digitalocean", "credential"]);
        assert!(retired.secret && retired.admin);
    }

    /// A key the path guard checks says so in both ways, and one that names
    /// a path says which rules hold it.
    #[test]
    fn every_path_key_says_which_rules_hold_it() {
        for spec in KEYS.iter() {
            match spec.path {
                Some(PathKind::Executable) => {
                    assert!(spec.exec_path && !spec.fs_path, "{}", spec.key)
                }
                Some(_) => assert!(spec.fs_path && !spec.exec_path, "{}", spec.key),
                None => assert!(!spec.exec_path && !spec.fs_path, "{}", spec.key),
            }
        }
    }

    #[test]
    fn the_state_mount_sockets_and_images_are_left_to_the_host() {
        let mut host_only: Vec<&str> = KEYS
            .iter()
            .filter(|spec| spec.host_only)
            .map(|spec| spec.key)
            .collect();
        host_only.sort_unstable();
        assert_eq!(
            host_only,
            [
                "boundary.resource_prefix",
                "gateway.harness_listen",
                "plugins.owners",
                "runtime.kubernetes.state_mount",
                "sandbox.base_image",
                "sandbox.bundle",
                "sandbox.release_url",
                "service.bundle",
            ]
        );
        assert!(lookup(&["runtime", "kubernetes"]).host_only);
        assert!(!lookup(&["runtime", "kubernetes", "namespace"]).host_only);
    }

    #[test]
    fn a_key_is_known_if_the_node_reads_it_or_a_table_holding_one() {
        for key in [
            &["publish", "gh"][..],
            &["publish"],
            &["repo"],
            &["repo", "egress"],
            &["providers", "anything", "models", "id"],
            &["providers", "anything"],
            &["github", "dispatch", "owner/name"],
            &["runtime", "podman", "driver"],
            &["runtime", "podman", "podman"],
            &["runtime", "apple"],
        ] {
            assert!(known(key), "{key:?}");
        }
        for key in [
            &[][..],
            &["qa"],
            &["digitalocean"],
            &["digitalocean", "region"],
            &["placement", "digitalocean"],
            &["placement", "repo", "forbid_digitalocean"],
            &["placement", "repo", "client"],
            &["placement", "channel", "acme", "client"],
            &["runtime", "kubernetes", "builder", "do_token_file"],
            &["runtime", "kind"],
            &["runtime", "kubernetes", "max_checks"],
            &["placement", "local_limit"],
            &["boundary", "podman"],
            &["publish", "ghh"],
            &["publish", "gh", "deeper"],
            &["repo", "mystery"],
        ] {
            assert!(!known(key), "{key:?}");
        }
    }

    /// Every key says what it holds, traced from the structs that read it.
    #[test]
    fn every_key_has_a_shape_a_form_can_offer() {
        for spec in KEYS.iter() {
            let shape = shape(spec.key).unwrap_or_else(|| panic!("{} has no shape", spec.key));
            assert!(!shape.kind.is_empty(), "{}", spec.key);
            if shape.kind == "list" {
                assert!(shape.item.is_some(), "{}", spec.key);
            }
        }
        let of = |key: &str| shape(key).unwrap().clone();
        assert_eq!(of("review.max_files").kind, "integer");
        assert!(!of("review.max_files").optional);
        assert_eq!(of("external.enabled").kind, "bool");
        assert_eq!(of("embed.min_similarity").kind, "float");
        assert_eq!(of("runtime.podman").kind, "table");
        assert_eq!(of("runtime.podman.max_sessions").kind, "integer");
        assert!(of("runtime.podman.max_sessions").optional);
        assert_eq!(of("runtime.kubernetes.driver").kind, "string");
        assert_eq!(of("runtime.kubernetes.builder.buildctl").kind, "string");
        assert_eq!(shape("runtime.kubernetes.max_checks"), None);
        let checks = of("repo.checks");
        assert_eq!(
            (checks.kind, checks.item, checks.optional),
            ("list", Some("string"), true)
        );
        assert_eq!(of("github.dispatch.*").item, Some("string"));
        assert_eq!(of("supervision.dependency_inputs.*").kind, "string");
        assert_eq!(of("providers.*.models.context").kind, "integer");
        assert!(of("mesh.hub_url").optional);
        assert_eq!(of("gateway.harness_listen").kind, "any");
        assert_eq!(array_of("service.port").as_deref(), Some("service"));
        assert_eq!(array_of("repo.style.types").as_deref(), Some("repo"));
        assert_eq!(
            array_of("providers.*.models.id").as_deref(),
            Some("providers.*.models")
        );
        assert_eq!(array_of("providers.*.upstream"), None);
        assert_eq!(array_of("session.budget_tokens"), None);
    }

    #[test]
    fn every_write_is_an_admin_action() {
        assert!(KEYS.iter().all(|spec| spec.admin));
    }
}
