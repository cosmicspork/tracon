//! `/api/schedules`: one-off and repeating session starts kept on this node
//! (`crate::schedule`).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{ApiError, ApiResult, AppState};
use crate::schedule::{self, Rule, Start};
use crate::session::Phase;
use crate::store::now_ms;
use crate::store::schedule::ScheduleRow;

fn unprocessable(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such schedule")
}

/// A new schedule: what to start, and when.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSchedule {
    pub channel: String,
    /// Unset: the prompt's first line.
    #[serde(default)]
    pub name: Option<String>,
    pub start: Start,
    pub rule: Rule,
    /// `skip` (the default) or `start`, when the last run is still going.
    #[serde(default)]
    pub overlap: Option<String>,
    /// Pause after this many failed runs in a row. Unset: never.
    #[serde(default)]
    pub pause_after: Option<i64>,
    /// The node to keep it on. Unset or this node: here.
    #[serde(default)]
    pub node_id: Option<String>,
}

/// Changes to a schedule; what is left out stays as it is. `start` replaces
/// the start's fields it names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleChange {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub start: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub rule: Option<Rule>,
    #[serde(default)]
    pub overlap: Option<String>,
    /// `0` or `null` turns the pause off.
    #[serde(default, deserialize_with = "some_or_null")]
    pub pause_after: Option<Option<i64>>,
}

fn some_or_null<'de, D>(d: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

/// The name a schedule gets when none is given: the prompt's first line,
/// cut to 60 characters.
fn default_name(prompt: &str) -> String {
    let line = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim();
    if line.chars().count() <= 60 {
        line.to_string()
    } else {
        format!("{}…", line.chars().take(59).collect::<String>())
    }
}

/// What makes a schedule unable to run, said before it is kept.
fn check(s: &AppState, row: &ScheduleRow) -> ApiResult<()> {
    if row.name.trim().is_empty() {
        return Err(unprocessable("a schedule needs a name or a prompt"));
    }
    let start: Start = serde_json::from_value(row.start.clone())
        .map_err(|e| unprocessable(format!("start: {e}")))?;
    if start.prompt.trim().is_empty() {
        return Err(unprocessable("the prompt is empty"));
    }
    if start.repo_path.trim().is_empty() {
        return Err(unprocessable(
            "a schedule names the repository its runs start in (`repo_path`)",
        ));
    }
    if start.phase == Phase::Review {
        return Err(unprocessable(
            "a schedule starts plan or execute sessions; reviews are started by the node",
        ));
    }
    if start.budget_tokens.is_some_and(|b| b < 0) {
        return Err(unprocessable("the budget must not be negative"));
    }
    let rule: Rule = serde_json::from_value(row.rule.clone())
        .map_err(|e| unprocessable(format!("rule: {e}")))?;
    rule.check().map_err(unprocessable)?;
    schedule::check_overlap(&row.overlap).map_err(unprocessable)?;
    if row.pause_after.is_some_and(|n| n < 0) {
        return Err(unprocessable("pause_after must not be negative"));
    }
    s.manager.channel_usable(&row.channel)?;
    s.manager.check_runtime_choice(None, start.execute_on)?;
    Ok(())
}

/// When a schedule fires next from now, or why it never will.
fn next_due(row: &ScheduleRow) -> ApiResult<Option<i64>> {
    if row.paused_ms.is_some() {
        return Ok(None);
    }
    let rule: Rule = serde_json::from_value(row.rule.clone())
        .map_err(|e| unprocessable(format!("rule: {e}")))?;
    let now = now_ms();
    match rule {
        // A minute's grace, for a one-off set for "now".
        Rule::Once { at_ms } if at_ms <= now - 60_000 => Err(unprocessable(
            "that time has passed: give one ahead of now, or run the schedule by hand",
        )),
        Rule::Once { at_ms } => Ok(Some(at_ms.max(now))),
        rule => Ok(rule.next_after(now)),
    }
}

fn own(s: &AppState, id: &str) -> ApiResult<ScheduleRow> {
    let row = s.store().get_schedule(id)?.ok_or_else(not_found)?;
    if row.node_id != s.node_id {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the schedule is kept on another node; change it there",
        ));
    }
    Ok(row)
}

pub async fn list(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let rows = s.store().list_schedules()?;
    let schedules: Vec<Value> = rows.iter().map(|r| schedule::view(s.store(), r)).collect();
    Ok(Json(
        json!({ "node_id": s.node_id, "schedules": schedules }),
    ))
}

pub async fn get(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = s.store().get_schedule(&id)?.ok_or_else(not_found)?;
    Ok(Json(schedule::view(s.store(), &row)))
}

