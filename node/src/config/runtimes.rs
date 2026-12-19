//! `[runtime.<name>]`: the runtimes a node runs its sandboxes on.
//!
//! A runtime exists only where a table declares it. The table is named after
//! its driver (`[runtime.podman]`), and `driver = "podman"` may say so or be
//! left out. A handful of keys every runtime's table may hold are read here,
//! by code shared by every runtime ([`Common`]); everything else in the table
//! is its driver's, parsed and checked only by the driver
//! (`driver::registry::Def::table`). A node with no table runs no sandboxes:
//! it serves everything else, and its work goes to mesh peers.
//!
//! A node may declare several, one per driver. They are held in the order
//! the file declares them, which is the order a session tries them unless
//! `[placement] order` gives another (`provider::requirements`).

use std::any::Any;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config_schema::{KeySpec, PathKind};
use crate::driver::registry::{self, Def};

/// What a node with no runtime says of itself: in its boundary status, in
/// its log as it starts, and to a session it is asked to start.
pub const NO_RUNTIME: &str = "no runtime: this node runs no sandboxes";

/// The keys every runtime's table may hold, read by shared code: what
/// sizes and bounds its sandboxes. A driver says which it honours by listing
/// them among its keys ([`Table::keys`]); one it does not is ignored with a
/// line in the log.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Common {
    /// The driver the runtime runs on, which is also the table's name; left
    /// out, the name says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    /// The most sessions at once here; one more is full. Unset: no limit of
    /// the node's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_sessions: Option<u32>,
    /// The most check and preparation sandboxes at once on this machine; one
    /// more waits in the check line (`mcp::checking`). Unset: 2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_checks: Option<u32>,
    /// What each sandbox gets (`"4G"`, `limits::parse_size`); empty for the
    /// runtime's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub memory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    /// The bounds of a repository's own figure (`[[repo]] memory`): one
    /// below `min_memory` is raised to it, one above `max_memory` is refused
    /// at load. Empty: no bound.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_memory: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub max_memory: String,
}

/// The common keys, as the table spells them.
pub const COMMON_KEYS: [&str; 7] = [
    "driver",
    "max_sessions",
    "max_checks",
    "memory",
    "cpu",
    "min_memory",
    "max_memory",
];

impl Common {
    /// Which common keys the table sets, by name.
    fn set(&self) -> Vec<&'static str> {
        let mut set = Vec::new();
        let mut note = |key: &'static str, on: bool| {
            if on {
                set.push(key);
            }
        };
        note("max_sessions", self.max_sessions.is_some());
        note("max_checks", self.max_checks.is_some());
        note("memory", !self.memory.trim().is_empty());
        note("cpu", self.cpu.is_some());
        note("min_memory", !self.min_memory.trim().is_empty());
        note("max_memory", !self.max_memory.trim().is_empty());
        set
    }
}

/// The machine a node's own `node.toml` is read on, for a driver's
/// [`Table::host`] check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Host {
    pub mac: bool,
    /// The node runs as a pod (the cluster gave it a service host).
    pub pod: bool,
}

impl Host {
    pub fn here() -> Self {
        Self {
            mac: cfg!(target_os = "macos"),
            pod: std::env::var_os("KUBERNETES_SERVICE_HOST").is_some(),
        }
    }
}

/// What the host a `node.toml` is read for decides about it, beyond what
/// the file says: whether each declared runtime can run there. Only a
/// node's own load and its own edits apply this host's rules; another
/// node's file, read here to check an edit before it goes there, is that
/// node's to judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostRules {
    pub host: Option<Host>,
}

impl HostRules {
    /// No host's: what the file says, and nothing a host would add.
    pub const NEUTRAL: Self = Self { host: None };

    /// This host's, for this node's own `node.toml`.
    pub fn here() -> Self {
        Self {
            host: Some(Host::here()),
        }
    }

    pub fn of(host: Host) -> Self {
        Self { host: Some(host) }
    }
}

