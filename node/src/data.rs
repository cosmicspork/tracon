//! What the node holds, kind by kind, for the data pane in Settings.
//!
//! Retention is decided: the node keeps everything and the operator deletes
//! by hand, or on a schedule the operator sets (`[gc]`, which removes only
//! runtime storage, never session rows, logs or evidence). This is the account that makes that workable: each kind of data,
//! how many there are and what they weigh, where it is deleted if it can be,
//! and what a delete does beyond this node. Read-only; the deletes stay where
//! they already are.

use std::path::Path;

use serde::Serialize;

use crate::config::Config;
use crate::store::Store;

/// Where a kind is deleted, in the interface.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Delete {
    /// The route that deletes one at a time.
    pub path: &'static str,
    pub label: &'static str,
}

/// One kind of data the node holds.
#[derive(Debug, Clone, Serialize)]
pub struct Holding {
    pub kind: &'static str,
    pub label: &'static str,
    /// What one of them is: the count is of these.
    pub unit: &'static str,
    pub count: i64,
    /// Rows: what the values carry. Directories: what the files take on disk.
    pub bytes: i64,
    /// Where it is deleted; none when nothing deletes it yet.
    pub delete: Option<Delete>,
    /// What a delete does beyond this node, or why there is none.
    pub propagation: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Inventory {
    /// The database file, free pages included.
    pub database_bytes: i64,
    /// The database and every directory counted below.
    pub total_bytes: i64,
    pub holdings: Vec<Holding>,
}

/// Where something lives: the tables whose rows it is (the first is what
/// is counted), and the state directories whose files it is.
struct Kind {
    kind: &'static str,
    label: &'static str,
    unit: &'static str,
    tables: &'static [&'static str],
    dirs: &'static [&'static str],
    delete: Option<Delete>,
    propagation: &'static str,
}

const RUNTIME_STORAGE: Delete = Delete {
    path: "/settings#nodes",
    label: "Nodes › Runtime storage, after archiving",
};

const KINDS: &[Kind] = &[
    Kind {
        kind: "sessions",
        label: "Sessions",
        unit: "session",
        tables: &[
            "session",
            "permission_request",
            "approval",
            "turn_usage",
            "model_usage",
            "harness_request_usage",
            "provider_limit_snapshot",
            "operator_question",
            "operator_issue",
            "operator_notification",
        ],
        dirs: &[],
        delete: None,
        propagation: "Archiving ends a session and frees its workspace.",
    },
    Kind {
        kind: "events",
        label: "Session logs",
        unit: "event",
        tables: &["event", "external_event"],
        dirs: &[],
        delete: None,
        propagation: "Kept whole.",
    },
    Kind {
        kind: "evidence",
        label: "Candidates and evidence",
        unit: "candidate",
        tables: &[
            "candidate",
            "candidate_file",
            "check_run",
            "demonstration",
            "review",
            "review_revision",
            "review_decision",
            "publication",
            "shown_work",
            "shown_page",
            "shown_file",
            "qa_deployment",
            "qa_browser_run",
            "qa_asset",
            "prototype",
        ],
        dirs: &[],
        delete: None,
        propagation: "Kept; a review may already be published.",
    },
    Kind {
        kind: "documents",
        label: "Stored documents",
        unit: "document",
        tables: &["document", "document_bundle_file", "document_bundle_chunk"],
        dirs: &[],
        delete: None,
        propagation: "This node only, and read-only: the documents an older release wrote. `tracon doc export` writes them out as files, and `tracon gc --documents --apply` then removes them.",
    },
    Kind {
        kind: "memories",
        label: "Memories",
        unit: "memory",
        tables: &["memory"],
        dirs: &[],
        delete: Some(Delete {
            path: "/memories",
            label: "Memories, one at a time",
        }),
        propagation: "Deletes replicate to the channel's nodes and the hub, and leave recall.",
    },
    Kind {
        kind: "work",
        label: "Tasks",
        unit: "task",
        tables: &["work_item"],
        dirs: &[],
        delete: Some(Delete {
            path: "/tasks",
            label: "Tasks, one at a time",
        }),
        propagation:
            "Deletes replicate to the channel's nodes and the hub. Sessions keep their record.",
    },
    Kind {
        kind: "index",
        label: "Search index",
        unit: "vector",
        tables: &["embedding"],
        dirs: &[],
        delete: None,
        propagation: "Rebuilt from memories. Not replicated.",
    },
    Kind {
        kind: "workspaces",
        label: "Workspaces",
        unit: "workspace",
        tables: &[],
        dirs: &["workspaces", "workspace-staging"],
        delete: Some(RUNTIME_STORAGE),
        propagation: "This node only. Removed by hand, or by the [gc] schedule once its session is archived. Removing one ends resuming, exporting and restoring.",
    },
    Kind {
        kind: "harness",
        label: "Harness state",
        unit: "session",
        tables: &[
            "opencode_session",
            "opencode_object",
            "opencode_intent",
            "opencode_state",
            "opencode_part_claim",
        ],
        dirs: &["sessions", "harness-state"],
        delete: Some(RUNTIME_STORAGE),
        propagation: "This node only. Removed by hand, or by the [gc] schedule once its session is archived. Removing one ends resuming the session.",
    },
    Kind {
        kind: "stash",
        label: "Artefact stash",
        unit: "repository",
        tables: &[],
        dirs: &[crate::stash::DIR],
        delete: None,
        propagation: "This node only, for sessions alone. Each repository keeps up to 1 GB; past that the least recently used entries are evicted, and a session rebuilds what it misses.",
    },
    Kind {
        kind: "plugins",
        label: "Plugins",
        unit: "plugin",
        tables: &["plugin"],
        // Builds, each plugin's data by channel, and its logs.
        dirs: &[crate::plugin::install::DIR],
        delete: Some(Delete {
            path: "/settings#nodes",
            label: "Nodes › Plugins, with tracon plugin rm --purge",
        }),
        propagation: "This node only. Removing a plugin keeps its data unless it is purged.",
    },
];