pub async fn create(
    State(s): State<AppState>,
    super::strict::StrictJson(body): super::strict::StrictJson<NewSchedule>,
) -> ApiResult<Response> {
    if let Some(node) = body.node_id.as_deref().filter(|n| *n != s.node_id) {
        return Err(unprocessable(format!(
            "a schedule is kept on the node that runs it, and this node cannot yet keep one \
             for node {node}: make it there"
        )));
    }
    let now = now_ms();
    let name = body
        .name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| default_name(&body.start.prompt));
    let mut row = ScheduleRow {
        id: uuid::Uuid::now_v7().to_string(),
        node_id: s.node_id.clone(),
        channel: body.channel.trim().to_string(),
        name,
        start: serde_json::to_value(&body.start).unwrap_or(Value::Null),
        rule: serde_json::to_value(&body.rule).unwrap_or(Value::Null),
        overlap: body.overlap.unwrap_or_else(|| "skip".into()),
        pause_after: body.pause_after.filter(|n| *n != 0),
        paused_ms: None,
        paused_reason: None,
        next_due_ms: None,
        created_ms: now,
        updated_ms: now,
    };
    check(&s, &row)?;
    row.next_due_ms = next_due(&row)?;
    s.store().insert_schedule(&row)?;
    Ok((StatusCode::CREATED, Json(schedule::view(s.store(), &row))).into_response())
}

pub async fn update(
    State(s): State<AppState>,
    Path(id): Path<String>,
    super::strict::StrictJson(change): super::strict::StrictJson<ScheduleChange>,
) -> ApiResult<Json<Value>> {
    let mut row = own(&s, &id)?;
    let mut moved = false;
    if let Some(name) = change.name {
        row.name = name.trim().to_string();
    }
    if let Some(channel) = change.channel {
        row.channel = channel.trim().to_string();
    }
    if let Some(fields) = change.start {
        let mut start = row.start.as_object().cloned().unwrap_or_default();
        for (key, value) in fields {
            if value.is_null() {
                start.remove(&key);
            } else {
                start.insert(key, value);
            }
        }
        // Read back through `Start`, so an unknown field is refused by name.
        let read: Start = serde_json::from_value(Value::Object(start))
            .map_err(|e| unprocessable(format!("start: {e}")))?;
        row.start = serde_json::to_value(read).unwrap_or(Value::Null);
    }
    if let Some(rule) = change.rule {
        row.rule = serde_json::to_value(rule).unwrap_or(Value::Null);
        moved = true;
    }
    if let Some(overlap) = change.overlap {
        row.overlap = overlap;
    }
    if let Some(after) = change.pause_after {
        row.pause_after = after.filter(|n| *n != 0);
    }
    check(&s, &row)?;
    if moved || (row.next_due_ms.is_none() && row.paused_ms.is_none()) {
        row.next_due_ms = next_due(&row)?;
    }
    s.store().update_schedule(&row)?;
    Ok(Json(schedule::view(s.store(), &row)))
}

pub async fn delete(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    own(&s, &id)?;
    s.store().delete_schedule(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Run it now: the rule is not moved, and a last run still going does not
/// hold it back. Answers with the run, `starting`; its session follows.
pub async fn run(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let row = own(&s, &id)?;
    let run = schedule::run_now(&s.manager, row)?;
    Ok((StatusCode::ACCEPTED, Json(json!(run))).into_response())
}

pub async fn pause(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let mut row = own(&s, &id)?;
    if row.paused_ms.is_none() {
        row.paused_ms = Some(now_ms());
        row.paused_reason = Some("paused by the operator".into());
        row.next_due_ms = None;
        s.store().update_schedule(&row)?;
    }
    Ok(Json(schedule::view(s.store(), &row)))
}

/// Carry on from now: a time missed while paused is not made up, and a
/// one-off whose time has passed fires at once.
pub async fn resume(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let mut row = own(&s, &id)?;
    row.paused_ms = None;
    row.paused_reason = None;
    let rule: Rule = serde_json::from_value(row.rule.clone())
        .map_err(|e| unprocessable(format!("rule: {e}")))?;
    row.next_due_ms = match rule {
        // A one-off fires once: one that already has is left to settle.
        Rule::Once { .. }
            if s.store()
                .schedule_runs(&id, 1000)?
                .iter()
                .any(|r| !r.manual) =>
        {
            None
        }
        Rule::Once { at_ms } => Some(at_ms),
        rule => rule.next_after(now_ms()),
    };
    s.store().update_schedule(&row)?;
    Ok(Json(schedule::view(s.store(), &row)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_defaults_to_the_prompts_first_line() {
        assert_eq!(default_name("\n  Check links\nthen more"), "Check links");
        let long = "x".repeat(80);
        assert_eq!(default_name(&long).chars().count(), 60);
    }
}