/// A driver's own part of its table, typed inside the driver's module.
pub trait Own: Any + Send + Sync + std::fmt::Debug {
    fn clone_own(&self) -> Box<dyn Own>;
    /// As the file would spell it.
    fn table(&self) -> toml::Table;
    fn any(&self) -> &dyn Any;
    fn any_mut(&mut self) -> &mut dyn Any;
}

impl<T> Own for T
where
    T: Any + Send + Sync + std::fmt::Debug + Clone + Serialize,
{
    fn clone_own(&self) -> Box<dyn Own> {
        Box::new(self.clone())
    }
    fn table(&self) -> toml::Table {
        toml::Table::try_from(self).unwrap_or_default()
    }
    fn any(&self) -> &dyn Any {
        self
    }
    fn any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// A driver's [`Table::parse`]: its own part of the table, as serde reads
/// it. Keys it does not read (the common ones among them) are left alone.
pub fn parse_own<T>(value: toml::Value) -> Result<Box<dyn Own>, String>
where
    T: Own + DeserializeOwned,
{
    T::deserialize(value)
        .map(|own| Box::new(own) as Box<dyn Own>)
        .map_err(|error| error.to_string())
}

/// A driver's [`Table::default`].
pub fn default_own<T: Own + Default>() -> Box<dyn Own> {
    Box::new(T::default())
}

/// A path-valued key a driver's table holds, with the rules the path guard
/// holds it to and, for a program, what it may be called.
#[derive(Debug, Clone, Copy)]
pub struct Guarded {
    pub key: &'static str,
    pub kind: PathKind,
    pub programs: &'static [&'static str],
    /// For a program, where it is looked for when `PATH` does not have it
    /// (a node launched from a desktop launcher inherits a minimal one).
    pub fallback: Option<fn() -> Vec<PathBuf>>,
}

/// A key changed at the node only (`KeySpec::host_only`), with why, and
/// whether even an edit made at the node may change it.
#[derive(Debug, Clone, Copy)]
pub struct HostOnly {
    pub key: &'static str,
    pub reason: &'static str,
    pub at_node: bool,
}

/// What a driver found in its table that the node no longer reads.
#[derive(Debug, Default)]
pub struct Retired {
    /// One line in the log each.
    pub ignored: Vec<String>,
    /// Why the table is refused, when a key asks for what is gone.
    pub refused: Option<String>,
}

/// A state volume's mount, by its key, and where a table puts it.
pub type Mount = (&'static str, fn(&Declared) -> PathBuf);

/// What shared config code needs of a driver's table. Every key is written
/// in full, as `node.toml` spells it (`runtime.podman.memory`).
pub struct Table {
    /// Every key the table holds, the common ones it honours among them
    /// (`driver` aside, which every table may hold).
    pub keys: &'static [KeySpec],
    /// The shapes of its own keys, traced from its own type
    /// (`config_schema::walk`), relative to the table.
    pub shapes: fn() -> Result<crate::config_schema::Traced, String>,
    /// Its own part of a table, as written.
    pub parse: fn(toml::Value) -> Result<Box<dyn Own>, String>,
    /// Its own part of a table that sets nothing.
    pub default: fn() -> Box<dyn Own>,
    /// Refuse what the runtime would not hold, and settle what the common
    /// keys decide in its own part, at load.
    pub settle: fn(&mut Declared) -> Result<(), String>,
    /// Whether a machine runs it: `Err` with why it cannot (a Mac cannot run
    /// Podman), `Ok(true)` where it is the machine's own (what `tracon
    /// setup` declares on a file that declares none).
    pub host: fn(&Host) -> Result<bool, String>,
    /// Its path-valued keys.
    pub guarded: &'static [Guarded],
    /// Each guarded key's value in a table, as the file holds it; an unset
    /// key is not listed.
    pub paths: fn(&Declared) -> Vec<(&'static str, String)>,
    /// Where the node's state volume is mounted, for a runtime whose
    /// sandboxes write it, by its key: everything under it is a place an
    /// agent can write, and no edit moves it.
    pub mount: Option<Mount>,
    /// Keys changed at the node only.
    pub host_only: &'static [HostOnly],
    /// The ports on this machine it listens on, by the key that sets each.
    pub ports: fn(&Declared) -> Vec<(&'static str, u16)>,
    /// What its table still sets that the node no longer reads.
    pub retired: fn(&toml::Table, &mut Retired),
    /// Move its keys' older spellings to the current ones in its table, as
    /// written, keeping comments (`limits::migrate`): each move as `(from,
    /// to)`, relative to the table.
    pub rename: fn(&mut toml_edit::Table) -> Vec<(String, String)>,
    /// What an edit that changed `changed` (dotted keys) is held to beyond
    /// what a load checks: a part the node only reports at start, which an
    /// edit should not write broken.
    pub edited: fn(&Declared, &[String]) -> Result<(), String>,
}

/// One runtime a `node.toml` declares.
pub struct Declared {
    /// The table's name.
    pub name: String,
    pub def: &'static Def,
    pub common: Common,
    own: Box<dyn Own>,
}

impl Clone for Declared {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            def: self.def,
            common: self.common.clone(),
            own: self.own.clone_own(),
        }
    }
}

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared")
            .field("name", &self.name)
            .field("driver", &self.def.name)
            .field("common", &self.common)
            .field("own", &self.own)
            .finish()
    }
}

