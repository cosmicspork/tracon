//! Sessions an agent started with `session_start` (`crate::mcp::sessions`),
//! kept by the caller that started them, the senders a session's operator
//! muted, and the repositories a session reads beside its own.
//!
//! A caller is `session:<id>` for a session this node runs, or `external`
//! for the harnesses the operator runs themselves on a channel, which share
//! one set of limits there: a harness's lane is a label it gives itself and
//! never authority.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterRow {
    pub session_id: String,
    pub channel: String,
    /// `session:<id>` or `external`.
    pub caller: String,
    /// How the caller reads to a person: a session's name, or an external
    /// harness's lane.
    pub label: Option<String>,
    pub started_ms: i64,
}

impl StarterRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            session_id: r.get("session_id")?,
            channel: r.get("channel")?,
            caller: r.get("caller")?,
            label: r.get("label")?,
            started_ms: r.get("started_ms")?,
        })
    }
}

/// A repository a session reads beside its own (`NewSession::also_read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlsoReadRow {
    pub repository: String,
    /// The ref it is read at; its default branch when `None`.
    pub reference: Option<String>,
    /// Where it is in the sandbox: `/repos/<name>`.
    pub name: String,
    /// The commit its copy was made at, once the session started.
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuteRow {
    pub sender: String,
    pub label: Option<String>,
    pub muted_ms: i64,
}

