//! What a session gets on each runtime, spelled the same way on every one
//! (#1282): `memory`, `cpu`, `disk` and `max_sessions` under
//! `[runtime.podman]`, `[runtime.apple]`, `[runtime.kubernetes]` and
//! `[digitalocean]`, with sizes (`"512M"`, `"2G"`) read by [`parse_size`]
//! alone.
//!
//! Every key is held by its runtime or refused at load ([`validate`]): none
//! is accepted and then ignored. Podman takes `--memory` and `--cpus`;
//! Apple's VMs their memory and whole CPUs; a Kubernetes session pod its
//! memory limit, CPU request and ephemeral-storage limit; DigitalOcean
//! chooses the cheapest size with at least the memory and vCPUs asked. A
//! disk size is refused where nothing holds a sandbox to one (Podman, whose
//! storage drivers do not all take one; Apple, whose VM disk is its image's;
//! DigitalOcean, whose size catalog does not say).
//!
//! The spellings before them (`[runtime.apple] limit` and `cpus`,
//! `[digitalocean] limit`, `[placement] local_limit`, and
//! `[runtime.kubernetes.resources.session] memory_limit` and `cpu_request`
//! in whole binary units) are rewritten by [`migrate`] at start, keeping the
//! file's comments; every load migrates the text it reads the same way in
//! memory, so they are still read for one release even where the file
//! cannot be written back.

use serde::Serialize;
use toml_edit::{DocumentMut, Item, Table};

use super::{Config, RuntimeKind};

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
fn quantity(bytes: u64) -> String {
    let spelled = spell(bytes);
    match spelled.ends_with(['K', 'M', 'G', 'T']) {
        true => format!("{spelled}i"),
        false => spelled,
    }
}

/// A CPU count as millicores, or why it is not one.
fn millis(key: &str, cpu: f64) -> Result<u32, String> {
    if !cpu.is_finite() || cpu <= 0.0 || cpu > 1024.0 {
        return Err(format!("{key} = {cpu} is not a number of CPUs above zero"));
    }
    Ok((cpu * 1000.0).round().max(1.0) as u32)
}

/// One table's `memory` in bytes, or `None` when empty.
fn memory(key: &str, value: &str) -> Result<Option<u64>, String> {
    match value.trim() {
        "" => Ok(None),
        size => parse_size(size)
            .map(Some)
            .map_err(|e| format!("{key}: {e}")),
    }
}

/// `max_checks` when it is not set: two checks at once on a machine.
pub const DEFAULT_MAX_CHECKS: u32 = 2;

