//! The replicated corpus as this node reads it: documents, memories, and
//! promotion batches, written through the sync layer's change log and read
//! locally always. Ranking for recall lives here too, as SQL over the FTS5
//! indexes the `sync` crate maintains.

use crate::corpus::html::{
    content_hash, media_type, validate_bundle, HtmlBundleError, HtmlFile, CHUNK_BYTES,
};
use crate::mcp::docs::{kind_of, KindFilter};
use base64::Engine;
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracon_sync::work::{Readiness, WorkItem};
use tracon_sync::{Applied, Change, ChangeOp};

use super::vectors::Neighbour;

use super::{now_ms, Result, SessionRow, Store, StoreError, SESSION_SELECT};

/// Kinds a memory can be. Directives are human-authored and always injected.
pub const KIND_DIRECTIVE: &str = "directive";
pub const KIND_FACT: &str = "fact";
pub const KIND_LESSON: &str = "lesson";
pub const KIND_EPISODE: &str = "episode";

/// Facts fade: a fact half as old as this counts half as much.
const FACT_HALF_LIFE_MS: f64 = 90.0 * 24.0 * 3600.0 * 1000.0;
/// Below this a fact is proposed rather than active.
pub const CONFIDENT: f64 = 0.7;

fn default_document_format() -> String {
    "markdown".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocumentRow {
    pub id: String,
    pub channel: String,
    pub slug: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub hash: String,
    #[serde(default = "default_document_format")]
    pub format: String,
    #[serde(default)]
    pub entry_path: Option<String>,
    #[serde(default)]
    pub source_name: Option<String>,
    pub site: String,
    pub hlc_ms: i64,
    pub deleted: i64,
    /// Kept and readable by slug, but out of listings and search unless asked.
    #[serde(default)]
    pub archived: i64,
    /// Operator-set only. Included in full, uncapped, in every session's
    /// orientation.
    #[serde(default)]
    pub pinned: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug)]
pub enum DocumentWrite {
    /// Written, with every change the write made in the order to publish
    /// them: the document's own, then tombstones for an HTML generation it
    /// replaced.
    Written {
        row: Box<DocumentRow>,
        changes: Vec<Change>,
    },
    Conflict {
        hash: String,
        body: String,
    },
}

#[derive(Debug)]
pub enum DocumentDelete {
    /// The document's tombstone, then its HTML generation's, in publish order.
    Deleted(Vec<Change>),
    Missing,
    /// `if_hash` named a version that is no longer the live one.
    Conflict {
        hash: String,
        body: String,
    },
}
#[derive(Debug, thiserror::Error)]
pub enum HtmlWriteError {
    #[error(transparent)]
    Bundle(#[from] HtmlBundleError),
    #[error("source name is invalid")]
    InvalidSourceName,
    #[error("document precondition failed")]
    Conflict { hash: String, body: String },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Sync(#[from] tracon_sync::SyncError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHtmlFile {
    pub path: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HtmlFileMetadata {
    pub path: String,
    pub media_type: String,
    pub size_bytes: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum HtmlReadError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("HTML bundle is incomplete or corrupt: {0}")]
    Corrupt(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRow {
    pub id: String,
    pub channel: String,
    pub scope: String,
    pub scope_ref: Option<String>,
    pub kind: String,
    pub body: String,
    pub source_session: Option<String>,
    pub source_node: Option<String>,
    pub confidence: f64,
    pub state: String,
    /// The memory this one would replace: a correction an agent retained.
    pub supersedes: Option<String>,
    pub site: String,
    pub hlc_ms: i64,
    pub deleted: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PromotionRow {
    pub id: String,
    pub channel: String,
    pub items_json: String,
    pub state: String,
    pub verdicts_json: Option<String>,
    pub decided_by: Option<String>,
    pub decided_ms: Option<i64>,
    pub site: String,
    pub hlc_ms: i64,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRow {
    pub id: String,
    pub channel: String,
    pub name: String,
    pub remote_url: Option<String>,
    pub created_ms: i64,
}

/// A ledger item as the interface reads it: the row, its derived readiness,
/// and the open session holding it, if any.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkView {
    #[serde(flatten)]
    pub item: WorkItem,
    pub readiness: Readiness,
    pub session_id: Option<String>,
    /// A plan was written for it (`crate::plans::of_item`).
    #[serde(default)]
    pub planned: bool,
}

pub fn work_from_row(r: &Row) -> rusqlite::Result<WorkItem> {
    let deps: String = r.get("deps_json")?;
    Ok(WorkItem {
        id: r.get("id")?,
        channel: r.get("channel")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        body: r.get("body")?,
        state: r.get("state")?,
        priority: r.get("priority")?,
        deps: serde_json::from_str(&deps).unwrap_or_default(),
        discovered_from: r.get("discovered_from")?,
        discovered_by_session: r.get("discovered_by_session")?,
        discovered_by_lane: r.get("discovered_by_lane")?,
        origin_plugin: r.get("origin_plugin")?,
        origin_ref: r.get("origin_ref")?,
        phase_plan_slug: r.get("phase_plan_slug")?,
        closed_by_session: r.get("closed_by_session")?,
        change_url: r.get("change_url")?,
        change_candidate: r.get("change_candidate")?,
        change_state: r.get("change_state")?,
        created_ms: r.get("created_ms")?,
        updated_ms: r.get("updated_ms")?,
    })
}

/// The columns the sync layer replicates for a work item.
pub fn work_change_row(w: &WorkItem) -> Value {
    json!({
        "channel": w.channel, "project_id": w.project_id, "title": w.title, "body": w.body,
        "state": w.state, "priority": w.priority, "deps_json": serde_json::to_string(&w.deps).unwrap_or_else(|_| "[]".into()),
        "discovered_from": w.discovered_from, "discovered_by_session": w.discovered_by_session,
        "discovered_by_lane": w.discovered_by_lane,
        "origin_plugin": w.origin_plugin, "origin_ref": w.origin_ref,
        "phase_plan_slug": w.phase_plan_slug,
        "closed_by_session": w.closed_by_session,
        // Not read since #1585; written as `merge` so an older peer closes
        // the item at merge too.
        "acceptance": "merge",
        "change_url": w.change_url, "change_candidate": w.change_candidate,
        "change_state": w.change_state,
        "created_ms": w.created_ms, "updated_ms": w.updated_ms,
    })
}

/// One recall result, across both indexes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecallHit {
    /// `directive`, `fact`, `lesson`, `episode`, or `document`.
    pub kind: String,
    pub id: String,
    /// Documents only: fetch the whole thing by this.
    pub slug: Option<String>,
    pub title: Option<String>,
    /// Documents only: source format for list/search presentation.
    #[serde(default)]
    pub format: Option<String>,
    /// The memory body, or a snippet of the document.
    pub text: String,
    pub scope: Option<String>,
    pub confidence: Option<f64>,
    /// Lower sorts first: the tier, less the fused score of the lists the
    /// hit was found in ([`fuse`]).
    pub rank: f64,
    /// Memories only: the id of a correction that would replace this one and
    /// is waiting for the operator. Until it is decided this memory is still
    /// live, but a session should not act on it blindly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction_pending: Option<String>,
}

impl DocumentRow {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            channel: r.get("channel")?,
            slug: r.get("slug")?,
            kind: r.get("kind")?,
            title: r.get("title")?,
            body: r.get("body")?,
            hash: r.get("hash")?,
            format: r.get("format")?,
            entry_path: r.get("entry_path")?,
            source_name: r.get("source_name")?,
            site: r.get("site")?,
            hlc_ms: r.get("hlc_ms")?,
            deleted: r.get("deleted")?,
            archived: r.get("archived")?,
            pinned: r.get("pinned")?,
            created_ms: r.get("created_ms")?,
            updated_ms: r.get("updated_ms")?,
        })
    }

    /// The columns the sync layer replicates, as the row JSON it takes.
    pub fn to_change_row(&self) -> Value {
        json!({
            "channel": self.channel, "slug": self.slug, "kind": self.kind, "title": self.title,
            "body": self.body, "hash": self.hash, "archived": self.archived, "pinned": self.pinned,
            "format": self.format, "entry_path": self.entry_path, "source_name": self.source_name,
            "created_ms": self.created_ms, "updated_ms": self.updated_ms,
        })
    }
}

impl MemoryRow {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            channel: r.get("channel")?,
            scope: r.get("scope")?,
            scope_ref: r.get("scope_ref")?,
            kind: r.get("kind")?,
            body: r.get("body")?,
            source_session: r.get("source_session")?,
            source_node: r.get("source_node")?,
            confidence: r.get("confidence")?,
            state: r.get("state")?,
            supersedes: r.get("supersedes")?,
            site: r.get("site")?,
            hlc_ms: r.get("hlc_ms")?,
            deleted: r.get("deleted")?,
            created_ms: r.get("created_ms")?,
            updated_ms: r.get("updated_ms")?,
        })
    }

    pub fn to_change_row(&self) -> Value {
        json!({
            "channel": self.channel, "scope": self.scope, "scope_ref": self.scope_ref, "kind": self.kind,
            "body": self.body, "source_session": self.source_session, "source_node": self.source_node,
            "confidence": self.confidence, "state": self.state, "supersedes": self.supersedes,
            "created_ms": self.created_ms, "updated_ms": self.updated_ms,
        })
    }

    /// The row with its body replaced and nothing else about it changed: an
    /// edit in place, the operator's own or an amendment they allowed.
    pub fn with_body(&self, body: &str, now_ms: i64) -> Value {
        let mut row = self.to_change_row();
        row["body"] = json!(body);
        row["updated_ms"] = json!(now_ms);
        row
    }
}

impl PromotionRow {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            channel: r.get("channel")?,
            items_json: r.get("items_json")?,
            state: r.get("state")?,
            verdicts_json: r.get("verdicts_json")?,
            decided_by: r.get("decided_by")?,
            decided_ms: r.get("decided_ms")?,
            site: r.get("site")?,
            hlc_ms: r.get("hlc_ms")?,
            created_ms: r.get("created_ms")?,
        })
    }

    pub fn to_change_row(&self) -> Value {
        json!({
            "channel": self.channel, "items_json": self.items_json, "state": self.state,
            "verdicts_json": self.verdicts_json, "decided_by": self.decided_by, "decided_ms": self.decided_ms,
            "created_ms": self.created_ms,
        })
    }
}

/// Where each kind of hit sorts in a recall. A tier is not a relevance
/// heuristic: it is the decision that the operator's standing directives
/// outrank facts, facts promoted lessons, and lessons documents, whatever
/// matched better. So the tier is the whole of a rank and what a hit scored
/// the fraction under it ([`rank_in`]).
fn tier_of(kind: &str) -> f64 {
    match kind {
        KIND_DIRECTIVE => 0.0,
        KIND_FACT => 1.0,
        KIND_LESSON => 2.0,
        "document" => TIER_DOCUMENT,
        _ => 4.0,
    }
}
const TIER_DOCUMENT: f64 = 3.0;

