//! Repository setups owned by channels, as this node holds them: the newest
//! signed record per repository (`crate::repo_records`). Whoever stores one
//! has already checked its signature against the pinned operator key.

use proto::repo_record::{RepoBuild, RepoEdit, RepoRecord};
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

/// How one node's builds of a repository stand against its record, as kept.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BuildRow {
    pub node: String,
    pub channel: String,
    #[serde(flatten)]
    pub build: RepoBuild,
}

const BUILD_COLUMNS: &str = "repo, node, channel, issued_ms, state, step, error, at_ms";

fn build_row(r: &Row<'_>) -> rusqlite::Result<BuildRow> {
    Ok(BuildRow {
        node: r.get(1)?,
        channel: r.get(2)?,
        build: RepoBuild {
            repo: r.get(0)?,
            issued_ms: r.get(3)?,
            state: r.get(4)?,
            step: r.get(5)?,
            error: r.get(6)?,
            at_ms: r.get(7)?,
        },
    })
}

impl Store {
    /// Keep what `node` says of its builds of a repository `channel` owns,
    /// unless it already said something newer. Whether it was kept.
    pub fn repo_build_put(&self, node: &str, channel: &str, build: &RepoBuild) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT INTO repo_build (repo, node, channel, issued_ms, state, step, error, at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(repo, node) DO UPDATE SET channel = ?3, issued_ms = ?4, state = ?5,
                 step = ?6, error = ?7, at_ms = ?8
             WHERE excluded.at_ms > repo_build.at_ms",
            params![
                build.repo,
                node,
                channel,
                build.issued_ms,
                build.state,
                build.step,
                build.error,
                build.at_ms
            ],
        )?;
        Ok(changed > 0)
    }

    /// What `node` last said of its builds of `repo`.
    pub fn repo_build_get(&self, repo: &str, node: &str) -> Result<Option<BuildRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                &format!("SELECT {BUILD_COLUMNS} FROM repo_build WHERE repo = ?1 AND node = ?2"),
                [repo, node],
                build_row,
            )
            .optional()?)
    }

    /// Every node's builds of every repository, by repository then node.
    pub fn repo_builds(&self) -> Result<Vec<BuildRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {BUILD_COLUMNS} FROM repo_build ORDER BY repo, node"
        ))?;
        let rows = stmt.query_map([], build_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What `node` said of its builds of the repositories `channel` owns.
    pub fn repo_builds_of(&self, node: &str, channel: &str) -> Result<Vec<RepoBuild>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {BUILD_COLUMNS} FROM repo_build WHERE node = ?1 AND channel = ?2 ORDER BY repo"
        ))?;
        let rows = stmt.query_map([node, channel], build_row)?;
        Ok(rows
            .map(|r| r.map(|row| row.build))
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// An edit of a channel's repository setup as this node keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRow {
    /// The node that made it, this node's own included.
    pub node: String,
    pub edit: RepoEdit,
    pub received_ms: i64,
    /// When this node's operator declined it.
    pub declined_ms: Option<i64>,
}

const EDIT_COLUMNS: &str = "node, repo, channel, setup_json, made_ms, received_ms, declined_ms";

fn edit_row(r: &Row<'_>) -> rusqlite::Result<EditRow> {
    Ok(EditRow {
        node: r.get(0)?,
        edit: RepoEdit {
            repo: r.get(1)?,
            channel: r.get(2)?,
            setup: r.get(3)?,
            made_ms: r.get(4)?,
        },
        received_ms: r.get(5)?,
        declined_ms: r.get(6)?,
    })
}

