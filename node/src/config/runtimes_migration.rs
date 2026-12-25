//! The move to `[runtime.<name>]` tables, made once at start as text: the
//! file is rewritten in place with its comments and everything else in it
//! kept, the original is kept beside it as `node.toml.pre-drivers`, and each
//! change is logged.
//!
//! A file is in the older shape when it sets a key this release moved
//! ([`MOVED`]), or has no `[runtime]` at all. It is in the new shape when a
//! runtime's table says `driver`, or `[runtime]` is there and empty (a node
//! with no runtime). A file with both is not migrated: its load refuses each
//! moved key by name (`runtimes::refuse_retired`).
//!
//! | Before | After |
//! |---|---|
//! | `[runtime] kind = "x"`, or none (Apple on a Mac, Podman elsewhere) | `[runtime.x]` with `driver = "x"`; another runtime's table commented out |
//! | `[runtime] local_sessions = false` | every runtime's table commented out, `[runtime]` left empty |
//! | `[placement] local_limit` | `[runtime.x] max_sessions`, unless that is set |
//! | `[boundary] podman`, `gateway_container` | `[runtime.podman] podman`, `gateway_name` |
//! | `[runtime] harness_memory`, `approved_images` | `[sandbox] harness_memory`, `approved_images` |

use toml_edit::{DocumentMut, Item, Table};

use crate::driver::registry;

/// The name a migrated file's original is kept under: `node.toml.pre-drivers`
/// (`config::config_backup_path`).
pub const MIGRATION: &str = "drivers";

/// What Settings says of that migration.
pub const MIGRATION_SUMMARY: &str = "Runtimes became [runtime.<name>] tables with a driver: \
     [runtime] kind and local_sessions, [placement] local_limit and [boundary] podman and \
     gateway_container moved.";

/// The keys this release moved, as `(table, key)`.
pub const MOVED: [(&str, &str); 7] = [
    ("runtime", "kind"),
    ("runtime", "local_sessions"),
    ("runtime", "harness_memory"),
    ("runtime", "approved_images"),
    ("placement", "local_limit"),
    ("boundary", "podman"),
    ("boundary", "gateway_container"),
];

/// The runtime a file that named no kind ran before this release: Apple
/// Containerization on a Mac, Podman elsewhere. Read here and nowhere else:
/// a node chooses no runtime from its host any more.
fn for_host(mac: bool) -> &'static str {
    match mac {
        true => "apple",
        false => "podman",
    }
}

/// `text` in the new shape, comments and layout kept, with a line for each
/// change; `None` when it is in the new shape already, holds both shapes
/// (the load refuses it), or does not parse (the load says why).
pub fn migrate(text: &str) -> Option<(String, Vec<String>)> {
    migrate_on(text, cfg!(target_os = "macos"))
}

/// The moved keys `doc` sets, as `(table, key)`.
fn moved(doc: &DocumentMut) -> Vec<(&'static str, &'static str)> {
    MOVED
        .into_iter()
        .filter(|(table, key)| {
            doc.get(table)
                .and_then(Item::as_table_like)
                .and_then(|t| t.get(key))
                .is_some_and(|item| !item.is_table())
        })
        .collect()
}

/// Whether a runtime's table in `doc` says `driver`, which only the new
/// shape does.
fn says_driver(doc: &DocumentMut) -> bool {
    doc.get("runtime")
        .and_then(Item::as_table_like)
        .is_some_and(|runtime| {
            runtime.iter().any(|(_, item)| {
                item.as_table_like()
                    .is_some_and(|table| table.contains_key("driver"))
            })
        })
}

