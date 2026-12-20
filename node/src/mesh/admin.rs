//! Administering a node from a peer (#1299).
//!
//! A node takes admin commands (reading and editing its `node.toml`, signing
//! its providers in and out, starting a reviewer on its models, allowing one
//! of its admin cards, running one of its admin routes) from any member of
//! the mesh its signed node list names, by one rule: every admin command but
//! a read carries an [`OperatorAssertion`] signed by the operator key, with
//! purpose `admin`, naming this node and exactly the command it is about to
//! run ([`op_hash`]). This node checks it against the operator key it pins
//! and spends its nonce, so it runs once, within two minutes, and never for
//! another operation or another node ([`admit`]). Which node sent it says
//! nothing more: no node's own key vouches for the operator.

use proto::frame::{Command, MESH_CHANNEL};
use proto::operator_assertion::{OperatorAssertion, Purpose, SKEW_MS};
use serde_json::{json, Value};

use super::forward::DEADLINE_SKEW_MS;
use crate::config::Config;
use crate::store::Store;

/// The operation a command is, as a statement binds it: the command as it
/// serializes, with its statement and frame deadline left out.
pub fn op_hash(target: &str, command: &Command) -> String {
    proto::admin::op_hash(
        target,
        &serde_json::to_value(command).unwrap_or(Value::Null),
    )
}

/// The operation a `ConfigPatch` of `ops` against `expected_hash` is, before
/// it has a statement to carry: what the sender's operator confirms.
pub fn config_patch_op_hash(target: &str, expected_hash: &str, ops: &[Value]) -> String {
    proto::admin::op_hash(
        target,
        &json!({ "op": "config_patch", "expected_hash": expected_hash, "ops": ops }),
    )
}

/// Whether `command` is an admin command, which needs the operator's word.
pub fn is_admin_command(command: &Command) -> bool {
    matches!(
        command,
        Command::ProviderConnect { .. }
            | Command::ProviderCode { .. }
            | Command::ProviderDisconnect { .. }
            | Command::ConfigRead
            | Command::ConfigPatch { .. }
            | Command::StartReviewer { .. }
            | Command::AdminRequest { .. }
    )
}

fn statement_of(command: &Command) -> Option<&OperatorAssertion> {
    match command {
        Command::ProviderConnect { statement, .. }
        | Command::ProviderCode { statement, .. }
        | Command::ProviderDisconnect { statement, .. }
        | Command::StartReviewer { statement, .. } => statement.as_ref(),
        Command::ConfigPatch { statement, .. } => Some(statement),
        Command::AdminRequest { statement, .. } => statement.as_deref(),
        _ => None,
    }
}

/// A node id as a message names it.
pub fn short(node_id: &str) -> &str {
    &node_id[..node_id.len().min(16)]
}

/// Who an admitted admin command is from, for the audit log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub issuer: String,
    /// Which operator session confirmed it: the node it was confirmed on
    /// and that node's session (`<node>-<session>`), or home's.
    pub session: String,
    /// What it is: the command's op.
    pub summary: String,
}

impl Admitted {
    /// The actor an edit made on this statement's strength is audited as.
    pub fn actor(&self) -> String {
        format!("peer {} for {}", short(&self.issuer), self.session)
    }
}

