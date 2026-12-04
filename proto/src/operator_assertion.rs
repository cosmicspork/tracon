//! What the home node says for the operator to another node (#1298): that
//! the operator, signed in at home, asked to sign in on that node, or
//! confirmed one exact admin request there with a passkey registered at
//! home. Signed by the operator key, which every node pins, so a node takes
//! it without holding the passkey or trusting home's word for anything else.
//!
//! An assertion names the one node it is for, lives two minutes at most,
//! and is spent once: a node keeps the nonces it took until they expire.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// The longest an assertion may live.
pub const MAX_TTL_MS: i64 = 2 * 60 * 1000;

/// What an assertion is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Give this browser a session on the target node.
    SignIn,
    /// Confirm one admin request on the target node, named by its
    /// `op_hash`.
    Admin,
}

impl Purpose {
    fn label(self) -> &'static str {
        match self {
            Purpose::SignIn => "sign_in",
            Purpose::Admin => "admin",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorAssertion {
    pub purpose: Purpose,
    /// The node id it is for, and no other.
    pub target: String,
    /// 32 hex digits, fresh for each assertion.
    pub nonce: String,
    pub issued_ms: i64,
    pub not_after_ms: i64,
    /// For [`Purpose::Admin`]: the hash of exactly the request it confirms
    /// (`http::passkey::op_hash` on the target).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_hash: Option<String>,
    /// The short id of the home session that asked, so revoking that
    /// session at home can reach what it made elsewhere.
    pub home_session: String,
    pub sig_hex: String,
}

fn plain(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The bytes the operator key signs.
pub fn message(
    purpose: Purpose,
    target: &str,
    nonce: &str,
    issued_ms: i64,
    not_after_ms: i64,
    op_hash: Option<&str>,
    home_session: &str,
) -> String {
    format!(
        "tracon-operator-assertion/v1\n{}\n{target}\n{nonce}\n{issued_ms}\n{not_after_ms}\n{}\n{home_session}\n",
        purpose.label(),
        op_hash.unwrap_or("-")
    )
}

/// Why a node does not take an assertion.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("it is not well formed")]
    Malformed,
    #[error("the operator key this node pins did not sign it")]
    Signature,
    #[error("it is for another node")]
    Target,
    #[error("it is for something else")]
    Purpose,
    #[error("it has expired; start again")]
    Expired,
    #[error("it claims to live longer than an assertion may")]
    TooLong,
    #[error("it was made in the future by this node's clock")]
    Future,
    #[error("it was confirmed for another request")]
    Operation,
}

/// How far a home's clock may run ahead of a node's.
pub const SKEW_MS: i64 = 30 * 1000;

impl OperatorAssertion {
    pub fn message(&self) -> String {
        message(
            self.purpose,
            &self.target,
            &self.nonce,
            self.issued_ms,
            self.not_after_ms,
            self.op_hash.as_deref(),
            &self.home_session,
        )
    }

    /// Whether this assertion holds on node `self_id` at `now` for
    /// `purpose` (and, for an admin request, `op_hash`), signed by
    /// `operator_key`. The caller still spends its nonce.
    pub fn check(
        &self,
        operator_key: &[u8; 32],
        self_id: &str,
        purpose: Purpose,
        op_hash: Option<&str>,
        now: i64,
    ) -> Result<(), Refused> {
        if !plain(&self.target)
            || !plain(&self.nonce)
            || self.nonce.len() < 32
            || !plain(&self.home_session)
            || self.op_hash.as_deref().is_some_and(|h| !plain(h))
        {
            return Err(Refused::Malformed);
        }
        let key = VerifyingKey::from_bytes(operator_key).map_err(|_| Refused::Signature)?;
        let bytes = hex::decode(self.sig_hex.trim())
            .ok()
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .ok_or(Refused::Malformed)?;
        key.verify(self.message().as_bytes(), &Signature::from_bytes(&bytes))
            .map_err(|_| Refused::Signature)?;
        if !self.target.eq_ignore_ascii_case(self_id) {
            return Err(Refused::Target);
        }
        if self.purpose != purpose {
            return Err(Refused::Purpose);
        }
        if self.not_after_ms < self.issued_ms || self.not_after_ms - self.issued_ms > MAX_TTL_MS {
            return Err(Refused::TooLong);
        }
        if self.issued_ms > now + SKEW_MS {
            return Err(Refused::Future);
        }
        if now > self.not_after_ms + SKEW_MS {
            return Err(Refused::Expired);
        }
        if purpose == Purpose::Admin && self.op_hash.as_deref() != op_hash {
            return Err(Refused::Operation);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(
        key: &SigningKey,
        purpose: Purpose,
        op: Option<&str>,
        issued: i64,
    ) -> OperatorAssertion {
        let mut a = OperatorAssertion {
            purpose,
            target: "a".repeat(64),
            nonce: "0".repeat(32),
            issued_ms: issued,
            not_after_ms: issued + 60_000,
            op_hash: op.map(str::to_string),
            home_session: "abcd1234".into(),
            sig_hex: String::new(),
        };
        a.sig_hex = hex::encode(key.sign(a.message().as_bytes()).to_bytes());
        a
    }

    #[test]
    fn an_assertion_holds_only_for_its_node_purpose_request_and_time() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let pk = key.verifying_key().to_bytes();
        let me = "a".repeat(64);
        let a = signed(&key, Purpose::SignIn, None, 1_000_000);
        assert_eq!(a.check(&pk, &me, Purpose::SignIn, None, 1_000_100), Ok(()));
        assert_eq!(
            a.check(&pk, &"b".repeat(64), Purpose::SignIn, None, 1_000_100),
            Err(Refused::Target)
        );
        assert_eq!(
            a.check(&pk, &me, Purpose::Admin, None, 1_000_100),
            Err(Refused::Purpose)
        );
        assert_eq!(
            a.check(&pk, &me, Purpose::SignIn, None, 2_000_000),
            Err(Refused::Expired)
        );
        let other = SigningKey::from_bytes(&[8u8; 32])
            .verifying_key()
            .to_bytes();
        assert_eq!(
            a.check(&other, &me, Purpose::SignIn, None, 1_000_100),
            Err(Refused::Signature)
        );
        let admin = signed(&key, Purpose::Admin, Some("op1"), 1_000_000);
        assert_eq!(
            admin.check(&pk, &me, Purpose::Admin, Some("op1"), 1_000_100),
            Ok(())
        );
        assert_eq!(
            admin.check(&pk, &me, Purpose::Admin, Some("op2"), 1_000_100),
            Err(Refused::Operation)
        );
        let mut forged = admin.clone();
        forged.op_hash = Some("op2".into());
        assert_eq!(
            forged.check(&pk, &me, Purpose::Admin, Some("op2"), 1_000_100),
            Err(Refused::Signature)
        );
    }
}