fn migrate_on(text: &str, mac: bool) -> Option<(String, Vec<String>)> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let moved = moved(&doc);
    // Moving nothing, a file with `[runtime]` declares what it says; with
    // the new shape's `driver` beside a moved key, it is in both, and its
    // load refuses each moved key by name.
    if (moved.is_empty() && doc.contains_key("runtime")) || (!moved.is_empty() && says_driver(&doc))
    {
        return None;
    }
    let mut said = Vec::new();
    let mut commented = Vec::new();

    let runtime_item = doc.entry("runtime").or_insert_with(|| {
        let mut fresh = Table::new();
        fresh.set_implicit(true);
        Item::Table(fresh)
    });
    let Some(runtime) = runtime_item.as_table_mut() else {
        // `runtime = …` that is no table: the load says what is wrong.
        return None;
    };
    let named = runtime
        .get("kind")
        .and_then(Item::as_str)
        .map(str::to_string);
    let kind = match named.as_deref() {
        Some(kind) if registry::find(kind).is_some() => kind.to_string(),
        // A kind no driver has: left for the load to refuse by name.
        Some(_) => return None,
        None => for_host(mac).to_string(),
    };
    let local = runtime
        .get("local_sessions")
        .and_then(Item::as_bool)
        .unwrap_or(true);
    let kind_decor = runtime.key("kind").map(|key| key.leaf_decor().clone());
    if runtime.remove("kind").is_some() {
        said.push(format!(
            "[runtime] kind = \"{kind}\" became [runtime.{kind}] driver = \"{kind}\""
        ));
    }
    if let Some(item) = runtime.remove("local_sessions") {
        match local {
            true => said.push(
                "[runtime] local_sessions = true is gone: a declared runtime runs sessions".into(),
            ),
            false => commented.push(format!(
                "[runtime] local_sessions = {}",
                item.as_value()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
                    .trim()
            )),
        }
    }
    let harness_memory = runtime.remove("harness_memory");
    let approved_images = runtime.remove("approved_images");

    // Every other runtime's table, and on a node with no runtime its own too,
    // goes out as comments: nothing is reinterpreted, and nothing is lost.
    let others: Vec<String> = runtime
        .iter()
        .filter(|(name, item)| item.is_table() && (!local || *name != kind.as_str()))
        .map(|(name, _)| name.to_string())
        .collect();
    let mut blocks = Vec::new();
    for name in &others {
        if let Some(item) = runtime.remove(name) {
            blocks.push(rendered(name, item));
            said.push(match local {
                true => format!(
                    "[runtime.{name}] was not this node's runtime ({kind}); it is commented out"
                ),
                false => format!(
                    "[runtime.{name}] is commented out: [runtime] local_sessions = false, so \
                     this node declares no runtime"
                ),
            });
        }
    }
    let had_values = runtime.iter().any(|(_, item)| !item.is_table());
    let commented_header = runtime
        .decor()
        .prefix()
        .and_then(|prefix| prefix.as_str())
        .is_some_and(|prefix| prefix.contains('#'));

    if local {
        let table = runtime.entry(&kind).or_insert_with(|| {
            said.push(format!("[runtime.{kind}] was added: this node runs {kind}"));
            Item::Table(Table::new())
        });
        let table = table.as_table_mut()?;
        table.set_implicit(false);
        put_first(table, "driver", toml_edit::value(kind.as_str()), kind_decor);
        runtime.set_implicit(!had_values && !commented_header);
    } else {
        // An empty `[runtime]` is how the file says it declares none.
        runtime.set_implicit(false);
        said.push("[runtime] is left empty: this node runs no sandboxes".into());
    }

    move_shared(&mut doc, "harness_memory", harness_memory, &mut said);
    move_shared(&mut doc, "approved_images", approved_images, &mut said);

    if let Some(limit) = table_mut(&mut doc, "placement").and_then(|p| p.remove("local_limit")) {
        let value = item_text(&limit);
        let target = local
            .then(|| table_mut(&mut doc, "runtime").and_then(|r| r.get_mut(&kind)))
            .flatten()
            .and_then(Item::as_table_mut);
        match target {
            Some(table) if table.contains_key("max_sessions") => {
                commented.push(format!("[placement] local_limit = {value}"));
                said.push(format!(
                    "[placement] local_limit = {value} was dropped: [runtime.{kind}] \
                     max_sessions is set and holds"
                ));
            }
            Some(table) => {
                table.insert("max_sessions", limit);
                said.push(format!(
                    "[placement] local_limit = {value} became [runtime.{kind}] max_sessions"
                ));
            }
            None => {
                commented.push(format!("[placement] local_limit = {value}"));
                said.push(format!(
                    "[placement] local_limit = {value} was dropped: this node declares no runtime"
                ));
            }
        }
    }

    for (key, to) in [("podman", "podman"), ("gateway_container", "gateway_name")] {
        let Some(item) = table_mut(&mut doc, "boundary").and_then(|b| b.remove(key)) else {
            continue;
        };
        let value = item_text(&item);
        let podman = (local && kind == "podman")
            .then(|| table_mut(&mut doc, "runtime").and_then(|r| r.get_mut("podman")))
            .flatten()
            .and_then(Item::as_table_mut);
        match podman {
            Some(table) if !table.contains_key(to) => {
                table.insert(to, item);
                said.push(format!(
                    "[boundary] {key} = {value} became [runtime.podman] {to}"
                ));
            }
            _ => {
                commented.push(format!("[boundary] {key} = {value}"));
                said.push(format!(
                    "[boundary] {key} = {value} is commented out: this node does not run Podman"
                ));
            }
        }
    }

    if !commented.is_empty() || !blocks.is_empty() {
        let mut tail = doc
            .trailing()
            .as_str()
            .unwrap_or_default()
            .trim_end()
            .to_string();
        tail.push_str(
            "\n\n# Kept as comments when runtimes became [runtime.<name>] tables \
             (node.toml.pre-drivers is the file before):\n",
        );
        for line in &commented {
            tail.push_str(&format!("# {line}\n"));
        }
        for block in blocks {
            tail.push_str(&block);
        }
        doc.set_trailing(tail);
    }
    (!said.is_empty()).then(|| (doc.to_string(), said))
}