impl Declared {
    /// The driver called `name`, with a table that sets nothing.
    fn empty(def: &'static Def) -> Self {
        Self {
            name: def.name.to_string(),
            def,
            common: Common::default(),
            own: (def.table.default)(),
        }
    }

    /// The driver's own part, when it is a `T`.
    pub fn own<T: 'static>(&self) -> Option<&T> {
        self.own.any().downcast_ref()
    }

    pub fn own_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.own.any_mut().downcast_mut()
    }

    /// The table's key `key` (`memory`), as the file spells it in full.
    pub fn key(&self, key: &str) -> String {
        format!("runtime.{}.{key}", self.name)
    }

    /// Whether its driver reads the common key `key`.
    pub fn honours(&self, key: &str) -> bool {
        honours(self.def, key)
    }

    /// The table as the file would spell it.
    fn table(&self) -> toml::Table {
        let mut table = toml::Table::try_from(&self.common).unwrap_or_default();
        table.extend(self.own.table());
        table
    }
}

/// Whether `def` reads the common key `key`.
pub fn honours(def: &Def, key: &str) -> bool {
    key == "driver" || {
        let full = format!("runtime.{}.{key}", def.name);
        def.table.keys.iter().any(|spec| spec.key == full)
    }
}

/// Every runtime a `node.toml` declares, in the order it declares them.
#[derive(Debug, Clone, Default)]
pub struct Runtimes {
    declared: Vec<Declared>,
}

impl Runtimes {
    /// The driver called `name`, declared with a table that sets nothing.
    /// Panics on a name no driver has: for callers that name one this build
    /// carries.
    pub fn of(name: &str) -> Self {
        let def = registry::find(name).unwrap_or_else(|| panic!("no driver is called {name}"));
        Self {
            declared: vec![Declared::empty(def)],
        }
    }

    /// The table of the driver called `name`, declared with one that sets
    /// nothing if it is not, in place of any other: what a test sets a
    /// runtime's keys through.
    #[cfg(any(test, feature = "test-support"))]
    pub fn table_mut(&mut self, name: &str) -> &mut Declared {
        if self.named(name).is_none() {
            *self = Self::of(name);
        }
        self.declared
            .iter_mut()
            .find(|runtime| runtime.name == name)
            .expect("declared above")
    }

    /// The common keys of the runtime called `name`, declared after the
    /// others if it is not: what a test of a node with several sets each
    /// one's keys through.
    #[cfg(any(test, feature = "test-support"))]
    pub fn also_mut(&mut self, name: &str) -> &mut Common {
        if self.named(name).is_none() {
            let def = registry::find(name).unwrap_or_else(|| panic!("no driver is called {name}"));
            self.declared.push(Declared::empty(def));
        }
        &mut self.table_mut(name).common
    }

