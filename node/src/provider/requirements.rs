//! What a repository or a channel requires of the provider its sessions run
//! on, and the `[placement]` table that says so.
//!
//! ```toml
//! [placement.channel.acme.require]
//! route = ["node-only"]
//! dns = ["none", "node"]
//!
//! [[placement.repo]]
//! path = "github.com/acme/site"
//! [placement.repo.require]
//! tier = ["microvm"]
//! memory = "4Gi"
//! ```
//!
//! Each requirement is the set of values it accepts; a capability left out
//! accepts any. `memory` is no capability but a floor on the sandbox's
//! memory, which Podman and Apple meet by making the sandbox at least that
//! big; it never refuses a provider. Where a channel and a repository both
//! speak, a provider must satisfy each of them: the stricter wins, and
//! nothing a repository says loosens what its channel requires.
//!
//! `order` names the node's runtimes in the order a session tries them
//! (`[placement] order`); a channel or a repository may give its own, and
//! the most specific given is the one tried ([`Placement::order_for`]).
//! Each lists every declared runtime once ([`validate_order`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::capabilities::{
    Capabilities, Dns, ImageIdentityKind, Privilege, Route, RuntimeSocket, Tier,
};

/// The values each capability may take for a session to run there. `None`
/// accepts any value; a list accepts only what it names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Requirements {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<Vec<Tier>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<Vec<Route>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns: Option<Vec<Dns>>,
    /// Asked only of a container: in a VM of its own, root is the VM's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privilege: Option<Vec<Privilege>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_socket: Option<Vec<RuntimeSocket>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_identity: Option<Vec<ImageIdentityKind>>,
    /// The least memory the sandbox is made with, as a Kubernetes quantity
    /// (`"4Gi"`). Where several speak, the larger wins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
}

/// One `[placement.channel.<name>]` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChannelPlacement {
    pub require: Requirements,
    /// The runtimes its sessions try, first first, in place of the node's
    /// `[placement] order`. Empty: the node's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

/// One `[[placement.repo]]` entry, matched as a `[[repo]]` entry's `path` is
/// (`config::repo_path_matches`); the first match wins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepoPlacement {
    pub path: PathBuf,
    pub require: Requirements,
    /// The runtimes its sessions try, first first, in place of its
    /// channel's order and the node's. Empty: theirs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

/// `[placement]`: where sessions may run. Read as each session starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    /// The node's runtimes in the order a session tries them: the first
    /// that is healthy, has room and meets what the session requires takes
    /// it, and the next is its overflow. Empty: the order the
    /// `[runtime.<name>]` tables are declared in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    pub channel: std::collections::BTreeMap<String, ChannelPlacement>,
    pub repo: Vec<RepoPlacement>,
}

/// What one session is held to, resolved from its channel and repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    pub requirements: Requirements,
}

/// Every accept list, by capability name, for one generic walk.
macro_rules! each_capability {
    ($m:ident) => {
        $m!(tier);
        $m!(route);
        $m!(dns);
        $m!(privilege);
        $m!(runtime_socket);
        $m!(image_identity);
    };
}

fn meet<T: Copy + PartialEq>(a: &Option<Vec<T>>, b: &Option<Vec<T>>) -> Option<Vec<T>> {
    match (a, b) {
        (None, None) => None,
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (Some(x), Some(y)) => Some(x.iter().copied().filter(|v| y.contains(v)).collect()),
    }
}

fn admits<T: Copy + PartialEq>(accepted: &Option<Vec<T>>, value: T) -> bool {
    accepted
        .as_ref()
        .is_none_or(|values| values.contains(&value))
}

fn spelled<T: Copy>(values: &[T], as_str: fn(T) -> &'static str) -> String {
    if values.is_empty() {
        return "nothing".into();
    }
    values
        .iter()
        .map(|v| as_str(*v))
        .collect::<Vec<_>>()
        .join(" or ")
}

impl Requirements {
    /// Any verified provider: what personal work is held to.
    pub fn any() -> Self {
        Self::default()
    }

