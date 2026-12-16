//! The reads a piece of work's links and its continuation use: a session's
//! whole lineage, and the reviews and forge follows across a set of
//! attempts. The one write is a continuation taking over the reviews its
//! attempt left open.

use rusqlite::params_from_iter;

use super::{Result, ReviewRow, SessionRow, Store, SESSION_SELECT};

/// The review states a continuation takes over: `new`, `claimed` and
/// `revising`. Undecided, so still open to a verdict and to evidence.
pub(crate) const CARRIED: &str = "'new','claimed','revising'";

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

impl Store {
    /// Every session linked to `id` by lineage (`continued_from` or
    /// `parent_session`, either direction, transitively), `id` included,
    /// oldest first. A session with no lineage is a lineage of one.
    pub fn session_lineage(&self, id: &str) -> Result<Vec<SessionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "WITH RECURSIVE linked(id) AS (
                 SELECT ?1
                 UNION
                 SELECT s.id FROM session s JOIN linked l
                   ON s.continued_from = l.id OR s.parent_session = l.id
                 UNION
                 SELECT p.id FROM session s JOIN linked l ON s.id = l.id
                   JOIN session p ON p.id = s.continued_from OR p.id = s.parent_session
             )
             {SESSION_SELECT} WHERE id IN (SELECT id FROM linked) ORDER BY created_ms, id"
        ))?;
        let rows = stmt
            .query_map([id], SessionRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every look `follow` recorded at the requests these sessions published,
    /// oldest first: the publication it was of, when it was taken, and its
    /// payload. A look is recorded only when something changed, so there are
    /// few.
    pub fn forge_follows_of_sessions(
        &self,
        ids: &[String],
    ) -> Result<Vec<(String, i64, serde_json::Value)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT ref_id, at_ms, payload FROM event
              WHERE kind = '{}' AND ref_id IS NOT NULL AND session_id IN ({})
              ORDER BY at_ms, seq",
            crate::session::state::event_kind::FORGE_FOLLOW,
            placeholders(ids.len())
        ))?;
        let rows = stmt
            .query_map(params_from_iter(ids), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, at, payload)| Some((id, at, serde_json::from_str(&payload).ok()?)))
            .collect())
    }

    /// The reviews these sessions submitted, oldest first.
    pub fn reviews_of_sessions(&self, ids: &[String]) -> Result<Vec<ReviewRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT * FROM review WHERE session_id IN ({}) ORDER BY created_ms",
            placeholders(ids.len())
        ))?;
        let rows = stmt
            .query_map(params_from_iter(ids), ReviewRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The reviews and reports `session_id` submitted that are still the
    /// work's to answer for, oldest first: waiting on the operator, or sent
    /// back for a revision.
    pub fn carried_reviews(&self, session_id: &str) -> Result<Vec<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT * FROM review WHERE session_id=?1 AND state IN ({CARRIED})
              ORDER BY created_ms, id"
        ))?;
        let rows = stmt
            .query_map([session_id], ReviewRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Hand `from`'s [carried](Self::carried_reviews) reviews to `to`, the
    /// session continuing it, and return them as they now stand. One write:
    /// every read that follows a review's session (its waits, its decision's
    /// delivery, who may resubmit it) then follows the live attempt. A review
    /// being published, decided or gone stays with the attempt it was decided
    /// for.
    pub fn hand_over_reviews(&self, from: &str, to: &str) -> Result<Vec<ReviewRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "UPDATE review SET session_id=?2 WHERE session_id=?1 AND state IN ({CARRIED})
             RETURNING *"
        ))?;
        let mut rows = stmt
            .query_map([from, to], ReviewRow::from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
        Ok(rows)
    }

    /// How many permission requests each of these sessions has open.
    pub fn open_permissions_of_sessions(&self, ids: &[String]) -> Result<i64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM permission_request WHERE session_id IN ({}) AND state='new'",
                placeholders(ids.len())
            ),
            params_from_iter(ids),
            |r| r.get(0),
        )
        .map_err(Into::into)
    }
}
