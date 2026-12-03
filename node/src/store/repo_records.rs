//! Repository setups owned by channels, as this node holds them: the newest
//! signed record per repository (`crate::repo_records`). Whoever stores one
//! has already checked its signature against the pinned operator key.

use proto::repo_record::RepoRecord;
use rusqlite::{params, OptionalExtension, Row};

use super::{Result, Store};

/// A record as this node keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldRecord {
    pub record: RepoRecord,
    pub received_ms: i64,
    /// The node that passed it here, this node's own for one it signed.
    pub from_node: String,
}

fn row(r: &Row<'_>) -> rusqlite::Result<HeldRecord> {
    Ok(HeldRecord {
        record: RepoRecord {
            repo: r.get(0)?,
            channel: r.get(1)?,
            issued_ms: r.get(2)?,
            setup: r.get(3)?,
            sig_hex: r.get(4)?,
        },
        received_ms: r.get(5)?,
        from_node: r.get(6)?,
    })
}

const COLUMNS: &str = "repo, channel, issued_ms, setup_json, sig_hex, received_ms, from_node";

impl Store {
    /// Keep `record` if it is newer than the one held for its repository
    /// (`RepoRecord::supersedes`). Whether it was kept.
    pub fn repo_record_put(&self, record: &RepoRecord, from_node: &str, now: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        let held = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM repo_record WHERE repo = ?1"),
                [&record.repo],
                row,
            )
            .optional()?;
        if held.is_some_and(|held| !record.supersedes(&held.record)) {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO repo_record (repo, channel, issued_ms, setup_json, sig_hex, received_ms, from_node)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(repo) DO UPDATE SET channel = ?2, issued_ms = ?3, setup_json = ?4,
                 sig_hex = ?5, received_ms = ?6, from_node = ?7",
            params![
                record.repo,
                record.channel,
                record.issued_ms,
                record.setup,
                record.sig_hex,
                now,
                from_node
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn repo_record_get(&self, repo: &str) -> Result<Option<HeldRecord>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM repo_record WHERE repo = ?1"),
                [repo],
                row,
            )
            .optional()?)
    }

    /// Every record held, removals included, by repository.
    pub fn repo_records(&self) -> Result<Vec<HeldRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM repo_record ORDER BY repo"))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The records `channel` owns, removals included.
    pub fn repo_records_in(&self, channel: &str) -> Result<Vec<RepoRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM repo_record WHERE channel = ?1 ORDER BY repo"
        ))?;
        let rows = stmt.query_map([channel], row)?;
        Ok(rows
            .map(|r| r.map(|held| held.record))
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(issued_ms: i64, sig: &str, setup: Option<&str>) -> RepoRecord {
        RepoRecord {
            channel: "personal".into(),
            repo: "github.com/acme/orbit".into(),
            issued_ms,
            setup: setup.map(str::to_string),
            sig_hex: sig.into(),
        }
    }

    #[test]
    fn only_a_newer_record_replaces_the_one_held() {
        let store = Store::open_in_memory().unwrap();
        assert!(store
            .repo_record_put(&record(5, "aa", Some("{}")), "n1", 1)
            .unwrap());
        assert!(!store
            .repo_record_put(&record(4, "ff", Some("{\"a\":1}")), "n2", 2)
            .unwrap());
        assert!(!store
            .repo_record_put(&record(5, "aa", Some("{}")), "n2", 2)
            .unwrap());
        assert!(store
            .repo_record_put(&record(6, "00", None), "n2", 3)
            .unwrap());
        let held = store
            .repo_record_get("github.com/acme/orbit")
            .unwrap()
            .unwrap();
        assert_eq!(held.record.setup, None);
        assert_eq!(held.from_node, "n2");
        assert_eq!(store.repo_records_in("personal").unwrap().len(), 1);
        assert!(store.repo_records_in("work").unwrap().is_empty());
        assert_eq!(store.repo_records().unwrap().len(), 1);
    }
}
