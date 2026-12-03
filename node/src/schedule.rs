//! Schedules: one-off and repeating session starts, kept on the node that
//! runs them.
//!
//! A schedule holds what a session start takes ([`Start`]) and a [`Rule`]:
//! once at an instant, or every hour, day, weekday or week at a time of day
//! in a named time zone. There is no cron syntax. The node's housekeeping
//! tick fires the ones due ([`tick`]), whether or not any other node or
//! client is up; a run is an ordinary session start, under the same policy,
//! gates, budget and review as any other, and a start the node refuses is a
//! failed run carrying the refusal's words.

use std::collections::HashSet;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::session::{Manager, NewSession, Phase};
use crate::store::now_ms;
use crate::store::schedule::{
    ScheduleRow, ScheduleRun, FAILED, SKIPPED, STARTED, STARTING, SUCCEEDED,
};

/// The runs shown with each schedule.
pub const RECENT_RUNS: i64 = 5;

/// What a run starts: the fields of a session start. A plan run writes a
/// task first, titled with the schedule's name and holding the prompt, as
/// the composer does; an execute run sends the prompt as the first message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub prompt: String,
    pub repo_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Empty: the channel's binding for the phase, as for any start.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default)]
    pub phase: Phase,
    /// The token budget of each run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::provider::de_execute_on"
    )]
    pub execute_on: Option<crate::provider::ProviderKind>,
}

/// When a schedule fires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    /// Once, at this instant. Removed once its run has started or failed.
    Once { at_ms: i64 },
    /// Every `unit` at `at` (`HH:MM`; for `hour`, the minute past it, `MM`)
    /// in the IANA time zone `tz`. A week names its day with `on`.
    Every {
        unit: Unit,
        at: String,
        tz: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<Day>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Hour,
    Day,
    Weekday,
    Week,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim().to_ascii_lowercase();
        let t = t.get(..3)?;
        Some(match t {
            "mon" => Self::Mon,
            "tue" => Self::Tue,
            "wed" => Self::Wed,
            "thu" => Self::Thu,
            "fri" => Self::Fri,
            "sat" => Self::Sat,
            "sun" => Self::Sun,
            _ => return None,
        })
    }

    fn weekday(self) -> jiff::civil::Weekday {
        use jiff::civil::Weekday as W;
        match self {
            Self::Mon => W::Monday,
            Self::Tue => W::Tuesday,
            Self::Wed => W::Wednesday,
            Self::Thu => W::Thursday,
            Self::Fri => W::Friday,
            Self::Sat => W::Saturday,
            Self::Sun => W::Sunday,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Mon => "Monday",
            Self::Tue => "Tuesday",
            Self::Wed => "Wednesday",
            Self::Thu => "Thursday",
            Self::Fri => "Friday",
            Self::Sat => "Saturday",
            Self::Sun => "Sunday",
        }
    }
}

impl Unit {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "hour" | "hourly" => Self::Hour,
            "day" | "daily" => Self::Day,
            "weekday" | "weekdays" => Self::Weekday,
            "week" | "weekly" => Self::Week,
            _ => return None,
        })
    }
}

/// `HH:MM` (or, for an hour, `MM` or `:MM`) as hour and minute.
fn clock(unit: Unit, at: &str) -> Result<(i8, i8), String> {
    let at = at.trim();
    let bad = || {
        if unit == Unit::Hour {
            format!("`{at}` is not a minute past the hour: give MM, 00 to 59")
        } else {
            format!("`{at}` is not a time of day: give HH:MM, 00:00 to 23:59")
        }
    };
    let (h, m) = match (unit, at.split_once(':')) {
        (Unit::Hour, None) => ("0", at),
        (Unit::Hour, Some(("", m))) => ("0", m),
        (Unit::Hour, Some(_)) => return Err(bad()),
        (_, Some((h, m))) => (h, m),
        (_, None) => return Err(bad()),
    };
    if m.len() != 2 || h.is_empty() || h.len() > 2 {
        return Err(bad());
    }
    let h: i8 = h.parse().map_err(|_| bad())?;
    let m: i8 = m.parse().map_err(|_| bad())?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return Err(bad());
    }
    Ok((h, m))
}

