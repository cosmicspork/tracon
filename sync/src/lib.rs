//! What the node and the hub share about records: the tables that replicate
//! (`document`, `memory`, `promotion`, `work_item`, `entity_name`), the change log that makes a change
//! idempotent, the hybrid logical clock that orders writes across sites, and
//! the last-writer-wins rule that applies them. One crate so the replica in
//! the hub is the same code as the replica in a node, and neither drags the
//! other's dependencies in.
//!
//! The shape stays close to `crsql_changes` (table, key, site, sequence,
//! clock) so the deferred cr-sqlite path remains open.

pub mod apply;
pub mod batch;
pub mod hlc;
pub mod schema;
pub mod work;

pub use apply::{apply_changes, write_change, Applied};
pub use hlc::Hlc;
pub use proto::frame::{Change, ChangeOp};

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Malformed(String),
}

pub type Result<T> = std::result::Result<T, SyncError>;

/// The replicated tables and their columns, in the order the row JSON is
/// read. `id` and the sync stamps are implicit on every table.
pub const TABLES: &[(&str, &[&str])] = &[
    (
        "document",
        &[
            "channel",
            "slug",
            "kind",
            "title",
            "body",
            "hash",
            "archived",
            "pinned",
            "format",
            "entry_path",
            "source_name",
            "created_ms",
            "updated_ms",
        ],
    ),
    (
        "memory",
        &[
            "channel",
            "scope",
            "scope_ref",
            "kind",
            "body",
            "source_session",
            "source_node",
            "confidence",
            "state",
            "supersedes",
            "created_ms",
            "updated_ms",
        ],
    ),
    (
        "promotion",
        &[
            "channel",
            "items_json",
            "state",
            "verdicts_json",
            "decided_by",
            "decided_ms",
            "created_ms",
        ],
    ),
    (
        "work_item",
        &[
            "channel",
            "project_id",
            "title",
            "body",
            "state",
            "priority",
            "deps_json",
            "discovered_from",
            "discovered_by_session",
            "discovered_by_lane",
            "origin_plugin",
            "origin_ref",
            "phase_plan_slug",
            "closed_by_session",
            "acceptance",
            "change_url",
            "change_candidate",
            "change_state",
            "accepted_candidate",
            "created_ms",
            "updated_ms",
        ],
    ),
    (
        "document_bundle_file",
        &[
            "channel",
            "document_id",
            "document_hash",
            "path",
            "media_type",
            "size_bytes",
            "content_hash",
            "chunk_count",
            "created_ms",
            "updated_ms",
        ],
    ),
    (
        "document_bundle_chunk",
        &[
            "channel",
            "document_id",
            "document_hash",
            "file_id",
            "chunk_ix",
            "bytes_b64",
            "content_hash",
            "created_ms",
            "updated_ms",
        ],
    ),
    // The operator's names for records, keyed `<kind>:<entity id>`. Sparse:
    // a record without a row reads by its generated name.
    (
        "entity_name",
        &[
            "channel",
            "kind",
            "entity_id",
            "name",
            "created_ms",
            "updated_ms",
        ],
    ),
];

/// Columns emptied on a tombstone so a deleted record carries no content.
pub const CLEARED_ON_DELETE: &[&str] = &[
    "title",
    "body",
    "items_json",
    "verdicts_json",
    "bytes_b64",
    "name",
];

pub fn columns_of(table: &str) -> Option<&'static [&'static str]> {
    TABLES.iter().find(|(t, _)| *t == table).map(|(_, c)| *c)
}