/// How many candidates each side of a search brings before the two are
/// fused, or the limit asked for if that is more. A hit found on both sides
/// should win over one found on either, which needs both lists deep enough to
/// hold it.
pub const CANDIDATES: usize = 50;

/// Reciprocal rank fusion's constant: how little the difference between
/// neighbouring positions counts next to being in another list at all.
const FUSION_K: f64 = 60.0;

/// What confidence and age weigh beside relevance, for facts.
const TRUST_WEIGHT: f64 = 0.5;

/// Fuse lists of ids, each best first with its weight, into one score per id:
/// the sum of `weight / (60 + position)` over the lists it is in. Positions
/// only, so a `bm25` score and a cosine distance never have to be compared.
fn fuse(lists: &[(f64, Vec<&str>)]) -> std::collections::HashMap<String, f64> {
    let mut out = std::collections::HashMap::new();
    for (weight, ids) in lists {
        for (at, id) in ids.iter().enumerate() {
            *out.entry(id.to_string()).or_insert(0.0) += weight / (FUSION_K + 1.0 + at as f64);
        }
    }
    out
}

/// A hit's rank: under its tier by its fused score, which is at most a few
/// hundredths, so no score crosses a tier.
fn rank_in(tier: f64, score: f64) -> f64 {
    tier - score.min(0.4)
}

fn by_rank(a: &RecallHit, b: &RecallHit) -> std::cmp::Ordering {
    a.rank
        .partial_cmp(&b.rank)
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// The best chunk per record, nearest first, as `(id, offset, len)`. A
/// document matching in three places is one hit at its nearest chunk, not
/// three.
fn nearest_by_source<'a>(
    vectors: impl IntoIterator<Item = &'a Neighbour>,
    table: &str,
) -> Vec<(&'a str, i64, i64)> {
    let mut seen = std::collections::HashSet::new();
    vectors
        .into_iter()
        .filter(|n| n.source_table == table && seen.insert(n.source_id.as_str()))
        .map(|n| (n.source_id.as_str(), n.offset, n.len))
        .collect()
}

/// What a document is embedded as. The title carries real meaning and is
/// worth indexing — but the corpus's own documents start with the title as an
/// H1, and prepending it again puts it in the snippet twice.
pub fn embed_text(title: &str, body: &str) -> String {
    if title.is_empty() {
        return body.to_string();
    }
    let head = body.trim_start().trim_start_matches('#').trim_start();
    if head.starts_with(title) {
        return body.to_string();
    }
    format!("{title}\n\n{body}")
}

/// The text a vector hit actually matched, read back out of the record. The
/// embedder indexes a document as title then body, so offsets index that.
fn span_of(title: &str, body: &str, offset: i64, len: i64) -> String {
    let text = embed_text(title, body);
    let start = (offset.max(0) as usize).min(text.len());
    let end = ((offset + len).max(0) as usize).min(text.len());
    // Offsets came from this text, but a record edited since indexing may be
    // shorter; falling back to the head is better than panicking on a slice.
    let slice = text.get(start..end).unwrap_or("");
    let slice = if slice.trim().is_empty() {
        &text
    } else {
        slice
    };
    slice.trim().chars().take(400).collect()
}

/// The words a title, slug or query names, lowercased, for matching one
/// against another. Words under three characters name nothing on their own.
fn name_words(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .collect()
}