/// Whether `sender` may run the admin command `command` here now. A read
/// needs only that the sender is a listed member of the mesh; everything
/// else also needs the operator's assertion it carries to hold for exactly
/// this command on this node, which is then spent. The one exception is the
/// code that finishes a sign-in: one the sender started with a confirmed
/// connect, still waiting and young enough (`login_confirmed(name)`, from
/// `Providers::confirmed_login`), rides on that connect's statement; a code
/// for any other sign-in needs its own. `Ok(None)` for a command that is not
/// an admin command, a read, or such a code.
pub fn admit(
    store: &Store,
    cfg: &Config,
    self_id: &str,
    sender: &str,
    command: &Command,
    now: i64,
    login_confirmed: &dyn Fn(&str) -> bool,
) -> Result<Option<Admitted>, String> {
    if !is_admin_command(command) {
        return Ok(None);
    }
    admin_member(store, cfg, self_id, sender)?;
    if matches!(command, Command::ConfigRead) {
        return Ok(None);
    }
    // A read needs no word from the operator, as `ConfigRead` needs none:
    // it runs for no one, and a route kept for an administrator refuses it.
    // One that carries the operator's word runs for the operator.
    // As does a write that grants nothing (`peer_routes::UNWORDED`).
    if let Command::AdminRequest {
        method,
        path,
        body,
        statement: None,
    } = command
    {
        let null = serde_json::Value::Null;
        let unworded = || {
            crate::http::peer_routes::describe(method, path, body.as_ref().unwrap_or(&null))
                .is_ok_and(|line| line.is_none())
        };
        if method == "GET" || unworded() {
            return Ok(None);
        }
    }
    if let Command::ConfigPatch { not_after_ms, .. } = command {
        if now > not_after_ms.saturating_add(DEADLINE_SKEW_MS) {
            return Err("this edit expired before it arrived; it was not run".into());
        }
    }
    if let Command::ProviderCode {
        name,
        statement: None,
        ..
    } = command
    {
        if login_confirmed(name) {
            return Ok(None);
        }
    }
    let Some(statement) = statement_of(command) else {
        return Err(NO_STATEMENT.into());
    };
    check(store, self_id, sender, command, statement, now).map(Some)
}

const NO_STATEMENT: &str = "an admin command from a peer must carry the operator's word for it, \
     signed by the operator key; the sender sent none (it may run an older build)";

/// Whether `sender` may give the answer `command` here, which this node
/// counts as an admin action (`http::api::admin_answer`): a listed member of
/// the mesh, carrying the operator's assertion for exactly this answer (card, option and any edited arguments) on this
/// node, which is then spent. Channel membership is the caller's check, as
/// for any answer.
pub fn admit_answer(
    store: &Store,
    cfg: &Config,
    self_id: &str,
    sender: &str,
    command: &Command,
    now: i64,
) -> Result<Admitted, String> {
    admin_member(store, cfg, self_id, sender)?;
    let Command::Answer {
        statement: Some(statement),
        ..
    } = command
    else {
        return Err(NO_STATEMENT.into());
    };
    check(store, self_id, sender, command, statement, now)
}

/// Whether `sender` is a member of the mesh by this node's own record of
/// the hub, and named by the node list the operator key signed.
fn admin_member(store: &Store, _cfg: &Config, _self_id: &str, sender: &str) -> Result<(), String> {
    let member = store
        .nodes_in_channel(MESH_CHANNEL)
        .is_ok_and(|members| members.iter().any(|m| m == sender));
    if !member || !crate::node_list::admits(store, sender) {
        return Err(format!(
            "{} is not a member of the mesh by this node's record",
            short(sender)
        ));
    }
    Ok(())
}

fn check(
    store: &Store,
    self_id: &str,
    sender: &str,
    command: &Command,
    statement: &OperatorAssertion,
    now: i64,
) -> Result<Admitted, String> {
    let refused = |why: &str| Err(format!("the operator's word for this is refused: {why}"));
    let Some(key) = crate::repo_records::pinned() else {
        return refused("this node pins no operator key, so nothing can vouch for the operator");
    };
    if let Err(why) = statement.check(
        &key,
        self_id,
        Purpose::Admin,
        Some(&op_hash(self_id, command)),
        now,
    ) {
        return refused(&why.to_string());
    }
    let fresh = store
        .operator_assertion_spend(
            &statement.nonce,
            statement.not_after_ms.saturating_add(SKEW_MS),
            now,
        )
        .map_err(|e| e.to_string())?;
    if !fresh {
        return refused("it was already used; confirm the action again");
    }
    Ok(Admitted {
        issuer: sender.to_string(),
        session: without_hidden(&statement.home_session)
            .chars()
            .take(40)
            .collect(),
        summary: serde_json::to_value(command)
            .ok()
            .and_then(|v| v["op"].as_str().map(str::to_string))
            .unwrap_or_default(),
    })
}