    /// The common keys of the runtime called `name`, declared if it is not.
    #[cfg(any(test, feature = "test-support"))]
    pub fn common_mut(&mut self, name: &str) -> &mut Common {
        &mut self.table_mut(name).common
    }

    /// The first runtime the node declares, if it declares one: on a node
    /// with one, the runtime it runs its sandboxes on.
    pub fn declared(&self) -> Option<&Declared> {
        self.declared.first()
    }

    pub fn declared_mut(&mut self) -> Option<&mut Declared> {
        self.declared.first_mut()
    }

    /// Every runtime declared, in the order the file declares them.
    pub fn all(&self) -> &[Declared] {
        &self.declared
    }

    /// Every table's name, in the order the file declares them.
    pub fn names(&self) -> Vec<String> {
        self.declared
            .iter()
            .map(|runtime| runtime.name.clone())
            .collect()
    }

    /// Put the tables in `order` (table names, as [`declared_order`] reads
    /// them); one it does not name keeps its place after those it does.
    pub fn reorder(&mut self, order: &[String]) {
        self.declared.sort_by_key(|runtime| {
            order
                .iter()
                .position(|name| *name == runtime.name)
                .unwrap_or(order.len())
        });
    }

    pub fn is_empty(&self) -> bool {
        self.declared.is_empty()
    }

    /// The first of the runtimes `order` names that is declared, else the
    /// first declared: the one a node tries first.
    pub fn first_in(&self, order: &[String]) -> Option<&Declared> {
        order
            .iter()
            .find_map(|name| self.declared.iter().find(|runtime| runtime.name == *name))
            .or_else(|| self.declared())
    }

    /// Whether the node declares a runtime of `kind`.
    pub fn declares(&self, kind: crate::provider::ProviderKind) -> bool {
        self.declared
            .iter()
            .any(|runtime| runtime.def.described.kind == kind)
    }

    /// The driver the node's runtime runs on, as stored data and the wire
    /// name it.
    pub fn kind(&self) -> Option<crate::provider::ProviderKind> {
        self.declared().map(|runtime| runtime.def.described.kind)
    }

    /// The runtime `def` runs, as declared, or with a table that sets
    /// nothing where none is: what a check of every driver's keys reads
    /// whether or not the node runs it.
    pub fn or_empty(&self, def: &'static Def) -> std::borrow::Cow<'_, Declared> {
        match self
            .declared
            .iter()
            .find(|runtime| runtime.def.name == def.name)
        {
            Some(runtime) => std::borrow::Cow::Borrowed(runtime),
            None => std::borrow::Cow::Owned(Declared::empty(def)),
        }
    }

    /// The runtime whose table is `name`.
    pub fn named(&self, name: &str) -> Option<&Declared> {
        self.declared.iter().find(|runtime| runtime.name == name)
    }

    /// The common keys of the runtime whose table is `name`, or a table's
    /// that sets none.
    pub fn common_of(&self, name: &str) -> &Common {
        static NONE: std::sync::OnceLock<Common> = std::sync::OnceLock::new();
        self.named(name)
            .map(|runtime| &runtime.common)
            .unwrap_or_else(|| NONE.get_or_init(Common::default))
    }

    /// The own part of the first runtime that is a `T`.
    pub fn own<T: 'static>(&self) -> Option<&T> {
        self.declared.iter().find_map(|runtime| runtime.own())
    }

