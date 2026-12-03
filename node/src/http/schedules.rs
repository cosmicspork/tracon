//! `/api/schedules`: one-off and repeating session starts kept on this node
//! (`crate::schedule`).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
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
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NewSchedule {
    pub channel: String,
    /// Unset: the prompt's first line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub start: Start,
    pub rule: Rule,
    /// `skip` (the default) or `start`, when the last run is still going.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<String>,
    /// Pause after this many failed runs in a row. Unset: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_after: Option<i64>,
    /// Its runs keep their sandbox while they wait on the operator. Unset:
    /// they give it back after `[session] unattended_idle_secs`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_sandbox: bool,
    /// The node to keep it on and run it. Unset or this node: here; a peer
    /// on the schedule's channel: made there, by a forwarded command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

/// Changes to a schedule; what is left out stays as it is. `start` replaces
/// the start's fields it names.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<serde_json::Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<String>,
    /// `0` or `null` turns the pause off.
    #[serde(
        default,
        deserialize_with = "some_or_null",
        skip_serializing_if = "Option::is_none"
    )]
    pub pause_after: Option<Option<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_sandbox: Option<bool>,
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

/// Whether `sender`, a peer, and this node are both members of `channel`.
fn member(s: &AppState, sender: Option<&str>, channel: &str) -> ApiResult<()> {
    let Some(sender) = sender else { return Ok(()) };
    let members = s.store().nodes_in_channel(channel)?;
    if members.iter().any(|m| m == sender) && members.contains(&s.node_id) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "sender and this node must both belong to the schedule's channel",
        ))
    }
}

/// What is asked of a schedule, here or on the node that keeps it.
pub enum Act {
    Create(NewSchedule),
    Update(String, ScheduleChange),
    Delete(String),
    Run(String),
    Pause(String),
    Resume(String),
}

impl Act {
    fn action(&self) -> &'static str {
        match self {
            Self::Create(_) => "create",
            Self::Update(..) => "update",
            Self::Delete(_) => "delete",
            Self::Run(_) => "run",
            Self::Pause(_) => "pause",
            Self::Resume(_) => "resume",
        }
    }

    fn id(&self) -> Option<&str> {
        match self {
            Self::Create(_) => None,
            Self::Update(id, _)
            | Self::Delete(id)
            | Self::Run(id)
            | Self::Pause(id)
            | Self::Resume(id) => Some(id),
        }
    }

    /// The command that asks the node keeping it.
    fn command(&self) -> proto::frame::Command {
        let body = match self {
            Self::Create(new) => {
                let mut v = serde_json::to_value(new).unwrap_or(Value::Null);
                if let Some(o) = v.as_object_mut() {
                    o.remove("node_id");
                }
                v
            }
            Self::Update(_, change) => serde_json::to_value(change).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        proto::frame::Command::Schedule {
            action: self.action().into(),
            schedule_id: self.id().map(str::to_string),
            body,
        }
    }

    /// The command a peer sent, read back.
    pub fn of(action: &str, id: Option<String>, body: Value) -> ApiResult<Self> {
        let id = || {
            id.clone()
                .ok_or_else(|| unprocessable("the command names no schedule"))
        };
        Ok(match action {
            "create" => Self::Create(
                serde_json::from_value(body).map_err(|e| unprocessable(e.to_string()))?,
            ),
            "update" => Self::Update(
                id()?,
                serde_json::from_value(body).map_err(|e| unprocessable(e.to_string()))?,
            ),
            "delete" => Self::Delete(id()?),
            "run" => Self::Run(id()?),
            "pause" => Self::Pause(id()?),
            "resume" => Self::Resume(id()?),
            other => return Err(unprocessable(format!("no schedule action {other}"))),
        })
    }
}

