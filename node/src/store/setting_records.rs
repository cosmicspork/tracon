//! Settings owned by channels, as this node holds them: the newest signed
//! record per channel and setting (`crate::channel_settings`). Whoever
//! stores one has already checked its signature against the pinned operator
//! key.

use proto::setting_record::SettingRecord;
use rusqlite::{params, OptionalExtension, Row};

use super::{Result, Store};

const COLUMNS: &str = "channel, key, issued_ms, value_json, sig_hex, received_ms, from_node";

fn row(r: &Row<'_>) -> rusqlite::Result<SettingRecord> {
    Ok(SettingRecord {
        channel: r.get(0)?,
        key: r.get(1)?,
        issued_ms: r.get(2)?,
        value: r.get(3)?,
        sig_hex: r.get(4)?,
    })
}

impl Store {
    /// Keep `record` if it is newer than the one held for its channel and
    /// setting (`SettingRecord::supersedes`). Whether it was kept.
    pub fn setting_record_put(
        &self,
        record: &SettingRecord,
        from_node: &str,
        now: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        let held = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM setting_record WHERE channel = ?1 AND key = ?2"),
                [&record.channel, &record.key],
                row,
            )
            .optional()?;
        if held.is_some_and(|held| !record.supersedes(&held)) {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO setting_record (channel, key, issued_ms, value_json, sig_hex, received_ms, from_node)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(channel, key) DO UPDATE SET issued_ms = ?3, value_json = ?4,
                 sig_hex = ?5, received_ms = ?6, from_node = ?7",
            params![
                record.channel,
                record.key,
                record.issued_ms,
                record.value,
                record.sig_hex,
                now,
                from_node
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn setting_record_get(&self, channel: &str, key: &str) -> Result<Option<SettingRecord>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM setting_record WHERE channel = ?1 AND key = ?2"),
                [channel, key],
                row,
            )
            .optional()?)
    }

    /// The records `channel` owns, removals included.
    pub fn setting_records_in(&self, channel: &str) -> Result<Vec<SettingRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM setting_record WHERE channel = ?1 ORDER BY key"
        ))?;
        let rows = stmt.query_map([channel], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// What one node proposed for one channel setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalRow {
    pub node: String,
    pub proposal: proto::setting_record::SettingProposal,
    pub received_ms: i64,
}

impl Store {
    /// Replace what `node` proposes with `proposals`, all of them: the
    /// latest list is the whole of it.
    pub fn setting_proposals_replace(
        &self,
        node: &str,
        proposals: &[proto::setting_record::SettingProposal],
        now: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM setting_proposal WHERE node = ?1", [node])?;
        for p in proposals {
            tx.execute(
                "INSERT OR REPLACE INTO setting_proposal (node, channel, key, value_json, received_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![node, p.channel, p.key, p.value, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn setting_proposals(&self) -> Result<Vec<ProposalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT node, channel, key, value_json, received_ms FROM setting_proposal
             ORDER BY channel, key, node",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ProposalRow {
                node: r.get(0)?,
                proposal: proto::setting_record::SettingProposal {
                    channel: r.get(1)?,
                    key: r.get(2)?,
                    value: r.get(3)?,
                },
                received_ms: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drop the proposals for one setting: every node's, or `node`'s alone.
    pub fn setting_proposals_drop(
        &self,
        channel: &str,
        key: &str,
        node: Option<&str>,
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(match node {
            None => conn.execute(
                "DELETE FROM setting_proposal WHERE channel = ?1 AND key = ?2",
                [channel, key],
            )?,
            Some(node) => conn.execute(
                "DELETE FROM setting_proposal WHERE channel = ?1 AND key = ?2 AND node = ?3",
                [channel, key, node],
            )?,
        })
    }
}