/// `text` without control, format or separator characters: how a name a
/// peer chose for itself is recorded and shown.
pub(crate) fn without_hidden(text: &str) -> String {
    text.chars()
        .filter(|&c| !crate::http::passkey::hidden(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::bundle;
    use proto::keys::Identity;
    use serde_json::json;

    fn ids() -> (Identity, Identity, Identity) {
        (
            Identity::from_seed(&[61u8; 32]),
            Identity::from_seed(&[62u8; 32]),
            Identity::from_seed(&[63u8; 32]),
        )
    }

    /// A node `b` whose mesh is `a`, `b` and `c`, pinning an operator key
    /// this test holds (key files live in the state directory; nextest runs
    /// each test in a process of its own).
    fn setup() -> (Store, Config, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("TRACON_STATE_DIR", dir.path());
        let (signing, _) = bundle::generate_key();
        bundle::write_key(&signing).unwrap();
        let store = Store::open_in_memory().unwrap();
        let (a, b, c) = ids();
        for id in [&a, &b, &c] {
            store
                .node_channels_set(&id.node_id(), &[MESH_CHANNEL.into()])
                .unwrap();
        }
        let cfg = Config {
            node_name: "beta".into(),
            ..Default::default()
        };
        (store, cfg, dir)
    }

    fn disconnect(statement: Option<OperatorAssertion>) -> Command {
        Command::ProviderDisconnect {
            name: "anthropic".into(),
            sign_in: None,
            confirm: false,
            statement,
        }
    }

    /// The operator's word for `command` on `target`, issued at `at`.
    fn signed(target: &str, command: &Command, at: i64) -> OperatorAssertion {
        signed_for(target, &op_hash(target, command), at)
    }

    fn signed_for(target: &str, op: &str, at: i64) -> OperatorAssertion {
        let mut a = OperatorAssertion {
            purpose: Purpose::Admin,
            target: target.into(),
            nonce: format!("{:032x}", rand::random::<u128>()),
            issued_ms: at,
            not_after_ms: at + proto::operator_assertion::MAX_TTL_MS,
            op_hash: Some(op.into()),
            home_session: "alpha-local".into(),
            sig_hex: String::new(),
        };
        a.sig_hex = bundle::sign_as_operator(&a.message()).unwrap();
        a
    }

    #[test]
    fn a_member_with_the_operators_word_for_this_very_command_is_admitted() {
        let (a, b, c) = ids();
        let (store, cfg, _dir) = setup();
        let bi = b.node_id();
        let now = 1_000_000;
        let bare = disconnect(None);
        let none = |_: &str| false;

        // Not an admin command: nothing to decide here.
        let kill = Command::Kill {
            session_id: "s".into(),
        };
        assert_eq!(
            admit(&store, &cfg, &bi, &c.node_id(), &kill, now, &none),
            Ok(None)
        );
        // Any member may read with no assertion, and must carry one for
        // anything else.
        assert_eq!(
            admit(
                &store,
                &cfg,
                &bi,
                &c.node_id(),
                &Command::ConfigRead,
                now,
                &none
            ),
            Ok(None)
        );
        let e = admit(&store, &cfg, &bi, &a.node_id(), &bare, now, &none).unwrap_err();
        assert!(e.contains("operator's word"), "{e}");

        // The operator's word for exactly this: admitted once, from
        // whichever member sends it.
        let s = signed(&bi, &bare, now);
        let admitted = admit(
            &store,
            &cfg,
            &bi,
            &c.node_id(),
            &disconnect(Some(s.clone())),
            now,
            &none,
        )
        .unwrap()
        .unwrap();
        assert_eq!(admitted.issuer, c.node_id());
        assert_eq!(admitted.session, "alpha-local");
        let e = admit(
            &store,
            &cfg,
            &bi,
            &a.node_id(),
            &disconnect(Some(s)),
            now,
            &none,
        )
        .unwrap_err();
        assert!(e.contains("already used"), "{e}");

        // For another operation, another node, stale, or from the future:
        // refused.
        let other_op = Command::ProviderDisconnect {
            name: "openai".into(),
            sign_in: None,
            confirm: false,
            statement: None,
        };
        let cases: Vec<(&str, OperatorAssertion)> = vec![
            (
                "another request",
                signed_for(&bi, &op_hash(&bi, &other_op), now),
            ),
            ("another node", signed(&c.node_id(), &bare, now)),
            (
                "expired",
                signed(
                    &bi,
                    &bare,
                    now - proto::operator_assertion::MAX_TTL_MS - SKEW_MS - 1,
                ),
            ),
            ("future", signed(&bi, &bare, now + SKEW_MS + 1)),
        ];
        for (words, s) in cases {
            let e = admit(
                &store,
                &cfg,
                &bi,
                &a.node_id(),
                &disconnect(Some(s)),
                now,
                &none,
            )
            .unwrap_err();
            assert!(e.contains(words), "{words}: {e}");
        }
        // Changed after it was signed, or signed by another key: refused.
        let mut long = signed(&bi, &bare, now);
        long.not_after_ms += 1;
        let e = admit(
            &store,
            &cfg,
            &bi,
            &a.node_id(),
            &disconnect(Some(long)),
            now,
            &none,
        )
        .unwrap_err();
        assert!(e.contains("did not sign"), "{e}");

        // A removed member is not admitted, even with the operator's word.
        store.node_channels_set(&a.node_id(), &[]).unwrap();
        let s = signed(&bi, &bare, now);
        let e = admit(
            &store,
            &cfg,
            &bi,
            &a.node_id(),
            &disconnect(Some(s)),
            now,
            &none,
        )
        .unwrap_err();
        assert!(e.contains("not a member of the mesh"), "{e}");
        let e = admit(
            &store,
            &cfg,
            &bi,
            &a.node_id(),
            &Command::ConfigRead,
            now,
            &none,
        )
        .unwrap_err();
        assert!(e.contains("not a member of the mesh"), "{e}");
    }

    /// The code that finishes a sign-in the sender started with a confirmed
    /// connect needs no assertion of its own; a code for any other sign-in
    /// does.
    #[test]
    fn a_code_rides_only_on_its_own_confirmed_sign_in() {
        let (a, b, _) = ids();
        let (store, cfg, _dir) = setup();
        let bi = b.node_id();
        let code = |name: &str| Command::ProviderCode {
            name: name.into(),
            code: "c".into(),
            statement: None,
        };
        let confirmed = |name: &str| name == "anthropic";
        assert_eq!(
            admit(
                &store,
                &cfg,
                &bi,
                &a.node_id(),
                &code("anthropic"),
                1,
                &confirmed
            ),
            Ok(None)
        );
        let e = admit(
            &store,
            &cfg,
            &bi,
            &a.node_id(),
            &code("openai"),
            1,
            &confirmed,
        )
        .unwrap_err();
        assert!(e.contains("operator's word"), "{e}");
    }

    #[test]
    fn a_config_patch_is_confirmed_before_it_carries_its_assertion() {
        let (_, b, _) = ids();
        let _dir = setup().2;
        let ops = vec![json!({ "op": "set", "key": "review.max_files", "value": 4 })];
        let before = config_patch_op_hash(&b.node_id(), "h", &ops);
        let command = Command::ConfigPatch {
            expected_hash: "h".into(),
            ops,
            statement: signed_for(&b.node_id(), &before, 1),
            not_after_ms: 99,
        };
        assert_eq!(op_hash(&b.node_id(), &command), before);
    }

    /// Starting a reviewer spends the owner's models, so it is an admin
    /// command: refused without the operator's word for exactly that start.
    #[test]
    fn a_reviewer_start_is_an_admin_command_that_needs_the_operators_word() {
        let (a, b, _) = ids();
        let (store, cfg, _dir) = setup();
        let bi = b.node_id();
        let none = |_: &str| false;
        let start = |statement| Command::StartReviewer {
            review_id: "rv1".into(),
            revision_id: Some("rev-1".into()),
            statement,
        };
        assert!(is_admin_command(&start(None)));
        let e = admit(&store, &cfg, &bi, &a.node_id(), &start(None), 1, &none).unwrap_err();
        assert!(e.contains("operator's word"), "{e}");
        let s = signed(&bi, &start(None), 1);
        let admitted = admit(&store, &cfg, &bi, &a.node_id(), &start(Some(s)), 1, &none)
            .unwrap()
            .unwrap();
        assert_eq!(admitted.issuer, a.node_id());
    }
}