/// Do `act` on a schedule this node keeps, for its operator (`sender`
/// `None`) or for a peer on the schedule's channel. Answers the status and
/// the schedule as it now stands (the run, for a run).
pub fn act_here(s: &AppState, act: Act, sender: Option<&str>) -> ApiResult<(StatusCode, Value)> {
    let own = |id: &str| -> ApiResult<ScheduleRow> {
        let row = s.store().get_schedule(id)?.ok_or_else(not_found)?;
        if row.node_id != s.node_id {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "the schedule is kept on another node; change it there",
            ));
        }
        member(s, sender, &row.channel)?;
        Ok(row)
    };
    let answer = match act {
        Act::Create(body) => {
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
                keep_sandbox: body.keep_sandbox,
                created_ms: now,
                updated_ms: now,
            };
            member(s, sender, &row.channel)?;
            check(s, &row)?;
            row.next_due_ms = next_due(&row)?;
            s.store().insert_schedule(&row)?;
            (StatusCode::CREATED, schedule::view(s.store(), &row))
        }
        Act::Update(id, change) => {
            let mut row = own(&id)?;
            let mut moved = false;
            if let Some(name) = change.name {
                row.name = name.trim().to_string();
            }
            if let Some(channel) = change.channel {
                row.channel = channel.trim().to_string();
                member(s, sender, &row.channel)?;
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
                // Read back through `Start`, so an unknown field is refused
                // by name.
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
            if let Some(keep) = change.keep_sandbox {
                row.keep_sandbox = keep;
            }
            check(s, &row)?;
            if moved || (row.next_due_ms.is_none() && row.paused_ms.is_none()) {
                row.next_due_ms = next_due(&row)?;
            }
            s.store().update_schedule(&row)?;
            (StatusCode::OK, schedule::view(s.store(), &row))
        }
        Act::Delete(id) => {
            own(&id)?;
            s.store().delete_schedule(&id)?;
            (StatusCode::NO_CONTENT, Value::Null)
        }
        // Run it now: the rule is not moved, and a last run still going
        // does not hold it back. Answers with the run, `starting`; its
        // session follows.
        Act::Run(id) => {
            let row = own(&id)?;
            let run = schedule::run_now(&s.manager, row)?;
            (StatusCode::ACCEPTED, json!(run))
        }
        Act::Pause(id) => {
            let mut row = own(&id)?;
            if row.paused_ms.is_none() {
                row.paused_ms = Some(now_ms());
                row.paused_reason = Some("paused by the operator".into());
                row.next_due_ms = None;
                s.store().update_schedule(&row)?;
            }
            (StatusCode::OK, schedule::view(s.store(), &row))
        }
        // Carry on from now: a time missed while paused is not made up, and
        // a one-off whose time has passed fires at once.
        Act::Resume(id) => {
            let mut row = own(&id)?;
            row.paused_ms = None;
            row.paused_reason = None;
            let rule: Rule = serde_json::from_value(row.rule.clone())
                .map_err(|e| unprocessable(format!("rule: {e}")))?;
            row.next_due_ms = match rule {
                // A one-off fires once: one that already has is left to
                // settle.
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
            (StatusCode::OK, schedule::view(s.store(), &row))
        }
    };
    schedule::announce(&s.manager);
    Ok(answer)
}

/// A schedule command from a peer (`Command::Schedule`).
pub fn forwarded(
    s: &AppState,
    sender: &str,
    action: &str,
    schedule_id: Option<String>,
    body: Value,
) -> ApiResult<Value> {
    let act = Act::of(action, schedule_id, body)?;
    act_here(s, act, Some(sender)).map(|(_, v)| v)
}

/// The node that keeps schedule `id`: this one, or the peer that last
/// reported it.
fn keeper(s: &AppState, id: &str) -> ApiResult<String> {
    if let Some(row) = s.store().get_schedule(id)? {
        return Ok(row.node_id);
    }
    for peer in s.store().peer_schedules(&s.node_id)? {
        if peer.schedules.iter().any(|v| v["id"] == id) {
            return Ok(peer.node_id);
        }
    }
    Err(not_found())
}

fn node_name(s: &AppState, node: &str) -> String {
    s.store()
        .get_node(node)
        .ok()
        .flatten()
        .map(|n| n.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| crate::names::node(node, None))
}