impl Store {
    /// Record that `caller` started `session_id` on `channel`.
    pub fn record_starter(
        &self,
        session_id: &str,
        channel: &str,
        caller: &str,
        label: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO session_starter (session_id, channel, caller, label, started_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, channel, caller, label, now_ms()],
        )?;
        Ok(())
    }

    /// Who started `session_id` with `session_start`, if an agent did.
    pub fn starter_of(&self, session_id: &str) -> Result<Option<StarterRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM session_starter WHERE session_id = ?1",
                params![session_id],
                StarterRow::from_row,
            )
            .optional()?)
    }

    /// The sessions `caller` started on `channel`, oldest first.
    pub fn started_by_caller(&self, channel: &str, caller: &str) -> Result<Vec<StarterRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM session_starter WHERE channel = ?1 AND caller = ?2
             ORDER BY started_ms, session_id",
        )?;
        let rows = stmt
            .query_map(params![channel, caller], StarterRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Every session an agent started, on every channel: what Home groups
    /// a coordinator's sessions under it by.
    pub fn all_starters(&self) -> Result<Vec<StarterRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT * FROM session_starter ORDER BY started_ms, session_id")?;
        let rows = stmt
            .query_map([], StarterRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Keep the repositories `session_id` reads, in order.
    pub fn put_also_read(&self, session_id: &str, rows: &[AlsoReadRow]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM session_also_read WHERE session_id = ?1",
            params![session_id],
        )?;
        for (position, row) in rows.iter().enumerate() {
            conn.execute(
                "INSERT INTO session_also_read
                 (session_id, position, repository, reference, name, commit_sha)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    position as i64,
                    row.repository,
                    row.reference,
                    row.name,
                    row.commit_sha
                ],
            )?;
        }
        Ok(())
    }

    /// The repositories `session_id` reads beside its own, in order.
    pub fn also_read_of(&self, session_id: &str) -> Result<Vec<AlsoReadRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT repository, reference, name, commit_sha FROM session_also_read
             WHERE session_id = ?1 ORDER BY position",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| {
                Ok(AlsoReadRow {
                    repository: r.get(0)?,
                    reference: r.get(1)?,
                    name: r.get(2)?,
                    commit_sha: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Mute `sender` for `session_id`, or lift the mute.
    pub fn set_mute(
        &self,
        session_id: &str,
        sender: &str,
        label: Option<&str>,
        muted: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if muted {
            conn.execute(
                "INSERT OR REPLACE INTO session_mute (session_id, sender, label, muted_ms)
                 VALUES (?1, ?2, ?3, ?4)",
                params![session_id, sender, label, now_ms()],
            )?;
        } else {
            conn.execute(
                "DELETE FROM session_mute WHERE session_id = ?1 AND sender = ?2",
                params![session_id, sender],
            )?;
        }
        Ok(())
    }

    pub fn is_muted(&self, session_id: &str, sender: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM session_mute WHERE session_id = ?1 AND sender = ?2",
            params![session_id, sender],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Keep a coordinator's shared budget for its sessions; `None` leaves
    /// it to the channel's `agents.max_tokens`.
    pub fn put_coordinator(&self, session_id: &str, sessions_budget: Option<i64>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO coordinator (session_id, sessions_budget_tokens) VALUES (?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET sessions_budget_tokens = excluded.sessions_budget_tokens",
            params![session_id, sessions_budget],
        )?;
        Ok(())
    }

    /// A coordinator's shared budget for its sessions, if it set one.
    pub fn coordinator_budget(&self, session_id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT sessions_budget_tokens FROM coordinator WHERE session_id = ?1",
                params![session_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    /// What a coordinator was last told of each session it started, by
    /// session id.
    pub fn coordinator_seen(
        &self,
        session_id: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        let conn = self.conn.lock().unwrap();
        let text: Option<String> = conn
            .query_row(
                "SELECT seen FROM coordinator WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(text
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default())
    }

    pub fn set_coordinator_seen(
        &self,
        session_id: &str,
        seen: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO coordinator (session_id, seen) VALUES (?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET seen = excluded.seen",
            params![
                session_id,
                serde_json::Value::Object(seen.clone()).to_string()
            ],
        )?;
        Ok(())
    }

    /// The senders muted for `session_id`.
    pub fn mutes(&self, session_id: &str) -> Result<Vec<MuteRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT sender, label, muted_ms FROM session_mute WHERE session_id = ?1
             ORDER BY muted_ms",
        )?;
        let rows = stmt
            .query_map(params![session_id], |r| {
                Ok(MuteRow {
                    sender: r.get(0)?,
                    label: r.get(1)?,
                    muted_ms: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_callers_starts_and_a_mute_are_kept() {
        let store = Store::open_in_memory().unwrap();
        store
            .record_starter("s2", "personal", "session:s1", Some("quiet-heron"))
            .unwrap();
        store
            .record_starter("s3", "personal", "external", None)
            .unwrap();
        let mine = store.started_by_caller("personal", "session:s1").unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].session_id, "s2");
        assert_eq!(store.starter_of("s3").unwrap().unwrap().caller, "external");
        assert!(store.starter_of("s1").unwrap().is_none());

        assert!(!store.is_muted("s2", "external").unwrap());
        store
            .set_mute("s2", "external", Some("laptop"), true)
            .unwrap();
        assert!(store.is_muted("s2", "external").unwrap());
        assert_eq!(
            store.mutes("s2").unwrap()[0].label.as_deref(),
            Some("laptop")
        );
        store.set_mute("s2", "external", None, false).unwrap();
        assert!(!store.is_muted("s2", "external").unwrap());
    }

    #[test]
    fn a_sessions_extra_repositories_are_kept_in_order() {
        let store = Store::open_in_memory().unwrap();
        let row = |name: &str| AlsoReadRow {
            repository: format!("github.com/acme/{name}"),
            reference: None,
            name: name.into(),
            commit_sha: None,
        };
        store.put_also_read("s", &[row("b"), row("a")]).unwrap();
        let mut again = vec![row("b"), row("a")];
        again[1].commit_sha = Some("abc".into());
        store.put_also_read("s", &again).unwrap();
        assert_eq!(store.also_read_of("s").unwrap(), again);
        assert!(store.also_read_of("t").unwrap().is_empty());
    }

    #[test]
    fn a_coordinators_budget_and_what_it_saw_are_kept_apart() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.coordinator_budget("c").unwrap(), None);
        let mut seen = serde_json::Map::new();
        seen.insert("s2".into(), serde_json::json!("running"));
        store.set_coordinator_seen("c", &seen).unwrap();
        store.put_coordinator("c", Some(9000)).unwrap();
        assert_eq!(store.coordinator_budget("c").unwrap(), Some(9000));
        assert_eq!(store.coordinator_seen("c").unwrap(), seen);
    }
}
