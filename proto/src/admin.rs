//! Admin operations: what an operator confirmed for one node, carried from
//! another (#1299).
//!
//! An admin action on a peer (its configuration, a provider sign-in on it,
//! one of its admin cards or routes) is confirmed where the operator is, for
//! exactly that operation on exactly that peer, and carried as an
//! [`crate::operator_assertion::OperatorAssertion`] signed by the operator
//! key with purpose `admin`, naming the peer and [`op_hash`] of the command.
//! The peer checks it against the operator key it pins and spends its nonce:
//! that is the whole rule.
//!
//! - [`op_hash`]: the command as sent, with the assertion and the frame
//!   deadline left out, bound to the node it is for.

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{put_bytes, put_str};

/// A command's fields an assertion does not cover: the assertion itself
/// (`statement`), and the deadline the frame carries, which the assertion's
/// own `not_after_ms` bounds.
const UNBOUND: &[&str] = &["statement", "not_after_ms"];

/// The operation an assertion is for: `command` (a command as it serializes,
/// its `op` included) on `target`, with [`UNBOUND`] fields left out of the
/// command's top level. Objects are hashed with their keys sorted, so the
/// hash does not depend on the order a build writes fields in; any field a
/// receiver's build does not read changes what it hashes, and the assertion
/// is refused rather than applied to less than the operator confirmed.
pub fn op_hash(target: &str, command: &Value) -> String {
    let mut bound = command.clone();
    if let Some(map) = bound.as_object_mut() {
        for key in UNBOUND {
            map.remove(*key);
        }
    }
    let mut canonical = String::new();
    write_canonical(&bound, &mut canonical);
    let mut out = crate::version_label("admin-op").into_bytes();
    put_str(&mut out, target);
    put_bytes(&mut out, canonical.as_bytes());
    hex::encode(Sha256::digest(&out))
}

/// JSON with every object's keys in byte order and no whitespace.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String((*key).clone()).to_string());
                out.push(':');
                write_canonical(&map[*key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{key32, Identity};
    use serde_json::json;

    fn ids() -> (Identity, Identity) {
        (
            Identity::from_seed(&[41u8; 32]),
            Identity::from_seed(&[42u8; 32]),
        )
    }

    #[test]
    fn the_op_hash_ignores_key_order_and_the_unbound_fields_only() {
        let (_, b) = ids();
        let target = b.node_id();
        let one = json!({ "op": "config_patch", "expected_hash": "h", "ops": [{ "op": "set", "key": "a", "value": 1 }] });
        let reordered = json!({ "ops": [{ "value": 1, "key": "a", "op": "set" }], "expected_hash": "h", "op": "config_patch" });
        let with_unbound = json!({
            "op": "config_patch", "expected_hash": "h",
            "ops": [{ "op": "set", "key": "a", "value": 1 }],
            "statement": { "anything": true }, "not_after_ms": 5,
        });
        let h = op_hash(&target, &one);
        assert_eq!(op_hash(&target, &reordered), h);
        assert_eq!(op_hash(&target, &with_unbound), h);
        // Another value, another key, another expected version, another
        // target, another op: each a different operation.
        for other in [
            json!({ "op": "config_patch", "expected_hash": "h", "ops": [{ "op": "set", "key": "a", "value": 2 }] }),
            json!({ "op": "config_patch", "expected_hash": "h", "ops": [{ "op": "set", "key": "b", "value": 1 }] }),
            json!({ "op": "config_patch", "expected_hash": "g", "ops": [{ "op": "set", "key": "a", "value": 1 }] }),
            json!({ "op": "config_read", "expected_hash": "h", "ops": [{ "op": "set", "key": "a", "value": 1 }] }),
            json!({ "op": "config_patch", "expected_hash": "h", "ops": [{ "op": "set", "key": "a", "value": 1, "statement": 1 }] }),
        ] {
            assert_ne!(op_hash(&target, &other), h, "{other}");
        }
        assert_ne!(op_hash(&ids().0.node_id(), &one), h);
        // An `UNBOUND` name is only left out at the command's top level.
        assert_ne!(
            op_hash(&target, &json!({ "op": "x", "inner": { "statement": 1 } })),
            op_hash(&target, &json!({ "op": "x", "inner": {} }))
        );
    }

    #[derive(serde::Deserialize)]
    struct VectorFile {
        contract_version: u32,
        target_seed_hex: String,
        command: Value,
        op_hash_hex: String,
    }
    const VECTORS: &str = include_str!("../../spec/vectors/admin-op.json");

    /// The op hash is pinned for a fixed command.
    #[test]
    fn matches_spec_vectors() {
        let f: VectorFile = serde_json::from_str(VECTORS).unwrap();
        assert_eq!(f.contract_version, crate::CONTRACT_VERSION);
        let target = Identity::from_seed(&key32(&f.target_seed_hex).unwrap());
        assert_eq!(op_hash(&target.node_id(), &f.command), f.op_hash_hex);
    }
}