/// Refuse a limit no runtime would hold, and write the ones Kubernetes
/// holds into the session pod's sizing: `memory` over
/// `resources.session.memory_limit` (with the request lowered to it when it
/// was left to its default and is above it), `cpu` over `cpu_request`, and
/// `disk` as the ephemeral-storage limit.
pub fn apply(config: &mut Config) -> Result<(), String> {
    let podman = &config.runtime.podman;
    memory("runtime.podman.memory", &podman.memory)?;
    if let Some(cpu) = podman.cpu {
        millis("runtime.podman.cpu", cpu)?;
    }
    if !podman.disk.trim().is_empty() {
        return Err(
            "runtime.podman.disk: Podman cannot hold a sandbox to a disk size on every \
             storage driver, so it is refused rather than ignored; leave it out"
                .into(),
        );
    }

    let apple = &config.runtime.apple;
    memory("runtime.apple.memory", &apple.memory)?;
    if let Some(cpu) = apple.cpu {
        if cpu < 1.0 || cpu.fract() != 0.0 {
            return Err(format!(
                "runtime.apple.cpu = {cpu}: a VM takes whole CPUs, at least 1"
            ));
        }
    }
    if !apple.disk.trim().is_empty() {
        return Err(
            "runtime.apple.disk: a sandbox VM's disk is its image's, so it is refused \
             rather than ignored; leave it out"
                .into(),
        );
    }

    let digitalocean = &config.digitalocean;
    memory("digitalocean.memory", &digitalocean.memory)?;
    if let Some(cpu) = digitalocean.cpu {
        millis("digitalocean.cpu", cpu)?;
    }
    if !digitalocean.disk.trim().is_empty() {
        return Err(
            "digitalocean.disk: DigitalOcean's size catalog says nothing of disk, so a \
             size cannot be chosen for one; it is refused rather than ignored"
                .into(),
        );
    }

    for (key, limit) in [
        (
            "runtime.podman.max_sessions",
            config.runtime.podman.max_sessions,
        ),
        (
            "runtime.apple.max_sessions",
            config.runtime.apple.max_sessions,
        ),
        (
            "runtime.kubernetes.max_sessions",
            config.runtime.kubernetes.max_sessions,
        ),
        ("placement.local_limit", config.placement.local_limit),
    ] {
        if limit == Some(0) {
            return Err(format!("{key} is 0: leave it out for no limit"));
        }
    }

    memory("runtime.harness_memory", &config.runtime.harness_memory)?;
    for (kind, default, min, max) in [
        (
            "podman",
            &config.runtime.podman.memory,
            &config.runtime.podman.min_memory,
            &config.runtime.podman.max_memory,
        ),
        ("apple", &apple.memory, &apple.min_memory, &apple.max_memory),
    ] {
        let min_key = format!("runtime.{kind}.min_memory");
        let max_key = format!("runtime.{kind}.max_memory");
        let default = memory(&format!("runtime.{kind}.memory"), default)?;
        let min = memory(&min_key, min)?;
        let max = memory(&max_key, max)?;
        if let (Some(min), Some(max)) = (min, max) {
            if min > max {
                return Err(format!("{min_key} is above {max_key}"));
            }
        }
        if let (Some(default), Some(min)) = (default, min) {
            if default < min {
                return Err(format!("runtime.{kind}.memory is below {min_key}"));
            }
        }
        if let (Some(default), Some(max)) = (default, max) {
            if default > max {
                return Err(format!("runtime.{kind}.memory is above {max_key}"));
            }
        }
    }
    let (bound, max) = match config.runtime.kind {
        RuntimeKind::Apple => ("runtime.apple.max_memory", &apple.max_memory),
        _ => (
            "runtime.podman.max_memory",
            &config.runtime.podman.max_memory,
        ),
    };
    let max = parse_size(max).ok();
    for repo in &config.repo {
        let key = format!("[[repo]] {} needs_memory", repo.path.display());
        memory(&key, &repo.needs_memory)?;
        let key = format!("[[repo]] {} memory", repo.path.display());
        if let (Some(figure), Some(max)) = (memory(&key, &repo.memory)?, max) {
            if figure > max {
                return Err(format!(
                    "{key} = {:?} is above {bound} ({}): raise {bound} or give the \
                     repository less",
                    repo.memory.trim(),
                    spell(max)
                ));
            }
        }
        if let Some(cpu) = repo.needs_cpu {
            millis(&format!("[[repo]] {} needs_cpu", repo.path.display()), cpu)?;
        }
    }

    let k = &mut config.runtime.kubernetes;
    let session = &mut k.resources.session;
    if let Some(bytes) = memory("runtime.kubernetes.memory", &k.memory)? {
        if session.memory_limit.is_some() {
            return Err(
                "runtime.kubernetes.memory and [runtime.kubernetes.resources.session] \
                 memory_limit both size a session's memory; keep memory"
                    .into(),
            );
        }
        session.memory_limit = Some(quantity(bytes));
        let default_request = 1u64 << 30;
        if session.memory_request.is_none() && bytes < default_request {
            session.memory_request = Some(quantity(bytes));
        }
    }
    if let Some(cpu) = k.cpu {
        let millis = millis("runtime.kubernetes.cpu", cpu)?;
        if session.cpu_request.is_some() {
            return Err(
                "runtime.kubernetes.cpu and [runtime.kubernetes.resources.session] \
                 cpu_request both size a session's CPU; keep cpu"
                    .into(),
            );
        }
        session.cpu_request = Some(format!("{millis}m"));
    }
    k.resources.session_disk = memory("runtime.kubernetes.disk", &k.disk)?.map(quantity);
    Ok(())
}