    /// What both `self` and `other` accept. A capability both constrain
    /// may come out accepting nothing, which no provider satisfies.
    pub fn and(&self, other: &Self) -> Self {
        let mut out = Self::default();
        macro_rules! m {
            ($f:ident) => {
                out.$f = meet(&self.$f, &other.$f);
            };
        }
        each_capability!(m);
        out.memory = match (&self.memory, &other.memory) {
            (Some(a), Some(b)) => Some(match memory_bytes(b) > memory_bytes(a) {
                true => b.clone(),
                false => a.clone(),
            }),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        out
    }

    /// The memory floor in bytes; `None` when none is set (or it does not
    /// parse, which `validate` refuses).
    pub fn memory_bytes(&self) -> Option<u64> {
        self.memory.as_deref().and_then(memory_bytes)
    }

    /// Whether these ask anything of a provider's capabilities: a memory
    /// floor alone does not, so it never refuses one.
    pub fn constrains_capabilities(&self) -> bool {
        Self {
            memory: None,
            ..self.clone()
        } != Self::any()
    }

    /// Why a provider with `caps` does not satisfy these, or `Ok`.
    pub fn check(&self, caps: &Capabilities) -> Result<(), String> {
        let mut misses = Vec::new();
        macro_rules! m {
            ($f:ident) => {
                let skip = stringify!($f) == "privilege" && caps.tier != Tier::Container;
                if !skip && !admits(&self.$f, caps.$f) {
                    misses.push(format!(
                        "{} is {}, and {} is required",
                        stringify!($f),
                        caps.$f.as_str(),
                        spelled(self.$f.as_deref().unwrap_or_default(), |v| v.as_str())
                    ));
                }
            };
        }
        each_capability!(m);
        match misses.is_empty() {
            true => Ok(()),
            false => Err(misses.join("; ")),
        }
    }

    /// A capability that accepts nothing, named: an empty list is never
    /// what an operator means.
    fn empty_list(&self) -> Option<&'static str> {
        macro_rules! m {
            ($f:ident) => {
                if self.$f.as_ref().is_some_and(Vec::is_empty) {
                    return Some(stringify!($f));
                }
            };
        }
        each_capability!(m);
        None
    }

    /// Why the memory floor is not one the node can hold a sandbox to.
    fn bad_memory(&self) -> Option<String> {
        let memory = self.memory.as_deref()?;
        match memory_bytes(memory) {
            Some(_) => None,
            None => Some(format!(
                "require.memory {memory:?} is not a memory size: write a Kubernetes quantity \
                 above zero, such as \"4Gi\""
            )),
        }
    }
}

/// A memory quantity in bytes, rounded up: `None` for one that does not
/// parse or is zero.
fn memory_bytes(quantity: &str) -> Option<u64> {
    crate::config::kube_quantity(quantity)
        .filter(|bytes| *bytes >= 1.0)
        .map(|bytes| bytes.ceil() as u64)
}

impl Placement {
    /// What a session on `channel`, in `repo` when it has one, is held to.
    pub fn resolve(&self, channel: &str, repo: Option<&Path>) -> Resolved {
        let on_channel = self.channel.get(channel);
        let on_repo = repo.and_then(|repo| {
            self.repo
                .iter()
                .find(|entry| crate::config::repo_path_matches(&entry.path, repo))
        });
        let mut requirements = Requirements::any();
        if let Some(c) = on_channel {
            requirements = requirements.and(&c.require);
        }
        if let Some(r) = on_repo {
            requirements = requirements.and(&r.require);
        }
        Resolved { requirements }
    }

    /// The runtimes a session on `channel`, in `repo` when it has one,
    /// tries, first first: its repository entry's order, else its
    /// channel's, else the node's, else `declared` (the order the node's
    /// tables are declared in). Load holds each to the declared runtimes
    /// ([`validate_order`]).
    pub fn order_for(
        &self,
        channel: &str,
        repo: Option<&Path>,
        declared: &[String],
    ) -> Vec<String> {
        let on_repo = repo.and_then(|repo| {
            self.repo
                .iter()
                .find(|entry| crate::config::repo_path_matches(&entry.path, repo))
        });
        [
            on_repo.map(|entry| &entry.order),
            self.channel.get(channel).map(|entry| &entry.order),
            Some(&self.order),
        ]
        .into_iter()
        .flatten()
        .find(|order| !order.is_empty())
        .cloned()
        .unwrap_or_else(|| declared.to_vec())
    }
}

