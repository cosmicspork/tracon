use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperatorQuestionRow {
    pub id: String,
    pub session_id: Option<String>,
    pub channel: String,
    pub node_id: String,
    pub request_key: Option<String>,
    pub prompt: String,
    pub choices_json: String,
    pub state: String,
    pub answer_json: Option<String>,
    pub created_ms: i64,
    pub answered_ms: Option<i64>,
}

impl OperatorQuestionRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            session_id: r.get("session_id")?,
            channel: r.get("channel")?,
            node_id: r.get("node_id")?,
            request_key: r.get("request_key")?,
            prompt: r.get("prompt")?,
            choices_json: r.get("choices_json")?,
            state: r.get("state")?,
            answer_json: r.get("answer_json")?,
            created_ms: r.get("created_ms")?,
            answered_ms: r.get("answered_ms")?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueDraftRow {
    pub id: String,
    pub session_id: Option<String>,
    pub channel: String,
    pub title: String,
    pub body: String,
    pub attachments_json: String,
    pub state: String,
    pub published_url: Option<String>,
    pub publish_error: Option<String>,
    pub created_ms: i64,
    pub approved_ms: Option<i64>,
    pub published_number: Option<i64>,
    pub decided_ms: Option<i64>,
    pub discard_reason: Option<String>,
    pub node_id: Option<String>,
}