impl Config {
    /// The most sessions at once on this node's own runtime: its table's
    /// `max_sessions`, else `[placement] local_limit` (read for one
    /// release). Unset: no limit of the node's own.
    pub fn local_max_sessions(&self) -> Option<u32> {
        let own = match self.runtime.kind {
            RuntimeKind::Podman => self.runtime.podman.max_sessions,
            RuntimeKind::Apple => self.runtime.apple.max_sessions,
            RuntimeKind::Kubernetes => self.runtime.kubernetes.max_sessions,
        };
        own.or(self.placement.local_limit)
    }

    /// The most check and preparation sandboxes at once on this node's own
    /// machine (`[runtime.apple]`/`[runtime.podman] max_checks`, 2 when
    /// unset, never under 1); `None` on Kubernetes, whose cluster says
    /// when it has no room (#1581).
    pub fn local_max_checks(&self) -> Option<u32> {
        let own = match self.runtime.kind {
            RuntimeKind::Podman => self.runtime.podman.max_checks,
            RuntimeKind::Apple => self.runtime.apple.max_checks,
            RuntimeKind::Kubernetes => return None,
        };
        Some(own.unwrap_or(DEFAULT_MAX_CHECKS).max(1))
    }

    /// What a Podman sandbox gets when its spec says nothing:
    /// `[runtime.podman] memory` and `cpu`.
    pub fn podman_resources(&self) -> crate::provider::Resources {
        let podman = &self.runtime.podman;
        crate::provider::Resources {
            cpu_millis: podman
                .cpu
                .and_then(|cpu| millis("runtime.podman.cpu", cpu).ok()),
            memory_bytes: parse_size(&podman.memory).ok(),
            disk_bytes: None,
        }
    }

