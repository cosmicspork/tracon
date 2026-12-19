//! Every driver this build carries. Adding a runtime is a module under
//! `driver/` and a line in [`DRIVERS`]; removing one is the reverse.

use std::sync::Arc;

use super::{Described, Driver};
use crate::config::Config;

/// What the node lends every driver it builds.
#[derive(Clone, Default)]
pub struct Ctx {
    /// The node's per-client egress grants, which a driver's builder holds a
    /// build's network to.
    pub grants: crate::gateway::proxy::Grants,
}

/// Build a driver for the node `cfg` configures. It cannot fail: what a
/// runtime lacks (a binary, a daemon, a credential) its checks report, and
/// the node refuses sessions on them rather than refusing to start.
pub type Build = fn(&Arc<Config>, &Ctx) -> Arc<dyn Driver>;

/// One driver, as the registry knows it.
pub struct Def {
    /// Its name: the `driver` a runtime's table names, and the table's own
    /// name (`[runtime.podman]`).
    pub name: &'static str,
    pub described: &'static Described,
    pub build: Build,
    /// Its `[runtime.<name>]` table: the keys in it, how they are read and
    /// checked, and the guards on them.
    pub table: &'static crate::config::runtimes::Table,
}

pub const DRIVERS: &[Def] = &[
    super::podman::DEF,
    super::apple::DEF,
    super::kubernetes::DEF,
    super::sprites::DEF,
];

/// The driver called `name`.
pub fn find(name: &str) -> Option<&'static Def> {
    DRIVERS.iter().find(|def| def.name == name)
}

/// Every driver's name, in the order they are registered.
pub fn names() -> Vec<&'static str> {
    DRIVERS.iter().map(|def| def.name).collect()
}

/// `names` as a sentence lists them, the last after `last`: "podman, apple
/// or kubernetes".
pub fn listed(names: &[&str], last: &str) -> String {
    match names.split_last() {
        Some((tail, [])) => tail.to_string(),
        Some((tail, rest)) => format!("{} {last} {tail}", rest.join(", ")),
        None => String::new(),
    }
}

/// The driver whose runtime is `kind`.
pub fn of(kind: crate::provider::ProviderKind) -> Option<&'static Def> {
    DRIVERS.iter().find(|def| def.described.kind == kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_driver_is_found_by_its_name_and_its_kind() {
        for def in DRIVERS {
            assert_eq!(find(def.name).unwrap().name, def.name);
            assert_eq!(of(def.described.kind).unwrap().name, def.name);
            assert_eq!(def.described.kind.as_str(), def.name);
        }
        assert!(find("nothing").is_none());
    }

    /// `ProviderKind` is what stored data (`runs_on`, `execute_on`, check
    /// evidence) and the mesh wire spell a runtime as: every one it parses
    /// is a driver's, and every driver's is one it parses.
    #[test]
    fn every_stored_runtime_name_is_a_drivers() {
        for name in ["podman", "apple", "kubernetes", "sprites"] {
            let kind = crate::provider::ProviderKind::parse(name).unwrap();
            assert_eq!(of(kind).map(|def| def.name), Some(name));
        }
        for def in DRIVERS {
            assert_eq!(
                crate::provider::ProviderKind::parse(def.name),
                Some(def.described.kind)
            );
        }
    }

    #[test]
    fn names_are_listed_as_a_sentence() {
        assert_eq!(
            listed(&names(), "or"),
            "podman, apple, kubernetes or sprites"
        );
        assert_eq!(listed(&["one"], "or"), "one");
        assert_eq!(listed(&[], "or"), "");
    }
}