/// Refuse an `order` that does not name each runtime the node declares
/// (`declared`, by table name) exactly once: in `[placement]`, a channel's
/// entry or a repository's.
pub fn validate_order(placement: &Placement, declared: &[String]) -> Result<(), String> {
    let held = |what: &str, order: &[String]| {
        if order.is_empty() {
            return Ok(());
        }
        for (at, name) in order.iter().enumerate() {
            if !declared.contains(name) {
                return Err(format!(
                    "{what} order names {name:?}, which no [runtime.{name}] table declares: \
                     declare it, or take it out of the list"
                ));
            }
            if order[..at].contains(name) {
                return Err(format!("{what} order names {name:?} twice"));
            }
        }
        if let Some(missing) = declared.iter().find(|name| !order.contains(name)) {
            return Err(format!(
                "{what} order leaves out [runtime.{missing}]: an order lists every runtime the \
                 node declares, in the order sessions try them"
            ));
        }
        Ok(())
    };
    held("[placement]", &placement.order)?;
    for (name, entry) in &placement.channel {
        held(&format!("[placement.channel.{name}]"), &entry.order)?;
    }
    for entry in &placement.repo {
        held(
            &format!("[[placement.repo]] {}", entry.path.display()),
            &entry.order,
        )?;
    }
    Ok(())
}