    /// `[runtime.apple] memory` as `container` takes it (`2G`), or empty.
    pub fn apple_memory(&self) -> String {
        parse_size(&self.runtime.apple.memory)
            .map(spell)
            .unwrap_or_default()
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
pub const MIGRATION_SUMMARY: &str = "Limits were renamed to memory, cpu, disk and max_sessions \
     under each runtime's table, and DigitalOcean's template settings moved under \
     [digitalocean.templates] (#1282).";

/// `text` with every old spelling of a limit rewritten to the new one,
/// comments and layout kept, and what was renamed; `None` when the file
/// names none, or does not parse (the ordinary load says why). A value
/// the new key cannot hold as written (a Kubernetes quantity in decimal
/// units) is left where it is, under its old name, which is still read.
pub fn migrate(text: &str) -> Option<(String, Vec<Renamed>)> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let mut renamed = Vec::new();
    let kind = doc
        .get("runtime")
        .and_then(|r| r.get("kind"))
        .and_then(Item::as_str)
        .map(str::to_string);

    rename(
        &mut doc,
        &["runtime", "apple"],
        "limit",
        "max_sessions",
        &mut renamed,
    );
    rename(&mut doc, &["runtime", "apple"], "cpus", "cpu", &mut renamed);
    rename(
        &mut doc,
        &["digitalocean"],
        "limit",
        "max_sessions",
        &mut renamed,
    );

    // DigitalOcean's template settings group under `[digitalocean.templates]`:
    // where they come from (`templates`, a string before), the one peer to
    // take them from, and the runtime base they are rebased onto.
    for (from, to) in [
        ("templates", "source"),
        ("builder", "builder"),
        ("base_template", "base"),
    ] {
        let Some(table) = table_mut(&mut doc, &["digitalocean"]) else {
            break;
        };
        if table.get(from).is_none_or(|i| i.is_table_like())
            || table
                .get("templates")
                .and_then(Item::as_table_like)
                .is_some_and(|t| t.contains_key(to))
        {
            continue;
        }
        let decor = table.key(from).map(|k| k.leaf_decor().clone());
        let Some(item) = table.remove(from) else {
            continue;
        };
        let group = ensure_table(&mut doc, &["digitalocean", "templates"]);
        group.insert(to, item);
        if let (Some(decor), Some(mut key)) = (decor, group.key_mut(to)) {
            *key.leaf_decor_mut() = decor;
        }
        renamed.push(Renamed {
            from: format!("digitalocean.{from}"),
            to: format!("digitalocean.templates.{to}"),
        });
    }

    // `[placement] local_limit` capped the node's own runtime, whichever it
    // was: it moves to that runtime's table. On a Mac with an Apple limit of
    // its own, the smaller of the two is what held.
    let own = match kind.as_deref() {
        Some("kubernetes") => "kubernetes",
        Some("apple") => "apple",
        Some("podman") => "podman",
        // Left to the host's default: Apple on a Mac, Podman elsewhere.
        _ if cfg!(target_os = "macos") => "apple",
        _ => "podman",
    };
    if let Some(local) = table_mut(&mut doc, &["placement"]).and_then(|p| p.remove("local_limit")) {
        if let Some(limit) = local.as_integer() {
            let target = ensure_table(&mut doc, &["runtime", own]);
            let held = target
                .get("max_sessions")
                .and_then(Item::as_integer)
                .map_or(limit, |own| own.min(limit));
            target.insert("max_sessions", toml_edit::value(held));
            renamed.push(Renamed {
                from: "placement.local_limit".into(),
                to: format!("runtime.{own}.max_sessions"),
            });
        } else if let Some(placement) = table_mut(&mut doc, &["placement"]) {
            placement.insert("local_limit", local);
        }
    }

    // A session pod's memory limit and CPU request, when whole binary units
    // and whole millicores say them exactly.
    let session = ["runtime", "kubernetes", "resources", "session"];
    let memory_limit = table_mut(&mut doc, &session)
        .and_then(|t| t.get("memory_limit"))
        .and_then(Item::as_str)
        .and_then(binary_quantity);
    if let Some(size) = memory_limit {
        if let Some(t) = table_mut(&mut doc, &session) {
            t.remove("memory_limit");
        }
        ensure_table(&mut doc, &["runtime", "kubernetes"]).insert("memory", toml_edit::value(size));
        renamed.push(Renamed {
            from: "runtime.kubernetes.resources.session.memory_limit".into(),
            to: "runtime.kubernetes.memory".into(),
        });
    }
    let cpu_request = table_mut(&mut doc, &session)
        .and_then(|t| t.get("cpu_request"))
        .and_then(Item::as_str)
        .and_then(cpu_count);
    if let Some(cpu) = cpu_request {
        if let Some(t) = table_mut(&mut doc, &session) {
            t.remove("cpu_request");
        }
        let value = match cpu.fract() == 0.0 {
            true => toml_edit::value(cpu as i64),
            false => toml_edit::value(cpu),
        };
        ensure_table(&mut doc, &["runtime", "kubernetes"]).insert("cpu", value);
        renamed.push(Renamed {
            from: "runtime.kubernetes.resources.session.cpu_request".into(),
            to: "runtime.kubernetes.cpu".into(),
        });
    }

    (!renamed.is_empty()).then(|| (doc.to_string(), renamed))
}

/// A Kubernetes quantity in whole binary units (`4Gi`) as a size (`4G`).
fn binary_quantity(value: &str) -> Option<String> {
    let (number, unit) = value.trim().split_at(value.trim().len().checked_sub(2)?);
    if !matches!(unit, "Ki" | "Mi" | "Gi" | "Ti") || number.is_empty() {
        return None;
    }
    number.parse::<u64>().ok()?;
    Some(format!("{number}{}", &unit[..1]))
}

/// A CPU quantity (`250m`, `2`, `1.5`) as a count, when it is one.
fn cpu_count(value: &str) -> Option<f64> {
    let value = value.trim();
    let count = match value.strip_suffix('m') {
        Some(millis) => millis.parse::<u32>().ok()? as f64 / 1000.0,
        None => value.parse::<f64>().ok()?,
    };
    (count.is_finite() && count > 0.0).then_some(count)
}

fn table_mut<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> Option<&'a mut Table> {
    let mut table = doc.as_table_mut();
    for key in path {
        table = table.get_mut(key)?.as_table_mut()?;
    }
    Some(table)
}