/// Turn free text into an FTS5 query: each word quoted, any word may match,
/// so punctuation in a question cannot break the syntax.
pub fn fts_query(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

impl Store {
    /// The connection, for the sync crate's planners. Held briefly.
    pub fn conn(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection> {
        self.conn.lock().unwrap()
    }

    /// Every channel with something to embed.
    pub fn embedded_channels(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT channel FROM memory WHERE deleted = 0
             UNION
             SELECT channel FROM document WHERE deleted = 0 AND format = 'markdown'
             ORDER BY channel",
        )?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Channels that hold memories at all, for a node without channel keys.
    pub fn memory_channels(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT DISTINCT channel FROM memory WHERE deleted = 0")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- work ledger ----

    pub fn work_get(&self, id: &str) -> Result<Option<WorkItem>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM work_item WHERE id = ?1 AND deleted = 0",
            [id],
            work_from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// The current item with its original synchronization stamp. Only return
    /// this node's own write: a forwarded Create cannot impersonate another site.
    pub fn work_item_change(&self, site: &str, channel: &str, id: &str) -> Result<Option<Change>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT * FROM work_item WHERE id=?1 AND channel=?2 AND site=?3 AND deleted=0",
            params![id, channel, site],
            |row| {
                let item = work_from_row(row)?;
                Ok(Change {
                    table: "work_item".into(),
                    op: ChangeOp::Upsert,
                    id: item.id.clone(),
                    site: site.to_string(),
                    site_seq: row.get("site_seq")?,
                    hlc_ms: row.get("hlc_ms")?,
                    hlc_ctr: row.get::<_, i64>("hlc_ctr")? as u32,
                    row: work_change_row(&item),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every open item, on any channel, whose change has merged: what an
    /// older release left waiting on the operator's acceptance.
    pub fn work_open_merged(&self) -> Result<Vec<WorkItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM work_item WHERE deleted = 0 AND state = 'open'
               AND change_state = 'merged'",
        )?;
        let rows = stmt
            .query_map([], work_from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every item of every channel this node holds, closed ones included and
    /// deleted ones not, oldest first: what `tracon work export` prints.
    /// Each has its project whole and its dependencies by id, so it reads on
    /// its own where the ledger is not.
    pub fn work_export(&self) -> Result<Vec<Value>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT w.*, p.name AS project_name, p.remote_url AS project_remote,
                    (SELECT s.id FROM session s
                      WHERE s.work_item_id = w.id AND s.phase != 'review'
                        AND s.state NOT IN ('closed', 'killed_budget', 'failed')
                      ORDER BY s.created_ms LIMIT 1) AS holder
               FROM work_item w LEFT JOIN project p ON p.id = w.project_id
              WHERE w.deleted = 0 ORDER BY w.created_ms, w.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let w = work_from_row(r)?;
                let name: Option<String> = r.get("project_name")?;
                let remote: Option<String> = r.get("project_remote")?;
                let holder: Option<String> = r.get("holder")?;
                Ok(json!({
                    "id": w.id,
                    "channel": w.channel,
                    "title": w.title,
                    "body": w.body,
                    "state": w.state,
                    "priority": w.priority,
                    "project": w.project_id.map(|id| json!({
                        "id": id, "name": name, "repo_remote": remote,
                    })),
                    "deps": w.deps,
                    "holder": holder,
                    "change": w.change_url.map(|url| json!({
                        "url": url, "state": w.change_state,
                    })),
                    "created_ms": w.created_ms,
                    "updated_ms": w.updated_ms,
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every live item on a channel (optionally one project), unordered.
    pub fn work_list(&self, channel: &str, project_id: Option<&str>) -> Result<Vec<WorkItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM work_item WHERE channel = ?1 AND deleted = 0
               AND (?2 IS NULL OR project_id = ?2)",
        )?;
        let rows = stmt
            .query_map(params![channel, project_id], work_from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The ledger as the interface shows it: readiness derived by the sync
    /// crate's order, and the session holding each item. Readiness is
    /// computed over the whole channel so cross-project deps count.
    pub fn work_status(&self, channel: &str, project_id: Option<&str>) -> Result<Vec<WorkView>> {
        let all = self.work_list(channel, None)?;
        let holders = self.work_holders(channel)?;
        let planned = self.planned_items(channel)?;
        Ok(tracon_sync::work::status(&all)
            .into_iter()
            .filter(|(i, _)| project_id.is_none_or(|p| i.project_id.as_deref() == Some(p)))
            .map(|(item, readiness)| {
                let session_id = holders.get(&item.id).cloned();
                WorkView {
                    planned: planned.contains(&item.id),
                    item,
                    readiness,
                    session_id,
                }
            })
            .collect())
    }

    /// Ready items only, in order, minus those a session already holds.
    pub fn work_ready(&self, channel: &str, project_id: Option<&str>) -> Result<Vec<WorkView>> {
        Ok(self
            .work_status(channel, project_id)?
            .into_iter()
            .filter(|v| v.readiness == Readiness::Ready && v.session_id.is_none())
            .collect())
    }

    /// Item id → the non-terminal session holding it, on any node. A review
    /// session carries the item it reviews against but does not hold it.
    fn work_holders(&self, channel: &str) -> Result<std::collections::HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT work_item_id, id FROM session
             WHERE channel = ?1 AND work_item_id IS NOT NULL AND phase != 'review'
               AND state NOT IN ('closed', 'killed_budget', 'failed')
             ORDER BY created_ms",
        )?;
        let rows = stmt.query_map([channel], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (item, session) = row?;
            out.entry(item).or_insert(session);
        }
        Ok(out)
    }

    /// The non-terminal session holding an item, if any.
    pub fn session_holding(&self, work_item_id: &str) -> Result<Option<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!(
                "{SESSION_SELECT} WHERE work_item_id = ?1 AND phase != 'review'
                   AND state NOT IN ('closed', 'killed_budget', 'failed')
                 ORDER BY created_ms LIMIT 1"
            ),
            [work_item_id],
            SessionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    // ---- sync plumbing ----

    /// Stamp, apply, and log a local write. The caller publishes the change.
    #[allow(clippy::too_many_arguments)]
    pub fn write_change(
        &self,
        site: &str,
        channel: &str,
        table: &str,
        op: ChangeOp,
        id: &str,
        row: Value,
    ) -> Result<Change> {
        let mut conn = self.conn.lock().unwrap();
        let was_live = (table == "work_item")
            .then(|| super::plugin_events::work_live(&conn, id))
            .transpose()?;
        let change =
            tracon_sync::write_change(&mut conn, site, channel, table, op, id, row, now_ms())
                .map_err(sync_err)?;
        if let Some(was) = was_live {
            super::plugin_events::record_work(&conn, id, was)?;
        }
        Ok(change)
    }

    /// Check a document edit precondition and write its replicated change
    /// while holding the store's single writer transaction. `archived` and
    /// `pinned` of `None` keep whatever the document already was.
    #[allow(clippy::too_many_arguments)]
    pub fn write_document_change(
        &self,
        site: &str,
        channel: &str,
        slug: &str,
        kind: &str,
        title: &str,
        body: &str,
        hash: &str,
        if_hash: Option<&str>,
        create_only: bool,
        new_id: &str,
        archived: Option<bool>,
        pinned: Option<bool>,
    ) -> Result<DocumentWrite> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
                 ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
                params![channel, slug],
                DocumentRow::from_row,
            )
            .optional()?;
        let hash_mismatch = if_hash
            .is_some_and(|want| existing.as_ref().map(|cur| cur.hash.as_str()) != Some(want));
        if (create_only && existing.is_some()) || hash_mismatch {
            let (hash, body) = existing.map(|cur| (cur.hash, cur.body)).unwrap_or_default();
            return Ok(DocumentWrite::Conflict { hash, body });
        }
        // Markdown over an HTML document converts it: the same row, and the
        // generation it served retired after the document change, as an HTML
        // replacement retires its predecessor.
        let (old_chunk_ids, old_file_ids) = match existing.as_ref().filter(|d| d.format == "html") {
            Some(current) => generation_ids(&tx, channel, &current.id, &current.hash)?,
            None => Default::default(),
        };

        let now = now_ms();
        let mut row = DocumentRow {
            id: existing
                .as_ref()
                .map(|d| d.id.clone())
                .unwrap_or_else(|| new_id.to_string()),
            channel: channel.to_string(),
            slug: slug.to_string(),
            kind: kind.to_string(),
            title: title.to_string(),
            body: body.to_string(),
            hash: hash.to_string(),
            format: "markdown".to_string(),
            entry_path: None,
            source_name: None,
            site: site.to_string(),
            hlc_ms: 0,
            deleted: 0,
            archived: archived
                .map(i64::from)
                .or(existing.as_ref().map(|d| d.archived))
                .unwrap_or(0),
            pinned: pinned
                .map(i64::from)
                .or(existing.as_ref().map(|d| d.pinned))
                .unwrap_or(0),
            created_ms: existing.as_ref().map(|d| d.created_ms).unwrap_or(now),
            updated_ms: now,
        };
        let change = tracon_sync::apply::write_change_in_tx(
            &tx,
            site,
            channel,
            "document",
            ChangeOp::Upsert,
            &row.id,
            row.to_change_row(),
            now,
        )
        .map_err(sync_err)?;
        row.hlc_ms = change.hlc_ms;
        let mut changes = vec![change];
        changes.extend(
            tombstone_generation(&tx, site, channel, old_chunk_ids, old_file_ids, now)
                .map_err(sync_err)?,
        );
        tx.commit()?;
        Ok(DocumentWrite::Written {
            row: Box::new(row),
            changes,
        })
    }

    /// Change only an existing document's archive flag, preserving its format,
    /// content identity, and bundle generation.
    pub fn set_document_archived_change(
        &self,
        site: &str,
        channel: &str,
        slug: &str,
        archived: bool,
        if_hash: Option<&str>,
    ) -> Result<DocumentWrite> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let Some(mut row) = tx
            .query_row(
                "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
                 ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
                params![channel, slug],
                DocumentRow::from_row,
            )
            .optional()?
        else {
            return Ok(DocumentWrite::Conflict {
                hash: String::new(),
                body: String::new(),
            });
        };
        if if_hash.is_some_and(|want| want != row.hash) {
            return Ok(DocumentWrite::Conflict {
                hash: row.hash,
                body: row.body,
            });
        }
        row.archived = i64::from(archived);
        row.updated_ms = now_ms();
        let change = tracon_sync::apply::write_change_in_tx(
            &tx,
            site,
            channel,
            "document",
            ChangeOp::Upsert,
            &row.id,
            row.to_change_row(),
            row.updated_ms,
        )
        .map_err(sync_err)?;
        row.hlc_ms = change.hlc_ms;
        tx.commit()?;
        Ok(DocumentWrite::Written {
            row: Box::new(row),
            changes: vec![change],
        })
    }

    /// Change only an existing document's pinned flag, preserving its format,
    /// content identity, and bundle generation.
    pub fn set_document_pinned_change(
        &self,
        site: &str,
        channel: &str,
        slug: &str,
        pinned: bool,
        if_hash: Option<&str>,
    ) -> Result<DocumentWrite> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let Some(mut row) = tx
            .query_row(
                "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
                 ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
                params![channel, slug],
                DocumentRow::from_row,
            )
            .optional()?
        else {
            return Ok(DocumentWrite::Conflict {
                hash: String::new(),
                body: String::new(),
            });
        };
        if if_hash.is_some_and(|want| want != row.hash) {
            return Ok(DocumentWrite::Conflict {
                hash: row.hash,
                body: row.body,
            });
        }
        row.pinned = i64::from(pinned);
        row.updated_ms = now_ms();
        let change = tracon_sync::apply::write_change_in_tx(
            &tx,
            site,
            channel,
            "document",
            ChangeOp::Upsert,
            &row.id,
            row.to_change_row(),
            row.updated_ms,
        )
        .map_err(sync_err)?;
        row.hlc_ms = change.hlc_ms;
        tx.commit()?;
        Ok(DocumentWrite::Written {
            row: Box::new(row),
            changes: vec![change],
        })
    }

    /// Validate and atomically install one immutable HTML bundle generation.
    ///
    /// Bundle records precede the document change; prior-generation tombstones
    /// follow it. Publishing the returned order prevents peers from observing
    /// a document generation before its files and chunks. An existing Markdown
    /// document converts in place. `archived` and `pinned` of `None` keep
    /// whatever the document already was.
    #[allow(clippy::too_many_arguments)]
    pub fn write_html_document_change(
        &self,
        kinds: &[crate::config::DocKind],
        site: &str,
        channel: &str,
        slug: &str,
        source_name: &str,
        entry_path: &str,
        files: Vec<HtmlFile>,
        if_hash: Option<&str>,
        create_only: bool,
        archived: Option<bool>,
        pinned: Option<bool>,
    ) -> std::result::Result<(DocumentRow, Vec<Change>), HtmlWriteError> {
        if source_name.is_empty()
            || source_name.len() > 255
            || source_name.contains(['\0', '/', '\\'])
        {
            return Err(HtmlWriteError::InvalidSourceName);
        }
        let bundle = validate_bundle(kinds, slug, entry_path, files)?;
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let existing = tx
            .query_row(
                "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
                 ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
                params![channel, slug],
                DocumentRow::from_row,
            )
            .optional()?;
        let hash_mismatch = if_hash
            .is_some_and(|want| existing.as_ref().map(|cur| cur.hash.as_str()) != Some(want));
        if (create_only && existing.is_some()) || hash_mismatch {
            let (hash, body) = existing.map(|cur| (cur.hash, cur.body)).unwrap_or_default();
            return Err(HtmlWriteError::Conflict { hash, body });
        }

        let (old_chunk_ids, old_file_ids) =
            match existing.as_ref().filter(|doc| doc.format == "html") {
                Some(current) => generation_ids(&tx, channel, &current.id, &current.hash)?,
                None => Default::default(),
            };

        let now = now_ms();
        let document_id = existing
            .as_ref()
            .map(|doc| doc.id.clone())
            .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
        let mut changes = Vec::new();
        for file in &bundle.files {
            let file_id = uuid::Uuid::now_v7().to_string();
            let chunks: Vec<&[u8]> = file.bytes.chunks(CHUNK_BYTES).collect();
            let file_row = json!({
                "channel": channel,
                "document_id": document_id,
                "document_hash": bundle.hash,
                "path": file.path,
                "media_type": media_type(&file.path, file.path == bundle.entry_path),
                "size_bytes": file.bytes.len() as i64,
                "content_hash": content_hash(&file.bytes),
                "chunk_count": chunks.len() as i64,
                "created_ms": now,
                "updated_ms": now,
            });
            changes.push(tracon_sync::apply::write_change_in_tx(
                &tx,
                site,
                channel,
                "document_bundle_file",
                ChangeOp::Upsert,
                &file_id,
                file_row,
                now,
            )?);
            for (chunk_ix, bytes) in chunks.into_iter().enumerate() {
                let chunk_id = uuid::Uuid::now_v7().to_string();
                let chunk_row = json!({
                    "channel": channel,
                    "document_id": document_id,
                    "document_hash": bundle.hash,
                    "file_id": file_id,
                    "chunk_ix": chunk_ix as i64,
                    "bytes_b64": base64::engine::general_purpose::STANDARD.encode(bytes),
                    "content_hash": content_hash(bytes),
                    "created_ms": now,
                    "updated_ms": now,
                });
                changes.push(tracon_sync::apply::write_change_in_tx(
                    &tx,
                    site,
                    channel,
                    "document_bundle_chunk",
                    ChangeOp::Upsert,
                    &chunk_id,
                    chunk_row,
                    now,
                )?);
            }
        }

        let mut row = DocumentRow {
            id: document_id,
            channel: channel.to_string(),
            slug: slug.to_string(),
            kind: kind_of(kinds, slug).to_string(),
            title: bundle.title,
            body: bundle.entry_html,
            hash: bundle.hash,
            format: "html".to_string(),
            entry_path: Some(bundle.entry_path),
            source_name: Some(source_name.to_string()),
            site: site.to_string(),
            hlc_ms: 0,
            deleted: 0,
            archived: archived
                .map(i64::from)
                .or(existing.as_ref().map(|doc| doc.archived))
                .unwrap_or(0),
            pinned: pinned
                .map(i64::from)
                .or(existing.as_ref().map(|doc| doc.pinned))
                .unwrap_or(0),
            created_ms: existing.as_ref().map(|doc| doc.created_ms).unwrap_or(now),
            updated_ms: now,
        };
        let document_change = tracon_sync::apply::write_change_in_tx(
            &tx,
            site,
            channel,
            "document",
            ChangeOp::Upsert,
            &row.id,
            row.to_change_row(),
            now,
        )?;
        row.hlc_ms = document_change.hlc_ms;
        changes.push(document_change);
        changes.extend(tombstone_generation(
            &tx,
            site,
            channel,
            old_chunk_ids,
            old_file_ids,
            now,
        )?);

        tx.commit()?;
        Ok((row, changes))
    }

    /// Tombstone a document and the current HTML generation in one commit.
    /// Markdown documents still produce exactly one document tombstone.
    /// `if_hash` is the caller's precondition: the hash it last read.
    pub fn delete_document_change(
        &self,
        site: &str,
        channel: &str,
        slug: &str,
        if_hash: Option<&str>,
    ) -> Result<DocumentDelete> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let Some(existing) = tx
            .query_row(
                "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
                 ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
                params![channel, slug],
                DocumentRow::from_row,
            )
            .optional()?
        else {
            return Ok(match if_hash {
                Some(_) => DocumentDelete::Conflict {
                    hash: String::new(),
                    body: String::new(),
                },
                None => DocumentDelete::Missing,
            });
        };
        if if_hash.is_some_and(|want| want != existing.hash) {
            return Ok(DocumentDelete::Conflict {
                hash: existing.hash,
                body: existing.body,
            });
        }
        let (chunk_ids, file_ids) = match existing.format.as_str() {
            "html" => generation_ids(&tx, channel, &existing.id, &existing.hash)?,
            _ => Default::default(),
        };

        let now = now_ms();
        let mut changes = vec![tracon_sync::apply::write_change_in_tx(
            &tx,
            site,
            channel,
            "document",
            ChangeOp::Delete,
            &existing.id,
            Value::Null,
            now,
        )
        .map_err(sync_err)?];
        changes.extend(
            tombstone_generation(&tx, site, channel, chunk_ids, file_ids, now).map_err(sync_err)?,
        );
        tx.commit()?;
        Ok(DocumentDelete::Deleted(changes))
    }

    pub fn apply_changes(
        &self,
        sender: &str,
        channel: &str,
        changes: &[Change],
    ) -> Result<Vec<Applied>> {
        let mut conn = self.conn.lock().unwrap();
        let was_live = changes
            .iter()
            .map(|c| {
                (c.table == "work_item")
                    .then(|| super::plugin_events::work_live(&conn, &c.id))
                    .transpose()
            })
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let results = tracon_sync::apply_changes(&mut conn, sender, channel, changes, now_ms())
            .map_err(sync_err)?;
        // A plugin following the items it created hears of a peer's change
        // as of a local one.
        let mut stored = std::collections::HashSet::new();
        for ((change, result), was) in changes.iter().zip(&results).zip(was_live) {
            if let (Some(was), Applied::Stored) = (was, result) {
                let was = was || stored.contains(change.id.as_str());
                super::plugin_events::record_work(&conn, &change.id, was)?;
                stored.insert(change.id.as_str());
            }
        }
        Ok(results)
    }

    pub fn changes_of_site_after(
        &self,
        site: &str,
        channel: &str,
        after: i64,
        limit: usize,
    ) -> Result<Vec<Change>> {
        let conn = self.conn.lock().unwrap();
        tracon_sync::apply::changes_of_site_after(&conn, site, channel, after, limit)
            .map_err(sync_err)
    }

    pub fn change_log_max(&self, site: &str, channel: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        tracon_sync::apply::change_log_max(&conn, site, channel).map_err(sync_err)
    }

    pub fn sites_on_channel(&self, channel: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        tracon_sync::apply::sites_on_channel(&conn, channel).map_err(sync_err)
    }

    pub fn prune_tombstones(&self, older_than_ms: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        tracon_sync::apply::prune_tombstones(&conn, older_than_ms).map_err(sync_err)
    }

    // ---- documents ----

    /// The live document at a slug. Two sites creating the same slug offline
    /// converge to two rows; the later write is the one that reads.
    pub fn doc_get(&self, channel: &str, slug: &str) -> Result<Option<DocumentRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM document WHERE channel = ?1 AND slug = ?2 AND deleted = 0
             ORDER BY hlc_ms DESC, hlc_ctr DESC LIMIT 1",
            params![channel, slug],
            DocumentRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn html_bundle_metadata(&self, document: &DocumentRow) -> Result<Vec<HtmlFileMetadata>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path, media_type, size_bytes FROM document_bundle_file
             WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND deleted = 0
             ORDER BY path",
        )?;
        let files = stmt
            .query_map(
                params![document.channel, document.id, document.hash],
                |row| {
                    Ok(HtmlFileMetadata {
                        path: row.get(0)?,
                        media_type: row.get(1)?,
                        size_bytes: row.get(2)?,
                    })
                },
            )?
            .collect::<std::result::Result<_, _>>()?;
        Ok(files)
    }

    /// Reassemble and authenticate the current HTML generation.
    pub fn read_html_bundle(
        &self,
        document: &DocumentRow,
    ) -> std::result::Result<Vec<StoredHtmlFile>, HtmlReadError> {
        use crate::corpus::html::{MAX_BUNDLE_BYTES, MAX_FILES, MAX_FILE_BYTES};

        if document.format != "html" {
            return Err(HtmlReadError::Corrupt("document is not HTML".into()));
        }
        let entry_path = document
            .entry_path
            .as_deref()
            .ok_or_else(|| HtmlReadError::Corrupt("entry path is missing".into()))?;
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, path, media_type, size_bytes, content_hash, chunk_count
             FROM document_bundle_file
             WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND deleted = 0
             ORDER BY path",
        )?;
        let records: Vec<(String, String, String, i64, String, i64)> = stmt
            .query_map(
                params![document.channel, document.id, document.hash],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )?
            .collect::<std::result::Result<_, _>>()?;
        if records.is_empty() || records.len() > MAX_FILES {
            return Err(HtmlReadError::Corrupt(
                "file set is missing or oversized".into(),
            ));
        }

        let mut total_bytes = 0usize;
        let mut html_files = Vec::with_capacity(records.len());
        let mut media_types = std::collections::HashMap::with_capacity(records.len());
        for (file_id, path, media_type, size_bytes, file_hash, chunk_count) in records {
            if size_bytes < 0 || size_bytes as usize > MAX_FILE_BYTES || chunk_count <= 0 {
                return Err(HtmlReadError::Corrupt(format!(
                    "invalid metadata for {path}"
                )));
            }
            let mut stmt = conn.prepare(
                "SELECT chunk_ix, bytes_b64, content_hash
                 FROM document_bundle_chunk
                 WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3
                   AND file_id = ?4 AND deleted = 0
                 ORDER BY chunk_ix",
            )?;
            let chunks: Vec<(i64, String, String)> = stmt
                .query_map(
                    params![document.channel, document.id, document.hash, file_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?
                .collect::<std::result::Result<_, _>>()?;
            if chunks.len() != chunk_count as usize {
                return Err(HtmlReadError::Corrupt(format!(
                    "chunk count does not match for {path}"
                )));
            }
            let mut bytes = Vec::with_capacity(size_bytes as usize);
            for (expected_ix, (chunk_ix, encoded, hash)) in chunks.into_iter().enumerate() {
                if chunk_ix != expected_ix as i64 {
                    return Err(HtmlReadError::Corrupt(format!(
                        "chunk order is incomplete for {path}"
                    )));
                }
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(encoded.as_bytes())
                    .map_err(|_| {
                        HtmlReadError::Corrupt(format!("chunk encoding is invalid for {path}"))
                    })?;
                if content_hash(&decoded) != hash {
                    return Err(HtmlReadError::Corrupt(format!(
                        "chunk hash does not match for {path}"
                    )));
                }
                bytes.extend_from_slice(&decoded);
            }
            if bytes.len() != size_bytes as usize || content_hash(&bytes) != file_hash {
                return Err(HtmlReadError::Corrupt(format!(
                    "file hash does not match for {path}"
                )));
            }
            total_bytes = total_bytes
                .checked_add(bytes.len())
                .ok_or_else(|| HtmlReadError::Corrupt("bundle size overflow".into()))?;
            if total_bytes > MAX_BUNDLE_BYTES {
                return Err(HtmlReadError::Corrupt(
                    "bundle exceeds its size limit".into(),
                ));
            }
            media_types.insert(path.clone(), media_type);
            html_files.push(HtmlFile { path, bytes });
        }
        let validated = validate_bundle(&[], &document.slug, entry_path, html_files)
            .map_err(|error| HtmlReadError::Corrupt(error.to_string()))?;
        if validated.hash != document.hash || validated.entry_html != document.body {
            return Err(HtmlReadError::Corrupt(
                "generation hash or entry body does not match".into(),
            ));
        }
        Ok(validated
            .files
            .into_iter()
            .map(|file| StoredHtmlFile {
                media_type: media_types
                    .remove(&file.path)
                    .unwrap_or_else(|| "application/octet-stream".into()),
                path: file.path,
                bytes: file.bytes,
            })
            .collect())
    }

    pub fn doc_by_id(&self, id: &str) -> Result<Option<DocumentRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM document WHERE id = ?1",
            [id],
            DocumentRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every live document, optionally on one channel, without bodies.
    /// Archived ones are included, flagged; the caller decides what to show.
    pub fn doc_list(&self, channel: Option<&str>) -> Result<Vec<DocumentRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, channel, slug, kind, title, '' AS body, hash, site, hlc_ms, deleted,
                    archived, pinned, format, entry_path, source_name, created_ms, updated_ms
             FROM document WHERE deleted = 0 AND (?1 IS NULL OR channel = ?1)
             ORDER BY channel, kind, slug",
        )?;
        let rows = stmt
            .query_map([channel], DocumentRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(dedupe_slugs(rows))
    }

    /// Every live document and memory body on this node, as
    /// `(table, id, channel, body)`, for the embedder to reconcile its index
    /// against. Tombstones are excluded: a deleted record must leave no vector
    /// behind, and `index_record` forgets one whose body has gone.
    pub fn rows_to_embed(&self) -> Result<Vec<(String, String, String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT id, channel, title, body FROM document
             WHERE deleted = 0 AND format = 'markdown'",
        )?;
        let rows = stmt.query_map([], |r| {
            let title: String = r.get(2)?;
            let body: String = r.get(3)?;
            Ok((
                "document".to_string(),
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                embed_text(&title, &body),
            ))
        })?;
        for row in rows {
            out.push(row?);
        }
        let mut stmt = conn.prepare(
            "SELECT id, channel, body FROM memory
             WHERE deleted = 0 AND state IN ('active', 'promoted')",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                "memory".to_string(),
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Rebuild the document and memory full-text indexes where they no longer
    /// match their tables, and say whether either needed it. Both are external
    /// content indexes keyed on rowid, which triggers keep in step; anything
    /// that writes around them leaves search answering from what used to be.
    pub fn repair_search_index(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let mut repaired = false;
        for table in ["document_fts", "memory_fts"] {
            let check = format!("INSERT INTO {table}({table}, rank) VALUES ('integrity-check', 1)");
            if conn.execute(&check, []).is_err() {
                conn.execute(
                    &format!("INSERT INTO {table}({table}) VALUES ('rebuild')"),
                    [],
                )?;
                repaired = true;
            }
        }
        Ok(repaired)
    }

    /// Documents matching free text, with a snippet, best first.
    pub fn doc_search(
        &self,
        channel: Option<&str>,
        kind: Option<KindFilter<'_>>,
        text: &str,
        limit: usize,
    ) -> Result<Vec<RecallHit>> {
        self.doc_search_hybrid(channel, kind, text, limit, &[])
    }

    /// The same, fused with the vector index's neighbours, each side weighing
    /// the same ([`fuse`]). With no `vectors` the order is the keyword one.
    ///
    /// `kind` is decided from each slug against the configured kinds, not
    /// from the kind stored with the row, which is only what it classified
    /// as when it was written.
    pub fn doc_search_hybrid(
        &self,
        channel: Option<&str>,
        kind: Option<KindFilter<'_>>,
        text: &str,
        limit: usize,
        vectors: &[Neighbour],
    ) -> Result<Vec<RecallHit>> {
        // One list per model: channels searched together may each be on
        // their own, and distances from two models cannot be compared.
        let mut near: Vec<Vec<(&str, i64, i64)>> = Vec::new();
        for (at, neighbour) in vectors.iter().enumerate() {
            if vectors[..at].iter().any(|n| n.model == neighbour.model) {
                continue;
            }
            let of_model = vectors.iter().filter(|n| n.model == neighbour.model);
            near.push(nearest_by_source(of_model, "document"));
        }
        let q = fts_query(text);
        if q.is_empty() && near.is_empty() {
            return Ok(Vec::new());
        }
        // Scoped: `doc_by_id` below takes the same lock, and this mutex is not
        // reentrant.
        let mut hits: Vec<RecallHit> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT d.id, d.slug, d.title, d.format, snippet(document_fts, 1, '', '', '…', 14) AS snip, bm25(document_fts) AS score
                 FROM document_fts JOIN document d ON d.rowid = document_fts.rowid
                 WHERE document_fts MATCH ?1 AND d.deleted = 0 AND d.archived = 0
                   AND (?2 IS NULL OR d.channel = ?2)
                 ORDER BY score LIMIT ?3",
            )?;
            // Filtered by kind after the query, so the limit is applied
            // after the filter.
            let candidates = limit.max(CANDIDATES);
            let sql_limit = if kind.is_some() {
                -1
            } else {
                candidates as i64
            };
            let rows: Vec<RecallHit> = stmt
                .query_map(params![q, channel, sql_limit], |r| {
                    Ok(RecallHit {
                        kind: "document".into(),
                        id: r.get(0)?,
                        slug: Some(r.get(1)?),
                        title: Some(r.get(2)?),
                        format: Some(r.get(3)?),
                        text: r.get(4)?,
                        scope: None,
                        confidence: None,
                        rank: TIER_DOCUMENT,
                        correction_pending: None,
                    })
                })?
                .collect::<std::result::Result<Vec<RecallHit>, _>>()?;
            rows.into_iter()
                .filter(|hit| {
                    kind.is_none_or(|k| hit.slug.as_deref().is_some_and(|slug| k.admits(slug)))
                })
                .take(candidates)
                .collect()
        };
        self.fuse_documents(&mut hits, &near, channel, kind)?;
        self.rank_named_first(&mut hits, channel, kind, text)?;
        hits.truncate(limit);
        Ok(hits)
    }

    /// Rank `hits`, in keyword order, together with the vector index's
    /// neighbours, a list for each model that found some, adding the ones keywords missed: the entire reason for
    /// having vectors.
    fn fuse_documents(
        &self,
        hits: &mut Vec<RecallHit>,
        near: &[Vec<(&str, i64, i64)>],
        channel: Option<&str>,
        kind: Option<KindFilter<'_>>,
    ) -> Result<()> {
        let keyword: Vec<String> = hits.iter().map(|h| h.id.clone()).collect();
        let mut lists = Vec::new();
        for of_model in near {
            let mut alike = Vec::new();
            for (id, offset, len) in of_model {
                if keyword.iter().any(|k| k == id) {
                    alike.push(*id);
                    continue;
                }
                let Some(row) = self.doc_by_id(id)? else {
                    continue;
                };
                // Only Markdown is embedded, and a vector left from before a
                // document became HTML would slice its new body at old offsets.
                if row.deleted != 0
                    || row.archived != 0
                    || row.format != "markdown"
                    || channel.is_some_and(|c| c != row.channel)
                    || kind.is_some_and(|k| !k.admits(&row.slug))
                {
                    continue;
                }
                alike.push(*id);
                hits.push(RecallHit {
                    kind: "document".into(),
                    id: row.id.clone(),
                    slug: Some(row.slug),
                    title: Some(row.title.clone()),
                    format: Some(row.format),
                    text: span_of(&row.title, &row.body, *offset, *len),
                    scope: None,
                    confidence: None,
                    rank: TIER_DOCUMENT,
                    correction_pending: None,
                });
            }
            lists.push((1.0, alike));
        }
        lists.push((1.0, keyword.iter().map(String::as_str).collect()));
        let score = fuse(&lists);
        for h in hits.iter_mut() {
            h.rank = rank_in(TIER_DOCUMENT, score.get(&h.id).copied().unwrap_or(0.0));
        }
        // Stable, so where the two sides tie the keyword match goes first.
        hits.sort_by(by_rank);
        Ok(())
    }

    /// Put the documents a query names first: those whose title or slug holds
    /// every significant word of it. bm25 weighs a word in a short title no
    /// more than the same word repeated through long bodies, and a slug is not
    /// indexed at all, so searching for `runbook` or `note-deploy-runbook` could
    /// return everything but "Deploy runbook". This reads titles and
    /// slugs directly, so it holds even where the full-text index has drifted.
    fn rank_named_first(
        &self,
        hits: &mut Vec<RecallHit>,
        channel: Option<&str>,
        kind: Option<KindFilter<'_>>,
        text: &str,
    ) -> Result<()> {
        let wanted = name_words(text);
        if wanted.is_empty() {
            return Ok(());
        }
        let named: Vec<(String, String, String)> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id, slug, title FROM document
                 WHERE deleted = 0 AND archived = 0
                   AND (?1 IS NULL OR channel = ?1)",
            )?;
            let rows = stmt
                .query_map(params![channel], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<Vec<(String, String, String)>, _>>()?;
            rows.into_iter()
                .filter(|(_, slug, _)| kind.is_none_or(|k| k.admits(slug)))
                .filter(|(_, slug, title)| {
                    let mut have = name_words(title);
                    have.extend(name_words(slug));
                    wanted.iter().all(|w| have.contains(w))
                })
                .collect()
        };
        if named.is_empty() {
            return Ok(());
        }
        let ids: std::collections::HashSet<&str> =
            named.iter().map(|(id, ..)| id.as_str()).collect();
        for (id, ..) in &named {
            if hits.iter().any(|h| &h.id == id) {
                continue;
            }
            let Some(row) = self.doc_by_id(id)? else {
                continue;
            };
            hits.push(RecallHit {
                kind: "document".into(),
                id: row.id.clone(),
                slug: Some(row.slug),
                title: Some(row.title.clone()),
                format: Some(row.format),
                text: span_of(&row.title, &row.body, 0, 0),
                scope: None,
                confidence: None,
                rank: TIER_DOCUMENT,
                correction_pending: None,
            });
        }
        // Named documents keep their order among themselves and go just ahead
        // of the best of the rest, so the tier they share with other documents
        // in recall is unchanged.
        let floor = hits
            .iter()
            .filter(|h| !ids.contains(h.id.as_str()))
            .map(|h| h.rank)
            .fold(TIER_DOCUMENT, f64::min);
        hits.sort_by(|a, b| {
            let (an, bn) = (ids.contains(a.id.as_str()), ids.contains(b.id.as_str()));
            bn.cmp(&an).then(by_rank(a, b))
        });
        let count = ids.len();
        for (i, h) in hits.iter_mut().take(count).enumerate() {
            // Together less than half a tier, however many are named.
            h.rank = floor - 0.5 * (count - i) as f64 / count as f64;
        }
        Ok(())
    }

    // ---- memory ----

    pub fn memory_get(&self, id: &str) -> Result<Option<MemoryRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM memory WHERE id = ?1",
            [id],
            MemoryRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Memories on a channel, newest first, optionally of one state.
    pub fn memory_list(
        &self,
        channel: &str,
        state: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemoryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM memory WHERE channel = ?1 AND deleted = 0 AND (?2 IS NULL OR state = ?2)
             ORDER BY hlc_ms DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![channel, state, limit as i64], MemoryRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// What a session is always told: the channel's directives, global and for
    /// its project, plus its project's high-confidence facts. A fact retained
    /// for the whole channel is not told to every session on it: it is about
    /// whatever its author was working on, which is rarely this session's
    /// repository, and `recall` still finds it. Empty query, no FTS.
    pub fn directives_for(
        &self,
        channel: &str,
        project_id: Option<&str>,
    ) -> Result<Vec<MemoryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM memory WHERE channel = ?1 AND deleted = 0
               AND state IN ('active', 'promoted')
               AND ((kind = 'directive'
                     AND (scope = 'global' OR scope = 'client' OR (scope = 'project' AND scope_ref = ?2)))
                 OR (kind = 'fact' AND confidence >= ?3 AND scope = 'project' AND scope_ref = ?2))
             ORDER BY CASE kind WHEN 'directive' THEN 0 ELSE 1 END, confidence DESC, created_ms DESC",
        )?;
        let rows = stmt
            .query_map(params![channel, project_id, CONFIDENT], MemoryRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Every memory a session on `project_id` is shown an index of at
    /// start: live, in the channel's global or client scope or that
    /// project's, and never an episode, a session's own, or a lesson the
    /// operator has not promoted. Directives first, then facts by confidence
    /// and age, then lessons. `None` for a caller with no project: the
    /// channel-wide ones alone.
    pub fn memory_index(&self, channel: &str, project_id: Option<&str>) -> Result<Vec<MemoryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM memory WHERE channel = ?1 AND deleted = 0
               AND state IN ('active', 'promoted')
               AND (scope = 'global' OR scope = 'client' OR (scope = 'project' AND scope_ref = ?2))
               AND (kind IN ('directive', 'fact') OR (kind = 'lesson' AND state = 'promoted'))
             ORDER BY CASE kind WHEN 'directive' THEN 0 WHEN 'fact' THEN 1 ELSE 2 END,
                      confidence DESC, created_ms DESC",
        )?;
        let rows = stmt
            .query_map(params![channel, project_id], MemoryRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Ranked recall across memories and documents: directives first, then
    /// facts by confidence and age, then promoted lessons, then documents by
    /// relevance; episodes only when asked for. Scope narrows to what the
    /// session can see: its own, its project's, the client's, the global.
    #[allow(clippy::too_many_arguments)]
    pub fn recall(
        &self,
        channel: &str,
        text: &str,
        project_id: Option<&str>,
        session_id: Option<&str>,
        kinds: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<RecallHit>> {
        self.recall_hybrid(channel, text, project_id, session_id, kinds, limit, &[])
    }

    /// The same, fused with the vector index's neighbours. Each tier
    /// ([`tier_of`]) is fused on its own, from its best matches by keyword and
    /// by vector, so a directive that matches at all is never crowded out by
    /// facts that match better. For facts, confidence and age are a third list
    /// at half weight.
    #[allow(clippy::too_many_arguments)]
    pub fn recall_hybrid(
        &self,
        channel: &str,
        text: &str,
        project_id: Option<&str>,
        session_id: Option<&str>,
        kinds: Option<&[String]>,
        limit: usize,
        vectors: &[Neighbour],
    ) -> Result<Vec<RecallHit>> {
        let near = nearest_by_source(vectors, "memory");
        let q = fts_query(text);
        if q.is_empty() && near.is_empty() {
            return Ok(Vec::new());
        }
        let want = |k: &str| {
            kinds
                .map(|ks| ks.iter().any(|x| x == k))
                .unwrap_or(k != KIND_EPISODE)
        };
        let now = now_ms() as f64;
        let candidates = limit.max(CANDIDATES);
        /// One tier's hits, with the lists they came from, best first.
        #[derive(Default)]
        struct Tier {
            hits: Vec<RecallHit>,
            keyword: Vec<String>,
            alike: Vec<String>,
            /// Facts only: confidence halved for every half-life of age.
            trust: Vec<(String, f64)>,
        }
        impl Tier {
            fn add(&mut self, row: MemoryRow, now: f64) {
                if row.kind == KIND_FACT {
                    let age = (now - row.created_ms as f64).max(0.0);
                    let trust = row.confidence * 0.5f64.powf(age / FACT_HALF_LIFE_MS);
                    self.trust.push((row.id.clone(), trust));
                }
                self.hits.push(RecallHit {
                    kind: row.kind,
                    id: row.id,
                    slug: None,
                    title: None,
                    format: None,
                    text: row.body,
                    scope: Some(row.scope),
                    confidence: Some(row.confidence),
                    rank: 0.0,
                    correction_pending: None,
                });
            }
        }
        let mut tiers: std::collections::BTreeMap<u8, Tier> = Default::default();
        // What this session may see, and what a recall returns: the same for
        // a match by meaning as for one by word, so neither is ever a way to
        // another project's or another session's memory.
        let visible = "m.channel = ?2 AND m.deleted = 0
               AND (m.state = 'promoted' OR (m.state = 'active' AND m.kind != 'lesson'))
               AND (m.scope = 'global' OR m.scope = 'client'
                    OR (m.scope = 'project' AND m.scope_ref = ?3)
                    OR (m.scope = 'session' AND m.scope_ref = ?4))";
        if !q.is_empty() {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&format!(
                "SELECT m.* FROM memory_fts JOIN memory m ON m.rowid = memory_fts.rowid
                 WHERE memory_fts MATCH ?1 AND {visible}
                 ORDER BY bm25(memory_fts)",
            ))?;
            let mut rows = stmt.query(params![q, channel, project_id, session_id])?;
            while let Some(row) = rows.next()? {
                let kind: String = row.get("kind")?;
                if !want(&kind) {
                    continue;
                }
                let tier = tiers.entry(tier_of(&kind) as u8).or_default();
                if tier.keyword.len() < candidates {
                    let row = MemoryRow::from_row(row)?;
                    tier.keyword.push(row.id.clone());
                    tier.add(row, now);
                }
            }
        }
        if !near.is_empty() {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&format!(
                "SELECT m.* FROM memory m WHERE m.id = ?1 AND {visible}"
            ))?;
            for (id, ..) in &near {
                let row = stmt
                    .query_row(
                        params![id, channel, project_id, session_id],
                        MemoryRow::from_row,
                    )
                    .optional()?;
                let Some(row) = row.filter(|row| want(&row.kind)) else {
                    continue;
                };
                let tier = tiers.entry(tier_of(&row.kind) as u8).or_default();
                tier.alike.push(row.id.clone());
                if !tier.keyword.contains(&row.id) {
                    tier.add(row, now);
                }
            }
        }
        let mut hits: Vec<RecallHit> = Vec::new();
        for mut tier in tiers.into_values() {
            tier.trust.sort_by(|a, b| b.1.total_cmp(&a.1));
            let score = fuse(&[
                (1.0, tier.keyword.iter().map(String::as_str).collect()),
                (1.0, tier.alike.iter().map(String::as_str).collect()),
                (
                    TRUST_WEIGHT,
                    tier.trust.iter().map(|(id, _)| id.as_str()).collect(),
                ),
            ]);
            for h in &mut tier.hits {
                h.rank = rank_in(tier_of(&h.kind), score.get(&h.id).copied().unwrap_or(0.0));
            }
            hits.append(&mut tier.hits);
        }
        // A memory a waiting correction names is still returned, marked, so a
        // session sees both that it may be wrong and what would replace it.
        if !hits.is_empty() {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id FROM memory WHERE supersedes = ?1 AND channel = ?2 AND deleted = 0
                   AND state IN ('candidate', 'proposed')
                 ORDER BY created_ms DESC LIMIT 1",
            )?;
            for h in hits.iter_mut() {
                h.correction_pending = stmt
                    .query_row(params![h.id, channel], |r| r.get(0))
                    .optional()?;
            }
        }
        if want("document") {
            hits.extend(self.doc_search_hybrid(Some(channel), None, text, limit, vectors)?);
        }
        hits.sort_by(by_rank);
        hits.truncate(limit);
        Ok(hits)
    }

    // ---- promotions ----

    pub fn promotion_get(&self, id: &str) -> Result<Option<PromotionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM promotion WHERE id = ?1",
            [id],
            PromotionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn open_promotions(&self) -> Result<Vec<PromotionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM promotion WHERE state = 'open' AND deleted = 0 ORDER BY created_ms ASC",
        )?;
        let rows = stmt
            .query_map([], PromotionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- projects ----

    pub fn project_put(&self, p: &ProjectRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project (id, channel, name, remote_url, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, remote_url = excluded.remote_url",
            params![p.id, p.channel, p.name, p.remote_url, p.created_ms],
        )?;
        Ok(())
    }

    /// The projects this node knows on a channel, by name. Projects are
    /// this node's own record; an item from a peer can name one missing here.
    pub fn project_list(&self, channel: &str) -> Result<Vec<ProjectRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM project WHERE channel = ?1 ORDER BY name COLLATE NOCASE, id")?;
        let rows = stmt
            .query_map([channel], |r| {
                Ok(ProjectRow {
                    id: r.get("id")?,
                    channel: r.get("channel")?,
                    name: r.get("name")?,
                    remote_url: r.get("remote_url")?,
                    created_ms: r.get("created_ms")?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn project_get(&self, id: &str) -> Result<Option<ProjectRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT * FROM project WHERE id = ?1", [id], |r| {
            Ok(ProjectRow {
                id: r.get("id")?,
                channel: r.get("channel")?,
                name: r.get("name")?,
                remote_url: r.get("remote_url")?,
                created_ms: r.get("created_ms")?,
            })
        })
        .optional()
        .map_err(Into::into)
    }

    /// The canonical remote (`host/owner/name`) of the repository a session
    /// works on, as its launch resolved it into the project row. A session
    /// launched on a retained workspace (a continuation, a reopen) has a
    /// workspace project with no remote, so the lineage is followed back to
    /// the session that was launched on the checkout.
    pub fn session_remote(&self, session_id: &str) -> Result<Option<String>> {
        // Lineage is a chain of continuations; nothing legitimate is anywhere
        // near this long, and the bound keeps a cycle from looping.
        const MAX_LINEAGE: usize = 32;
        let mut next = Some(session_id.to_string());
        for _ in 0..MAX_LINEAGE {
            let Some(id) = next else { break };
            let Some(session) = self.get_session(&id)? else {
                break;
            };
            if let Some(remote) = session
                .project_id
                .as_deref()
                .map(|project| self.project_get(project))
                .transpose()?
                .flatten()
                .and_then(|project| project.remote_url)
            {
                return Ok(Some(remote));
            }
            next = session.continued_from.or(session.parent_session);
        }
        Ok(None)
    }
}

/// Of rows sharing a slug (two sites created it offline), keep the newest.
/// The live chunk and file ids of one HTML bundle generation, chunks first,
/// in the order their tombstones are written.
fn generation_ids(
    tx: &rusqlite::Transaction<'_>,
    channel: &str,
    document_id: &str,
    hash: &str,
) -> rusqlite::Result<(Vec<String>, Vec<String>)> {
    let ids = |sql: &str| -> rusqlite::Result<Vec<String>> {
        tx.prepare(sql)?
            .query_map(params![channel, document_id, hash], |row| {
                row.get::<_, String>(0)
            })?
            .collect()
    };
    Ok((
        ids("SELECT id FROM document_bundle_chunk
             WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND deleted = 0
             ORDER BY file_id, chunk_ix")?,
        ids("SELECT id FROM document_bundle_file
             WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND deleted = 0
             ORDER BY path")?,
    ))
}

/// Tombstone a generation's chunks and then its files, inside `tx`. Always
/// written after the document change that stops serving it.
fn tombstone_generation(
    tx: &rusqlite::Transaction<'_>,
    site: &str,
    channel: &str,
    chunk_ids: Vec<String>,
    file_ids: Vec<String>,
    now: i64,
) -> std::result::Result<Vec<Change>, tracon_sync::SyncError> {
    let chunks = chunk_ids
        .into_iter()
        .map(|id| ("document_bundle_chunk", id));
    let files = file_ids.into_iter().map(|id| ("document_bundle_file", id));
    chunks
        .chain(files)
        .map(|(table, id)| {
            tracon_sync::apply::write_change_in_tx(
                tx,
                site,
                channel,
                table,
                ChangeOp::Delete,
                &id,
                Value::Null,
                now,
            )
        })
        .collect()
}

fn dedupe_slugs(rows: Vec<DocumentRow>) -> Vec<DocumentRow> {
    let mut out: Vec<DocumentRow> = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(existing) = out
            .iter_mut()
            .find(|d| d.channel == r.channel && d.slug == r.slug)
        {
            if r.hlc_ms > existing.hlc_ms {
                *existing = r;
            }
        } else {
            out.push(r);
        }
    }
    out
}

pub(crate) fn sync_err(e: tracon_sync::SyncError) -> StoreError {
    match e {
        tracon_sync::SyncError::Sqlite(e) => e.into(),
        tracon_sync::SyncError::Malformed(m) => StoreError::Invalid(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(channel: &str, slug: &str, kind: &str, title: &str, body: &str) -> Value {
        json!({"channel": channel, "slug": slug, "kind": kind, "title": title, "body": body, "hash": "h", "created_ms": 1, "updated_ms": 1})
    }
    fn mem(
        kind: &str,
        scope: &str,
        scope_ref: Option<&str>,
        body: &str,
        confidence: f64,
        state: &str,
        created_ms: i64,
    ) -> Value {
        json!({"channel": "personal", "scope": scope, "scope_ref": scope_ref, "kind": kind, "body": body,
               "source_session": null, "source_node": null, "confidence": confidence, "state": state,
               "created_ms": created_ms, "updated_ms": created_ms})
    }

    #[test]
    fn a_word_in_the_title_or_slug_ranks_that_document_first() {
        let s = Store::open_in_memory().unwrap();
        // Long bodies that say the word over and over outweigh a short title
        // in bm25 alone.
        let chatter = "we follow the runbook daily and the runbook steps find things; ".repeat(20);
        for i in 0..4 {
            s.write_change(
                "A",
                "personal",
                "document",
                ChangeOp::Upsert,
                &format!("chatter{i}"),
                doc(
                    "personal",
                    &format!("repo-chatter{i}"),
                    "repo",
                    &format!("Chatter {i}"),
                    &chatter,
                ),
            )
            .unwrap();
        }
        s.write_change(
            "A",
            "personal",
            "document",
            ChangeOp::Upsert,
            "named",
            doc(
                "personal",
                "note-deploy-runbook",
                "note",
                "Deploy runbook",
                "A list.",
            ),
        )
        .unwrap();
        for query in ["runbook", "Deploy runbook", "note-deploy-runbook"] {
            let hits = s.doc_search(Some("personal"), None, query, 2).unwrap();
            assert_eq!(hits[0].id, "named", "{query}: {hits:?}");
        }
        // Not every word named: the title is no better than any other match.
        let hits = s
            .doc_search(Some("personal"), None, "runbook chatter", 5)
            .unwrap();
        assert_ne!(hits[0].id, "named");

        // Found by its title even when the full-text index has lost it.
        let rowid: i64 = s
            .conn()
            .query_row("SELECT rowid FROM document WHERE id = 'named'", [], |r| {
                r.get(0)
            })
            .unwrap();
        s.conn()
            .execute(
                "INSERT INTO document_fts(document_fts, rowid, title, body)
                 VALUES ('delete', ?1, 'Deploy runbook', 'A list.')",
                [rowid],
            )
            .unwrap();
        let hits = s.doc_search(Some("personal"), None, "runbook", 2).unwrap();
        assert_eq!(hits[0].id, "named");
        assert_eq!(hits[0].text, "Deploy runbook\n\nA list.");

        // And the repair puts it back in the index.
        assert!(s.repair_search_index().unwrap());
        assert!(!s.repair_search_index().unwrap());
        let indexed: i64 = s
            .conn()
            .query_row(
                "SELECT count(*) FROM document_fts WHERE document_fts MATCH 'deploy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 1);
    }

    #[test]
    fn documents_are_read_by_slug_searched_and_deduplicated() {
        let s = Store::open_in_memory().unwrap();
        s.write_change(
            "A",
            "personal",
            "document",
            ChangeOp::Upsert,
            "d1",
            doc(
                "personal",
                "guide-workspace",
                "guide",
                "Workspace",
                "run just test to test",
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "document",
            ChangeOp::Upsert,
            "d2",
            doc(
                "personal",
                "ref-deploy",
                "ref",
                "Deploy",
                "flux reconciles main",
            ),
        )
        .unwrap();
        assert_eq!(
            s.doc_get("personal", "guide-workspace")
                .unwrap()
                .unwrap()
                .body,
            "run just test to test"
        );
        assert!(s.doc_get("work", "guide-workspace").unwrap().is_none());
        let hits = s
            .doc_search(Some("personal"), None, "how do I test?", 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slug.as_deref(), Some("guide-workspace"));
        assert!(hits[0].text.contains("test"));
        let kinds = crate::config::default_doc_kinds();
        let refs = KindFilter {
            kinds: &kinds,
            kind: "ref",
        };
        assert_eq!(s.doc_search(None, Some(refs), "flux", 5).unwrap().len(), 1);
        assert_eq!(s.doc_list(Some("personal")).unwrap().len(), 2);
        // A second site created the same slug later: the list shows one, the newer.
        s.write_change(
            "B",
            "personal",
            "document",
            ChangeOp::Upsert,
            "d3",
            doc("personal", "ref-deploy", "ref", "Deploy (B)", "newer"),
        )
        .unwrap();
        let list = s.doc_list(Some("personal")).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(
            s.doc_get("personal", "ref-deploy").unwrap().unwrap().id,
            "d3"
        );
        // Deleting hides it from every read.
        s.write_change(
            "B",
            "personal",
            "document",
            ChangeOp::Delete,
            "d3",
            Value::Null,
        )
        .unwrap();
        assert_eq!(
            s.doc_get("personal", "ref-deploy").unwrap().unwrap().id,
            "d2"
        );
    }

    fn remember(s: &Store, id: &str, kind: &str, body: &str, confidence: f64) {
        let state = if kind == KIND_LESSON {
            "promoted"
        } else {
            "active"
        };
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            id,
            mem(kind, "global", None, body, confidence, state, now_ms()),
        )
        .unwrap();
    }

    /// A neighbour `id`, as the index returns them: nearest first.
    fn near(table: &str, id: &str) -> Neighbour {
        Neighbour {
            source_table: table.into(),
            source_id: id.into(),
            chunk_ix: 0,
            offset: 0,
            len: 1000,
            distance: 0.5,
            model: "m".into(),
        }
    }

    fn recalled(s: &Store, text: &str, limit: usize, vectors: &[Neighbour]) -> Vec<String> {
        s.recall_hybrid("personal", text, None, None, None, limit, vectors)
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect()
    }

    /// However many facts match better, by word, by meaning and by trust, a
    /// directive that matches at all comes first, and a lesson after them.
    #[test]
    fn no_match_is_strong_enough_to_cross_a_tier() {
        let s = Store::open_in_memory().unwrap();
        let filler = "words that have nothing to do with the question at all ".repeat(12);
        remember(&s, "rule", KIND_DIRECTIVE, &format!("{filler} deploy"), 0.1);
        remember(&s, "lesson", KIND_LESSON, "deploy deploy deploy", 1.0);
        let mut vectors = vec![near("memory", "lesson")];
        for i in 0..60 {
            let id = format!("fact{i:02}");
            remember(&s, &id, KIND_FACT, "deploy with just deploy", 1.0);
            vectors.push(near("memory", &id));
        }
        for vectors in [&vectors[..], &[]] {
            let ids = recalled(&s, "how do I deploy", 100, vectors);
            assert_eq!(ids.first().map(String::as_str), Some("rule"));
            assert_eq!(ids.last().map(String::as_str), Some("lesson"));
            assert_eq!(ids.len(), 62);
            assert_eq!(recalled(&s, "how do I deploy", 1, vectors), ["rule"]);
        }
    }

    #[test]
    fn keywords_and_meaning_weigh_the_same_and_agreement_wins() {
        let s = Store::open_in_memory().unwrap();
        for (id, body) in [
            ("word", "pest pest pest"),
            (
                "both",
                "pest runs, among a good many other words, the whole suite",
            ),
            ("meaning", "how the checks are started"),
        ] {
            remember(&s, id, KIND_LESSON, body, 0.5);
        }
        // Alone, keywords decide.
        assert_eq!(recalled(&s, "pest", 5, &[]), ["word", "both"]);
        // Second by word and by meaning beats first on either side, and a
        // memory sharing no word with the question is found.
        let vectors = [near("memory", "meaning"), near("memory", "both")];
        let ids = recalled(&s, "pest", 5, &vectors);
        assert_eq!(ids, ["both", "word", "meaning"]);
    }

    /// Confidence and age weigh half of what relevance does.
    #[test]
    fn a_fact_is_not_lifted_over_a_better_match_by_confidence_alone() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "match", KIND_FACT, "pest", 0.2);
        remember(
            &s,
            "sure",
            KIND_FACT,
            "pest is mentioned here in passing among other words",
            0.9,
        );
        assert_eq!(recalled(&s, "pest", 5, &[]), ["match", "sure"]);
        // Equally good matches go by it.
        remember(&s, "surer", KIND_FACT, "pest", 0.8);
        let ids = recalled(&s, "pest", 5, &[near("memory", "surer")]);
        assert_eq!(ids[0], "surer");
    }

    #[test]
    fn documents_named_by_the_query_stay_in_their_tier() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "lesson", KIND_LESSON, "read the runbook", 0.5);
        for i in 0..150 {
            s.write_change(
                "A",
                "personal",
                "document",
                ChangeOp::Upsert,
                &format!("d{i}"),
                doc(
                    "personal",
                    &format!("note-runbook-{i}"),
                    "note",
                    &format!("Runbook {i}"),
                    "steps",
                ),
            )
            .unwrap();
        }
        let ids = recalled(&s, "runbook", 200, &[]);
        assert_eq!(ids[0], "lesson");
        assert_eq!(ids.len(), 151);
    }

    #[test]
    fn recall_ranks_directives_then_facts_by_confidence_and_age_then_lessons_then_documents() {
        let s = Store::open_in_memory().unwrap();
        let now = now_ms();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-dir",
            mem(
                KIND_DIRECTIVE,
                "global",
                None,
                "the test command is just test",
                1.0,
                "active",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-fact-new",
            mem(
                KIND_FACT,
                "project",
                Some("p1"),
                "tests live under node/tests",
                0.9,
                "active",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-fact-old",
            mem(
                KIND_FACT,
                "project",
                Some("p1"),
                "tests used to be slow",
                0.9,
                "active",
                now - 400 * 24 * 3600 * 1000,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-lesson",
            mem(
                KIND_LESSON,
                "global",
                None,
                "flaky tests hide behind retries",
                0.8,
                "promoted",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-proposed",
            mem(
                KIND_LESSON,
                "global",
                None,
                "a proposed lesson about tests",
                0.8,
                "proposed",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-other-project",
            mem(
                KIND_FACT,
                "project",
                Some("p2"),
                "another project's test fact",
                0.9,
                "active",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-episode",
            mem(
                KIND_EPISODE,
                "session",
                Some("s1"),
                "ran the tests once",
                1.0,
                "active",
                now,
            ),
        )
        .unwrap();
        s.write_change(
            "A",
            "personal",
            "document",
            ChangeOp::Upsert,
            "d1",
            doc(
                "personal",
                "guide-testing",
                "guide",
                "Testing",
                "how the tests are run",
            ),
        )
        .unwrap();

        let hits = s
            .recall("personal", "test", Some("p1"), Some("s1"), None, 10)
            .unwrap();
        let kinds: Vec<&str> = hits.iter().map(|h| h.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["directive", "fact", "fact", "lesson", "document"],
            "{hits:#?}"
        );
        assert_eq!(
            hits[1].id, "m-fact-new",
            "the fresh fact outranks the decayed one"
        );
        assert!(hits
            .iter()
            .all(|h| h.id != "m-proposed" && h.id != "m-other-project"));
        assert!(
            hits.iter().all(|h| h.kind != "episode"),
            "episodes only when asked"
        );
        let eps = s
            .recall(
                "personal",
                "tests",
                None,
                Some("s1"),
                Some(&["episode".to_string()]),
                10,
            )
            .unwrap();
        assert_eq!(eps.len(), 1);
        assert_eq!(eps[0].kind, "episode");

        s.write_change(
            "A",
            "personal",
            "memory",
            ChangeOp::Upsert,
            "m-fact-channel",
            mem(
                KIND_FACT,
                "global",
                None,
                "usage is counted at the gateway",
                0.9,
                "active",
                now,
            ),
        )
        .unwrap();
        let always = s.directives_for("personal", Some("p1")).unwrap();
        let ids: Vec<&str> = always.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m-dir", "m-fact-new", "m-fact-old"]);
        assert!(s
            .recall("personal", "???", None, None, None, 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn html_generations_write_bundle_before_document_and_retire_prior_rows() {
        let store = Store::open_in_memory().unwrap();
        let first = vec![
            HtmlFile {
                path: "index.html".into(),
                bytes: b"<title>First</title><script src=\"app.js\"></script>".to_vec(),
            },
            HtmlFile {
                path: "app.js".into(),
                bytes: vec![b'x'; CHUNK_BYTES + 1],
            },
        ];
        let (created, changes) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                "ref-demo",
                "demo",
                "index.html",
                first,
                None,
                true,
                None,
                None,
            )
            .unwrap();
        assert_eq!(created.format, "html");
        assert_eq!(created.title, "First");
        assert_eq!(
            created.body,
            "<title>First</title><script src=\"app.js\"></script>"
        );
        assert!(store
            .rows_to_embed()
            .unwrap()
            .iter()
            .all(|(table, id, ..)| table != "document" || id != &created.id));
        let document_ix = changes
            .iter()
            .position(|change| change.table == "document")
            .unwrap();
        assert!(changes[..document_ix]
            .iter()
            .all(|change| change.op == ChangeOp::Upsert));
        assert!(changes[..document_ix]
            .iter()
            .any(|change| change.table == "document_bundle_chunk"));

        let stale = store.write_html_document_change(
            &[],
            "node-a",
            "personal",
            "ref-demo",
            "demo",
            "index.html",
            vec![HtmlFile {
                path: "index.html".into(),
                bytes: b"<title>Stale</title>".to_vec(),
            }],
            Some("stale"),
            false,
            None,
            None,
        );
        assert!(matches!(stale, Err(HtmlWriteError::Conflict { .. })));

        let (replaced, changes) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                "ref-demo",
                "demo",
                "index.html",
                vec![HtmlFile {
                    path: "index.html".into(),
                    bytes: b"<title>Second</title>".to_vec(),
                }],
                Some(&created.hash),
                false,
                None,
                None,
            )
            .unwrap();
        let document_ix = changes
            .iter()
            .position(|change| change.table == "document")
            .unwrap();
        assert!(changes[document_ix + 1..]
            .iter()
            .all(|change| change.op == ChangeOp::Delete));
        let conn = store.conn();
        let retired_files: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM document_bundle_file WHERE document_hash = ?1 AND deleted = 1",
                [&created.hash],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retired_files, 2);
        drop(conn);
        let DocumentDelete::Deleted(deleted) = store
            .delete_document_change("node-a", "personal", "ref-demo", None)
            .unwrap()
        else {
            panic!("expected a delete");
        };
        assert_eq!(deleted[0].table, "document");
        assert_eq!(deleted.len(), 3);
        assert!(store.doc_get("personal", "ref-demo").unwrap().is_none());
        let conn = store.conn();
        let live_generation_rows: i64 = conn
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM document_bundle_file
                     WHERE document_hash = ?1 AND deleted = 0) +
                    (SELECT COUNT(*) FROM document_bundle_chunk
                     WHERE document_hash = ?1 AND deleted = 0)",
                [&replaced.hash],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(live_generation_rows, 0);
    }

    fn live_generation_rows(store: &Store, hash: &str) -> i64 {
        store
            .conn()
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM document_bundle_file
                     WHERE document_hash = ?1 AND deleted = 0) +
                    (SELECT COUNT(*) FROM document_bundle_chunk
                     WHERE document_hash = ?1 AND deleted = 0)",
                [hash],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn two_file_html(store: &Store, slug: &str) -> DocumentRow {
        let (row, _) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                slug,
                "demo",
                "index.html",
                vec![
                    HtmlFile {
                        path: "index.html".into(),
                        bytes: b"<title>Plan</title><script src=\"app.js\"></script>".to_vec(),
                    },
                    HtmlFile {
                        path: "app.js".into(),
                        bytes: vec![b'x'; CHUNK_BYTES + 1],
                    },
                ],
                None,
                true,
                Some(true),
                Some(true),
            )
            .unwrap();
        row
    }

    #[test]
    fn markdown_over_html_converts_in_place_and_then_retires_the_generation() {
        let store = Store::open_in_memory().unwrap();
        let html = two_file_html(&store, "plan-hdr");
        assert_eq!((html.archived, html.pinned), (1, 1));
        assert!(live_generation_rows(&store, &html.hash) > 0);

        let stale = store
            .write_document_change(
                "node-a",
                "personal",
                "plan-hdr",
                "plan",
                "Plan",
                "# Plan",
                "md-hash",
                Some("stale"),
                false,
                "unused",
                None,
                None,
            )
            .unwrap();
        assert!(matches!(stale, DocumentWrite::Conflict { ref hash, .. } if *hash == html.hash));

        let DocumentWrite::Written { row, changes } = store
            .write_document_change(
                "node-a",
                "personal",
                "plan-hdr",
                "plan",
                "Plan",
                "# Plan",
                "md-hash",
                Some(&html.hash),
                false,
                "unused",
                None,
                None,
            )
            .unwrap()
        else {
            panic!("expected a write");
        };
        assert_eq!(row.id, html.id);
        assert_eq!(row.format, "markdown");
        assert_eq!((row.archived, row.pinned), (1, 1));
        assert_eq!(row.created_ms, html.created_ms);
        assert_eq!(
            (row.entry_path.as_deref(), row.source_name.as_deref()),
            (None, None)
        );
        // The document change, then nothing but the old generation's
        // tombstones: a peer never sees a document whose files are gone.
        assert_eq!(changes[0].table, "document");
        assert_eq!(changes[0].op, ChangeOp::Upsert);
        assert!(changes.len() > 1);
        assert!(changes[1..].iter().all(|c| c.op == ChangeOp::Delete
            && matches!(
                c.table.as_str(),
                "document_bundle_file" | "document_bundle_chunk"
            )));
        assert_eq!(live_generation_rows(&store, &html.hash), 0);
        let read = store.doc_get("personal", "plan-hdr").unwrap().unwrap();
        assert_eq!((read.format.as_str(), read.archived), ("markdown", 1));
    }

    #[test]
    fn html_over_markdown_converts_in_place_and_honours_its_hash() {
        let store = Store::open_in_memory().unwrap();
        let DocumentWrite::Written { row: md, .. } = store
            .write_document_change(
                "node-a",
                "personal",
                "guide-flip",
                "guide",
                "Flip",
                "# Flip",
                "md-hash",
                None,
                true,
                "d-flip",
                Some(true),
                Some(true),
            )
            .unwrap()
        else {
            panic!("expected a write");
        };
        let page = || {
            vec![HtmlFile {
                path: "guide-flip.html".into(),
                bytes: b"<title>Flip</title>".to_vec(),
            }]
        };
        let stale = store.write_html_document_change(
            &[],
            "node-a",
            "personal",
            "guide-flip",
            "guide-flip.html",
            "guide-flip.html",
            page(),
            Some("stale"),
            false,
            None,
            None,
        );
        assert!(
            matches!(stale, Err(HtmlWriteError::Conflict { ref hash, .. }) if *hash == md.hash)
        );
        let (html, _) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                "guide-flip",
                "guide-flip.html",
                "guide-flip.html",
                page(),
                Some(&md.hash),
                false,
                None,
                None,
            )
            .unwrap();
        assert_eq!(html.id, md.id);
        assert_eq!(html.format, "html");
        assert_eq!((html.archived, html.pinned), (1, 1));
        assert_eq!(html.created_ms, md.created_ms);
    }

    #[test]
    fn a_delete_with_a_stale_hash_conflicts_and_leaves_the_bundle() {
        let store = Store::open_in_memory().unwrap();
        let html = two_file_html(&store, "ref-keep");
        let refused = store
            .delete_document_change("node-a", "personal", "ref-keep", Some("stale"))
            .unwrap();
        assert!(matches!(refused, DocumentDelete::Conflict { ref hash, .. } if *hash == html.hash));
        assert!(store.doc_get("personal", "ref-keep").unwrap().is_some());
        assert!(live_generation_rows(&store, &html.hash) > 0);
        assert!(matches!(
            store
                .delete_document_change("node-a", "personal", "ref-keep", Some(&html.hash))
                .unwrap(),
            DocumentDelete::Deleted(_)
        ));
        assert_eq!(live_generation_rows(&store, &html.hash), 0);
        assert!(matches!(
            store
                .delete_document_change("node-a", "personal", "ref-keep", None)
                .unwrap(),
            DocumentDelete::Missing
        ));
    }

    #[test]
    fn pinned_is_preserved_across_edits_and_html_reimports() {
        let store = Store::open_in_memory().unwrap();
        let DocumentWrite::Written { row, .. } = store
            .write_document_change(
                "node-a",
                "personal",
                "guide-pinned",
                "guide",
                "Pinned",
                "# Pinned\n\noriginal",
                "h1",
                None,
                true,
                "d1",
                None,
                Some(true),
            )
            .unwrap()
        else {
            panic!("expected a write");
        };
        assert_eq!(row.pinned, 1);

        // An edit that says nothing about it keeps it pinned.
        let DocumentWrite::Written { row, .. } = store
            .write_document_change(
                "node-a",
                "personal",
                "guide-pinned",
                "guide",
                "Pinned",
                "# Pinned\n\nedited",
                "h2",
                Some(&row.hash),
                false,
                "d1",
                None,
                None,
            )
            .unwrap()
        else {
            panic!("expected a write");
        };
        assert_eq!(row.pinned, 1);

        // Saying so unpins it.
        let DocumentWrite::Written { row, .. } = store
            .write_document_change(
                "node-a",
                "personal",
                "guide-pinned",
                "guide",
                "Pinned",
                "# Pinned\n\nedited again",
                "h3",
                Some(&row.hash),
                false,
                "d1",
                None,
                Some(false),
            )
            .unwrap()
        else {
            panic!("expected a write");
        };
        assert_eq!(row.pinned, 0);

        // An HTML bundle re-import preserves pinned across generations, the
        // same way it already preserves archived.
        let (created, _) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                "ref-html-pinned",
                "demo",
                "index.html",
                vec![HtmlFile {
                    path: "index.html".into(),
                    bytes: b"<title>First</title>".to_vec(),
                }],
                None,
                true,
                None,
                None,
            )
            .unwrap();
        assert_eq!(created.pinned, 0);
        let set = store
            .set_document_pinned_change("node-a", "personal", "ref-html-pinned", true, None)
            .unwrap();
        let DocumentWrite::Written { row: set, .. } = set else {
            panic!("expected a write");
        };
        assert_eq!(set.pinned, 1);
        let (reimported, _) = store
            .write_html_document_change(
                &[],
                "node-a",
                "personal",
                "ref-html-pinned",
                "demo",
                "index.html",
                vec![HtmlFile {
                    path: "index.html".into(),
                    bytes: b"<title>Second</title>".to_vec(),
                }],
                Some(&set.hash),
                false,
                None,
                None,
            )
            .unwrap();
        assert_eq!(reimported.pinned, 1);
    }

    #[test]
    fn legacy_document_json_defaults_to_markdown() {
        let document: DocumentRow = serde_json::from_value(json!({
            "id": "legacy",
            "channel": "personal",
            "slug": "guide-legacy",
            "kind": "guide",
            "title": "Legacy",
            "body": "# Legacy",
            "hash": "hash",
            "site": "old-node",
            "hlc_ms": 1,
            "deleted": 0,
            "archived": 0,
            "created_ms": 1,
            "updated_ms": 1
        }))
        .unwrap();
        assert_eq!(document.format, "markdown");
        assert_eq!(document.entry_path, None);
        assert_eq!(document.source_name, None);
    }

    #[test]
    fn fts_queries_survive_punctuation() {
        assert_eq!(
            fts_query("what's the \"test\" command?"),
            "\"what\" OR \"s\" OR \"the\" OR \"test\" OR \"command\""
        );
        assert_eq!(fts_query("  "), "");
    }
}
