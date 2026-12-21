//! Answering the node's own cards carried on `@mesh` (`crate::mesh_cards`):
//! here, on the node that raised them, whether the answer came from a browser
//! on this node or from a peer. Who may give it was checked before: an
//! allow, and anything that signs, is an admin action (`admin_answer_of`),
//! confirmed with this node's passkey, at home, or by the operator's
//! assertion a peer carried.

use serde_json::{json, Value};

use super::AppState;
use crate::mesh_cards::{
    DEVICE_SIGN_IN_TOOL, DEVICE_STEP_UP_TOOL, MESH_ADMIT_TOOL, OPTION_DECLINE_REMOVE,
    OPTION_DENY_ALL, UNLISTED_MEMBER_TOOL,
};
use crate::session::{OperatorAnswer, SessionError};
use crate::store::approvals::{
    ApprovalRow, Decision, FAILED, PENDING, REJECTED, RUNNING, SUCCEEDED,
};

/// Answer card `id` when it is one of this node's mesh cards: `None` for
/// any other card, which the caller answers as before.
pub(crate) async fn answer(
    s: &AppState,
    id: &str,
    answer: &OperatorAnswer,
) -> Option<Result<(), SessionError>> {
    let approval = s.store().get_approval(id).ok().flatten()?;
    if approval.node_id != s.node_id || !crate::mesh_cards::is_mesh_card(&approval.tool) {
        return None;
    }
    let rejected = |m: &str| Err(SessionError::Rejected(m.to_string()));
    if approval.state != PENDING {
        return Some(rejected("this card is no longer waiting"));
    }
    if approval.expires_ms <= crate::store::now_ms() {
        return Some(rejected("this card has expired"));
    }
    Some(match approval.tool.as_str() {
        UNLISTED_MEMBER_TOOL => unlisted_member(s, &approval, answer).await,
        MESH_ADMIT_TOOL => admit(s, &approval, answer).await,
        DEVICE_SIGN_IN_TOOL | DEVICE_STEP_UP_TOOL => device(s, &approval, answer).await,
        _ => rejected("this card cannot be answered here"),
    })
}

/// Decide `approval` with the answer before acting on it, so nothing that
/// acting sets off (a directory refresh that settles cards) can take it from
/// under the answer: [`RUNNING`] for an allow, else [`REJECTED`].
fn decide(
    s: &AppState,
    approval: &ApprovalRow,
    answer: &OperatorAnswer,
    state: &str,
) -> Result<ApprovalRow, SessionError> {
    let edited = answer.arguments.as_ref().map(|a| a.to_string());
    let decision = Decision {
        state,
        option_id: &answer.option_id,
        edited_arguments: edited.as_deref(),
        reason: answer.reason.as_deref(),
        note: answer.notes.as_deref(),
        bound_to: Some(&approval.arguments),
        ..Default::default()
    };
    if !s.store().decide_approval(&approval.id, &decision)? {
        return Err(SessionError::Rejected(
            "this card is no longer waiting".into(),
        ));
    }
    Ok(s.store()
        .get_approval(&approval.id)?
        .unwrap_or_else(|| approval.clone()))
}

/// Finish an allow decided [`RUNNING`]: [`SUCCEEDED`] with `result`, or
/// [`FAILED`] with why, said on the record and the queue.
async fn finish(
    s: &AppState,
    decided: &ApprovalRow,
    by: Option<&str>,
    outcome: Result<Value, String>,
) -> Result<(), SessionError> {
    s.manager.approval_answered(decided, RUNNING, by).await;
    let (state, result, why) = match &outcome {
        Ok(result) => (SUCCEEDED, Some(result.to_string()), None),
        Err(why) => (FAILED, None, Some(why.as_str())),
    };
    s.store()
        .finish_approval(&decided.id, state, result.as_deref(), why)?;
    if let Some(settled) = s.store().get_approval(&decided.id)? {
        s.manager.approval_decided(&settled, state).await;
    }
    outcome.map(|_| ()).map_err(SessionError::Rejected)
}

