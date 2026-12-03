//! What a publication did outside this node.
//!
//! A push and an opened merge request are side effects the node cannot take
//! back, so the record of each is written *before* it is attempted and
//! completed after. That ordering is the whole point: a crash in between
//! leaves a row that says "this may have happened", which is the truth, and
//! recovery then asks the forge what actually landed instead of pushing again
//! or reporting a failure that did not happen.
//!
//! States:
//!
//! - `pending` — nothing has been attempted yet, or the attempt is in flight.
//! - `pushed` — the branch was pushed and the remote was observed to hold the
//!   reviewed commit.
//! - `opening` — the forge CLI was about to be asked to open the change.
//! - `opened` — it is open, and `result` is where.
//! - `failed` — the attempt stopped somewhere no side effect could have
//!   landed, or the forge refused outright. Retryable.
//! - `uncertain` — the outcome is genuinely unknown: the node restarted
//!   mid-attempt, or the forge could not be reached to establish what is
//!   there. Never presented as success or failure.
//!
//! Beside the state, a row keeps what the publication was authorized to say
//! (`title`, `body`, `outputs_json`) and whether any attempt got as far as
//! speaking to the forge (`forge_contacted`). The first is what a recovery
//! retries — never new prose, which would need a fresh approval — and the
//! second is what tells "refused before anything was attempted" from "the
//! forge refused it" when the operator is deciding what to do next.
//!
//! It also keeps which step the latest attempt is on (`step`, from
//! `review::publish::Step`), since when, and the steps it planned, so the
//! review page shows the attempt as it runs, and the same again after a
//! reload or on another device. That is for the operator to watch; nothing
//! decides on it.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicationRow {
    pub id: String,
    pub review_id: String,
    pub revision_id: Option<String>,
    pub candidate_id: String,
    pub channel: String,
    pub node_id: String,
    pub provider: String,
    pub project: String,
    pub base: String,
    pub branch: String,
    pub head_sha: String,
    pub state: String,
    pub pushed_sha: Option<String>,
    pub result: Option<String>,
    pub note: Option<String>,
    pub attempts: i64,
    pub instance: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub title: Option<String>,
    pub body: Option<String>,
    pub outputs_json: Option<String>,
    pub forge_contacted: bool,
    /// The step the latest attempt is on, or stopped at when it failed;
    /// `published` once it opened. `None` on a row from before steps were
    /// recorded.
    pub step: Option<String>,
    pub step_started_ms: Option<i64>,
    /// The steps the latest attempt planned, as a JSON array of step names.
    pub steps_json: Option<String>,
}

/// What a publication record means to the operator, settled from its state
/// and its evidence. Exactly one of these is ever shown; none of them is a
/// guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationOutcome {
    /// Refused before any attempt spoke to the forge: nothing can exist there
    /// because of it.
    NotAttempted,
    /// This process is attempting it now.
    InProgress,
    /// It stopped, or the forge refused it, and nothing it did is unaccounted
    /// for.
    Failed,
    /// What the forge holds is unknown. Recovery looks before it acts.
    Uncertain,
    Published,
}

impl PublicationRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            review_id: r.get("review_id")?,
            revision_id: r.get("revision_id")?,
            candidate_id: r.get("candidate_id")?,
            channel: r.get("channel")?,
            node_id: r.get("node_id")?,
            provider: r.get("provider")?,
            project: r.get("project")?,
            base: r.get("base")?,
            branch: r.get("branch")?,
            head_sha: r.get("head_sha")?,
            state: r.get("state")?,
            pushed_sha: r.get("pushed_sha")?,
            result: r.get("result")?,
            note: r.get("note")?,
            attempts: r.get("attempts")?,
            instance: r.get("instance")?,
            created_ms: r.get("created_ms")?,
            updated_ms: r.get("updated_ms")?,
            title: r.get("title")?,
            body: r.get("body")?,
            outputs_json: r.get("outputs_json")?,
            forge_contacted: r.get("forge_contacted")?,
            step: r.get("step")?,
            step_started_ms: r.get("step_started_ms")?,
            steps_json: r.get("steps_json")?,
        })
    }

    /// The outcome as `instance` (the process asking) sees it. An attempt
    /// still marked in flight under another process was interrupted, which is
    /// uncertain whatever step it had reached.
    pub fn outcome(&self, instance: &str) -> PublicationOutcome {
        match self.state.as_str() {
            "opened" => PublicationOutcome::Published,
            "uncertain" => PublicationOutcome::Uncertain,
            "failed" if !self.forge_contacted && self.pushed_sha.is_none() => {
                PublicationOutcome::NotAttempted
            }
            "failed" => PublicationOutcome::Failed,
            _ if self.instance == instance => PublicationOutcome::InProgress,
            _ => PublicationOutcome::Uncertain,
        }
    }

    /// Whether anything may already exist on the forge because of this row.
    /// `pending` counts: the crash could have landed on either side of the
    /// push, which is exactly why recovery looks before it acts.
    pub fn may_have_reached_the_forge(&self) -> bool {
        self.state != "failed" || self.pushed_sha.is_some()
    }

    /// The steps the latest attempt planned, by name, in order.
    pub fn steps(&self) -> Vec<String> {
        self.steps_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

/// What a publication attempt is about to do, recorded before it does it.
pub struct PublicationBegin<'a> {
    pub id: &'a str,
    pub review_id: &'a str,
    pub revision_id: Option<&'a str>,
    pub candidate_id: &'a str,
    pub channel: &'a str,
    pub node_id: &'a str,
    pub provider: &'a str,
    pub project: &'a str,
    pub base: &'a str,
    pub branch: &'a str,
    pub head_sha: &'a str,
    pub instance: &'a str,
}

