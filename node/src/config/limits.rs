//! What a session gets on each runtime, spelled the same way on every one
//! (#1282): `memory`, `cpu`, `max_sessions` and the rest of the common keys
//! under each runtime's table (`runtimes::Common`), with sizes (`"512M"`,
//! `"2G"`) read by [`parse_size`] alone.
//!
//! Every key is held by its runtime or refused at load: none is accepted
//! and then ignored without a word. Each driver checks its own table and
//! says what it holds (`runtimes::Table::settle`); what is shared by every
//! runtime is checked here and in `runtimes`.
//!
//! The spellings before them (a driver's own, such as a key it renamed) are
//! rewritten by [`migrate`] at start, keeping the file's comments; every
//! load migrates the text it reads the same way in memory, so they are still
//! read for one release even where the file cannot be written back.

use serde::Serialize;
use toml_edit::{DocumentMut, Item};

use super::Config;

/// A size in bytes: a whole number, optionally followed by `K`, `M`, `G` or
/// `T` (binary: `1K` is 1024), and optionally `i` and `B` after it (`2Gi`,
/// `512MB` and `512MiB` read as `512M`). Zero is refused: no sandbox runs in
/// none.
pub fn parse_size(value: &str) -> Result<u64, String> {
    let bad = || {
        format!(
            "{value:?} is not a size: write a whole number and a unit, such as \"512M\" or \"2G\""
        )
    };
    let text = value.trim();
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(digits);
    let number: u64 = number.parse().map_err(|_| bad())?;
    let unit = unit.trim_start();
    let unit = unit
        .strip_suffix('B')
        .or_else(|| unit.strip_suffix('b'))
        .unwrap_or(unit);
    let unit = unit.strip_suffix('i').unwrap_or(unit);
    let shift = match unit {
        "" => 0,
        "K" | "k" => 10,
        "M" | "m" => 20,
        "G" | "g" => 30,
        "T" | "t" => 40,
        _ => return Err(bad()),
    };
    let bytes = number.checked_shl(shift).filter(|b| b >> shift == number);
    match bytes {
        Some(0) => Err(format!("{value:?} is zero")),
        Some(bytes) => Ok(bytes),
        None => Err(bad()),
    }
}

/// `bytes` as the largest whole binary unit that holds it exactly, as
/// Podman and `container` take a size (`2G`, `1536M`).
pub fn spell(bytes: u64) -> String {
    for (shift, unit) in [(40, "T"), (30, "G"), (20, "M"), (10, "K")] {
        if bytes.is_multiple_of(1 << shift) {
            return format!("{}{unit}", bytes >> shift);
        }
    }
    bytes.to_string()
}

/// `bytes` as a Kubernetes quantity (`2Gi`, `1536Mi`).
pub fn quantity(bytes: u64) -> String {
    let spelled = spell(bytes);
    match spelled.ends_with(['K', 'M', 'G', 'T']) {
        true => format!("{spelled}i"),
        false => spelled,
    }
}

/// A CPU count as millicores, or why it is not one.
pub fn millis(key: &str, cpu: f64) -> Result<u32, String> {
    if !cpu.is_finite() || cpu <= 0.0 || cpu > 1024.0 {
        return Err(format!("{key} = {cpu} is not a number of CPUs above zero"));
    }
    Ok((cpu * 1000.0).round().max(1.0) as u32)
}

/// One table's `memory` in bytes, or `None` when empty.
pub fn memory(key: &str, value: &str) -> Result<Option<u64>, String> {
    match value.trim() {
        "" => Ok(None),
        size => parse_size(size)
            .map(Some)
            .map_err(|e| format!("{key}: {e}")),
    }
}

/// `max_checks` when it is not set: two checks at once on a machine.
pub const DEFAULT_MAX_CHECKS: u32 = 2;

/// Refuse a limit nothing would hold: the harness's share, and each
/// repository's figures, a repository's own `memory` above the ceiling the
/// node's runtimes set for it (each one's `max_memory`) among them.
pub fn apply(config: &mut Config) -> Result<(), String> {
    memory("sandbox.harness_memory", &config.sandbox.harness_memory)?;
    // Each runtime's: a repository's sessions may be placed on any of them.
    let ceilings: Vec<_> = config
        .runtime
        .all()
        .iter()
        .filter(|runtime| runtime.honours("max_memory"))
        .filter_map(|runtime| {
            parse_size(&runtime.common.max_memory)
                .ok()
                .map(|max| (runtime.key("max_memory"), max))
        })
        .collect();
    for repo in &config.repo {
        let key = format!("[[repo]] {} needs_memory", repo.path.display());
        memory(&key, &repo.needs_memory)?;
        let key = format!("[[repo]] {} memory", repo.path.display());
        if let Some(figure) = memory(&key, &repo.memory)? {
            for (bound, max) in &ceilings {
                if figure > *max {
                    return Err(format!(
                        "{key} = {:?} is above {bound} ({}): raise {bound} or give the \
                         repository less",
                        repo.memory.trim(),
                        spell(*max)
                    ));
                }
            }
        }
        if let Some(cpu) = repo.needs_cpu {
            millis(&format!("[[repo]] {} needs_cpu", repo.path.display()), cpu)?;
        }
    }
    Ok(())
}

