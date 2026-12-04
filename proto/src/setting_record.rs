//! A setting a channel owns, signed by the operator key: the value every
//! node that holds the channel applies for one setting of it (its shared
//! bindings, say). Nodes pass records along on the channel and keep the
//! newest one per channel and setting; a node applies a record only if the
//! operator key it pins signed it, so a member that does not hold the key can
//! carry a record but never write one. The record mechanism of
//! [`crate::repo_record`], for any setting named by a key.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// The most a record's value may take: well past any real one.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;

/// A channel's shared bindings, as a [`SettingRecord`] key: the bindings
/// object without the ones each node keeps for itself.
pub const BINDINGS: &str = "bindings";

/// A channel setting as a node without the operator key held it before the
/// channel had a record of it, or as it held it when the first record came
/// and differed: sent to the nodes that hold the key, where the operator
/// picks which value the channel keeps. Never signed; a holder only reads
/// it to show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingProposal {
    pub channel: String,
    pub key: String,
    /// The value as compact JSON.
    pub value: String,
}

/// One setting of a channel, or its removal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingRecord {
    /// The channel that owns it, and the only one it travels on.
    pub channel: String,
    /// Which setting: [`BINDINGS`], or another a later node knows.
    pub key: String,
    /// When the operator key signed it. The newest record for a setting
    /// wins; at the same instant, the greater signature does, so every node
    /// settles on the same one whatever order they arrive in.
    pub issued_ms: i64,
    /// The value as compact JSON, exactly as signed; `None` removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub sig_hex: String,
}

/// The bytes the operator key signs for a record. A value is compact JSON,
/// which holds no raw newline; a removal is `-`, which no JSON value is.
pub fn message(channel: &str, key: &str, issued_ms: i64, value: Option<&str>) -> String {
    format!(
        "tracon-setting-record/v1\n{channel}\n{key}\n{issued_ms}\n{}\n",
        value.unwrap_or("-")
    )
}

impl SettingRecord {
    /// What [`message`] gives for this record.
    pub fn message(&self) -> String {
        message(
            &self.channel,
            &self.key,
            self.issued_ms,
            self.value.as_deref(),
        )
    }

    /// Whether `operator_key` signed this record, and it is well formed.
    pub fn verifies(&self, operator_key: &[u8; 32]) -> bool {
        if self.channel.contains('\n')
            || self.key.contains('\n')
            || self
                .value
                .as_deref()
                .is_some_and(|v| v.contains('\n') || v == "-" || v.len() > MAX_VALUE_BYTES)
        {
            return false;
        }
        let Ok(key) = VerifyingKey::from_bytes(operator_key) else {
            return false;
        };
        let Some(bytes) = hex::decode(self.sig_hex.trim())
            .ok()
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
        else {
            return false;
        };
        key.verify(self.message().as_bytes(), &Signature::from_bytes(&bytes))
            .is_ok()
    }

    /// Whether this record replaces `held`, the one kept for the same
    /// channel and setting.
    pub fn supersedes(&self, held: &SettingRecord) -> bool {
        (self.issued_ms, self.sig_hex.as_str()) > (held.issued_ms, held.sig_hex.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(key: &SigningKey, value: Option<&str>, issued_ms: i64) -> SettingRecord {
        let sig = key.sign(message("personal", BINDINGS, issued_ms, value).as_bytes());
        SettingRecord {
            channel: "personal".into(),
            key: BINDINGS.into(),
            issued_ms,
            value: value.map(str::to_string),
            sig_hex: hex::encode(sig.to_bytes()),
        }
    }

    #[test]
    fn a_setting_verifies_only_as_signed_and_under_its_key() {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let other = SigningKey::from_bytes(&[4u8; 32]);
        let public = key.verifying_key().to_bytes();
        let record = signed(&key, Some(r#"{"budget_usd":5}"#), 7);
        assert!(record.verifies(&public));
        assert!(!record.verifies(&other.verifying_key().to_bytes()));
        let mut moved = record.clone();
        moved.channel = "work".into();
        assert!(!moved.verifies(&public));
        let mut renamed = record.clone();
        renamed.key = "manifest".into();
        assert!(!renamed.verifies(&public));
        assert!(!signed(&key, Some("-"), 7).verifies(&public));
        assert!(!signed(&key, Some("{\n}"), 7).verifies(&public));
        let newer = signed(&key, None, 8);
        assert!(newer.verifies(&public));
        assert!(newer.supersedes(&record) && !record.supersedes(&newer));
    }
}