fn zone(tz: &str) -> Result<jiff::tz::TimeZone, String> {
    jiff::tz::TimeZone::get(tz.trim())
        .map_err(|_| format!("`{tz}` is not a time zone: name one such as Europe/London or UTC"))
}

impl Rule {
    /// Whether it can fire: a known zone, a time of day, a week's day.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Self::Once { .. } => Ok(()),
            Self::Every { unit, at, tz, on } => {
                clock(*unit, at)?;
                zone(tz)?;
                match (unit, on) {
                    (Unit::Week, None) => {
                        Err("a weekly schedule names its day (`on`: mon to sun)".into())
                    }
                    (Unit::Week, Some(_)) => Ok(()),
                    (_, Some(_)) => Err("only a weekly schedule names a day (`on`)".into()),
                    (_, None) => Ok(()),
                }
            }
        }
    }

    /// The first instant strictly after `after_ms` it fires at; `None` for a
    /// one-off whose instant is not after it.
    pub fn next_after(&self, after_ms: i64) -> Option<i64> {
        match self {
            Self::Once { at_ms } => (*at_ms > after_ms).then_some(*at_ms),
            Self::Every { unit, at, tz, on } => {
                let (h, m) = clock(*unit, at).ok()?;
                let tz = zone(tz).ok()?;
                let now = jiff::Timestamp::from_millisecond(after_ms)
                    .ok()?
                    .to_zoned(tz.clone());
                if *unit == Unit::Hour {
                    let mut at = now
                        .with()
                        .minute(m)
                        .second(0)
                        .subsec_nanosecond(0)
                        .build()
                        .ok()?;
                    while at.timestamp().as_millisecond() <= after_ms {
                        at = at.checked_add(jiff::Span::new().hours(1)).ok()?;
                    }
                    return Some(at.timestamp().as_millisecond());
                }
                let mut date = now.date();
                for _ in 0..16 {
                    let fits = match unit {
                        Unit::Weekday => !matches!(
                            date.weekday(),
                            jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday
                        ),
                        Unit::Week => on.map(Day::weekday) == Some(date.weekday()),
                        _ => true,
                    };
                    if fits {
                        // A time a clock change skips is the instant after
                        // the gap; one it repeats, the first of the two.
                        let at = date.at(h, m, 0, 0).to_zoned(tz.clone()).ok()?;
                        let ms = at.timestamp().as_millisecond();
                        if ms > after_ms {
                            return Some(ms);
                        }
                    }
                    date = date.tomorrow().ok()?;
                }
                None
            }
        }
    }

    /// The rule in words: "every weekday at 09:00 (Asia/Kolkata)".
    pub fn describe(&self) -> String {
        match self {
            Self::Once { at_ms } => format!("once, at {}", instant(*at_ms)),
            Self::Every { unit, at, tz, on } => {
                let at = at.trim();
                match unit {
                    Unit::Hour => format!("every hour at :{} ({tz})", at.trim_start_matches(':')),
                    Unit::Day => format!("every day at {at} ({tz})"),
                    Unit::Weekday => format!("every weekday at {at} ({tz})"),
                    Unit::Week => format!(
                        "every {} at {at} ({tz})",
                        on.map(Day::name).unwrap_or("week")
                    ),
                }
            }
        }
    }
}

fn instant(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|_| ms.to_string())
}

/// What to do when a schedule falls due while its last run is still going.
pub fn check_overlap(overlap: &str) -> Result<(), String> {
    match overlap {
        "skip" | "start" => Ok(()),
        other => Err(format!(
            "overlap `{other}` is not one: `skip` (the default) or `start`"
        )),
    }
}