/// `[runtime.<name>]` as the file had it, every line commented.
fn rendered(name: &str, item: Item) -> String {
    let mut lone = DocumentMut::new();
    let mut runtime = Table::new();
    runtime.set_implicit(true);
    runtime.insert(name, item);
    lone.insert("runtime", Item::Table(runtime));
    let mut out = String::new();
    for line in lone.to_string().trim().lines() {
        match line.trim().is_empty() {
            true => out.push_str("#\n"),
            false => out.push_str(&format!("# {line}\n")),
        }
    }
    out
}

/// `key` set at the top of `table`, before every other key, with the
/// comments `decor` held.
fn put_first(table: &mut Table, key: &str, value: Item, decor: Option<toml_edit::Decor>) {
    let kept: Vec<(toml_edit::Key, Item)> = table
        .iter()
        .filter(|(name, _)| *name != key)
        .filter_map(|(name, _)| {
            let (k, v) = table.get_key_value(name)?;
            Some((k.clone(), v.clone()))
        })
        .collect();
    let existing = table.get(key).cloned();
    table.clear();
    table.insert(key, existing.unwrap_or(value));
    if let (Some(decor), Some(mut k)) = (decor, table.key_mut(key)) {
        *k.leaf_decor_mut() = decor;
    }
    for (k, v) in kept {
        table.insert_formatted(&k, v);
    }
}

/// `[runtime] <key>` moved to `[sandbox] <key>`, unless that is set.
fn move_shared(doc: &mut DocumentMut, key: &str, item: Option<Item>, said: &mut Vec<String>) {
    let Some(item) = item else { return };
    let value = item_text(&item);
    let sandbox = doc
        .entry("sandbox")
        .or_insert_with(|| Item::Table(Table::new()));
    let Some(sandbox) = sandbox.as_table_mut() else {
        return;
    };
    match sandbox.contains_key(key) {
        true => said.push(format!(
            "[runtime] {key} = {value} was dropped: [sandbox] {key} is set and holds"
        )),
        false => {
            sandbox.insert(key, item);
            said.push(format!("[runtime] {key} = {value} became [sandbox] {key}"));
        }
    }
}