impl Store {
    /// Open (or reopen) the record for one publication. The row exists before
    /// the first side effect is attempted; a retry increments `attempts` and
    /// keeps everything the earlier attempt observed. A new attempt starts at
    /// `verifying`, with no steps planned yet.
    pub fn publication_begin(&self, begin: &PublicationBegin<'_>) -> Result<PublicationRow> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO publication
                    (id, review_id, revision_id, candidate_id, channel, node_id, provider, project,
                     base, branch, head_sha, state, attempts, instance, created_ms, updated_ms,
                     forge_contacted, step, step_started_ms)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'pending',1,?12,?13,?13,0,
                         'verifying',?13)
                 ON CONFLICT(id) DO UPDATE SET
                    state=CASE WHEN publication.state='opened' THEN 'opened' ELSE 'pending' END,
                    step=CASE WHEN publication.state='opened' THEN publication.step
                              ELSE 'verifying' END,
                    step_started_ms=CASE WHEN publication.state='opened'
                              THEN publication.step_started_ms ELSE excluded.step_started_ms END,
                    steps_json=CASE WHEN publication.state='opened' THEN publication.steps_json
                              ELSE NULL END,
                    attempts=publication.attempts + 1,
                    instance=excluded.instance,
                    updated_ms=excluded.updated_ms",
                params![
                    begin.id,
                    begin.review_id,
                    begin.revision_id,
                    begin.candidate_id,
                    begin.channel,
                    begin.node_id,
                    begin.provider,
                    begin.project,
                    begin.base,
                    begin.branch,
                    begin.head_sha,
                    begin.instance,
                    now_ms(),
                ],
            )?;
        }
        self.publication(begin.id)?
            .ok_or_else(|| super::StoreError::Invalid("publication record vanished".into()))
    }

    pub fn publication(&self, id: &str) -> Result<Option<PublicationRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM publication WHERE id=?1",
            [id],
            PublicationRow::from_row,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Every publication record for a review, newest first, so the operator
    /// sees an interrupted attempt beside the review it belongs to.
    pub fn publications_for_review(&self, review_id: &str) -> Result<Vec<PublicationRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT * FROM publication WHERE review_id=?1 ORDER BY created_ms DESC")?;
        let rows = stmt
            .query_map([review_id], PublicationRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The latest publication of a review's latest revision, when it failed
    /// and the review went back to the operator. A failure of an earlier
    /// revision, or one a later attempt replaced, is not this review's now.
    pub fn failed_publication(&self, review: &super::ReviewRow) -> Result<Option<PublicationRow>> {
        if !matches!(review.state.as_str(), "new" | "claimed") {
            return Ok(None);
        }
        let latest = self
            .latest_review_revision(&review.id)?
            .map(|revision| revision.id);
        // The last attempted, not the last created: retrying an older
        // publication updates its row in place.
        Ok(self
            .publications_for_review(&review.id)?
            .into_iter()
            .max_by_key(|row| row.updated_ms)
            .filter(|row| row.state == "failed" && row.revision_id == latest))
    }

    /// The commits this node pushed as `sha` to `project` on `channel`,
    /// whichever review pushed them: what a squash was made from.
    pub fn publications_that_pushed(
        &self,
        channel: &str,
        project: &str,
        sha: &str,
    ) -> Result<Vec<PublicationRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM publication WHERE channel=?1 AND project=?2 AND pushed_sha=?3 \
             ORDER BY created_ms DESC",
        )?;
        let rows = stmt
            .query_map([channel, project, sha], PublicationRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// What this publication was authorized to send, written with each
    /// attempt. A recovery reads it back rather than taking prose from the
    /// caller, so retrying can never publish words nobody approved.
    pub fn publication_authorized(
        &self,
        id: &str,
        title: &str,
        body: &str,
        outputs_json: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication SET title=?2, body=?3, outputs_json=?4 WHERE id=?1",
            params![id, title, body, outputs_json],
        )?;
        Ok(())
    }

    /// About to speak to the forge for the first time in this attempt. Once
    /// set it stays set: a later attempt refused early does not make an
    /// earlier one's effects disappear.
    pub fn publication_contacting(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication SET forge_contacted=1, updated_ms=?2 WHERE id=?1",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    /// Every publication not yet settled: in flight, or interrupted somewhere
    /// a recovery still has to look. `opened` and `failed` are settled; a
    /// retry of a failed one starts from the candidate again.
    pub fn publications_unsettled(&self) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id FROM publication WHERE state NOT IN ('opened', 'failed')")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }

    /// The branch was pushed and the remote was then observed to hold it.
    /// This node's opened publications: the requests the node follows on the
    /// forge until they close.
    pub fn publications_opened(&self, node_id: &str) -> Result<Vec<PublicationRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT * FROM publication WHERE state='opened' AND node_id=?1 ORDER BY created_ms",
        )?;
        let rows = stmt
            .query_map([node_id], PublicationRow::from_row)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// The payload of the newest `kind` event a session recorded about
    /// `ref_id`.
    pub fn latest_event_payload(
        &self,
        session_id: &str,
        kind: &str,
        ref_id: &str,
    ) -> Result<Option<serde_json::Value>> {
        let conn = self.conn.lock().unwrap();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM event WHERE session_id=?1 AND kind=?2 AND ref_id=?3
                 ORDER BY seq DESC LIMIT 1",
                params![session_id, kind, ref_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(payload.and_then(|p| serde_json::from_str(&p).ok()))
    }

    /// The first or the latest event of `kind` on `session_id` about
    /// `ref_id`, with when it was recorded.
    pub fn event_at_end(
        &self,
        session_id: &str,
        kind: &str,
        ref_id: &str,
        latest: bool,
    ) -> Result<Option<(i64, serde_json::Value)>> {
        let conn = self.conn.lock().unwrap();
        let order = if latest { "DESC" } else { "ASC" };
        let row: Option<(i64, String)> = conn
            .query_row(
                &format!(
                    "SELECT at_ms, payload FROM event WHERE session_id=?1 AND kind=?2 AND ref_id=?3
                     ORDER BY seq {order} LIMIT 1"
                ),
                params![session_id, kind, ref_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(at, p)| serde_json::from_str(&p).ok().map(|p| (at, p))))
    }

    /// When the operator last opened `review_id`'s page, and how many
    /// comments its change had then (`follow::standing`). Kept on this node.
    pub fn review_seen(&self, review_id: &str) -> Result<Option<(i64, u64)>> {
        Ok(self
            .kv_get(&format!("review_seen:{review_id}"))?
            .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
            .and_then(|v| Some((v["ms"].as_i64()?, v["comments"].as_u64().unwrap_or(0)))))
    }

    pub fn put_review_seen(&self, review_id: &str, at_ms: i64, comments: u64) -> Result<()> {
        self.kv_put(
            &format!("review_seen:{review_id}"),
            &serde_json::json!({ "ms": at_ms, "comments": comments }).to_string(),
        )
    }

    /// Record the latest mark of `review_id`'s change ready or back into a
    /// draft (`mcp::review::record_change_ready`). Kept by review, not on a
    /// session's log, because a review an external harness submitted has no
    /// session, and its change is drafted all the same.
    pub fn put_change_mark(&self, review_id: &str, mark: &serde_json::Value) -> Result<()> {
        self.kv_put(&change_mark_key(review_id), &mark.to_string())
    }

    /// The latest mark of `review_id`'s change, if anything marked it.
    pub fn change_mark(&self, review_id: &str) -> Result<Option<serde_json::Value>> {
        Ok(self
            .kv_get(&change_mark_key(review_id))?
            .and_then(|mark| serde_json::from_str(&mark).ok()))
    }

    /// `latest_event_payload`, with when the event was recorded: what tells
    /// whether it came after something kept outside the log.
    pub fn latest_event_at(
        &self,
        session_id: &str,
        kind: &str,
        ref_id: &str,
    ) -> Result<Option<(i64, serde_json::Value)>> {
        let conn = self.conn.lock().unwrap();
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT at_ms, payload FROM event WHERE session_id=?1 AND kind=?2 AND ref_id=?3
                 ORDER BY seq DESC LIMIT 1",
                params![session_id, kind, ref_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(at, payload)| {
            serde_json::from_str(&payload)
                .ok()
                .map(|payload| (at, payload))
        }))
    }

    /// The latest attempt began `step` now.
    pub fn publication_step(&self, id: &str, step: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication SET step=?2, step_started_ms=?3 WHERE id=?1",
            params![id, step, now_ms()],
        )?;
        Ok(())
    }

    /// The steps the latest attempt will run, as a JSON array of names.
    pub fn publication_steps(&self, id: &str, steps_json: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication SET steps_json=?2 WHERE id=?1",
            params![id, steps_json],
        )?;
        Ok(())
    }

    pub fn publication_pushed(&self, id: &str, sha: &str) -> Result<()> {
        self.publication_set(id, "pushed", Some(sha), None, None)
    }

    /// About to ask the forge to open the change. Written first, so a crash
    /// during the call is visible as "an open may exist".
    pub fn publication_opening(&self, id: &str) -> Result<()> {
        self.publication_set(id, "opening", None, None, None)
    }

    /// It landed at `result`: the last step is `published`. One statement, so
    /// the step, which is only for the operator to watch, cannot fail a
    /// publication the record already calls opened.
    pub fn publication_opened(&self, id: &str, result: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication
                SET state='opened', result=?2, note=NULL, updated_ms=?3,
                    step='published', step_started_ms=?3
              WHERE id=?1",
            params![id, result, now_ms()],
        )?;
        Ok(())
    }

    pub fn publication_failed(&self, id: &str, note: &str) -> Result<()> {
        self.publication_set(id, "failed", None, None, Some(note))
    }

    /// The honest state when the forge could not be reached: not success, not
    /// failure, and never retried blindly.
    pub fn publication_uncertain(&self, id: &str, note: &str) -> Result<()> {
        self.publication_set(id, "uncertain", None, None, Some(note))
    }

    fn publication_set(
        &self,
        id: &str,
        state: &str,
        pushed_sha: Option<&str>,
        result: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE publication
                SET state=?2,
                    pushed_sha=COALESCE(?3, pushed_sha),
                    result=COALESCE(?4, result),
                    note=?5,
                    updated_ms=?6
              WHERE id=?1",
            params![id, state, pushed_sha, result, note, now_ms()],
        )?;
        Ok(())
    }

    /// A review left mid-publish with no publication record to show for it
    /// was interrupted before the attempt could write down what it was about
    /// to do — and that write comes before anything outside this node. So
    /// nothing external can have happened, and the review belongs back in the
    /// queue rather than sitting in `publishing` with no way out.
    ///
    /// Only safe at startup, when no publish of this node's is in flight,
    /// and only for reviews `node_id` owns: a peer's review publishing on
    /// its owner has its record there, never here.
    pub fn reconcile_publishing_without_record(&self, node_id: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE review SET state='claimed', updated_ms=?2
              WHERE node_id=?1 AND state='publishing'
                AND id NOT IN (SELECT review_id FROM publication)",
            params![node_id, now_ms()],
        )?)
    }

    /// Any attempt this process did not start is one a previous process left
    /// in flight: the node went down between writing the record and learning
    /// the outcome. Relabel it `uncertain` rather than leaving it looking
    /// live, and leave the evidence (`pushed_sha`, `result`) alone.
    pub fn publication_reconcile_interrupted(&self, instance: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE publication
                SET state='uncertain',
                    note=COALESCE(note, 'the node restarted before this publication reported its outcome'),
                    updated_ms=?2
              WHERE state IN ('pending','opening') AND instance <> ?1",
            params![instance, now_ms()],
        )?)
    }
}