    pub fn own_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.declared
            .iter_mut()
            .find_map(|runtime| runtime.own_mut())
    }

    /// Refuse what the tables declare that the node cannot run, and settle
    /// each one: `raw` is the `[runtime]` table as written, for the keys a
    /// driver no longer reads; `host` the machine's rules. Each line to log
    /// is pushed onto `notes`.
    pub fn settle(
        &mut self,
        raw: Option<&toml::Table>,
        host: HostRules,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        for runtime in &mut self.declared {
            let table = runtime.def.table;
            if let Some(host) = host.host {
                (table.host)(&host).map_err(|why| format!("[runtime.{}]: {why}", runtime.name))?;
            }
            if let Some(raw) = raw
                .and_then(|raw| raw.get(&runtime.name))
                .and_then(toml::Value::as_table)
            {
                let mut retired = Retired::default();
                (table.retired)(raw, &mut retired);
                if let Some(refused) = retired.refused {
                    return Err(refused);
                }
                notes.extend(retired.ignored);
            }
            for key in runtime.common.set() {
                if !runtime.honours(key) {
                    notes.push(format!(
                        "{} is ignored: the {} runtime does not read it, so the line can go",
                        runtime.key(key),
                        runtime.def.name
                    ));
                }
            }
            settle_common(runtime)?;
            (table.settle)(runtime)?;
        }
        Ok(())
    }

    /// The ports the declared runtimes listen on, by the key that sets each.
    pub fn ports(&self) -> Vec<(&'static str, u16)> {
        self.declared
            .iter()
            .flat_map(|runtime| (runtime.def.table.ports)(runtime))
            .collect()
    }
}

/// Refuse a common key no runtime would hold as written.
fn settle_common(runtime: &Declared) -> Result<(), String> {
    use super::limits::{memory, millis};
    let common = &runtime.common;
    let key = |name: &str| runtime.key(name);
    if runtime.honours("max_sessions") && common.max_sessions == Some(0) {
        return Err(format!(
            "{} is 0: leave it out for no limit",
            key("max_sessions")
        ));
    }
    if runtime.honours("max_checks") && common.max_checks == Some(0) {
        return Err(format!("{} is 0: leave it out for 2", key("max_checks")));
    }
    if runtime.honours("cpu") {
        if let Some(cpu) = common.cpu {
            millis(&key("cpu"), cpu)?;
        }
    }
    let default = match runtime.honours("memory") {
        true => memory(&key("memory"), &common.memory)?,
        false => None,
    };
    if !runtime.honours("min_memory") {
        return Ok(());
    }
    let (min_key, max_key) = (key("min_memory"), key("max_memory"));
    let min = memory(&min_key, &common.min_memory)?;
    let max = memory(&max_key, &common.max_memory)?;
    if let (Some(min), Some(max)) = (min, max) {
        if min > max {
            return Err(format!("{min_key} is above {max_key}"));
        }
    }
    if let (Some(default), Some(min)) = (default, min) {
        if default < min {
            return Err(format!("{} is below {min_key}", key("memory")));
        }
    }
    if let (Some(default), Some(max)) = (default, max) {
        if default > max {
            return Err(format!("{} is above {max_key}", key("memory")));
        }
    }
    Ok(())
}

impl Serialize for Runtimes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.declared.len()))?;
        for runtime in &self.declared {
            map.serialize_entry(&runtime.name, &runtime.table())?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Runtimes {
    /// Each table under `[runtime]`, by its driver. A key under `[runtime]`
    /// that is no table is one an older file set there, which a load refuses
    /// by name (`refuse_retired`); it declares nothing.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tables = toml::Table::deserialize(deserializer)?;
        let mut declared = Vec::new();
        for (name, value) in tables {
            if !value.is_table() {
                continue;
            }
            declared.push(declare(&name, value).map_err(serde::de::Error::custom)?);
        }
        Ok(Self { declared })
    }
}