fn table_mut<'a>(doc: &'a mut DocumentMut, name: &str) -> Option<&'a mut Table> {
    doc.get_mut(name)?.as_table_mut()
}

fn item_text(item: &Item) -> String {
    item.as_value()
        .map(|value| value.to_string().trim().to_string())
        .unwrap_or_default()
}

/// Keep `[runtime]` in a file whose last runtime's table an edit removed:
/// with no table left the file would read as one from before the move, and
/// be given this machine's runtime at the next start.
pub fn keep_declaration(doc: &mut DocumentMut) {
    if let Some(runtime) = doc.get_mut("runtime").and_then(Item::as_table_mut) {
        if runtime.is_empty() {
            runtime.set_implicit(false);
        }
    }
}

/// Run [`migrate`] on the file at `path` and write it back, the original
/// kept beside it as `node.toml.pre-drivers` and each change logged. Returns
/// the text the node loads either way: a file that cannot be written (a
/// read-only mount) is migrated in memory at every start, and says so.
pub fn migrate_file(path: &std::path::Path, text: String) -> String {
    let Some((migrated, said)) = migrate(&text) else {
        return text;
    };
    let backup = crate::config::config_backup_path(path, MIGRATION);
    let written = (|| {
        if !backup.exists() {
            std::fs::copy(path, &backup)?;
        }
        std::fs::write(path, &migrated)
    })();
    let changes = said.join("; ");
    match written {
        Ok(()) => tracing::warn!(
            path = %path.display(),
            backup = %backup.display(),
            "node.toml declared its runtime the old way and was migrated: {changes}"
        ),
        Err(error) => tracing::warn!(
            path = %path.display(),
            %error,
            "node.toml declares its runtime the old way; read as migrated ({changes}), but \
             the file could not be rewritten, so this happens at every start"
        ),
    }
    migrated
}