/// Where a review's latest change mark is kept.
fn change_mark_key(review_id: &str) -> String {
    format!("change_ready:{review_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin<'a>(id: &'a str, instance: &'a str) -> PublicationBegin<'a> {
        PublicationBegin {
            id,
            review_id: "r1",
            revision_id: Some("rev1"),
            candidate_id: "c1",
            channel: "work",
            node_id: "n1",
            provider: "github",
            project: "owner/name",
            base: "main",
            branch: "feat/x",
            head_sha: "abc",
            instance,
        }
    }

    #[test]
    fn a_retry_keeps_the_row_and_what_the_last_attempt_observed() {
        let store = Store::open_in_memory().unwrap();
        let row = store.publication_begin(&begin("p1", "one")).unwrap();
        assert_eq!(row.state, "pending");
        assert_eq!(row.attempts, 1);
        store.publication_pushed("p1", "abc").unwrap();

        let again = store.publication_begin(&begin("p1", "two")).unwrap();
        assert_eq!(again.attempts, 2);
        assert_eq!(again.instance, "two");
        assert_eq!(
            again.pushed_sha.as_deref(),
            Some("abc"),
            "a retry must not forget that the push landed"
        );
    }

    #[test]
    fn an_attempt_another_process_left_in_flight_becomes_uncertain() {
        let store = Store::open_in_memory().unwrap();
        store.publication_begin(&begin("p1", "before")).unwrap();
        store.publication_opening("p1").unwrap();
        store.publication_begin(&begin("p2", "now")).unwrap();
        store.publication_pushed("p2", "abc").unwrap();

        assert_eq!(store.publication_reconcile_interrupted("now").unwrap(), 1);
        let interrupted = store.publication("p1").unwrap().unwrap();
        assert_eq!(interrupted.state, "uncertain");
        assert!(interrupted.note.unwrap().contains("restarted"));
        // A row that reached a settled state is left exactly as it was.
        assert_eq!(store.publication("p2").unwrap().unwrap().state, "pushed");
    }

    #[test]
    fn the_outcome_tells_not_attempted_from_failed_and_live_from_interrupted() {
        let store = Store::open_in_memory().unwrap();
        let row = store.publication_begin(&begin("p1", "one")).unwrap();
        assert_eq!(row.outcome("one"), PublicationOutcome::InProgress);
        assert_eq!(row.outcome("two"), PublicationOutcome::Uncertain);

        store.publication_failed("p1", "no credential").unwrap();
        let row = store.publication("p1").unwrap().unwrap();
        assert_eq!(row.outcome("one"), PublicationOutcome::NotAttempted);

        // Once an attempt spoke to the forge, a later early refusal does not
        // make that disappear.
        store.publication_begin(&begin("p1", "one")).unwrap();
        store.publication_contacting("p1").unwrap();
        store.publication_failed("p1", "refused").unwrap();
        store.publication_begin(&begin("p1", "one")).unwrap();
        store.publication_failed("p1", "no credential").unwrap();
        let row = store.publication("p1").unwrap().unwrap();
        assert_eq!(row.outcome("one"), PublicationOutcome::Failed);

        store
            .publication_opened("p1", "https://forge/pull/1")
            .unwrap();
        let row = store.publication("p1").unwrap().unwrap();
        assert_eq!(row.outcome("one"), PublicationOutcome::Published);
    }

    #[test]
    fn an_attempt_starts_verifying_and_keeps_the_step_it_stopped_at() {
        let store = Store::open_in_memory().unwrap();
        let row = store.publication_begin(&begin("p1", "one")).unwrap();
        assert_eq!(row.step.as_deref(), Some("verifying"));
        assert!(row.step_started_ms.is_some());
        store
            .publication_steps("p1", r#"["verifying","pushing","published"]"#)
            .unwrap();
        store.publication_step("p1", "pushing").unwrap();
        store
            .publication_failed("p1", "the forge refused it")
            .unwrap();
        let row = store.publication("p1").unwrap().unwrap();
        assert_eq!(row.step.as_deref(), Some("pushing"));
        assert_eq!(row.steps(), ["verifying", "pushing", "published"]);
        assert_eq!(row.note.as_deref(), Some("the forge refused it"));

        // A retry starts over, with nothing planned until it says so.
        let again = store.publication_begin(&begin("p1", "one")).unwrap();
        assert_eq!(again.step.as_deref(), Some("verifying"));
        assert!(again.steps().is_empty());

        store
            .publication_opened("p1", "https://forge/pull/1")
            .unwrap();
        assert_eq!(
            store.publication("p1").unwrap().unwrap().step.as_deref(),
            Some("published")
        );
        // Asking again of an opened one leaves what it reached alone.
        let opened = store.publication_begin(&begin("p1", "two")).unwrap();
        assert_eq!(opened.step.as_deref(), Some("published"));
    }

    #[test]
    fn an_opened_publication_is_never_reopened_as_pending() {
        let store = Store::open_in_memory().unwrap();
        store.publication_begin(&begin("p1", "one")).unwrap();
        store
            .publication_opened("p1", "https://forge/pull/1")
            .unwrap();
        let again = store.publication_begin(&begin("p1", "two")).unwrap();
        assert_eq!(again.state, "opened");
        assert_eq!(again.result.as_deref(), Some("https://forge/pull/1"));
    }
}