/// A repository's persistent data for a catalogue service
/// (`crate::service_volume`): counted by its rows, weighed by its trees
/// where the node keeps its sandboxes' files.
const SERVICE_DATA: Kind = Kind {
    kind: "service_data",
    label: "Service data",
    unit: "volume",
    tables: &["service_volume"],
    dirs: &[],
    delete: Some(Delete {
        path: "/settings#nodes",
        label: "Nodes › Service data, reset one at a time, or tracon repo reset-volume",
    }),
    propagation: "This node only. Kept between sessions until reset; removed with its repository's data by the [gc] schedule or tracon gc once no [[repo]] entry names the repository.",
};

/// What the node holds now. Walks the state directories, so call it off
/// the async runtime. `files_root` is where the node keeps its sandboxes'
/// trees (`runner::sandbox_files`), which holds the service volumes.
pub fn inventory(store: &Store, files_root: &Path) -> Result<Inventory, crate::store::StoreError> {
    inventory_in(store, &Config::state_dir(), files_root)
}

pub fn inventory_in(
    store: &Store,
    state_dir: &Path,
    files_root: &Path,
) -> Result<Inventory, crate::store::StoreError> {
    let mut holdings = Vec::new();
    let mut on_disk = 0;
    for kind in KINDS.iter().chain([&SERVICE_DATA]) {
        let mut count = 0;
        let mut bytes = 0;
        for (i, table) in kind.tables.iter().enumerate() {
            let weight = store.table_weight(table)?;
            if i == 0 {
                count = weight.rows;
            }
            bytes += weight.bytes;
        }
        for dir in kind.dirs {
            let (entries, size) = directory(&state_dir.join(dir));
            if kind.tables.is_empty() {
                count += entries;
            }
            bytes += size;
            on_disk += size;
        }
        if kind.kind == SERVICE_DATA.kind {
            for row in store.service_volumes()? {
                let size = size(&files_root.join(&row.volume));
                bytes += size;
                on_disk += size;
            }
        }
        holdings.push(Holding {
            kind: kind.kind,
            label: kind.label,
            unit: kind.unit,
            count,
            bytes,
            delete: kind.delete.clone(),
            propagation: kind.propagation,
        });
    }
    let database_bytes = store.database_bytes()?;
    Ok(Inventory {
        database_bytes,
        total_bytes: database_bytes + on_disk,
        holdings,
    })
}

