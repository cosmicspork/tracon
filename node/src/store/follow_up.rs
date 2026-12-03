//! The node following up a failed check on a change it published
//! (`crate::follow::follow_up`), one row per review: a resubmission keeps the
//! review id, so the count runs across the change's revisions.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FollowUpRow {
    pub review_id: String,
    /// Follow-ups made so far.
    pub count: i64,
    /// The head the last one was for: a failure there is not followed up
    /// twice.
    pub last_sha: Option<String>,
    /// The session the last one went to.
    pub session_id: Option<String>,
    pub last_ms: Option<i64>,
    /// When the cap was reached and said so, once.
    pub capped_ms: Option<i64>,
    /// When the operator stopped following up on this change.
    pub stopped_ms: Option<i64>,
}

impl FollowUpRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            review_id: r.get("review_id")?,
            count: r.get("count")?,
            last_sha: r.get("last_sha")?,
            session_id: r.get("session_id")?,
            last_ms: r.get("last_ms")?,
            capped_ms: r.get("capped_ms")?,
            stopped_ms: r.get("stopped_ms")?,
        })
    }
}

impl Store {
    pub fn follow_up(&self, review_id: &str) -> Result<Option<FollowUpRow>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM follow_up WHERE review_id = ?1",
                params![review_id],
                FollowUpRow::from_row,
            )
            .optional()?)
    }

    /// Count one follow-up on `review_id`, for the failure on `sha`, given
    /// to `session_id`. `false` when one for `sha` was already counted.
    pub fn count_follow_up(&self, review_id: &str, sha: &str, session_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT INTO follow_up (review_id, count, last_sha, session_id, last_ms)
             VALUES (?1, 1, ?2, ?3, ?4)
             ON CONFLICT(review_id) DO UPDATE SET count = count + 1, last_sha = ?2,
                 session_id = ?3, last_ms = ?4
             WHERE follow_up.last_sha IS NOT ?2",
            params![review_id, sha, session_id, now_ms()],
        )?;
        Ok(n > 0)
    }

    /// The session a follow-up went to, once it is known (a continuation
    /// made for it).
    pub fn set_follow_up_session(&self, review_id: &str, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE follow_up SET session_id = ?2 WHERE review_id = ?1",
            params![review_id, session_id],
        )?;
        Ok(())
    }

    /// Mark the cap reached, once. `false` when it already was.
    pub fn cap_follow_up(&self, review_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT INTO follow_up (review_id, capped_ms) VALUES (?1, ?2)
             ON CONFLICT(review_id) DO UPDATE SET capped_ms = ?2
             WHERE follow_up.capped_ms IS NULL",
            params![review_id, now_ms()],
        )?;
        Ok(n > 0)
    }

    /// The operator stops (or, with `false`, resumes) following up on the
    /// change `review_id` opened.
    pub fn stop_follow_up(&self, review_id: &str, stop: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let at = stop.then(now_ms);
        conn.execute(
            "INSERT INTO follow_up (review_id, stopped_ms) VALUES (?1, ?2)
             ON CONFLICT(review_id) DO UPDATE SET stopped_ms = ?2",
            params![review_id, at],
        )?;
        Ok(())
    }
}