/// The table at `path`, made (implicitly, so no empty header is written for
/// a parent) where it is missing.
fn ensure_table<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> &'a mut Table {
    let mut table = doc.as_table_mut();
    for (i, key) in path.iter().enumerate() {
        if !table.contains_key(key) {
            let mut fresh = Table::new();
            fresh.set_implicit(i + 1 < path.len());
            table.insert(key, Item::Table(fresh));
        }
        table = table[*key].as_table_mut().expect("a table");
    }
    table
}

/// Move `from` to `to` within the table at `path`, keeping its comments,
/// unless `to` is already there.
fn rename(doc: &mut DocumentMut, path: &[&str], from: &str, to: &str, renamed: &mut Vec<Renamed>) {
    let Some(table) = table_mut(doc, path) else {
        return;
    };
    if table.contains_key(to) || !table.contains_key(from) {
        return;
    }
    let decor = table.key(from).map(|k| k.leaf_decor().clone());
    let Some(item) = table.remove(from) else {
        return;
    };
    table.insert(to, item);
    if let (Some(decor), Some(mut key)) = (decor, table.key_mut(to)) {
        *key.leaf_decor_mut() = decor;
    }
    renamed.push(Renamed {
        from: format!("{}.{from}", path.join(".")),
        to: format!("{}.{to}", path.join(".")),
    });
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

    #[test]
    fn digitaloceans_template_settings_move_under_one_table() {
        let text = r#"[digitalocean]
# from the amd64 box
templates = "peer"
builder = "amd64-box"
base_template = "coding-base-2"
region = "sfo"
"#;
        let (out, renamed) = migrate(text).unwrap();
        let moved: Vec<_> = renamed
            .iter()
            .map(|r| (r.from.as_str(), r.to.as_str()))
            .collect();
        assert_eq!(
            moved,
            [
                ("digitalocean.templates", "digitalocean.templates.source"),
                ("digitalocean.builder", "digitalocean.templates.builder"),
                ("digitalocean.base_template", "digitalocean.templates.base"),
            ]
        );
        assert!(
            out.contains("[digitalocean.templates]\n# from the amd64 box\nsource = \"peer\""),
            "{out}"
        );
        assert!(migrate(&out).is_none());
        let path = std::path::Path::new("node.toml");
        let old = super::super::edit::load_text(text, path).unwrap();
        let new = Config::from_toml(&out, path).unwrap();
        assert_eq!(old.digitalocean, new.digitalocean);
        let templates = &new.digitalocean.templates;
        assert_eq!(
            templates.source,
            crate::provider::digitalocean::TemplateSource::Peer
        );
        assert_eq!(templates.builder, "amd64-box");
        assert_eq!(templates.base, "coding-base-2");
        assert_eq!(new.digitalocean.region, "sfo");
    }

    #[test]
    fn old_spellings_are_rewritten_keeping_comments() {
        let text = r#"# my node
[runtime]
kind = "kubernetes"

[runtime.apple]
# how many VMs
limit = 3 # at most
cpus = 2

[digitalocean]
limit = 5

[placement]
digitalocean = "overflow"
local_limit = 4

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
                "digitalocean.limit",
                "placement.local_limit",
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
        assert_eq!(v["digitalocean"]["max_sessions"].as_integer(), Some(5));
        assert_eq!(
            v["runtime"]["kubernetes"]["max_sessions"].as_integer(),
            Some(4)
        );
        assert_eq!(v["runtime"]["kubernetes"]["memory"].as_str(), Some("6G"));
        assert_eq!(v["runtime"]["kubernetes"]["cpu"].as_float(), Some(0.5));
        assert!(v["placement"].get("local_limit").is_none());
        assert_eq!(
            v["runtime"]["kubernetes"]["resources"]["session"]["memory_request"].as_str(),
            Some("1Gi")
        );
        // Once only: the migrated file names nothing old.
        assert!(migrate(&out).is_none());
        // The old file still loads as before: every load migrates it in
        // memory.
        let path = std::path::Path::new("node.toml");
        let old = super::super::edit::load_text(text, path).unwrap();
        let new = Config::from_toml(&out, path).unwrap();
        assert_eq!(old.local_max_sessions(), new.local_max_sessions());
        assert_eq!(new.local_max_sessions(), Some(4));
        assert_eq!(
            old.runtime.kubernetes.resources.session(),
            new.runtime.kubernetes.resources.session()
        );
        assert_eq!(old.digitalocean.max_sessions, new.digitalocean.max_sessions);
        assert_eq!(old.runtime.apple.cpu, Some(2.0));
    }

    #[test]
    fn a_decimal_quantity_stays_where_it_is() {
        let text = "[runtime.kubernetes.resources.session]\nmemory_limit = \"4G\"\n";
        assert!(migrate(text).is_none());
        assert!(migrate("[runtime]\nkind = \"podman\"\n").is_none());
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

    #[test]
    fn a_repositorys_figure_is_held_within_its_runtimes_bounds() {
        let path = std::path::Path::new("node.toml");
        for (text, says) in [
            (
                "[runtime]\nkind = \"apple\"\n[runtime.apple]\nmax_memory = \"8G\"\n[[repo]]\npath = \"/r/tracon\"\nmemory = \"12G\"\n",
                "[[repo]] /r/tracon memory = \"12G\" is above runtime.apple.max_memory (8G)",
            ),
            (
                "[runtime.podman]\nmin_memory = \"4G\"\nmax_memory = \"2G\"\n",
                "runtime.podman.min_memory is above runtime.podman.max_memory",
            ),
            (
                "[runtime.apple]\nmemory = \"1G\"\nmin_memory = \"2G\"\n",
                "runtime.apple.memory is below runtime.apple.min_memory",
            ),
            ("[runtime]\nharness_memory = \"lots\"\n", "runtime.harness_memory"),
        ] {
            let error = Config::from_toml(text, path).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        // Within bounds, and the other runtime's bound does not hold it.
        Config::from_toml(
            "[runtime.apple]\nmax_memory = \"8G\"\n[[repo]]\npath = \"/r/m\"\nmemory = \"12G\"\n",
            path,
        )
        .unwrap();
    }

    #[test]
    fn each_runtime_holds_what_it_is_given() {
        let path = std::path::Path::new("node.toml");
        let c = Config::from_toml(
            "[runtime.podman]\nmemory = \"2G\"\ncpu = 1.5\nmax_sessions = 3\n",
            path,
        )
        .unwrap();
        let r = c.podman_resources();
        assert_eq!(r.memory_bytes, Some(2 << 30));
        assert_eq!(r.cpu_millis, Some(1500));
        let c = Config::from_toml(
            "[runtime]\nkind = \"kubernetes\"\n[runtime.kubernetes]\nmemory = \"512M\"\nshm_size = \"256Mi\"\ncpu = 2\ndisk = \"20G\"\nmax_sessions = 6\n",
            path,
        )
        .unwrap();
        let session = c.runtime.kubernetes.resources.session();
        assert_eq!(session.memory_limit, "512Mi");
        assert_eq!(session.memory_request, "512Mi");
        assert_eq!(session.cpu_request, "2000m");
        assert_eq!(session.disk_limit.as_deref(), Some("20Gi"));
        assert_eq!(c.runtime.kubernetes.resources.command().disk_limit, None);
        assert_eq!(c.local_max_sessions(), Some(6));
        let c = Config::from_toml("[runtime.apple]\nmemory = \"2048M\"\ncpu = 2\n", path).unwrap();
        assert_eq!(c.apple_memory(), "2G");
    }
}