/// A hub member the node list leaves out (#1658): add it to the list, or
/// decline it (and remove it from the hub, where this node admitted it
/// there).
async fn unlisted_member(
    s: &AppState,
    approval: &ApprovalRow,
    answer: &OperatorAnswer,
) -> Result<(), SessionError> {
    let rejected = |m: String| Err(SessionError::Rejected(m));
    let args: Value = serde_json::from_str(&approval.arguments).unwrap_or_default();
    let id = args["node_id"].as_str().unwrap_or_default().to_string();
    let Some(mesh) = s.mesh.as_ref() else {
        return rejected("this node is not in a mesh".into());
    };
    // The card is for the member as the hub recorded it when it was raised:
    // one changed since is another card.
    let entry = crate::unlisted_members::entry(s.store(), &id);
    let current = entry.as_ref().is_some_and(|e| {
        crate::unlisted_members::Declined {
            node_id: e.node_id.to_ascii_lowercase(),
            x25519_pub: e.x25519_pub.to_ascii_lowercase(),
            admitted_ms: e.admitted_ms,
        } == crate::unlisted_members::Declined {
            node_id: id.to_ascii_lowercase(),
            x25519_pub: args["x25519_pub"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            admitted_ms: args["hub"]["admitted_ms"].as_i64().unwrap_or_default(),
        }
    });
    let Some(entry) = entry.filter(|_| current) else {
        let _ = s.store().withdraw_approval(
            &approval.id,
            "the hub no longer records the member as this card shows it",
        );
        s.manager.publish_queue().await;
        return rejected(
            "the hub no longer records this member as the card shows it; nothing was decided"
                .into(),
        );
    };
    match answer.option_id.as_str() {
        crate::adapter::types::OPTION_ALLOW_ONCE => {
            if !crate::mesh_cards::compared(answer.arguments.as_ref()) {
                return Err(SessionError::Unfit(vec![crate::mcp::schema::FieldError {
                    field: "compared".into(),
                    message: "compare this fingerprint with the one the node itself shows, then \
                              say so (compared: true)"
                        .into(),
                }]));
            }
            if let Some(why) = crate::unlisted_members::refuse_allow(&entry) {
                return rejected(why);
            }
            let decided = decide(s, approval, answer, RUNNING)?;
            let outcome = crate::node_list::add(&s.cfg, s.store(), &s.node_id, &entry.node_id)
                .map(|_| json!({ "listed": entry.node_id }));
            if outcome.is_ok() {
                mesh.send_mesh_settings();
                mesh.after_membership_record(crate::node_list::KEY);
                tracing::info!(member = %entry.node_id, "an unlisted member added to the node list from its card");
            }
            finish(s, &decided, answer.by.as_deref(), outcome).await
        }
        crate::adapter::types::OPTION_REJECT_ONCE | OPTION_DECLINE_REMOVE => {
            let remove = answer.option_id == OPTION_DECLINE_REMOVE;
            if remove && !entry.admitted_by.eq_ignore_ascii_case(&s.node_id) {
                return rejected(
                    "the hub lets only the node that admitted a member remove it, and this node \
                     did not; decline it instead"
                        .into(),
                );
            }
            if !crate::policy::bundle::holds_key() {
                return rejected(
                    "declining a member signs a record with the operator key, which this node \
                     does not hold"
                        .into(),
                );
            }
            let decided = decide(s, approval, answer, REJECTED)?;
            if let Err(why) = crate::unlisted_members::decline(s.store(), &entry) {
                tracing::warn!(member = %entry.node_id, %why, "a declined member's record was not signed");
                return rejected(format!(
                    "the card is closed, but the record was not signed: {why}"
                ));
            }
            mesh.send_mesh_settings();
            let discarded = crate::unlisted_members::discard_held_from(s.store(), &entry.node_id);
            tracing::info!(member = %entry.node_id, discarded, remove, "an unlisted member declined from its card");
            s.manager
                .approval_answered(&decided, REJECTED, answer.by.as_deref())
                .await;
            if remove {
                crate::mesh::enroll::remove_member(
                    mesh.identity(),
                    &mesh.hub_url(),
                    &entry.node_id,
                )
                .await
                .map_err(|e| {
                    SessionError::Rejected(format!("declined, but the hub did not remove it: {e}"))
                })?;
                let _ = mesh.refresh_members().await;
            }
            Ok(())
        }
        other => rejected(format!("{other} is not an answer this card takes")),
    }
}

/// A joining node answered one of this node's invitations (#1653): admit it
/// with exactly the invitation's channels, or reject it, which cancels the
/// invitation and discards the answer.
async fn admit(
    s: &AppState,
    approval: &ApprovalRow,
    answer: &OperatorAnswer,
) -> Result<(), SessionError> {
    let args: Value = serde_json::from_str(&approval.arguments).unwrap_or_default();
    let code = args["code"].as_str().unwrap_or_default().to_string();
    let Some(kept) = crate::invitations::get(s.store(), &code) else {
        return Err(SessionError::Rejected(
            "this node no longer keeps that invitation".into(),
        ));
    };
    // The card is for the answer it shows: one taken since is another.
    let answered_by = kept.received.as_ref().map(|r| r.node_id.as_str());
    if answered_by != args["node_id"].as_str() {
        return Err(SessionError::Rejected(
            "the invitation's answer is not the one this card shows; nothing was decided".into(),
        ));
    }
    match answer.option_id.as_str() {
        crate::adapter::types::OPTION_ALLOW_ONCE => {
            if !crate::mesh_cards::compared(answer.arguments.as_ref()) {
                return Err(SessionError::Unfit(vec![crate::mcp::schema::FieldError {
                    field: "compared".into(),
                    message: "compare these fingerprints with what the joining node printed, \
                              then say they match (compared: true)"
                        .into(),
                }]));
            }
            let decided = decide(s, approval, answer, RUNNING)?;
            let outcome = super::admin::admit_kept(s, &code)
                .await
                .map_err(|e| e.message().to_string());
            finish(s, &decided, answer.by.as_deref(), outcome).await
        }
        crate::adapter::types::OPTION_REJECT_ONCE => {
            let decided = decide(s, approval, answer, REJECTED)?;
            if let Err(e) = super::admin::cancel_kept(
                s,
                &code,
                crate::invitations::REJECTED,
                "rejected from its card",
            )
            .await
            {
                tracing::warn!(%code, error = %e.message(), "a rejected invitation was not cancelled on the hub");
                crate::invitations::settle(
                    s.store(),
                    &code,
                    crate::invitations::REJECTED,
                    "rejected from its card",
                    crate::store::now_ms(),
                );
            }
            s.manager
                .approval_answered(&decided, REJECTED, answer.by.as_deref())
                .await;
            Ok(())
        }
        other => Err(SessionError::Rejected(format!(
            "{other} is not an answer this card takes"
        ))),
    }
}

/// A window waiting on a device approval (#1657): approve one request with
/// the code its window shows, deny one, or deny every open sign-in. The card
/// itself is never decided here: it stands for the requests, and follows
/// them (`crate::device_cards::sync`) once one is decided.
///
/// Approving was confirmed before this ran, as an admin action no device
/// approval may confirm (`NOT_DELEGABLE`): this node's passkey bound to the
/// answer, or the operator's assertion for exactly this answer, typed code
/// included, that a peer carried. Then the code is checked exactly as the
/// approve page checks it, a wrong one counting toward the request's tries.
async fn device(
    s: &AppState,
    approval: &ApprovalRow,
    answer: &OperatorAnswer,
) -> Result<(), SessionError> {
    let rejected = |m: String| Err(SessionError::Rejected(m));
    let args: Value = serde_json::from_str(&approval.arguments).unwrap_or_default();
    let by = answer.by.clone().unwrap_or_else(|| "operator".into());
    let now = crate::store::now_ms();
    let outcome = match answer.option_id.as_str() {
        OPTION_DENY_ALL if approval.tool == DEVICE_SIGN_IN_TOOL => {
            let mut denied = 0;
            for entry in args["requests"].as_array().into_iter().flatten() {
                let Some(id) = entry["id"].as_str() else {
                    continue;
                };
                if s.store().device_approval_decide(id, false, &by, now)? {
                    denied += 1;
                }
            }
            tracing::info!(denied, by = %by, "device sign-ins denied from their card");
            Ok(())
        }
        crate::adapter::types::OPTION_ALLOW_ONCE | crate::adapter::types::OPTION_REJECT_ONCE => {
            let allow = answer.option_id == crate::adapter::types::OPTION_ALLOW_ONCE;
            let id = requested(approval, &args, answer);
            match id {
                None => rejected("say which request this answers (request_id)".into()),
                Some(id) => decide_request(s, &id, allow, answer, &by).await,
            }
        }
        other => rejected(format!("{other} is not an answer this card takes")),
    };
    super::device::sync_cards(s).await;
    outcome
}

/// The request an answer is for: the one its arguments name, where the card
/// lists it, or a step-up card's own.
fn requested(approval: &ApprovalRow, args: &Value, answer: &OperatorAnswer) -> Option<String> {
    let named = answer
        .arguments
        .as_ref()
        .and_then(|a| a["request_id"].as_str())
        .map(str::to_string);
    match (approval.tool.as_str(), named) {
        (_, Some(id)) => crate::device_cards::lists(args, &id).then_some(id),
        (DEVICE_STEP_UP_TOOL, None) => args["request_id"].as_str().map(str::to_string),
        _ => None,
    }
}

async fn decide_request(
    s: &AppState,
    id: &str,
    allow: bool,
    answer: &OperatorAnswer,
    by: &str,
) -> Result<(), SessionError> {
    let rejected = |m: String| Err(SessionError::Rejected(m));
    let now = crate::store::now_ms();
    let Some(row) = s.store().device_approval_get(id)? else {
        return rejected("no request by that ID; it was collected or never made".into());
    };
    if !row.open(now) {
        return rejected(format!(
            "this request is {} and can no longer be decided",
            row.shown_status(now)
        ));
    }
    if allow {
        let typed = answer
            .arguments
            .as_ref()
            .and_then(|a| a["user_code"].as_str())
            .unwrap_or_default();
        if typed.trim().is_empty() {
            return Err(SessionError::Unfit(vec![crate::mcp::schema::FieldError {
                field: "user_code".into(),
                message: "type the code the asking window shows".into(),
            }]));
        }
        if let Err(why) = super::device::check_code(s, &row, typed) {
            return rejected(why);
        }
    }
    if !s.store().device_approval_decide(&row.id, allow, by, now)? {
        return rejected("this request was decided or expired first".into());
    }
    tracing::info!(
        approval = %row.id,
        kind = %row.kind,
        by = %by,
        approved = allow,
        "device approval decided from its card"
    );
    Ok(())
}
