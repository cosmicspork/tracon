//! A repository's setup as a channel owns it: the entry every node that holds
//! the channel builds and runs that repository with, signed by the operator
//! key. Nodes pass records along on the channel and keep the newest one per
//! repository; a node applies a record only if the operator key it pins
//! signed it, so a member that does not hold the key can carry a record but
//! never write one.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// The most a record's setup may take, as JSON: well past any real one.
pub const MAX_SETUP_BYTES: usize = 64 * 1024;

/// One repository's setup, or its removal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoRecord {
    /// The channel that owns it, and the only one it travels on.
    pub channel: String,
    /// The repository's forge identity, `host/owner/name`.
    pub repo: String,
    /// When the operator key signed it. The newest record for a repository
    /// wins; at the same instant, the greater signature does, so every node
    /// settles on the same one whatever order they arrive in.
    pub issued_ms: i64,
    /// The setup as compact JSON, exactly as signed; `None` removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    pub sig_hex: String,
}

/// The bytes the operator key signs for a record. A setup is compact JSON,
/// which holds no raw newline; a removal is `-`, which no JSON setup is.
pub fn message(channel: &str, repo: &str, issued_ms: i64, setup: Option<&str>) -> String {
    format!(
        "tracon-repo-record/v1\n{channel}\n{repo}\n{issued_ms}\n{}\n",
        setup.unwrap_or("-")
    )
}

impl RepoRecord {
    /// What [`message`] gives for this record.
    pub fn message(&self) -> String {
        message(
            &self.channel,
            &self.repo,
            self.issued_ms,
            self.setup.as_deref(),
        )
    }

    /// Whether `operator_key` signed this record, and it is well formed.
    pub fn verifies(&self, operator_key: &[u8; 32]) -> bool {
        if self.channel.contains('\n')
            || self.repo.contains('\n')
            || self
                .setup
                .as_deref()
                .is_some_and(|s| s.contains('\n') || s == "-" || s.len() > MAX_SETUP_BYTES)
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
    /// repository.
    pub fn supersedes(&self, held: &RepoRecord) -> bool {
        (self.issued_ms, self.sig_hex.as_str()) > (held.issued_ms, held.sig_hex.as_str())
    }
}

/// A setup a node that does not hold the operator key asks one that does to
/// sign: an entry from its own `node.toml`, for a repository no record
/// sets yet or whose record says otherwise. The holder signs it only when
/// nothing disagrees with it, and otherwise shows its operator the choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoProposal {
    /// The repository's forge identity.
    pub repo: String,
    /// The channel the proposer would give it to, when it could tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// The setup as compact JSON, as a record would carry it.
    pub setup: String,
}

/// A change to a channel's repository setup made on a node that does not
/// hold the operator key, sent to one that does. Its operator confirms it
/// there, which signs it as the channel's record, or declines it. A
/// node's newest edit for a repository replaces its last.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEdit {
    /// The repository's forge identity.
    pub repo: String,
    /// The channel that owns it, or that the sender would give it to; `None`
    /// when it could not tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// The setup as compact JSON, as a record would carry it; `None` removes
    /// the repository's setup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// When the sender made it.
    pub made_ms: i64,
}

/// How the current record of a repository stands on one node that built
/// it, as that node says on the repository's channel: built, rebuilding, or
/// failed at a step. Each node sends only its own; the newest `at_ms` from
/// a node replaces the last.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoBuild {
    /// The repository's forge identity.
    pub repo: String,
    /// The `issued_ms` of the record this is the state of.
    pub issued_ms: i64,
    /// `built`, `rebuilding` or `failed`. Any other a receiver drops.
    pub state: String,
    /// What it is doing, or failed at: `image`, `snapshot` or `cleanup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at_ms: i64,
}

/// The states a [`RepoBuild`] can say. `no_builder`: the node's runtime
/// cannot build images, so it does not build this repository at all (#1385).
pub const BUILD_STATES: &[&str] = &["built", "rebuilding", "failed", "no_builder"];

/// The longest `error` a [`RepoBuild`] carries; a longer one is cut.
pub const MAX_BUILD_ERROR: usize = 2000;

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(key: &SigningKey, setup: Option<&str>, issued_ms: i64) -> RepoRecord {
        let sig =
            key.sign(message("personal", "github.com/acme/orbit", issued_ms, setup).as_bytes());
        RepoRecord {
            channel: "personal".into(),
            repo: "github.com/acme/orbit".into(),
            issued_ms,
            setup: setup.map(str::to_string),
            sig_hex: hex::encode(sig.to_bytes()),
        }
    }

    #[test]
    fn a_record_verifies_only_as_signed_and_under_its_key() {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let other = SigningKey::from_bytes(&[4u8; 32]);
        let public = key.verifying_key().to_bytes();
        let record = signed(&key, Some(r#"{"checks":["just check"]}"#), 7);
        assert!(record.verifies(&public));
        assert!(!record.verifies(&other.verifying_key().to_bytes()));

        let mut moved = record.clone();
        moved.channel = "work".into();
        assert!(!moved.verifies(&public));
        let mut changed = record.clone();
        changed.setup = Some(r#"{"checks":[]}"#.into());
        assert!(!changed.verifies(&public));
        let mut removed = record.clone();
        removed.setup = None;
        assert!(!removed.verifies(&public));

        let removal = signed(&key, None, 8);
        assert!(removal.verifies(&public));
        assert!(removal.supersedes(&record));
        assert!(!record.supersedes(&removal));
        assert!(!record.supersedes(&record));
    }

    #[test]
    fn a_setup_that_could_be_read_as_another_is_refused() {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let public = key.verifying_key().to_bytes();
        assert!(!signed(&key, Some("-"), 7).verifies(&public));
        assert!(!signed(&key, Some("{\n}"), 7).verifies(&public));
    }
}