/// A schedule as the API gives it: the row, its rule in words, whether it
/// is paused, and its last runs.
pub fn view(store: &crate::store::Store, row: &ScheduleRow) -> serde_json::Value {
    let runs = store
        .schedule_runs(&row.id, RECENT_RUNS)
        .unwrap_or_default();
    let rule: Option<Rule> = serde_json::from_value(row.rule.clone()).ok();
    json!({
        "id": row.id,
        "node_id": row.node_id,
        "channel": row.channel,
        "name": row.name,
        "start": row.start,
        "rule": row.rule,
        "describe": rule.as_ref().map(Rule::describe),
        "overlap": row.overlap,
        "pause_after": row.pause_after,
        "keep_sandbox": row.keep_sandbox,
        "paused": row.paused_ms.map(|at| json!({ "at_ms": at, "reason": row.paused_reason })),
        "next_due_ms": row.next_due_ms,
        "failures_in_a_row": failures_in_a_row(&store.schedule_runs(&row.id, 1000).unwrap_or_default()),
        "created_ms": row.created_ms,
        "updated_ms": row.updated_ms,
        "runs": runs,
    })
}

/// The failed runs since the last one that started a session that did not
/// fail. Skipped runs and runs still going are passed over.
pub fn failures_in_a_row(latest_first: &[ScheduleRun]) -> i64 {
    let mut n = 0;
    for run in latest_first {
        match run.outcome.as_str() {
            FAILED => n += 1,
            SUCCEEDED => break,
            _ => {}
        }
    }
    n
}

/// The runs this process is asking a session for, so a tick does not ask
/// again for one still in hand.
static IN_HAND: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn take(run_id: &str) -> bool {
    let mut held = IN_HAND.lock().unwrap();
    held.get_or_insert_with(HashSet::new)
        .insert(run_id.to_string())
}

fn release(run_id: &str) {
    if let Some(held) = IN_HAND.lock().unwrap().as_mut() {
        held.remove(run_id);
    }
}

/// Whether a run's session still counts as going: not ended, and not put
/// away once its work was published.
fn going(state: &str) -> bool {
    !matches!(state, "closed" | "killed_budget" | "failed" | "suspended")
}

/// Fire what is due, settle runs whose sessions ended, and ask again for a
/// run a stop cut off. Called from the node's housekeeping tick.
pub async fn tick(manager: &Manager) {
    let store = manager.store().clone();
    let now = now_ms();
    let mut changed = settle(manager);
    // A run written before a stop and never answered: asked for again with
    // the same request id, which cannot make a second session.
    for run in store.open_schedule_runs().unwrap_or_default() {
        if run.outcome != STARTING {
            continue;
        }
        let Ok(Some(row)) = store.get_schedule(&run.schedule_id) else {
            let _ = store.settle_schedule_run(
                &run.id,
                FAILED,
                None,
                None,
                Some("its schedule was removed before it started"),
            );
            continue;
        };
        if take(&run.id) {
            spawn_start(manager.clone(), row, run);
        }
    }
    for row in store
        .due_schedules(manager.node_id(), now)
        .unwrap_or_default()
    {
        let Some(due) = row.next_due_ms else { continue };
        let rule: Option<Rule> = serde_json::from_value(row.rule.clone()).ok();
        // The next instant after now, not after the one missed: a node that
        // was down fires once on start. A one-off fires once.
        let next = match &rule {
            Some(Rule::Once { .. }) | None => None,
            Some(r) => r.next_after(now.max(due)),
        };
        let run_id = uuid::Uuid::now_v7().to_string();
        let mut run = ScheduleRun {
            id: run_id.clone(),
            schedule_id: row.id.clone(),
            due_ms: due,
            fired_ms: now,
            manual: false,
            session_id: None,
            work_item_id: None,
            outcome: STARTING.into(),
            detail: None,
            ended_ms: None,
        };
        if rule.is_none() {
            run.outcome = FAILED.into();
            run.detail = Some("its rule cannot be read".into());
        } else if row.overlap != "start" {
            if let Some(going) = last_going(&store, &row.id) {
                run.outcome = SKIPPED.into();
                run.detail = Some(format!("the last run's session, {going}, is still going"));
                run.ended_ms = Some(now);
            }
        }
        match store.fire_schedule(&run, due, next) {
            Ok(true) => changed = true,
            _ => continue,
        }
        if run.outcome == STARTING && take(&run.id) {
            spawn_start(manager.clone(), row, run);
        } else if run.outcome != STARTING {
            after_settled(manager, &row.id);
        }
    }
    if changed {
        announce(manager);
    }
}

/// Tell the interface, and the members of each channel, that this node's
/// schedules changed.
pub fn announce(manager: &Manager) {
    manager.bus().publish(crate::stream::Frame::Schedules);
}

