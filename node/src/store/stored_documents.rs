//! What is left of the documents an older release kept, and removing it
//! (`tracon gc --documents`) once the operator has exported it.

use rusqlite::params_from_iter;
use serde::Serialize;

use super::{Result, Store};

/// A document that stays: the plan of a task that is still open, which has
/// no other copy a session starting on the task would read.
const KEPT: &str = "SELECT d.id FROM document d JOIN work_item w
      ON w.channel = d.channel AND w.phase_plan_slug = d.slug
   WHERE d.deleted = 0 AND w.deleted = 0 AND w.state != 'closed'";

/// The stored documents of one channel.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StoredDocuments {
    pub channel: String,
    pub documents: i64,
    /// Their text, and an HTML one's files.
    pub bytes: i64,
    /// Slugs that stay, each the plan of an open task.
    pub kept: Vec<String>,
}

impl Store {
    /// The stored documents, by channel: what a removal takes and what it
    /// leaves.
    pub fn stored_documents(&self) -> Result<Vec<StoredDocuments>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT d.channel, d.slug, d.id IN ({KEPT}),
                    CASE d.format WHEN 'html'
                    THEN COALESCE((SELECT SUM(f.size_bytes) FROM document_bundle_file f
                                    WHERE f.document_id = d.id AND f.document_hash = d.hash
                                      AND f.deleted = 0), 0)
                    ELSE LENGTH(CAST(d.body AS BLOB)) END
             FROM document d WHERE d.deleted = 0 ORDER BY d.channel, d.slug"
        ))?;
        let mut rows = stmt.query([])?;
        let mut out: Vec<StoredDocuments> = Vec::new();
        while let Some(row) = rows.next()? {
            let channel: String = row.get(0)?;
            if out.last().is_none_or(|last| last.channel != channel) {
                out.push(StoredDocuments {
                    channel,
                    documents: 0,
                    bytes: 0,
                    kept: Vec::new(),
                });
            }
            let entry = out.last_mut().expect("pushed");
            if row.get(2)? {
                entry.kept.push(row.get(1)?);
            } else {
                entry.documents += 1;
                entry.bytes += row.get::<_, i64>(3)?;
            }
        }
        Ok(out)
    }

    /// Remove every stored document but those [`KEPT`], their files and what
    /// the change log holds of them. The log's entries stay, empty: a site
    /// numbers its next change from the last one there.
    pub fn remove_stored_documents(&self) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let kept = tx
            .prepare(KEPT)?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let marks = vec!["?"; kept.len()].join(", ");
        for (table, document) in [
            ("document_bundle_chunk", "document_id"),
            ("document_bundle_file", "document_id"),
            ("document", "id"),
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE {document} NOT IN ({marks})"),
                params_from_iter(&kept),
            )?;
            tx.execute(
                &format!(
                    "UPDATE change_log SET row_json = NULL
                     WHERE tbl = '{table}' AND row_json IS NOT NULL
                       AND record_id NOT IN (SELECT id FROM {table})"
                ),
                [],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_leaves_an_open_tasks_plan_and_the_logs_numbering() {
        let store = Store::open_in_memory().unwrap();
        store
            .conn()
            .execute_batch(
                "INSERT INTO document (id, channel, slug, body, site, site_seq, hlc_ms, deleted,
                                       created_ms, updated_ms)
                 VALUES ('d1', 'personal', 'guide-x', 'four', 'n1', 1, 1, 0, 1, 1),
                        ('d2', 'personal', 'plan-open', 'the plan', 'n1', 2, 1, 0, 1, 1),
                        ('d3', 'personal', 'plan-done', 'done', 'n1', 3, 1, 0, 1, 1),
                        ('d4', 'personal', 'note-gone', '', 'n1', 4, 1, 1, 1, 1);
                 INSERT INTO document (id, channel, slug, format, hash, site, site_seq, hlc_ms,
                                       created_ms, updated_ms)
                 VALUES ('d5', 'work', 'ref-page', 'html', 'h', 'n1', 5, 1, 1, 1);
                 INSERT INTO document_bundle_file (id, channel, document_id, document_hash, path,
                                                   size_bytes, site, site_seq, hlc_ms)
                 VALUES ('f1', 'work', 'd5', 'h', 'index.html', 100, 'n1', 6, 1);
                 INSERT INTO document_bundle_chunk (id, channel, document_id, document_hash,
                                                    file_id, site, site_seq, hlc_ms)
                 VALUES ('c1', 'work', 'd5', 'h', 'f1', 'n1', 7, 1);
                 INSERT INTO work_item (id, channel, title, state, phase_plan_slug, site, site_seq,
                                        hlc_ms, created_ms, updated_ms)
                 VALUES ('w1', 'personal', 'Open', 'open', 'plan-open', 'n1', 8, 1, 1, 1),
                        ('w2', 'personal', 'Done', 'closed', 'plan-done', 'n1', 9, 1, 1, 1);
                 INSERT INTO change_log (site, site_seq, channel, tbl, op, record_id, hlc_ms,
                                         hlc_ctr, row_json, applied, created_ms)
                 VALUES ('n1', 1, 'personal', 'document', 'upsert', 'd1', 1, 0, '{}', 1, 1),
                        ('n1', 2, 'personal', 'document', 'upsert', 'd2', 1, 0, '{}', 1, 1),
                        ('n1', 8, 'personal', 'work_item', 'upsert', 'w1', 1, 0, '{}', 1, 1),
                        ('n1', 9, 'work', 'document_bundle_chunk', 'upsert', 'c1', 1, 0, '{}', 1, 1);",
            )
            .unwrap();
        let entry = |channel: &str, documents, bytes, kept: &[&str]| StoredDocuments {
            channel: channel.into(),
            documents,
            bytes,
            kept: kept.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            store.stored_documents().unwrap(),
            [
                entry("personal", 2, 8, &["plan-open"]),
                entry("work", 1, 100, &[])
            ]
        );
        store.remove_stored_documents().unwrap();
        assert_eq!(
            store.stored_documents().unwrap(),
            [entry("personal", 0, 0, &["plan-open"])]
        );
        assert!(store.doc_get("personal", "plan-open").unwrap().is_some());
        let conn = store.conn();
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM document"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM document_bundle_file"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM document_bundle_chunk"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM change_log"), 4);
        let filled: Vec<i64> = conn
            .prepare("SELECT site_seq FROM change_log WHERE row_json IS NOT NULL ORDER BY 1")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(filled, [2, 8]);
    }
}