/// Do `act` where the schedule is kept: here, or on the peer that keeps it,
/// which decides it under its own checks. A peer that is unreachable is not
/// asked: its schedules are shown as it last reported them until it is back.
async fn act(s: &AppState, act: Act, node: Option<String>) -> ApiResult<Response> {
    let node = match (node, act.id()) {
        (Some(node), _) => node,
        (None, Some(id)) => keeper(s, id)?,
        (None, None) => s.node_id.clone(),
    };
    if node == s.node_id {
        let (status, body) = act_here(s, act, None)?;
        return Ok(if status == StatusCode::NO_CONTENT {
            status.into_response()
        } else {
            (status, Json(body)).into_response()
        });
    }
    let name = node_name(s, &node);
    let Some(mesh) = s.mesh.as_ref() else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!("{name} keeps this schedule, and this node is not on a mesh to reach it"),
        ));
    };
    if !mesh.peer_reachable(&node) {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "{name} is unreachable: its schedules are shown as it last reported them, and \
                 can be changed once it is back"
            ),
        ));
    }
    let timeout = std::time::Duration::from_secs(s.cfg.mesh.command_timeout_secs.max(1));
    let status = match act {
        Act::Create(_) => StatusCode::CREATED,
        Act::Delete(_) => StatusCode::NO_CONTENT,
        Act::Run(_) => StatusCode::ACCEPTED,
        _ => StatusCode::OK,
    };
    match mesh.command(&node, act.command(), timeout).await {
        Ok(body) if status == StatusCode::NO_CONTENT => {
            let _ = body;
            Ok(status.into_response())
        }
        Ok(body) => Ok((status, Json(body)).into_response()),
        Err(crate::mesh::forward::CommandError::Timeout) => Err(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            format!(
                "{name} did not answer in time, so it may or may not have done it: look at its \
                 schedules once it reports them again"
            ),
        )),
        Err(crate::mesh::forward::CommandError::Refused(why)) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("{name}: {why}"),
        )),
        Err(e) => Err(ApiError::new(StatusCode::BAD_GATEWAY, e.to_string())),
    }
}

/// A peer's schedule as it last reported it, with when and whether its
/// node can be asked to change it now.
fn reported(s: &AppState, peer: &crate::store::schedule::PeerSchedules, v: &Value) -> Value {
    let reachable = s
        .mesh
        .as_ref()
        .is_some_and(|mesh| mesh.peer_reachable(&peer.node_id));
    let mut v = v.clone();
    v["here"] = json!(false);
    v["reported_ms"] = json!(peer.reported_ms);
    v["node_name"] = json!(node_name(s, &peer.node_id));
    v["unreachable"] = if reachable {
        Value::Null
    } else {
        json!(format!(
            "{} is unreachable: shown as it last reported, and can be changed once it is back",
            node_name(s, &peer.node_id)
        ))
    };
    v
}

/// This node's schedules and each peer's as last reported, by node.
pub async fn list(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let mut schedules: Vec<Value> = s
        .store()
        .list_schedules()?
        .iter()
        .filter(|r| r.node_id == s.node_id)
        .map(|r| {
            let mut v = schedule::view(s.store(), r);
            v["here"] = json!(true);
            v["node_name"] = json!(s.cfg.node_name);
            v
        })
        .collect();
    for peer in s.store().peer_schedules(&s.node_id)? {
        for v in &peer.schedules {
            schedules.push(reported(&s, &peer, v));
        }
    }
    Ok(Json(
        json!({ "node_id": s.node_id, "schedules": schedules }),
    ))
}

pub async fn get(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if let Some(row) = s.store().get_schedule(&id)? {
        let mut v = schedule::view(s.store(), &row);
        v["here"] = json!(true);
        return Ok(Json(v));
    }
    for peer in s.store().peer_schedules(&s.node_id)? {
        if let Some(v) = peer.schedules.iter().find(|v| v["id"] == id.as_str()) {
            return Ok(Json(reported(&s, &peer, v)));
        }
    }
    Err(not_found())
}

pub async fn create(
    State(s): State<AppState>,
    super::strict::StrictJson(body): super::strict::StrictJson<NewSchedule>,
) -> ApiResult<Response> {
    let node = body
        .node_id
        .clone()
        .filter(|n| !n.is_empty() && *n != "self");
    act(&s, Act::Create(body), node).await
}

pub async fn update(
    State(s): State<AppState>,
    Path(id): Path<String>,
    super::strict::StrictJson(change): super::strict::StrictJson<ScheduleChange>,
) -> ApiResult<Response> {
    act(&s, Act::Update(id, change), None).await
}

pub async fn delete(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    act(&s, Act::Delete(id), None).await
}

pub async fn run(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    act(&s, Act::Run(id), None).await
}

pub async fn pause(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    act(&s, Act::Pause(id), None).await
}

pub async fn resume(State(s): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    act(&s, Act::Resume(id), None).await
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