impl Config {
    /// The runtime the node tries first: the first `[placement] order`
    /// names, else the first table declared.
    pub fn primary_runtime(&self) -> Option<&crate::config::runtimes::Declared> {
        self.runtime.first_in(&self.placement.order)
    }

    /// The most sessions at once on this node's own runtime (the first it
    /// tries, on a node with several): its table's `max_sessions`. Unset,
    /// or with no runtime: no limit of the node's own.
    pub fn local_max_sessions(&self) -> Option<u32> {
        crate::provider::described::figures(self).and_then(|figures| figures.max_sessions)
    }

    /// The most check and preparation sandboxes at once on this node's own
    /// machine (the runtime's `max_checks`, 2 when unset, never under 1);
    /// `None` on a runtime whose machines say themselves when they have no
    /// room (a cluster's), or with no runtime.
    pub fn local_max_checks(&self) -> Option<u32> {
        crate::provider::described::figures(self).and_then(|figures| figures.max_checks)
    }
}

/// One key [`migrate`] moved: where it was and where it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Renamed {
    pub from: String,
    pub to: String,
}

/// The name a migrated file's original is kept under: `node.toml.pre-limits`
/// (`legacy::config_backup_path`).
pub const MIGRATION: &str = "limits";

/// What Settings says of that migration.
pub const MIGRATION_SUMMARY: &str =
    "Limits were renamed to memory, cpu, disk and max_sessions under each runtime's table (#1282).";

/// `text` with every old spelling of a limit rewritten to the new one,
/// comments and layout kept, and what was renamed; `None` when the file
/// names none, or does not parse (the ordinary load says why). Each
/// runtime's table is its driver's to rewrite (`runtimes::Table::rename`);
/// a table no driver this build carries is left as written.
pub fn migrate(text: &str) -> Option<(String, Vec<Renamed>)> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let mut renamed = Vec::new();
    if let Some(runtime) = doc.get_mut("runtime").and_then(Item::as_table_mut) {
        for (name, item) in runtime.iter_mut() {
            let Some(def) = crate::driver::registry::find(name.get()) else {
                continue;
            };
            let Some(table) = item.as_table_mut() else {
                continue;
            };
            for (from, to) in (def.table.rename)(table) {
                renamed.push(Renamed {
                    from: format!("runtime.{}.{from}", name.get()),
                    to: format!("runtime.{}.{to}", name.get()),
                });
            }
        }
    }
    (!renamed.is_empty()).then(|| (doc.to_string(), renamed))
}

/// Move `from` to `to` within `table`, keeping its comments, unless `to` is
/// already there; `true` when it moved.
pub fn rename(table: &mut toml_edit::Table, from: &str, to: &str) -> bool {
    if table.contains_key(to) || !table.contains_key(from) {
        return false;
    }
    let decor = table.key(from).map(|k| k.leaf_decor().clone());
    let Some(item) = table.remove(from) else {
        return false;
    };
    table.insert(to, item);
    if let (Some(decor), Some(mut key)) = (decor, table.key_mut(to)) {
        *key.leaf_decor_mut() = decor;
    }
    true
}