/// Run a schedule now, by hand: its rule is not moved, and the last run's
/// still going does not hold it back.
pub fn run_now(
    manager: &Manager,
    row: ScheduleRow,
) -> Result<ScheduleRun, crate::store::StoreError> {
    let now = now_ms();
    let run = ScheduleRun {
        id: uuid::Uuid::now_v7().to_string(),
        schedule_id: row.id.clone(),
        due_ms: now,
        fired_ms: now,
        manual: true,
        session_id: None,
        work_item_id: None,
        outcome: STARTING.into(),
        detail: None,
        ended_ms: None,
    };
    manager.store().insert_schedule_run(&run)?;
    if take(&run.id) {
        spawn_start(manager.clone(), row, run.clone());
    }
    Ok(run)
}

/// The session of the schedule's latest run, while it is still going.
fn last_going(store: &crate::store::Store, schedule_id: &str) -> Option<String> {
    let runs = store.schedule_runs(schedule_id, 20).ok()?;
    let run = runs
        .iter()
        .find(|r| r.outcome == STARTED || r.outcome == STARTING)?;
    if run.outcome == STARTING {
        return Some("still starting".into());
    }
    let id = run.session_id.as_deref()?;
    let session = store.get_session(id).ok()??;
    going(&session.state).then(|| crate::names::session(id))
}

/// Mark the runs whose sessions ended as succeeded or failed. Whether any did.
fn settle(manager: &Manager) -> bool {
    let store = manager.store();
    let mut touched = HashSet::new();
    for run in store.open_schedule_runs().unwrap_or_default() {
        if run.outcome != STARTED {
            continue;
        }
        let Some(id) = run.session_id.as_deref() else {
            continue;
        };
        let Ok(Some(session)) = store.get_session(id) else {
            continue;
        };
        if going(&session.state) {
            continue;
        }
        let (outcome, detail) = match session.state.as_str() {
            "failed" => (
                FAILED,
                Some(
                    session
                        .last_error
                        .clone()
                        .filter(|e| !e.is_empty())
                        .unwrap_or_else(|| "its session failed".into()),
                ),
            ),
            "killed_budget" => (FAILED, Some("its session ran out of budget".into())),
            _ => (SUCCEEDED, None),
        };
        let _ = store.settle_schedule_run(&run.id, outcome, None, None, detail.as_deref());
        touched.insert(run.schedule_id.clone());
    }
    for id in &touched {
        after_settled(manager, id);
    }
    !touched.is_empty()
}

/// After a run settles: a one-off whose run is over is removed, and a
/// schedule with `pause_after` failed runs in a row is paused.
fn after_settled(manager: &Manager, schedule_id: &str) {
    let store = manager.store();
    let Ok(Some(mut row)) = store.get_schedule(schedule_id) else {
        return;
    };
    let runs = store.schedule_runs(schedule_id, 1000).unwrap_or_default();
    let once = matches!(
        serde_json::from_value::<Rule>(row.rule.clone()),
        Ok(Rule::Once { .. })
    );
    // Removed once its run has an answer: started or refused. Its session
    // goes on, and its run is still settled when that session ends.
    let open = runs.iter().any(|r| r.outcome == STARTING);
    if once && row.next_due_ms.is_none() && row.paused_ms.is_none() && !open {
        let fired = runs.iter().any(|r| !r.manual);
        if fired {
            let _ = store.delete_schedule(schedule_id);
            return;
        }
    }
    let failures = failures_in_a_row(&runs);
    if let Some(limit) = row.pause_after.filter(|n| *n > 0) {
        if row.paused_ms.is_none() && failures >= limit {
            let last = runs
                .iter()
                .find(|r| r.outcome == FAILED)
                .and_then(|r| r.detail.clone())
                .unwrap_or_default();
            row.paused_ms = Some(now_ms());
            row.paused_reason = Some(if last.is_empty() {
                format!("paused after {failures} failed runs in a row")
            } else {
                format!("paused after {failures} failed runs in a row; the last: {last}")
            });
            row.next_due_ms = None;
            let _ = store.update_schedule(&row);
        }
    }
}