impl IssueDraftRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            session_id: r.get("session_id")?,
            channel: r.get("channel")?,
            title: r.get("title")?,
            body: r.get("body")?,
            attachments_json: r.get("attachments_json")?,
            state: r.get("state")?,
            published_url: r.get("published_url")?,
            publish_error: r.get("publish_error")?,
            created_ms: r.get("created_ms")?,
            approved_ms: r.get("approved_ms")?,
            published_number: r.get("published_number")?,
            decided_ms: r.get("decided_ms")?,
            discard_reason: r.get("discard_reason")?,
            node_id: r.get("node_id")?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationAttemptRow {
    pub id: String,
    pub notification_id: String,
    pub device_id: String,
    pub outcome: String,
    pub attempted_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperatorNotificationRow {
    pub id: String,
    pub expires_ms: i64,
}

impl Store {
    /// Insert a session-scoped retry key or atomically load its first row.
    pub fn insert_operator_question(
        &self,
        row: &OperatorQuestionRow,
    ) -> Result<OperatorQuestionRow> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO operator_question (id, session_id, channel, node_id, request_key, prompt, choices_json, state, answer_json, created_ms, answered_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,'unanswered',NULL,?8,NULL)",
            params![row.id,row.session_id,row.channel,row.node_id,row.request_key,row.prompt,row.choices_json,row.created_ms],
        )?;
        let stored = tx.query_row(
            "SELECT * FROM operator_question
             WHERE session_id IS ?1 AND channel=?2 AND request_key=?3",
            params![row.session_id, row.channel, row.request_key],
            OperatorQuestionRow::from_row,
        )?;
        tx.commit()?;
        Ok(stored)
    }
    pub fn operator_question(&self, id: &str) -> Result<Option<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM operator_question WHERE id=?1",
            [id],
            OperatorQuestionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn operator_question_for_request(
        &self,
        session_id: &str,
        request_key: &str,
    ) -> Result<Option<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM operator_question WHERE session_id=?1 AND request_key=?2",
            params![session_id, request_key],
            OperatorQuestionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// This node's question for a caller with no session, by its key. Only
    /// `node_id`'s own: a peer's question mirrored here, on its own external
    /// session, is never the local caller's to resume.
    pub fn operator_question_for_channel_request(
        &self,
        channel: &str,
        node_id: &str,
        request_key: &str,
    ) -> Result<Option<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT q.* FROM operator_question q LEFT JOIN session s ON s.id=q.session_id
             WHERE q.channel=?1 AND q.request_key=?2 AND q.node_id=?3
               AND (q.session_id IS NULL OR s.harness_id='external')
             ORDER BY q.created_ms DESC LIMIT 1",
            params![channel, request_key, node_id],
            OperatorQuestionRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }
    pub fn open_operator_questions(&self) -> Result<Vec<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM operator_question WHERE state='unanswered' ORDER BY created_ms",
        )?;
        let rows = stmt
            .query_map([], OperatorQuestionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
    pub fn session_operator_questions(&self, session_id: &str) -> Result<Vec<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM operator_question WHERE session_id=?1 AND state='unanswered' ORDER BY created_ms")?;
        let rows = stmt
            .query_map([session_id], OperatorQuestionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
    /// Every question a session asked, in any state, oldest first: what it
    /// is still waiting on and what it has been answered.
    pub fn operator_questions_of_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<OperatorQuestionRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM operator_question WHERE session_id=?1 ORDER BY created_ms")?;
        let rows = stmt
            .query_map([session_id], OperatorQuestionRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
    /// Answer and record the intervention in one transaction. A duplicate
    /// answer cannot create a second metrics event.
    pub fn answer_operator_question(
        &self,
        id: &str,
        answer_json: &str,
    ) -> Result<Option<(Option<String>, i64)>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let row = tx
            .query_row(
                "SELECT q.session_id, q.created_ms, q.channel, q.node_id FROM operator_question q
             LEFT JOIN session s ON s.id=q.session_id
             WHERE q.id=?1 AND q.state='unanswered'
               AND (q.session_id IS NULL OR s.harness_id='external'
                    OR s.state NOT IN ('closed', 'killed_budget', 'failed'))",
                [id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((session_id, created_ms, channel, node_id)) = row else {
            return Ok(None);
        };
        let now = now_ms();
        tx.execute(
            "UPDATE operator_question SET state='answered', answer_json=?2, answered_ms=?3 WHERE id=?1",
            params![id, answer_json, now],
        )?;
        let payload =
            serde_json::json!({"question_id": id, "waiting_ms": (now - created_ms).max(0)})
                .to_string();
        match &session_id {
            Some(session_id) => tx.execute(
                "INSERT INTO event (session_id, work_item_id, kind, ref_id, payload, at_ms, mono_ms, node_id)
                 VALUES (?1, (SELECT work_item_id FROM session WHERE id=?1), 'operator_question_answered', ?2, ?3, ?4, 0, (SELECT node_id FROM session WHERE id=?1))",
                params![session_id, id, payload, now],
            )?,
            None => tx.execute(
                "INSERT INTO external_event (channel, node_id, lane, kind, ref_id, payload, at_ms)
                 VALUES (?1, ?2, NULL, 'operator_question_answered', ?3, ?4, ?5)",
                params![channel, node_id, id, payload, now],
            )?,
        };
        tx.commit()?;
        Ok(Some((session_id, created_ms)))
    }
    /// Upsert a question a peer mirrored to us. An id already held for
    /// another node or channel is never rewritten: that is `false`.
    ///
    /// A listing is the owner's open questions when it was sent, so one
    /// replayed or delivered late never reopens a copy already answered or
    /// cancelled here.
    pub fn upsert_operator_question_mirror(&self, row: &OperatorQuestionRow) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let held: Option<(String, String, String)> = conn
            .query_row(
                "SELECT node_id, channel, state FROM operator_question WHERE id = ?1",
                [&row.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match &held {
            Some((node_id, channel, _)) if *node_id != row.node_id || *channel != row.channel => {
                return Ok(false)
            }
            Some((_, _, state)) if state != "unanswered" && row.state == "unanswered" => {
                return Ok(true)
            }
            _ => {}
        }
        let changed = conn.execute(
            "INSERT INTO operator_question (id, session_id, channel, node_id, request_key, prompt, choices_json, state, answer_json, created_ms, answered_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(id) DO UPDATE SET prompt=?6, choices_json=?7, state=?8, answer_json=?9, answered_ms=?11
             WHERE operator_question.node_id=?4 AND operator_question.channel=?3",
            params![
                row.id,
                row.session_id,
                row.channel,
                row.node_id,
                row.request_key,
                row.prompt,
                row.choices_json,
                row.state,
                row.answer_json,
                row.created_ms,
                row.answered_ms
            ],
        )?;
        Ok(changed == 1)
    }

    /// Open mirrored questions of `node_id` on `channel` not in `keep` are
    /// closed: the owner no longer lists them, so they were answered or
    /// withdrawn there. The owner's row says which.
    pub fn close_absent_operator_questions(
        &self,
        node_id: &str,
        channel: &str,
        keep: &[String],
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM operator_question
             WHERE node_id=?1 AND channel=?2 AND state='unanswered' AND session_id IS NOT NULL",
        )?;
        let open: Vec<String> = stmt
            .query_map([node_id, channel], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut n = 0;
        for id in open.into_iter().filter(|id| !keep.contains(id)) {
            n += conn.execute(
                "UPDATE operator_question SET state='cancelled', answered_ms=?2
                 WHERE id=?1 AND state='unanswered'",
                params![id, now_ms()],
            )?;
        }
        Ok(n)
    }

    /// Close a peer's question mirrored here that its owner says is no
    /// longer waiting there. Returns whether a copy was open.
    pub fn cancel_mirrored_operator_question(&self, id: &str, self_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE operator_question SET state='cancelled', answered_ms=?3
             WHERE id=?1 AND node_id<>?2 AND state='unanswered'",
            params![id, self_id, now_ms()],
        )?;
        Ok(n == 1)
    }

    /// Record on a mirrored question the answer its owner accepted from
    /// here, ahead of the owner's next list saying so. No event is written:
    /// the owner records the intervention, and its event mirrors back.
    ///
    /// The owner lists its open questions before it acks the answer, so that
    /// list can arrive first and close the copy here as cancelled. The ack
    /// says it was answered, so a cancelled copy takes the answer too; a
    /// question this node (`self_id`) asked is never touched here.
    pub fn answer_mirrored_operator_question(
        &self,
        id: &str,
        self_id: &str,
        answer_json: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE operator_question SET state='answered', answer_json=?2, answered_ms=?3
             WHERE id=?1 AND node_id<>?4 AND state IN ('unanswered','cancelled')",
            params![id, answer_json, now_ms(), self_id],
        )? == 1)
    }

    pub fn cancel_operator_question(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("UPDATE operator_question SET state='cancelled', answered_ms=?2 WHERE id=?1 AND state='unanswered'", params![id, now_ms()])? == 1)
    }
    pub fn insert_issue_draft(&self, row: &IssueDraftRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("INSERT INTO operator_issue (id,session_id,channel,title,body,attachments_json,state,published_url,publish_error,created_ms,approved_ms,node_id) VALUES (?1,?2,?3,?4,?5,?6,'draft',NULL,NULL,?7,NULL,?8)", params![row.id,row.session_id,row.channel,row.title,row.body,row.attachments_json,row.created_ms,row.node_id])?;
        Ok(())
    }
    pub fn issue_drafts(&self, open_only: bool) -> Result<Vec<IssueDraftRow>> {
        let conn = self.conn.lock().unwrap();
        let sql = if open_only {
            "SELECT * FROM operator_issue WHERE state IN ('draft','publishing') ORDER BY created_ms"
        } else {
            "SELECT * FROM operator_issue ORDER BY created_ms DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([], IssueDraftRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
    pub fn issue_draft(&self, id: &str) -> Result<Option<IssueDraftRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM operator_issue WHERE id=?1",
            [id],
            IssueDraftRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }
    /// Replace a draft's text, while it is still a draft: `false` once the
    /// operator has begun publishing it, published it or discarded it.
    pub fn revise_issue_draft(
        &self,
        id: &str,
        title: &str,
        body: &str,
        attachments_json: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE operator_issue SET title=?2, body=?3, attachments_json=?4 WHERE id=?1 AND state='draft'",
            params![id, title, body, attachments_json],
        )? == 1)
    }
    pub fn begin_issue_publication(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("UPDATE operator_issue SET state='publishing', approved_ms=?2 WHERE id=?1 AND state='draft'", params![id, now_ms()])? == 1)
    }
    pub fn finish_issue_publication(&self, id: &str, url: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE operator_issue SET state='published', published_url=?2, published_number=?3, publish_error=NULL, decided_ms=?4 WHERE id=?1 AND state='publishing'",
            params![id, url, issue_number(url), now_ms()],
        )?;
        Ok(())
    }
    /// An uncertain draft can be discarded too: that is the operator's word
    /// that it is not one to track here, whatever reached GitHub.
    pub fn discard_issue_draft(&self, id: &str, reason: Option<&str>) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE operator_issue SET state='discarded', discard_reason=?2, decided_ms=?3 WHERE id=?1 AND state IN ('draft','uncertain')",
            params![id, reason, now_ms()],
        )? == 1)
    }
    pub fn mark_issue_publication_uncertain(&self, id: &str, reason: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE operator_issue SET state='uncertain', publish_error=?2 WHERE id=?1 AND state='publishing'",
            params![id, reason],
        )?;
        Ok(())
    }

    /// A process can die after dispatch but before it hears GitHub's reply.
    /// Preserve the marker-bearing draft for explicit operator reconciliation;
    /// never retry blindly and create a second issue.
    pub fn reconcile_operator_issue_publications(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE operator_issue SET state='uncertain', publish_error='publication outcome unknown after node restart; reconcile the draft marker before retrying' WHERE state='publishing'",
            [],
        )?)
    }

    pub fn retry_uncertain_issue_publication(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE operator_issue SET state='draft', publish_error=NULL WHERE id=?1 AND state='uncertain'",
            [id],
        )? == 1)
    }
    pub fn fail_issue_publication(&self, id: &str, error: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE operator_issue SET state='draft', publish_error=?2 WHERE id=?1 AND state='publishing'", params![id,error])?;
        Ok(())
    }
    pub fn record_notification_attempt(
        &self,
        notification_id: &str,
        device_id: &str,
        outcome: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("INSERT INTO operator_notification_attempt (id,notification_id,device_id,outcome,attempted_ms) VALUES (?1,?2,?3,?4,?5)", params![uuid::Uuid::now_v7().to_string(),notification_id,device_id,outcome,now_ms()])?;
        Ok(())
    }
    pub fn notification_attempts(
        &self,
        notification_id: &str,
    ) -> Result<Vec<NotificationAttemptRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt=conn.prepare("SELECT * FROM operator_notification_attempt WHERE notification_id=?1 ORDER BY attempted_ms")?;
        let rows = stmt
            .query_map([notification_id], |r| {
                Ok(NotificationAttemptRow {
                    id: r.get("id")?,
                    notification_id: r.get("notification_id")?,
                    device_id: r.get("device_id")?,
                    outcome: r.get("outcome")?,
                    attempted_ms: r.get("attempted_ms")?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
    pub fn operator_notifications(&self) -> Result<Vec<OperatorNotificationRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, expires_ms FROM operator_notification WHERE expires_ms > ?1 ORDER BY expires_ms DESC",
        )?;
        let rows = stmt
            .query_map([now_ms()], |r| {
                Ok(OperatorNotificationRow {
                    id: r.get(0)?,
                    expires_ms: r.get(1)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// A durable per-origin/channel fixed window. Deduplicated calls never
    /// reach here, so a body change cannot evade the quota.
    pub fn claim_operator_notification_rate(
        &self,
        channel: &str,
        origin: &str,
        limit: i64,
        window_ms: i64,
    ) -> Result<bool> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let now = now_ms();
        let existing: Option<(i64, i64)> = tx
            .query_row(
                "SELECT window_started_ms, count FROM operator_notification_rate WHERE channel=?1 AND origin=?2",
                params![channel, origin],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let allowed = match existing {
            Some((started, count)) if now - started < window_ms => {
                if count >= limit {
                    false
                } else {
                    tx.execute(
                        "UPDATE operator_notification_rate SET count=count+1 WHERE channel=?1 AND origin=?2",
                        params![channel, origin],
                    )?;
                    true
                }
            }
            _ => {
                tx.execute(
                    "INSERT INTO operator_notification_rate (channel,origin,window_started_ms,count)
                     VALUES (?1,?2,?3,1)
                     ON CONFLICT(channel,origin) DO UPDATE SET window_started_ms=excluded.window_started_ms,count=1",
                    params![channel, origin, now],
                )?;
                true
            }
        };
        tx.commit()?;
        Ok(allowed)
    }
    pub fn claim_operator_notification(
        &self,
        dedup_key: &str,
        id: &str,
        ttl_ms: i64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = now_ms();
        conn.execute(
            "DELETE FROM operator_notification WHERE expires_ms <= ?1",
            [now],
        )?;
        Ok(conn.execute("INSERT OR IGNORE INTO operator_notification (dedup_key,id,expires_ms) VALUES (?1,?2,?3)", params![dedup_key,id,now+ttl_ms])? == 1)
    }

    pub fn release_operator_notification(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM operator_notification WHERE id=?1", [id])?;
        Ok(())
    }
}

/// The number GitHub gave an issue, from its URL.
pub fn issue_number(url: &str) -> Option<i64> {
    let (path, number) = url.trim().trim_end_matches('/').rsplit_once('/')?;
    if !path.ends_with("/issues")
        || number.is_empty()
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    number.parse().ok()
}