impl Store {
    /// Keep `node`'s edit unless it already sent a newer one, or this one.
    /// A newer edit is no longer declined. Whether it was kept.
    pub fn repo_edit_put(&self, node: &str, edit: &RepoEdit, now: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT INTO repo_edit (node, repo, channel, setup_json, made_ms, received_ms, declined_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)
             ON CONFLICT(node, repo) DO UPDATE SET channel = ?3, setup_json = ?4, made_ms = ?5,
                 received_ms = ?6, declined_ms = NULL
             WHERE excluded.made_ms > repo_edit.made_ms",
            params![node, edit.repo, edit.channel, edit.setup, edit.made_ms, now],
        )?;
        Ok(changed > 0)
    }

    /// Every edit held, declined ones included, by repository then node.
    pub fn repo_edits(&self) -> Result<Vec<EditRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {EDIT_COLUMNS} FROM repo_edit ORDER BY repo, node"
        ))?;
        let rows = stmt.query_map([], edit_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The edits `node` made, by repository.
    pub fn repo_edits_of(&self, node: &str) -> Result<Vec<RepoEdit>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {EDIT_COLUMNS} FROM repo_edit WHERE node = ?1 ORDER BY repo"
        ))?;
        let rows = stmt.query_map([node], edit_row)?;
        Ok(rows
            .map(|r| r.map(|row| row.edit))
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Drop the edits for `repo`: `node`'s, or every node's. With `before`,
    /// only those made before it. How many.
    pub fn repo_edits_drop(
        &self,
        repo: &str,
        node: Option<&str>,
        before: Option<i64>,
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "DELETE FROM repo_edit WHERE repo = ?1 AND (?2 IS NULL OR node = ?2)
                 AND (?3 IS NULL OR made_ms < ?3)",
            params![repo, node, before],
        )?)
    }

    /// Mark `node`'s edit for `repo` declined. Whether there was one.
    pub fn repo_edit_decline(&self, repo: &str, node: &str, now: i64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE repo_edit SET declined_ms = ?3 WHERE repo = ?1 AND node = ?2",
            params![repo, node, now],
        )? > 0)
    }
}

/// A `[[repo]]` entry waiting for this node's operator before it is signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalRow {
    /// The node whose file holds it, this node's own included.
    pub node: String,
    pub repo: String,
    pub channel: Option<String>,
    pub setup: String,
    pub received_ms: i64,
}

fn proposal(r: &Row<'_>) -> rusqlite::Result<ProposalRow> {
    Ok(ProposalRow {
        node: r.get(0)?,
        repo: r.get(1)?,
        channel: r.get(2)?,
        setup: r.get(3)?,
        received_ms: r.get(4)?,
    })
}

impl Store {
    /// Replace what `node` proposes with `proposals` (repo, channel, setup):
    /// the latest list is the whole of it.
    pub fn repo_proposals_set(
        &self,
        node: &str,
        proposals: &[(String, Option<String>, String)],
        now: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM repo_proposal WHERE node = ?1", [node])?;
        for (repo, channel, setup) in proposals {
            tx.execute(
                "INSERT OR REPLACE INTO repo_proposal (node, repo, channel, setup_json, received_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![node, repo, channel, setup, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every waiting proposal, by repository then node.
    pub fn repo_proposals(&self) -> Result<Vec<ProposalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT node, repo, channel, setup_json, received_ms FROM repo_proposal ORDER BY repo, node",
        )?;
        let rows = stmt.query_map([], proposal)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drop what waits for `repo`, from `node` or from every node.
    pub fn repo_proposals_drop(&self, repo: &str, node: Option<&str>) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(match node {
            Some(node) => conn.execute(
                "DELETE FROM repo_proposal WHERE repo = ?1 AND node = ?2",
                [repo, node],
            )?,
            None => conn.execute("DELETE FROM repo_proposal WHERE repo = ?1", [repo])?,
        })
    }

    /// The channel and repository of this node's latest sessions on ordinary
    /// channels, newest first: which channel a repository is worked on in.
    pub fn recent_session_channels(&self, limit: usize) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT channel, repo_path FROM session
             WHERE channel NOT LIKE '@%' AND repo_path <> ''
             ORDER BY created_ms DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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