/// Run [`migrate`] on the file at `path` and write it back, the original
/// kept beside it as `node.toml.pre-limits` and each renamed key logged.
/// Returns the text the node loads either way.
pub fn migrate_file(path: &std::path::Path, text: String) -> String {
    let Some((migrated, renamed)) = migrate(&text) else {
        return text;
    };
    let keys = renamed
        .iter()
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect::<Vec<_>>()
        .join(", ");
    let backup = crate::legacy::config_backup_path(path, MIGRATION);
    let written = (|| {
        if !backup.exists() {
            std::fs::copy(path, &backup)?;
        }
        std::fs::write(path, &migrated)
    })();
    match written {
        Ok(()) => tracing::warn!(
            path = %path.display(),
            backup = %backup.display(),
            "node.toml spelled limits the old way; renamed {keys}"
        ),
        Err(error) => tracing::warn!(
            path = %path.display(),
            %error,
            "node.toml spells limits the old way ({keys}); they are read as before, but the \
             file could not be rewritten"
        ),
    }
    migrated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_size_syntax_reads_every_size() {
        assert_eq!(parse_size("512M"), Ok(512 << 20));
        assert_eq!(parse_size("2G"), Ok(2 << 30));
        assert_eq!(parse_size("2Gi"), Ok(2 << 30));
        assert_eq!(parse_size("512MiB"), Ok(512 << 20));
        assert_eq!(parse_size("1T"), Ok(1 << 40));
        assert_eq!(parse_size("4096"), Ok(4096));
        assert_eq!(parse_size(" 3g "), Ok(3 << 30));
        for bad in ["", "G", "1.5G", "-1G", "2X", "0", "0G", "99999999999999T"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
        assert_eq!(spell(2 << 30), "2G");
        assert_eq!(spell(1536 << 20), "1536M");
        assert_eq!(quantity(2 << 30), "2Gi");
    }

    /// The `[digitalocean]` table is ignored at load now, so its old
    /// spellings are left as written rather than moved.
    #[test]
    fn digitaloceans_old_spellings_are_left_alone() {
        let text = r#"[digitalocean]
limit = 5
templates = "peer"
builder = "amd64-box"
base_template = "coding-base-2"
"#;
        assert!(migrate(text).is_none());
        let both = format!("{text}\n[runtime.apple]\ncpus = 2\n");
        let (out, renamed) = migrate(&both).unwrap();
        let froms: Vec<_> = renamed.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(froms, ["runtime.apple.cpus"]);
        assert!(
            out.contains("[digitalocean]\nlimit = 5\ntemplates = \"peer\""),
            "{out}"
        );
    }

    #[test]
    fn old_spellings_are_rewritten_keeping_comments() {
        let text = r#"# my node
[runtime.apple]
# how many VMs
limit = 3 # at most
cpus = 2

[runtime.kubernetes.resources.session]
memory_limit = "6Gi"   # browsers
cpu_request = "500m"
memory_request = "1Gi"
"#;
        let (out, renamed) = migrate(text).unwrap();
        let froms: Vec<_> = renamed.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(
            froms,
            [
                "runtime.apple.limit",
                "runtime.apple.cpus",
                "runtime.kubernetes.resources.session.memory_limit",
                "runtime.kubernetes.resources.session.cpu_request",
            ]
        );
        assert!(out.contains("# my node"), "{out}");
        assert!(
            out.contains("# how many VMs\nmax_sessions = 3 # at most"),
            "{out}"
        );
        assert!(out.contains("cpu = 2"), "{out}");
        let v: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(v["runtime"]["kubernetes"]["memory"].as_str(), Some("6G"));
        assert_eq!(v["runtime"]["kubernetes"]["cpu"].as_float(), Some(0.5));
        assert_eq!(
            v["runtime"]["kubernetes"]["resources"]["session"]["memory_request"].as_str(),
            Some("1Gi")
        );
        // Once only: the migrated file names nothing old.
        assert!(migrate(&out).is_none());
    }

    #[test]
    fn a_decimal_quantity_stays_where_it_is() {
        let text = "[runtime.kubernetes.resources.session]\nmemory_limit = \"4G\"\n";
        assert!(migrate(text).is_none());
        assert!(migrate("[runtime.podman]\nmax_sessions = 2\n").is_none());
    }

    #[test]
    fn a_key_no_runtime_holds_is_refused() {
        let path = std::path::Path::new("node.toml");
        for (text, says) in [
            ("[runtime.podman]\ndisk = \"10G\"\n", "runtime.podman.disk"),
            ("[runtime.apple]\ndisk = \"10G\"\n", "runtime.apple.disk"),
            ("[runtime.apple]\ncpu = 1.5\n", "whole CPUs"),
            ("[runtime.podman]\nmemory = \"lots\"\n", "runtime.podman.memory"),
            ("[runtime.podman]\nmax_sessions = 0\n", "max_sessions is 0"),
            (
                "[runtime.kubernetes]\nmemory = \"2G\"\n[runtime.kubernetes.resources.session]\nmemory_limit = \"3Gi\"\n",
                "keep memory",
            ),
        ] {
            let error = Config::from_toml(text, path).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
    }

    /// A repository's figure is held to the declared runtime's own ceiling,
    /// and to no other runtime's.
    #[test]
    fn a_repositorys_figure_is_held_within_its_runtimes_bounds() {
        let path = std::path::Path::new("node.toml");
        for (text, says) in [
            (
                "[runtime.apple]\nmax_memory = \"8G\"\n[[repo]]\npath = \"/r/tracon\"\nmemory = \"12G\"\n",
                "[[repo]] /r/tracon memory = \"12G\" is above runtime.apple.max_memory (8G)",
            ),
            (
                "[runtime.podman]\nmax_memory = \"8G\"\n[[repo]]\npath = \"/r/tracon\"\nmemory = \"12G\"\n",
                "[[repo]] /r/tracon memory = \"12G\" is above runtime.podman.max_memory (8G)",
            ),
            (
                "[runtime.podman]\nmin_memory = \"4G\"\nmax_memory = \"2G\"\n",
                "runtime.podman.min_memory is above runtime.podman.max_memory",
            ),
            (
                "[runtime.apple]\nmemory = \"1G\"\nmin_memory = \"2G\"\n",
                "runtime.apple.memory is below runtime.apple.min_memory",
            ),
            ("[sandbox]\nharness_memory = \"lots\"\n", "sandbox.harness_memory"),
        ] {
            let error = Config::from_toml(text, path).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        // A runtime with no ceiling of its own holds none, whatever another
        // runtime's table would have said.
        Config::from_toml(
            "[runtime.kubernetes]\n[[repo]]\npath = \"/r/m\"\nmemory = \"12G\"\n",
            path,
        )
        .unwrap();
        Config::from_toml("[[repo]]\npath = \"/r/m\"\nmemory = \"12G\"\n", path).unwrap();
    }
}