/// The runtime the table `[runtime.<name>]` declares.
fn declare(name: &str, value: toml::Value) -> Result<Declared, String> {
    let common =
        Common::deserialize(value.clone()).map_err(|error| format!("[runtime.{name}]: {error}"))?;
    let names = registry::names();
    let def = match (registry::find(name), common.driver.as_deref()) {
        (Some(def), None) => def,
        (Some(def), Some(driver)) if driver == def.name => def,
        (_, Some(driver)) if registry::find(driver).is_some() => {
            return Err(format!(
                "[runtime.{name}] runs driver {driver:?}, but in this release a runtime's table \
                 is named after its driver: call it [runtime.{driver}]"
            ))
        }
        (_, Some(driver)) => {
            return Err(format!(
                "[runtime.{name}]: driver {driver:?} is none this build carries ({})",
                registry::listed(&names, "or")
            ))
        }
        (None, None) => {
            return Err(format!(
                "[runtime.{name}] names no driver this build carries ({}); a runtime's table \
                 is named after its driver",
                registry::listed(&names, "or")
            ))
        }
    };
    let own = (def.table.parse)(value).map_err(|error| format!("[runtime.{name}]: {error}"))?;
    Ok(Declared {
        name: name.to_string(),
        def,
        common,
        own,
    })
}

/// The `[runtime.<name>]` tables `text` declares, by name, in the order it
/// writes them: what a session tries them in when `[placement] order` is
/// left out. Read from the text because a parsed table keeps its keys
/// sorted. Empty for a file that does not parse, whose load says why.
pub fn declared_order(text: &str) -> Vec<String> {
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(runtime) = doc.get("runtime").and_then(toml_edit::Item::as_table_like) else {
        return Vec::new();
    };
    // A table written as a header carries its place in the file; a dotted
    // or inline one sits where its parent does.
    let mut named: Vec<(isize, usize, String)> = runtime
        .iter()
        .enumerate()
        .filter(|(_, (_, item))| item.is_table_like())
        .map(|(at, (name, item))| {
            let position = item
                .as_table()
                .and_then(toml_edit::Table::position)
                .unwrap_or(0);
            (position, at, name.to_string())
        })
        .collect();
    named.sort();
    named.into_iter().map(|(_, _, name)| name).collect()
}

/// The keys of `[runtime]` itself an older file set, and what each became.
const RETIRED_RUNTIME_KEYS: [(&str, &str); 4] = [
    (
        "kind",
        "a runtime is declared by its own table: [runtime.<name>], with driver = \"<name>\"",
    ),
    (
        "local_sessions",
        "a node with no [runtime.<name>] table runs no sandboxes: delete the runtime's table \
         and keep an empty [runtime]",
    ),
    ("harness_memory", "[sandbox] harness_memory"),
    ("approved_images", "[sandbox] approved_images"),
];

/// Refuse a key an older `node.toml` set that this one has moved, naming
/// where it went. The migration at start moves each of them
/// (`runtimes_migration`); one is still here only where the file also holds
/// a table in the new shape, which it does not migrate.
pub fn refuse_retired(value: &toml::Value) -> Result<(), String> {
    let mut refused = Vec::new();
    if let Some(runtime) = value.get("runtime").and_then(toml::Value::as_table) {
        for (key, now) in RETIRED_RUNTIME_KEYS {
            if runtime.get(key).is_some_and(|value| !value.is_table()) {
                refused.push(format!("[runtime] {key} (now {now})"));
            }
        }
    }
    if value
        .get("placement")
        .and_then(|placement| placement.get("local_limit"))
        .is_some()
    {
        refused.push("[placement] local_limit (now the runtime's own max_sessions)".into());
    }
    for (key, now) in [
        ("podman", "[runtime.podman] podman"),
        ("gateway_container", "[runtime.podman] gateway_name"),
    ] {
        if value
            .get("boundary")
            .and_then(|boundary| boundary.get(key))
            .is_some()
        {
            refused.push(format!("[boundary] {key} (now {now})"));
        }
    }
    if refused.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} {} no longer read. The file also declares a runtime as [runtime.<name>] with \
         driver set, so it was not migrated: move each to where it went, or delete it",
        refused.join(", "),
        if refused.len() == 1 { "is" } else { "are" },
    ))
}