/// How many entries a directory has, and what its files take, without
/// following links out of it.
fn directory(path: &Path) -> (i64, i64) {
    let Ok(entries) = std::fs::read_dir(path) else {
        return (0, 0);
    };
    let mut count = 0;
    let mut bytes = 0;
    for entry in entries.flatten() {
        count += 1;
        bytes += size(&entry.path());
    }
    (count, bytes)
}

/// What the files under `path` take, without following links out of it.
pub fn tree_bytes(path: &Path) -> i64 {
    size(path)
}

fn size(path: &Path) -> i64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| size(&e.path())).sum())
            .unwrap_or(0)
    } else if meta.is_file() {
        meta.len() as i64
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_accounted_for_and_only_real_deletes_are_offered() {
        let store = Store::open_in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("workspaces/w1/src")).unwrap();
        std::fs::write(dir.path().join("workspaces/w1/src/a"), [0u8; 100]).unwrap();
        std::fs::create_dir_all(dir.path().join("workspace-staging/w2")).unwrap();
        std::fs::create_dir_all(dir.path().join("plugins/data/p/personal")).unwrap();
        std::fs::write(dir.path().join("plugins/data/p/personal/db"), [0u8; 40]).unwrap();
        std::fs::create_dir_all(dir.path().join("stash/r1/e1/data")).unwrap();
        std::fs::write(dir.path().join("stash/r1/e1/data/shot.png"), [0u8; 60]).unwrap();
        std::fs::create_dir_all(dir.path().join("sandbox-files/tracon-svcdata-a")).unwrap();
        std::fs::write(
            dir.path().join("sandbox-files/tracon-svcdata-a/PG_VERSION"),
            [0u8; 7],
        )
        .unwrap();
        store
            .service_volume_used("tracon-svcdata-a", "/r", "postgres", 1)
            .unwrap();
        let inventory =
            inventory_in(&store, dir.path(), &dir.path().join("sandbox-files")).unwrap();
        let kinds: Vec<&str> = inventory.holdings.iter().map(|h| h.kind).collect();
        assert_eq!(
            kinds,
            [
                "sessions",
                "events",
                "evidence",
                "documents",
                "memories",
                "work",
                "index",
                "workspaces",
                "harness",
                "stash",
                "plugins",
                "service_data"
            ]
        );
        // A repository's service data is counted by its volumes and weighs
        // what its trees take.
        let service_data = &inventory.holdings[11];
        assert_eq!(service_data.count, 1);
        assert!(service_data.bytes >= 7, "{}", service_data.bytes);
        let workspaces = &inventory.holdings[7];
        assert_eq!((workspaces.count, workspaces.bytes), (2, 100));
        // The stash is counted by repository, and weighs what it keeps.
        let stash = &inventory.holdings[9];
        assert_eq!((stash.count, stash.bytes), (1, 60));
        // Plugins are counted by their rows, and weigh their files too.
        let plugins = &inventory.holdings[10];
        assert_eq!((plugins.count, plugins.bytes), (0, 40));
        assert_eq!(
            inventory.total_bytes,
            inventory.database_bytes + 207,
            "the total is the database and the directories"
        );
        // Each table a kind names is one the schema has: a renamed table
        // would otherwise weigh nothing, silently.
        let missing: Vec<&str> = KINDS
            .iter()
            .chain([&SERVICE_DATA])
            .flat_map(|k| k.tables.iter().copied())
            .filter(|t| !store.has_table(t))
            .collect();
        assert!(missing.is_empty(), "missing: {missing:?}");
        for holding in &inventory.holdings {
            let deletable = holding.delete.is_some();
            let named = [
                "memories",
                "work",
                "workspaces",
                "harness",
                "plugins",
                "service_data",
            ]
            .contains(&holding.kind);
            assert_eq!(deletable, named, "{}", holding.kind);
            assert!(!holding.propagation.is_empty());
        }
        // The node keeps no documents of its own now: what an older release
        // stored is read-only, and says how to take it away.
        let documents = &inventory.holdings[3];
        assert!(
            documents.propagation.contains("tracon doc export"),
            "{}",
            documents.propagation
        );
        assert!(!inventory.holdings[6].propagation.contains("documents"));
    }
}