fn spawn_start(manager: Manager, row: ScheduleRow, run: ScheduleRun) {
    tokio::spawn(async move {
        let result = start(&manager, &row, &run).await;
        let store = manager.store();
        match result {
            Ok((session, item)) => {
                let _ = store.settle_schedule_run(
                    &run.id,
                    STARTED,
                    Some(&session),
                    item.as_deref(),
                    None,
                );
            }
            Err((why, item)) => {
                let _ =
                    store.settle_schedule_run(&run.id, FAILED, None, item.as_deref(), Some(&why));
            }
        }
        release(&run.id);
        after_settled(&manager, &row.id);
        announce(&manager);
    });
}

/// Start the run's session: `Ok((session, task))`, or the refusal's words
/// and the task written before it, if any.
async fn start(
    manager: &Manager,
    row: &ScheduleRow,
    run: &ScheduleRun,
) -> Result<(String, Option<String>), (String, Option<String>)> {
    let spec: Start = serde_json::from_value(row.start.clone())
        .map_err(|e| (format!("its start cannot be read: {e}"), None))?;
    // A plan writes its task first, as the composer does; a start asked for
    // again after a stop finds the task the first attempt wrote.
    let mut item = run.work_item_id.clone();
    if spec.phase == Phase::Plan && item.is_none() {
        let written = crate::corpus::work::create(
            manager.store(),
            manager.bus(),
            manager.node_id(),
            crate::corpus::work::NewWork {
                channel: row.channel.clone(),
                project_id: None,
                title: row.name.clone(),
                body: spec.prompt.clone(),
                deps: vec![],
                priority: manager.cfg().live().work.default_priority,
                discovered_from: None,
                discovered_by_session: None,
                discovered_by_lane: None,
                origin_plugin: None,
                origin_ref: None,
            },
        )
        .map_err(|e| (e.to_string(), None))?;
        let _ =
            manager
                .store()
                .settle_schedule_run(&run.id, STARTING, None, Some(&written.id), None);
        item = Some(written.id);
    }
    let plan = spec.phase == Phase::Plan;
    let new = NewSession {
        channel: row.channel.clone(),
        repo_path: spec.repo_path.clone(),
        branch: spec.branch.clone(),
        base: spec.base.clone(),
        work_item_id: item.clone(),
        model: spec.model.clone(),
        budget_tokens: spec.budget_tokens,
        initial_prompt: (!plan).then(|| spec.prompt.clone()),
        node_id: None,
        phase: spec.phase,
        review_id: None,
        base_sha: None,
        workspace_id: None,
        parent_session: None,
        continued_from: None,
        forked_from: None,
        harness: spec.harness.clone(),
        on_exhaustion: None,
        told_reviews: Vec::new(),
        request_id: Some(run.id.clone()),
        project_id: None,
        execute_on: spec.execute_on,
        started_by: crate::session::StartedBy::Schedule,
        sessions_budget_tokens: None,
        also_read: None,
    };
    let session = manager
        .create(new)
        .await
        .map_err(|e| (e.to_string(), item.clone()))?;
    let rule: Option<Rule> = serde_json::from_value(row.rule.clone()).ok();
    manager.record_event(
        &session.id,
        crate::session::state::event_kind::SCHEDULED_START,
        json!({
            "schedule_id": row.id,
            "name": row.name,
            "run_id": run.id,
            "due_ms": run.due_ms,
            "manual": run.manual,
            "rule": rule.as_ref().map(Rule::describe),
        }),
    );
    Ok((session.id, item))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(text: &str) -> i64 {
        text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }

    fn every(unit: Unit, at: &str, tz: &str, on: Option<Day>) -> Rule {
        Rule::Every {
            unit,
            at: at.into(),
            tz: tz.into(),
            on,
        }
    }

    #[test]
    fn a_day_fires_at_its_time_in_its_zone() {
        let r = every(Unit::Day, "09:00", "Asia/Kolkata", None);
        // 03:30 UTC is 09:00 in Kolkata.
        assert_eq!(
            r.next_after(ms("2026-12-03T00:00:00Z")),
            Some(ms("2026-12-03T03:30:00Z"))
        );
        assert_eq!(
            r.next_after(ms("2026-12-03T03:30:00Z")),
            Some(ms("2026-12-04T03:30:00Z"))
        );
    }

    #[test]
    fn a_weekday_passes_over_the_weekend() {
        let r = every(Unit::Weekday, "08:15", "UTC", None);
        // 2026-12-04 is a Friday.
        assert_eq!(
            r.next_after(ms("2026-12-04T09:00:00Z")),
            Some(ms("2026-12-07T08:15:00Z"))
        );
    }

    #[test]
    fn a_week_fires_on_its_day() {
        let r = every(Unit::Week, "18:00", "UTC", Some(Day::Sun));
        assert_eq!(
            r.next_after(ms("2026-12-03T00:00:00Z")),
            Some(ms("2026-12-06T18:00:00Z"))
        );
    }

    #[test]
    fn an_hour_fires_at_its_minute() {
        let r = every(Unit::Hour, "15", "UTC", None);
        assert_eq!(
            r.next_after(ms("2026-12-03T10:20:00Z")),
            Some(ms("2026-12-03T11:15:00Z"))
        );
        assert_eq!(
            r.next_after(ms("2026-12-03T10:10:00Z")),
            Some(ms("2026-12-03T10:15:00Z"))
        );
    }

    #[test]
    fn a_clock_change_keeps_the_local_time() {
        let r = every(Unit::Day, "09:00", "Europe/London", None);
        // London moves to BST on 2027-03-28: 09:00 is 09:00Z before, 08:00Z after.
        assert_eq!(
            r.next_after(ms("2027-03-27T10:00:00Z")),
            Some(ms("2027-03-28T08:00:00Z"))
        );
    }

    #[test]
    fn a_once_fires_only_ahead_of_now() {
        let r = Rule::Once {
            at_ms: ms("2026-12-05T00:00:00Z"),
        };
        assert_eq!(
            r.next_after(ms("2026-12-04T00:00:00Z")),
            Some(ms("2026-12-05T00:00:00Z"))
        );
        assert_eq!(r.next_after(ms("2026-12-06T00:00:00Z")), None);
    }

    #[test]
    fn a_bad_rule_is_refused_with_why() {
        assert!(every(Unit::Day, "25:00", "UTC", None)
            .check()
            .unwrap_err()
            .contains("not a time of day"));
        assert!(every(Unit::Day, "09:00", "Mars/Olympus", None)
            .check()
            .unwrap_err()
            .contains("not a time zone"));
        assert!(every(Unit::Week, "09:00", "UTC", None)
            .check()
            .unwrap_err()
            .contains("names its day"));
        assert!(every(Unit::Day, "09:00", "UTC", Some(Day::Mon))
            .check()
            .is_err());
        assert!(every(Unit::Hour, "9:00", "UTC", None).check().is_err());
        assert!(every(Unit::Hour, ":05", "UTC", None).check().is_ok());
    }

    #[test]
    fn a_rule_reads_in_words() {
        assert_eq!(
            every(Unit::Weekday, "09:00", "Asia/Kolkata", None).describe(),
            "every weekday at 09:00 (Asia/Kolkata)"
        );
        assert_eq!(
            every(Unit::Week, "18:00", "UTC", Some(Day::Sun)).describe(),
            "every Sunday at 18:00 (UTC)"
        );
        assert_eq!(
            every(Unit::Hour, "05", "UTC", None).describe(),
            "every hour at :05 (UTC)"
        );
    }

    fn run(outcome: &str) -> ScheduleRun {
        ScheduleRun {
            id: String::new(),
            schedule_id: String::new(),
            due_ms: 0,
            fired_ms: 0,
            manual: false,
            session_id: None,
            work_item_id: None,
            outcome: outcome.into(),
            detail: None,
            ended_ms: None,
        }
    }

    #[test]
    fn failures_count_back_to_the_last_success() {
        let runs = [
            run(FAILED),
            run(SKIPPED),
            run(FAILED),
            run(SUCCEEDED),
            run(FAILED),
        ];
        assert_eq!(failures_in_a_row(&runs), 2);
        assert_eq!(failures_in_a_row(&[run(STARTED), run(FAILED)]), 1);
    }
}