/// The driver this machine runs when `tracon setup` declares one: the first
/// whose [`Table::host`] says the machine is its own.
pub fn host_default(host: &Host) -> Option<&'static Def> {
    registry::DRIVERS
        .iter()
        .find(|def| (def.table.host)(host) == Ok(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Runtimes, String> {
        let value: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let runtime = value
            .get("runtime")
            .cloned()
            .unwrap_or(toml::Value::Table(Default::default()));
        Runtimes::deserialize(runtime).map_err(|e| e.to_string())
    }

    #[test]
    fn a_table_declares_the_runtime_named_after_its_driver() {
        let runtimes = parse("[runtime.podman]\nmax_sessions = 3\n").unwrap();
        let podman = runtimes.declared().unwrap();
        assert_eq!(
            (podman.name.as_str(), podman.def.name),
            ("podman", "podman")
        );
        assert_eq!(podman.common.max_sessions, Some(3));
        let said = parse("[runtime.apple]\ndriver = \"apple\"\n").unwrap();
        assert_eq!(said.declared().unwrap().def.name, "apple");
        assert!(parse("").unwrap().is_empty());
        assert!(parse("[runtime]\n").unwrap().is_empty());
    }

    #[test]
    fn a_table_named_otherwise_is_refused_saying_why() {
        let custom = parse("[runtime.fast]\ndriver = \"podman\"\n").unwrap_err();
        assert!(custom.contains("call it [runtime.podman]"), "{custom}");
        let unknown = parse("[runtime.qemu]\n").unwrap_err();
        assert!(
            unknown.contains("podman, apple, kubernetes or sprites"),
            "{unknown}"
        );
        let mismatched = parse("[runtime.podman]\ndriver = \"apple\"\n").unwrap_err();
        assert!(
            mismatched.contains("call it [runtime.apple]"),
            "{mismatched}"
        );
        let nothing = parse("[runtime.podman]\ndriver = \"qemu\"\n").unwrap_err();
        assert!(nothing.contains("none this build carries"), "{nothing}");
    }

    /// Each table is a runtime of its own, with its own keys, settled as
    /// one alone is.
    #[test]
    fn several_runtimes_are_declared_each_with_its_own_keys() {
        let mut two =
            parse("[runtime.podman]\nmax_sessions = 3\n\n[runtime.kubernetes]\nmax_sessions = 6\n")
                .unwrap();
        two.settle(None, HostRules::NEUTRAL, &mut Vec::new())
            .unwrap();
        assert_eq!(two.all().len(), 2);
        assert_eq!(two.common_of("podman").max_sessions, Some(3));
        assert_eq!(two.common_of("kubernetes").max_sessions, Some(6));
        let bad = parse("[runtime.podman]\n[runtime.kubernetes]\nmax_sessions = 0\n")
            .unwrap()
            .settle(None, HostRules::NEUTRAL, &mut Vec::new())
            .unwrap_err();
        assert!(
            bad.contains("runtime.kubernetes.max_sessions is 0"),
            "{bad}"
        );
    }

    /// The file's order, not the parser's: `[placement] order` left out
    /// means the order the tables are written in.
    #[test]
    fn the_tables_are_held_in_the_order_the_file_declares_them() {
        let text = "[runtime.podman]\n\n[runtime.kubernetes]\nmax_sessions = 2\n";
        assert_eq!(declared_order(text), ["podman", "kubernetes"]);
        let mut runtimes = parse(text).unwrap();
        runtimes.reorder(&declared_order(text));
        assert_eq!(runtimes.names(), ["podman", "kubernetes"]);
        let backwards = "[runtime.kubernetes]\n[runtime.podman]\n";
        let mut runtimes = parse(backwards).unwrap();
        runtimes.reorder(&declared_order(backwards));
        assert_eq!(runtimes.names(), ["kubernetes", "podman"]);
        assert_eq!(runtimes.declared().unwrap().name, "kubernetes");
        // Dotted and inline spellings declare in place too.
        assert_eq!(
            declared_order("runtime.kubernetes.max_sessions = 1\n[runtime.apple]\n"),
            ["kubernetes", "apple"]
        );
        assert_eq!(
            declared_order("runtime = { podman = {}, apple = {} }\n"),
            ["podman", "apple"]
        );
        assert!(declared_order("").is_empty());
        assert!(declared_order("not toml [").is_empty());
    }

    #[test]
    fn a_runtime_the_machine_cannot_run_is_refused_only_by_its_own_host() {
        let mac = Host {
            mac: true,
            pod: false,
        };
        let mut podman = parse("[runtime.podman]\n").unwrap();
        let error = podman
            .clone()
            .settle(None, HostRules::of(mac), &mut Vec::new())
            .unwrap_err();
        assert!(error.contains("not supported on macOS"), "{error}");
        podman
            .settle(None, HostRules::NEUTRAL, &mut Vec::new())
            .unwrap();
        assert_eq!(host_default(&mac).unwrap().name, "apple");
        let linux = Host {
            mac: false,
            pod: false,
        };
        assert_eq!(host_default(&linux).unwrap().name, "podman");
        let pod = Host {
            mac: false,
            pod: true,
        };
        assert_eq!(host_default(&pod).unwrap().name, "kubernetes");
    }

    #[test]
    fn a_common_key_a_driver_does_not_read_is_named_and_ignored() {
        let mut kube = parse("[runtime.kubernetes]\nmax_checks = 3\n").unwrap();
        let mut notes = Vec::new();
        kube.settle(None, HostRules::NEUTRAL, &mut notes).unwrap();
        assert_eq!(
            notes,
            ["runtime.kubernetes.max_checks is ignored: the kubernetes runtime does not read it, so the line can go"]
        );
    }

    #[test]
    fn every_retired_key_is_refused_naming_where_it_went() {
        for (text, says) in [
            (
                "[runtime]\nkind = \"podman\"\n",
                "[runtime] kind (now a runtime is declared by its own table",
            ),
            (
                "[runtime]\nlocal_sessions = false\n",
                "[runtime] local_sessions (now a node with no",
            ),
            (
                "[runtime]\nharness_memory = \"1G\"\n",
                "[runtime] harness_memory (now [sandbox] harness_memory)",
            ),
            (
                "[runtime]\napproved_images = []\n",
                "[runtime] approved_images (now [sandbox] approved_images)",
            ),
            (
                "[placement]\nlocal_limit = 2\n",
                "[placement] local_limit (now the runtime's own max_sessions)",
            ),
            (
                "[boundary]\npodman = \"/usr/bin/podman\"\n",
                "[boundary] podman (now [runtime.podman] podman)",
            ),
            (
                "[boundary]\ngateway_container = \"gw\"\n",
                "[boundary] gateway_container (now [runtime.podman] gateway_name)",
            ),
        ] {
            let value: toml::Value = toml::from_str(text).unwrap();
            let error = refuse_retired(&value).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        let fine: toml::Value =
            toml::from_str("[runtime.podman]\n[boundary]\nresource_prefix = \"x\"\n").unwrap();
        refuse_retired(&fine).unwrap();
    }

    #[test]
    fn a_runtime_serializes_as_its_table() {
        let mut runtimes =
            parse("[runtime.podman]\ndriver = \"podman\"\nmax_sessions = 2\nsandbox_init = true\n")
                .unwrap();
        runtimes
            .settle(None, HostRules::NEUTRAL, &mut Vec::new())
            .unwrap();
        let table = toml::Table::try_from(&runtimes).unwrap();
        let podman = table["podman"].as_table().unwrap();
        assert_eq!(podman["driver"].as_str(), Some("podman"));
        assert_eq!(podman["max_sessions"].as_integer(), Some(2));
        assert_eq!(podman["sandbox_init"].as_bool(), Some(true));
        let back = Runtimes::deserialize(toml::Value::Table(table)).unwrap();
        assert_eq!(
            back.declared().unwrap().common,
            runtimes.declared().unwrap().common
        );
    }
}