/// What `tracon setup` makes of the file at `path` before it sets anything
/// up: a node with no file is given one declaring this machine's runtime
/// (the driver whose host check takes it), or, with `no_runtime`, one that
/// declares none. A file that is there is left to the migration at load,
/// except that `no_runtime` on one that has no `[runtime]` at all, which the
/// migration would give this machine's runtime, writes an empty one. Returns
/// what it wrote, for the operator.
pub fn declare_for_setup(
    path: &std::path::Path,
    no_runtime: bool,
    host: &crate::config::Host,
) -> Result<Option<String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let write = |text: &str| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    let empty = "# This node runs no sandboxes: its sessions go to mesh peers. Add a\n\
                 # [runtime.<name>] table to run them here (docs/reference/configuration.md).\n\
                 [runtime]\n";
    match (text, no_runtime) {
        (None, true) => {
            write(empty)?;
            Ok(Some(format!("wrote {} with no runtime", path.display())))
        }
        (None, false) => {
            let Some(def) = super::runtimes::host_default(host) else {
                write(empty)?;
                return Ok(Some(format!(
                    "wrote {} with no runtime: no driver this build carries runs on this machine",
                    path.display()
                )));
            };
            write(&format!("[runtime.{0}]\ndriver = \"{0}\"\n", def.name))?;
            Ok(Some(format!(
                "wrote {} declaring [runtime.{}], this machine's runtime",
                path.display(),
                def.name
            )))
        }
        (Some(text), true) => {
            let mut doc: DocumentMut = text
                .parse()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            match doc.get("runtime") {
                None => {
                    let mut table = Table::new();
                    table.decor_mut().set_prefix(
                        "\n# This node runs no sandboxes: its sessions go to mesh peers.\n",
                    );
                    doc.insert("runtime", Item::Table(table));
                    write(&doc.to_string())?;
                    Ok(Some(format!(
                        "added an empty [runtime] to {}: no runtime",
                        path.display()
                    )))
                }
                Some(_) => {
                    let declared: Vec<String> = doc["runtime"]
                        .as_table_like()
                        .map(|runtime| {
                            runtime
                                .iter()
                                .filter(|(_, item)| item.is_table_like())
                                .map(|(name, _)| format!("[runtime.{name}]"))
                                .collect()
                        })
                        .unwrap_or_default();
                    match declared.is_empty() {
                        true => Ok(None),
                        false => Err(format!(
                            "{} declares {}: --no-runtime does not remove a runtime; delete or \
                             comment out its table and keep an empty [runtime]",
                            path.display(),
                            declared.join(" and ")
                        )),
                    }
                }
            }
        }
        (Some(_), false) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn linux(text: &str) -> (String, Vec<String>) {
        migrate_on(text, false).unwrap_or_else(|| panic!("not migrated:\n{text}"))
    }

    fn load(text: &str) -> Config {
        Config::from_toml(text, std::path::Path::new("node.toml"))
            .unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    /// A Linux node that named nothing (most of them) keeps Podman.
    #[test]
    fn a_linux_file_with_no_runtime_keeps_podman() {
        let text = "# my node\n[boundary]\nresource_prefix = \"scrd3\"\n\n[docs]\npreview_listen = \"127.0.0.1:7999\"\n";
        let (out, said) = linux(text);
        assert!(out.starts_with(text), "{out}");
        assert!(
            out.ends_with("[runtime.podman]\ndriver = \"podman\"\n"),
            "{out}"
        );
        assert_eq!(said, ["[runtime.podman] was added: this node runs podman"]);
        let cfg = load(&out);
        assert_eq!(cfg.runtime.declared().unwrap().name, "podman");
        assert!(migrate_on(&out, false).is_none(), "once only");
        // A file that is not there at all reads the same.
        assert_eq!(linux("").0, "[runtime.podman]\ndriver = \"podman\"\n");
    }

    /// A Mac that named nothing keeps Apple; one whose `[runtime.apple]`
    /// table says so already is read as it is.
    #[test]
    fn a_mac_file_with_no_kind_keeps_apple() {
        let (bare, said) = migrate_on("node_name = \"mac\"\n", true).unwrap();
        assert!(
            bare.ends_with("[runtime.apple]\ndriver = \"apple\"\n"),
            "{bare}"
        );
        assert_eq!(said, ["[runtime.apple] was added: this node runs apple"]);
        let text = "[runtime.apple]\n# VMs\nmemory = \"4G\"\n";
        assert!(migrate_on(text, true).is_none());
        assert_eq!(load(text).runtime.declared().unwrap().name, "apple");
        // With a moved key beside it, the kind in force gets `driver`.
        let (out, _) =
            migrate_on(&format!("[runtime]\nharness_memory = \"1G\"\n{text}"), true).unwrap();
        assert!(
            out.contains("[runtime.apple]\ndriver = \"apple\"\n# VMs\nmemory = \"4G\"\n"),
            "{out}"
        );
    }

    #[test]
    fn a_named_kind_keeps_its_table_and_comments_the_others_out() {
        let text = r#"# top
[runtime]
# the cluster
kind = "kubernetes"

[runtime.kubernetes]
namespace = "tracon"

[runtime.kubernetes.resources.session]
memory_request = "1Gi"

[runtime.podman]
memory = "2G" # old laptop

[session]
worktree_root = "/state/work"
"#;
        let (out, said) = linux(text);
        assert!(out.starts_with("# top\n"), "{out}");
        assert!(
            out.contains("[runtime.kubernetes]\n# the cluster\ndriver = \"kubernetes\"\nnamespace = \"tracon\"\n"),
            "{out}"
        );
        assert!(
            out.contains("[runtime.kubernetes.resources.session]\nmemory_request = \"1Gi\"\n"),
            "{out}"
        );
        assert!(
            out.contains("[session]\nworktree_root = \"/state/work\"\n"),
            "{out}"
        );
        // The comment above `[runtime]` stays where it was, so its header does.
        assert!(
            out.starts_with("# top\n[runtime]\n\n[runtime.kubernetes]\n"),
            "{out}"
        );
        assert!(
            out.contains("# [runtime.podman]\n# memory = \"2G\" # old laptop\n"),
            "{out}"
        );
        assert!(
            said.iter()
                .any(|s| s.contains("[runtime.podman] was not this node's runtime (kubernetes)")),
            "{said:?}"
        );
        let cfg = load(&out);
        assert_eq!(cfg.runtime.declared().unwrap().name, "kubernetes");
        assert!(migrate_on(&out, false).is_none());
    }

    #[test]
    fn local_sessions_off_leaves_no_runtime_and_stays_so() {
        let text = "[runtime]\nkind = \"podman\"\nlocal_sessions = false\n\n[runtime.podman]\nmemory = \"2G\"\n\n[placement]\nlocal_limit = 3\n";
        let (out, said) = linux(text);
        assert!(out.starts_with("[runtime]\n"), "{out}");
        assert!(
            out.contains("# [runtime.podman]\n# memory = \"2G\"\n"),
            "{out}"
        );
        assert!(out.contains("# [placement] local_limit = 3\n"), "{out}");
        assert!(
            out.contains("# [runtime] local_sessions = false\n"),
            "{out}"
        );
        assert!(
            said.iter().any(|s| s.contains("[runtime] is left empty")),
            "{said:?}"
        );
        let cfg = load(&out);
        assert!(cfg.runtime.is_empty());
        // The next start finds it in the new shape, and runtime-less.
        assert!(migrate_on(&out, false).is_none());
        assert!(migrate_on(&out, true).is_none());
    }

    #[test]
    fn a_local_limit_moves_to_the_runtimes_max_sessions_unless_it_is_set() {
        let (out, said) = linux("[placement]\nlocal_limit = 4\n");
        assert!(
            out.contains("[runtime.podman]\ndriver = \"podman\"\nmax_sessions = 4\n"),
            "{out}"
        );
        assert!(
            said.iter()
                .any(|s| s == "[placement] local_limit = 4 became [runtime.podman] max_sessions"),
            "{said:?}"
        );
        assert_eq!(load(&out).local_max_sessions(), Some(4));
        let (out, said) =
            linux("[runtime.podman]\nmax_sessions = 2\n\n[placement]\nlocal_limit = 4\n");
        assert!(out.contains("max_sessions = 2\n"), "{out}");
        assert!(out.contains("# [placement] local_limit = 4\n"), "{out}");
        assert!(
            said.iter()
                .any(|s| s.contains("dropped: [runtime.podman] max_sessions is set")),
            "{said:?}"
        );
        assert_eq!(load(&out).local_max_sessions(), Some(2));
    }

    #[test]
    fn podmans_boundary_keys_move_into_its_table() {
        let text = "[boundary]\npodman = \"/usr/bin/podman\"\ngateway_container = \"scratch-gw\"\nresource_prefix = \"scr\"\n";
        let (out, said) = linux(text);
        assert!(
            out.contains("[boundary]\nresource_prefix = \"scr\"\n"),
            "{out}"
        );
        assert!(out.contains("[runtime.podman]\ndriver = \"podman\"\npodman = \"/usr/bin/podman\"\ngateway_name = \"scratch-gw\"\n"), "{out}");
        assert_eq!(said.len(), 3, "{said:?}");
        let cfg = load(&out);
        let podman = crate::driver::podman::table::settings(&cfg);
        assert_eq!(podman.gateway_name, "scratch-gw");
        // On another runtime they have no home, and are kept as comments.
        let (out, _) = linux(&format!("[runtime]\nkind = \"kubernetes\"\n{text}"));
        assert!(
            out.contains("# [boundary] podman = \"/usr/bin/podman\"\n"),
            "{out}"
        );
        assert!(!out.contains("[runtime.podman]"), "{out}");
    }

    #[test]
    fn the_shared_runtime_keys_move_to_sandbox() {
        let (out, said) =
            linux("[runtime]\nharness_memory = \"2G\"\napproved_images = [\"x@sha256:1\"]\n");
        let v: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(v["sandbox"]["harness_memory"].as_str(), Some("2G"));
        assert_eq!(
            v["sandbox"]["approved_images"][0].as_str(),
            Some("x@sha256:1")
        );
        assert_eq!(v["runtime"]["podman"]["driver"].as_str(), Some("podman"));
        assert_eq!(said.len(), 3, "{said:?}");
        load(&out);
    }

    #[test]
    fn a_file_in_both_shapes_is_not_migrated_and_is_refused() {
        let text = "[runtime]\nkind = \"podman\"\n\n[runtime.podman]\ndriver = \"podman\"\n";
        assert!(migrate_on(text, false).is_none());
        let error = Config::from_toml(text, std::path::Path::new("node.toml")).unwrap_err();
        assert!(
            error.contains("[runtime] kind (now a runtime is declared by its own table"),
            "{error}"
        );
        assert!(error.contains("so it was not migrated"), "{error}");
    }

    #[test]
    fn a_file_in_the_new_shape_is_left_alone() {
        for text in [
            "[runtime.podman]\ndriver = \"podman\"\n",
            "[runtime]\n",
            "[runtime.kubernetes]\ndriver = \"kubernetes\"\nnamespace = \"x\"\n",
        ] {
            assert!(migrate_on(text, false).is_none(), "{text}");
        }
    }

    #[test]
    fn an_edit_that_removes_the_last_runtime_keeps_the_file_runtime_less() {
        let mut doc: DocumentMut = "[runtime.podman]\ndriver = \"podman\"\n".parse().unwrap();
        doc["runtime"].as_table_mut().unwrap().remove("podman");
        keep_declaration(&mut doc);
        assert_eq!(doc.to_string(), "[runtime]\n");
        assert!(migrate_on(&doc.to_string(), false).is_none());
    }

    /// `tracon setup` gives a node with no file this machine's runtime, or
    /// none when asked; it leaves a file that is there to the migration,
    /// but keeps one with no `[runtime]` runtime-less when asked.
    #[test]
    fn setup_declares_the_machine_runtime_only_on_a_new_node() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config").join("node.toml");
        let linux = crate::config::Host {
            mac: false,
            pod: false,
        };
        let said = declare_for_setup(&path, false, &linux).unwrap().unwrap();
        assert!(said.contains("[runtime.podman]"), "{said}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[runtime.podman]\ndriver = \"podman\"\n"
        );
        assert_eq!(declare_for_setup(&path, false, &linux).unwrap(), None);
        let refused = declare_for_setup(&path, true, &linux).unwrap_err();
        assert!(refused.contains("declares [runtime.podman]"), "{refused}");

        std::fs::remove_file(&path).unwrap();
        let mac = crate::config::Host {
            mac: true,
            pod: false,
        };
        declare_for_setup(&path, false, &mac).unwrap().unwrap();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("[runtime.apple]"));

        std::fs::remove_file(&path).unwrap();
        declare_for_setup(&path, true, &linux).unwrap().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(migrate(&text).is_none(), "{text}");
        assert!(load(&text).runtime.is_empty());

        std::fs::write(&path, "node_name = \"n\"\n").unwrap();
        declare_for_setup(&path, true, &linux).unwrap().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("node_name = \"n\"\n"), "{text}");
        assert!(migrate(&text).is_none(), "{text}");
        assert!(load(&text).runtime.is_empty());
        assert_eq!(declare_for_setup(&path, true, &linux).unwrap(), None);
    }
}