/// Refuse a `[placement]` table the node could not honour: a memory floor
/// that is not a size, an accept list that accepts nothing, or a repository
/// entry with no path or named twice.
pub fn validate(placement: &Placement) -> Result<(), String> {
    let held = |what: String, require: &Requirements| {
        if let Some(why) = require.bad_memory() {
            return Err(format!("placement {what}: {why}"));
        }
        if let Some(field) = require.empty_list() {
            return Err(format!(
                "placement {what}: require.{field} accepts nothing; leave it out to accept any"
            ));
        }
        Ok(())
    };
    for (name, entry) in &placement.channel {
        held(format!("channel {name}"), &entry.require)?;
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for entry in &placement.repo {
        if entry.path.as_os_str().is_empty() {
            return Err("placement repo entry has no path: name the repository it is for".into());
        }
        held(format!("repo {}", entry.path.display()), &entry.require)?;
        let path = crate::config::expand_home(&entry.path);
        if seen.contains(&path) {
            return Err(format!(
                "placement repo {} is named twice: the first match wins, so the second entry \
                 could never apply",
                entry.path.display()
            ));
        }
        seen.push(path);
    }
    Ok(())
}

/// What `client = true` stood for, spelled as the table that replaced it.
const CLIENT_REPLACEMENT: &str = "route = [\"node-only\"] and dns = [\"none\", \"node\"]";

/// Refuse a `client` key under a `[placement.channel.<name>]` or
/// `[[placement.repo]]` entry, naming what replaced it. It is refused
/// rather than ignored, whatever its value: ignored, `true` would quietly
/// loosen what the operator held that work to.
pub fn refuse_retired(value: &toml::Value) -> Result<(), String> {
    let Some(placement) = value.get("placement") else {
        return Ok(());
    };
    let mut refused = Vec::new();
    let mut held = |key: String, require: String, set: Option<&toml::Value>| {
        let Some(set) = set else { return };
        let mut line =
            format!("{key} is retired: use [{require}] {CLIENT_REPLACEMENT} in its place");
        if set.as_bool() == Some(false) {
            line.push_str(" (client = false asked nothing, so the line can simply go)");
        }
        refused.push(line);
    };
    if let Some(channels) = placement.get("channel").and_then(toml::Value::as_table) {
        for (name, entry) in channels {
            held(
                format!("placement.channel.{name}.client"),
                format!("placement.channel.{name}.require"),
                entry.get("client"),
            );
        }
    }
    if let Some(repos) = placement.get("repo").and_then(toml::Value::as_array) {
        for entry in repos {
            let path = entry
                .get("path")
                .and_then(toml::Value::as_str)
                .map(|path| format!(" ({path})"))
                .unwrap_or_default();
            held(
                format!("placement.repo.client{path}"),
                "placement.repo.require".into(),
                entry.get("client"),
            );
        }
    }
    match refused.is_empty() {
        true => Ok(()),
        false => Err(refused.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> Capabilities {
        Capabilities {
            tier: Tier::Container,
            route: Route::NodeOnly,
            dns: Dns::None,
            privilege: Privilege::Unprivileged,
            runtime_socket: RuntimeSocket::Absent,
            image_identity: ImageIdentityKind::Exact,
        }
    }

    /// A VM whose route is limited to the node, with the provider's
    /// resolver open and the image rebuilt.
    fn open_vm() -> Capabilities {
        Capabilities {
            tier: Tier::Microvm,
            route: Route::NodeOnly,
            dns: Dns::ProviderOpen,
            privilege: Privilege::RootInVm,
            runtime_socket: RuntimeSocket::Absent,
            image_identity: ImageIdentityKind::Derived,
        }
    }

    fn parse(text: &str) -> Placement {
        toml::from_str(text).unwrap()
    }

    /// The sandbox may reach nothing but the node, and no resolver may
    /// carry names out: what `client = true` stood for.
    fn held_to_the_node() -> Requirements {
        Requirements {
            route: Some(vec![Route::NodeOnly]),
            dns: Some(vec![Dns::None, Dns::Node]),
            ..Requirements::default()
        }
    }

    #[test]
    fn personal_work_accepts_any_provider() {
        let any = Placement::default().resolve("personal", Some(Path::new("/src/blog")));
        assert_eq!(any, Resolved::default());
        assert!(any.requirements.check(&caps()).is_ok());
        assert!(any.requirements.check(&open_vm()).is_ok());
        let worst = Capabilities {
            route: Route::Unverified,
            dns: Dns::ProviderOpen,
            runtime_socket: RuntimeSocket::Present,
            ..open_vm()
        };
        assert!(any.requirements.check(&worst).is_ok());
    }

    #[test]
    fn node_only_with_no_open_resolver_refuses_an_open_resolver() {
        let held = held_to_the_node();
        assert!(held.check(&caps()).is_ok());
        assert!(held
            .check(&Capabilities {
                dns: Dns::Node,
                ..caps()
            })
            .is_ok());
        let open = held.check(&open_vm()).unwrap_err();
        assert!(
            open.contains("dns is provider-open, and none or node is required"),
            "{open}"
        );
        let unverified = held
            .check(&Capabilities {
                route: Route::Unverified,
                ..caps()
            })
            .unwrap_err();
        assert!(unverified.contains("route is unverified"), "{unverified}");
        assert!(unverified.contains("node-only is required"), "{unverified}");
    }

    #[test]
    fn a_repository_held_to_the_node_holds_only_its_own_sessions() {
        let p = parse(
            r#"
            [[repo]]
            path = "github.com/acme/site"
            [repo.require]
            route = ["node-only"]
            dns = ["none", "node"]
            "#,
        );
        let r = p.resolve(
            "personal",
            Some(Path::new("/home/me/src/github.com/acme/site")),
        );
        assert_eq!(r.requirements, held_to_the_node());
        // Another repository on the same channel keeps the personal default.
        let other = p.resolve("personal", Some(Path::new("/home/me/src/blog")));
        assert_eq!(other.requirements, Requirements::any());
        // A session with no repository is held to the channel alone.
        assert_eq!(p.resolve("personal", None), Resolved::default());
    }

    #[test]
    fn a_channel_held_to_the_node_holds_every_repository_on_it() {
        let p = parse(
            r#"
            [channel.acme.require]
            route = ["node-only"]
            dns = ["none", "node"]
            "#,
        );
        let r = p.resolve("acme", Some(Path::new("/src/anything")));
        assert_eq!(r.requirements, held_to_the_node());
        assert_eq!(p.resolve("personal", None), Resolved::default());
    }

    #[test]
    fn the_stricter_requirement_wins_and_a_repository_cannot_loosen_its_channel() {
        let p = parse(
            r#"
            [channel.acme.require]
            tier = ["container", "microvm"]
            route = ["node-only"]
            dns = ["none", "node"]

            [[repo]]
            path = "acme/site"
            [repo.require]
            tier = ["microvm"]
            dns = ["none", "node", "provider-open"]
            "#,
        );
        let r = p.resolve("acme", Some(Path::new("/src/acme/site")));
        assert_eq!(r.requirements.tier, Some(vec![Tier::Microvm]));
        // The repository named provider-open; its channel did not.
        assert_eq!(r.requirements.dns, Some(vec![Dns::None, Dns::Node]));
        assert_eq!(r.requirements.route, Some(vec![Route::NodeOnly]));
    }

    #[test]
    fn requirements_that_meet_on_nothing_admit_nothing() {
        let a = Requirements {
            tier: Some(vec![Tier::Container]),
            ..Requirements::default()
        };
        let b = Requirements {
            tier: Some(vec![Tier::Microvm]),
            ..Requirements::default()
        };
        let both = a.and(&b);
        assert_eq!(both.tier, Some(vec![]));
        let why = both.check(&caps()).unwrap_err();
        assert!(why.contains("nothing is required"), "{why}");
        assert!(both
            .check(&Capabilities {
                tier: Tier::Microvm,
                ..caps()
            })
            .is_err());
    }

    #[test]
    fn privilege_is_asked_only_of_a_container() {
        let unprivileged = Requirements {
            privilege: Some(vec![Privilege::Unprivileged]),
            ..Requirements::default()
        };
        assert!(unprivileged.check(&caps()).is_ok());
        assert!(unprivileged.check(&open_vm()).is_ok());
        let root_container = Capabilities {
            privilege: Privilege::RootInVm,
            ..caps()
        };
        assert!(unprivileged.check(&root_container).is_err());
    }

    #[test]
    fn every_capability_is_checked() {
        let strict = Requirements {
            tier: Some(vec![Tier::Microvm]),
            route: Some(vec![Route::NodeOnly]),
            dns: Some(vec![Dns::None]),
            privilege: Some(vec![Privilege::Unprivileged]),
            runtime_socket: Some(vec![RuntimeSocket::Absent]),
            image_identity: Some(vec![ImageIdentityKind::Exact]),
            memory: None,
        };
        let worst = Capabilities {
            tier: Tier::Container,
            route: Route::Unverified,
            dns: Dns::ProviderOpen,
            privilege: Privilege::RootInVm,
            runtime_socket: RuntimeSocket::Present,
            image_identity: ImageIdentityKind::Derived,
        };
        let why = strict.check(&worst).unwrap_err();
        for name in [
            "tier",
            "route",
            "dns",
            "privilege",
            "runtime_socket",
            "image_identity",
        ] {
            assert!(why.contains(&format!("{name} is ")), "{name}: {why}");
        }
    }

    #[test]
    fn the_first_matching_repository_entry_wins() {
        let p = parse(
            r#"
            [[repo]]
            path = "acme/site"
            [repo.require]
            route = ["node-only"]
            [[repo]]
            path = "site"
            [repo.require]
            tier = ["microvm"]
            "#,
        );
        let r = p.resolve("personal", Some(Path::new("/src/acme/site")));
        assert_eq!(r.requirements.route, Some(vec![Route::NodeOnly]));
        assert!(r.requirements.tier.is_none());
        let r = p.resolve("personal", Some(Path::new("/src/other/site")));
        assert!(r.requirements.route.is_none());
        assert_eq!(r.requirements.tier, Some(vec![Tier::Microvm]));
        // Component-wise, as `[[repo]]` matches.
        assert_eq!(
            p.resolve("personal", Some(Path::new("/src/acme/website"))),
            Resolved::default()
        );
    }

    #[test]
    fn values_parse_as_the_table_spells_them() {
        let p = parse(
            r#"
            [channel.x.require]
            tier = ["container", "microvm"]
            route = ["node-only", "unverified"]
            dns = ["none", "node", "provider-open"]
            privilege = ["unprivileged", "root-in-vm"]
            runtime_socket = ["absent", "present"]
            image_identity = ["exact", "derived"]
            "#,
        );
        let r = &p.channel["x"].require;
        assert_eq!(r.tier.as_ref().unwrap().len(), 2);
        assert_eq!(r.dns.as_ref().unwrap().len(), 3);
        assert!(toml::from_str::<Placement>("[channel.x.require]\nroute = [\"open\"]").is_err());
        assert!(toml::from_str::<Placement>("[channel.x.require]\nsandbox = [\"x\"]").is_err());
        assert!(toml::from_str::<Placement>("[channel.x]\nclinet = true").is_err());
        // The retired shorthand is no field of either entry.
        assert!(toml::from_str::<Placement>("[channel.x]\nclient = true").is_err());
        assert!(toml::from_str::<Placement>("[[repo]]\npath = \"a/b\"\nclient = true").is_err());
    }

    #[test]
    fn validation_refuses_what_could_never_apply() {
        validate(&Placement::default()).unwrap();
        validate(&parse(
            "[[repo]]\npath = \"acme/site\"\n[repo.require]\nroute = [\"node-only\"]\n\
             [[repo]]\npath = \"blog\"",
        ))
        .unwrap();

        let empty = validate(&parse("[channel.x.require]\ndns = []")).unwrap_err();
        assert!(empty.contains("require.dns accepts nothing"), "{empty}");

        let unnamed =
            validate(&parse("[[repo]]\n[repo.require]\nroute = [\"node-only\"]")).unwrap_err();
        assert!(unnamed.contains("no path"), "{unnamed}");

        let twice =
            validate(&parse("[[repo]]\npath = \"a/b\"\n[[repo]]\npath = \"a/b\"")).unwrap_err();
        assert!(twice.contains("named twice"), "{twice}");
    }

    /// `client`, true or false, under a channel or a repository entry
    /// (inline as well), is refused naming the entry and its replacement.
    #[test]
    fn a_retired_client_key_is_refused_naming_its_replacement() {
        let refused = |text: &str| refuse_retired(&toml::from_str(text).unwrap());
        refused("").unwrap();
        refused("[placement.channel.acme.require]\nroute = [\"node-only\"]").unwrap();
        refused("[[placement.repo]]\npath = \"a/b\"").unwrap();

        assert_eq!(
            refused("[[placement.repo]]\npath = \"github.com/x/y\"\nclient = true").unwrap_err(),
            "placement.repo.client (github.com/x/y) is retired: use [placement.repo.require] \
             route = [\"node-only\"] and dns = [\"none\", \"node\"] in its place"
        );
        assert_eq!(
            refused("[placement.channel.acme]\nclient = true").unwrap_err(),
            "placement.channel.acme.client is retired: use [placement.channel.acme.require] \
             route = [\"node-only\"] and dns = [\"none\", \"node\"] in its place"
        );
        for text in [
            "[[placement.repo]]\npath = \"a/b\"\nclient = false",
            "[placement.channel.acme]\nclient = false",
        ] {
            let why = refused(text).unwrap_err();
            assert!(
                why.contains("route = [\"node-only\"] and dns = [\"none\", \"node\"]"),
                "{why}"
            );
            assert!(why.contains("client = false asked nothing"), "{why}");
        }
        let inline = "[placement]\nrepo = [{ path = \"a/b\", client = true }]\n\
                      channel = { work = { client = true } }\n";
        let why = refused(inline).unwrap_err();
        assert!(
            why.contains("placement.channel.work.client is retired"),
            "{why}"
        );
        assert!(
            why.contains("placement.repo.client (a/b) is retired"),
            "{why}"
        );
        let unnamed = refused("[[placement.repo]]\nclient = true").unwrap_err();
        assert!(
            unnamed.starts_with("placement.repo.client is retired"),
            "{unnamed}"
        );
    }

    #[test]
    fn a_memory_floor_parses_and_the_larger_wins() {
        let p = parse(
            r#"
            [channel.acme.require]
            memory = "2Gi"

            [[repo]]
            path = "acme/site"
            [repo.require]
            memory = "4Gi"
            "#,
        );
        assert_eq!(p.channel["acme"].require.memory.as_deref(), Some("2Gi"));
        let r = p.resolve("acme", Some(Path::new("/src/acme/site")));
        assert_eq!(r.requirements.memory.as_deref(), Some("4Gi"));
        assert_eq!(r.requirements.memory_bytes(), Some(4 << 30));
        let floor = |m: &str| Requirements {
            memory: Some(m.into()),
            ..Requirements::default()
        };
        // Either way round, and against none.
        assert_eq!(floor("2Gi").and(&floor("4Gi")), floor("4Gi"));
        assert_eq!(floor("4Gi").and(&floor("2Gi")), floor("4Gi"));
        assert_eq!(floor("4Gi").and(&Requirements::any()), floor("4Gi"));
        assert_eq!(Requirements::any().and(&floor("2Gi")), floor("2Gi"));
        // Requirements with no floor of their own keep the other's.
        assert_eq!(
            held_to_the_node().and(&floor("4Gi")).memory_bytes(),
            Some(4 << 30)
        );
    }

    #[test]
    fn a_memory_floor_never_refuses_a_provider() {
        let floor = Requirements {
            memory: Some("64Gi".into()),
            ..Requirements::default()
        };
        assert!(floor.check(&caps()).is_ok());
        assert!(floor.check(&open_vm()).is_ok());
        assert!(!floor.constrains_capabilities());
        assert!(held_to_the_node().constrains_capabilities());
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    /// The node's order, a channel's, then a repository's: the most
    /// specific that gives one wins, and none leaves the declared order.
    #[test]
    fn the_most_specific_order_given_is_the_one_tried() {
        let declared = names(&["podman", "kubernetes"]);
        let none = Placement::default();
        assert_eq!(none.order_for("personal", None, &declared), declared);
        let p = parse(
            r#"
            order = ["kubernetes", "podman"]

            [channel.work]
            order = ["podman", "kubernetes"]

            [[repo]]
            path = "acme/site"
            order = ["kubernetes", "podman"]
            "#,
        );
        assert_eq!(
            p.order_for("personal", None, &declared),
            names(&["kubernetes", "podman"])
        );
        assert_eq!(
            p.order_for("work", Some(Path::new("/src/blog")), &declared),
            names(&["podman", "kubernetes"])
        );
        assert_eq!(
            p.order_for("work", Some(Path::new("/src/acme/site")), &declared),
            names(&["kubernetes", "podman"])
        );
    }

    #[test]
    fn an_order_is_refused_unless_it_names_each_declared_runtime_once() {
        let declared = names(&["podman", "kubernetes"]);
        validate_order(&Placement::default(), &declared).unwrap();
        validate_order(&parse("order = [\"kubernetes\", \"podman\"]"), &declared).unwrap();

        let unknown = validate_order(
            &parse("order = [\"podman\", \"kubernetes\", \"apple\"]"),
            &declared,
        )
        .unwrap_err();
        assert_eq!(
            unknown,
            "[placement] order names \"apple\", which no [runtime.apple] table declares: \
             declare it, or take it out of the list"
        );
        let left_out = validate_order(&parse("order = [\"kubernetes\"]"), &declared).unwrap_err();
        assert_eq!(
            left_out,
            "[placement] order leaves out [runtime.podman]: an order lists every runtime the \
             node declares, in the order sessions try them"
        );
        let twice = validate_order(
            &parse("order = [\"podman\", \"kubernetes\", \"podman\"]"),
            &declared,
        )
        .unwrap_err();
        assert_eq!(twice, "[placement] order names \"podman\" twice");

        let channel =
            validate_order(&parse("[channel.work]\norder = [\"podman\"]"), &declared).unwrap_err();
        assert!(
            channel.starts_with("[placement.channel.work] order leaves out [runtime.kubernetes]"),
            "{channel}"
        );
        let repo = validate_order(
            &parse("[[repo]]\npath = \"acme/site\"\norder = [\"podman\", \"qemu\"]"),
            &declared,
        )
        .unwrap_err();
        assert!(
            repo.starts_with("[[placement.repo]] acme/site order names \"qemu\""),
            "{repo}"
        );
        // A node with no runtime has nothing to order.
        let nothing = validate_order(&parse("order = [\"podman\"]"), &[]).unwrap_err();
        assert!(nothing.contains("no [runtime.podman] table"), "{nothing}");
    }

    #[test]
    fn validation_refuses_a_memory_floor_that_is_not_a_size() {
        validate(&parse("[channel.x.require]\nmemory = \"4Gi\"")).unwrap();
        validate(&parse(
            "[[repo]]\npath = \"a/b\"\n[repo.require]\nmemory = \"512Mi\"",
        ))
        .unwrap();
        for bad in ["0", "4GiB", "lots"] {
            let why = validate(&parse(&format!(
                "[[repo]]\npath = \"a/b\"\n[repo.require]\nmemory = \"{bad}\""
            )))
            .unwrap_err();
            assert!(why.contains("require.memory"), "{bad}: {why}");
            assert!(why.contains("repo a/b"), "{bad}: {why}");
        }
    }
}
