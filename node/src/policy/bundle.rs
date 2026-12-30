//! Signed policy bundles.
//!
//! The signing key never reaches the hub, so a compromised hub can serve stale
//! policy but not new policy. On the node, verification is what turns a file on
//! disk into rules the gate will act on: an unsigned or badly signed bundle
//! yields nothing, and nothing means every request is asked.

use std::io::Write;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use super::Policy;

#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("the bundle is not valid TOML: {0}")]
    Parse(String),
    #[error("the signature file is missing; a bundle the node cannot verify is not applied")]
    NoSignature,
    #[error("the signature does not match the bundle")]
    BadSignature,
    #[error("no signing key is configured on this node")]
    NoKey,
    #[error("the key is malformed: {0}")]
    BadKey(String),
    #[error("the bundle is signed by a key this node does not trust")]
    KeyMismatch,
    #[error("no policy key is installed here, and this bundle did not arrive through enrollment")]
    Untrusted,
    #[error("a policy bundle or signing identity already exists; initialization never replaces custom policy or rotates keys")]
    AlreadyConfigured,
    #[error("the key rotation does not follow from the key this node pins: {0}")]
    BadRotation(String),
}

/// Where the bundle, its signature, and the keys live.
pub struct Paths;

impl Paths {
    pub fn bundle() -> PathBuf {
        crate::config::Config::state_dir().join("policy.toml")
    }
    pub fn signature() -> PathBuf {
        crate::config::Config::state_dir().join("policy.toml.sig")
    }
    /// The public half, which the node needs and may safely hold.
    pub fn public_key() -> PathBuf {
        crate::config::Config::state_dir().join("policy-key.pub")
    }
    /// The private half. Kept off the hub, and only present on a machine that
    /// signs policy.
    pub fn signing_key() -> PathBuf {
        crate::config::Config::state_dir().join("policy-key")
    }
    /// Every rotation of the operator key this node has made or taken, in
    /// order: public, and what a member that missed some is sent.
    pub fn rotations() -> PathBuf {
        crate::config::Config::state_dir().join("policy-key.rotations")
    }
}

pub fn generate_key() -> (SigningKey, VerifyingKey) {
    let mut bytes = [0u8; 32];
    use rand::Rng;
    rand::rng().fill(&mut bytes);
    let signing = SigningKey::from_bytes(&bytes);
    let verifying = signing.verifying_key();
    (signing, verifying)
}

pub fn write_key(signing: &SigningKey) -> Result<(), BundleError> {
    let dir = Paths::signing_key();
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(Paths::signing_key())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(hex::encode(signing.to_bytes()).as_bytes())?;
    std::fs::write(
        Paths::public_key(),
        hex::encode(signing.verifying_key().to_bytes()),
    )?;
    Ok(())
}

fn read_hex_key(path: &Path) -> Result<[u8; 32], BundleError> {
    let text = std::fs::read_to_string(path)?;
    let bytes = hex::decode(text.trim()).map_err(|e| BundleError::BadKey(e.to_string()))?;
    bytes
        .try_into()
        .map_err(|_| BundleError::BadKey("expected 32 bytes".into()))
}

pub fn sign(bundle: &str) -> Result<String, BundleError> {
    let key = SigningKey::from_bytes(&read_hex_key(&Paths::signing_key())?);
    Ok(hex::encode(key.sign(bundle.as_bytes()).to_bytes()))
}

/// The configured trust identity, never the signing secret.
pub fn public_identity() -> Result<String, BundleError> {
    Ok(hex::encode(read_hex_key(&Paths::public_key())?))
}

/// Whether this node holds the operator key: the private half is here and is
/// the key the node pins. A private half that is not the pinned key's signs
/// nothing anyone accepts, so it does not count.
pub fn holds_key() -> bool {
    let (Ok(private), Ok(public)) = (
        read_hex_key(&Paths::signing_key()),
        read_hex_key(&Paths::public_key()),
    ) else {
        return false;
    };
    SigningKey::from_bytes(&private).verifying_key().to_bytes() == public
}

/// `message` signed by the operator key, hex, on a node that [holds](holds_key)
/// it: what a member checks against its pin (a mesh move, for one).
pub fn sign_as_operator(message: &str) -> Result<String, BundleError> {
    if !holds_key() {
        return Err(BundleError::NoKey);
    }
    let signing = SigningKey::from_bytes(&read_hex_key(&Paths::signing_key())?);
    Ok(hex::encode(signing.sign(message.as_bytes()).to_bytes()))
}

/// The operator key's private half, for sealing to another node the operator
/// chose. `NoKey` unless this node [holds](holds_key) it.
pub(crate) fn private_key_hex() -> Result<String, BundleError> {
    if !holds_key() {
        return Err(BundleError::NoKey);
    }
    Ok(hex::encode(read_hex_key(&Paths::signing_key())?))
}

/// What came of keeping a shared operator key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Written: this node holds it now.
    Stored,
    /// It already held exactly this key.
    AlreadyHeld,
}

/// Keep the operator key's private half, shared by another node. Only the key
/// this node already pins is kept: `pubkey_hex` must be the pinned key and
/// `key_hex` its private half, so a share can never change what this node
/// trusts, only let it sign.
pub fn keep_shared_key(key_hex: &str, pubkey_hex: &str) -> Result<Kept, BundleError> {
    let pinned = read_hex_key(&Paths::public_key()).map_err(|e| match e {
        BundleError::Io(_) => BundleError::Untrusted,
        other => other,
    })?;
    let offered: [u8; 32] = hex::decode(pubkey_hex.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| BundleError::BadKey("expected 32 hex bytes".into()))?;
    if offered != pinned {
        return Err(BundleError::KeyMismatch);
    }
    let private: [u8; 32] = hex::decode(key_hex.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| BundleError::BadKey("expected 32 hex bytes".into()))?;
    let signing = SigningKey::from_bytes(&private);
    if signing.verifying_key().to_bytes() != pinned {
        return Err(BundleError::KeyMismatch);
    }
    if holds_key() {
        return Ok(Kept::AlreadyHeld);
    }
    write_key(&signing)?;
    Ok(Kept::Stored)
}

/// Remove the operator key's private half from this node. Its pin stays, so
/// it keeps verifying policy it can no longer sign. `false` when there was
/// none.
pub fn drop_key() -> Result<bool, BundleError> {
    match std::fs::remove_file(Paths::signing_key()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// One rotation of the operator key: `old` hands over to `new` at
/// `issued_ms`. Signed by the old key, which is what a member that pins it
/// checks, and by the new one, so a rotation can only name a key someone
/// holds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rotation {
    pub old: String,
    pub new: String,
    pub issued_ms: i64,
    pub old_sig: String,
    pub new_sig: String,
}

impl Rotation {
    /// The bytes both keys sign.
    fn message(old: &str, new: &str, issued_ms: i64) -> String {
        format!("tracon-operator-key-rotation/v1\n{old}\n{new}\n{issued_ms}\n")
    }

    /// Whether both signatures hold for this record's own keys.
    fn verifies(&self) -> bool {
        let message = Self::message(&self.old, &self.new, self.issued_ms);
        let key =
            |hex_key: &str| -> Option<[u8; 32]> { hex::decode(hex_key).ok()?.try_into().ok() };
        match (key(&self.old), key(&self.new)) {
            (Some(old), Some(new)) => {
                verify(&message, &self.old_sig, &old).is_ok()
                    && verify(&message, &self.new_sig, &new).is_ok()
            }
            _ => false,
        }
    }
}

/// The rotations this node has made or taken, oldest first.
pub fn rotations() -> Vec<Rotation> {
    std::fs::read_to_string(Paths::rotations())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_rotations(list: &[Rotation]) -> Result<(), BundleError> {
    let text = serde_json::to_string_pretty(list).map_err(|e| BundleError::Parse(e.to_string()))?;
    let path = Paths::rotations();
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Whether `key` is one this node's rotations have moved past: a member
/// still pinning it is owed the rotations from there.
pub fn is_rotated_from(key: &str) -> bool {
    let key = key.trim().to_ascii_lowercase();
    rotations().iter().any(|r| r.old == key)
}

/// Replace the operator key with a new one, here, on a node that holds it:
/// a record signed by both keys, the installed bundle signed again with the
/// new one, and the new key written. Returns the record and the bundle as
/// now signed, for the members.
pub fn rotate() -> Result<(Rotation, SignedBundle), BundleError> {
    if !holds_key() {
        return Err(BundleError::NoKey);
    }
    let installed = current()?;
    let old_signing = SigningKey::from_bytes(&read_hex_key(&Paths::signing_key())?);
    let (new_signing, new_verifying) = generate_key();
    let old = hex::encode(old_signing.verifying_key().to_bytes());
    let new = hex::encode(new_verifying.to_bytes());
    let issued_ms = crate::store::now_ms();
    let message = Rotation::message(&old, &new, issued_ms);
    let rotation = Rotation {
        old,
        new,
        issued_ms,
        old_sig: hex::encode(old_signing.sign(message.as_bytes()).to_bytes()),
        new_sig: hex::encode(new_signing.sign(message.as_bytes()).to_bytes()),
    };
    let sig_hex = hex::encode(new_signing.sign(installed.toml.as_bytes()).to_bytes());
    let mut list = rotations();
    list.push(rotation.clone());
    write_rotations(&list)?;
    write_key(&new_signing)?;
    let tmp = Paths::signature().with_extension("tmp");
    std::fs::write(&tmp, &sig_hex)?;
    std::fs::rename(&tmp, Paths::signature())?;
    Ok((rotation, current()?))
}

/// What came of a rotation a member sent.
#[derive(Debug, Clone)]
pub enum Rotated {
    /// The pin moved to the newest key; the bundle that came with it is
    /// installed.
    Moved(Policy),
    /// This node already pins the newest key.
    AlreadyCurrent,
}

/// Take a chain of rotations from a member: from the key this node pins,
/// each record must follow from the last and verify under both its keys.
/// The bundle that comes with it must verify under the newest key; it is
/// installed with the new pin, and a private half of a key rotated away is
/// removed. A chain that does not start at this node's pin, or breaks, is
/// refused whole.
pub fn take_rotation(
    chain: &[Rotation],
    bundle: &str,
    sig_hex: &str,
) -> Result<Rotated, BundleError> {
    let pinned = hex::encode(read_hex_key(&Paths::public_key()).map_err(|e| match e {
        BundleError::Io(_) => BundleError::Untrusted,
        other => other,
    })?);
    let Some(start) = chain.iter().position(|r| r.old == pinned) else {
        if chain.last().is_some_and(|r| r.new == pinned) || chain.is_empty() {
            return Ok(Rotated::AlreadyCurrent);
        }
        return Err(BundleError::BadRotation(
            "no rotation in it is from the pinned key".into(),
        ));
    };
    let mut key = pinned.clone();
    let mut taken = Vec::new();
    for rotation in &chain[start..] {
        if rotation.old != key {
            return Err(BundleError::BadRotation(format!(
                "a rotation from {} does not follow from {}",
                short(&rotation.old),
                short(&key)
            )));
        }
        if !rotation.verifies() {
            return Err(BundleError::BadRotation(format!(
                "the rotation to {} is not signed by both keys",
                short(&rotation.new)
            )));
        }
        key = rotation.new.clone();
        taken.push(rotation.clone());
    }
    let newest: [u8; 32] = hex::decode(&key)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| BundleError::BadKey("expected 32 hex bytes".into()))?;
    verify(bundle, sig_hex.trim(), &newest)?;
    let mut policy: Policy =
        toml::from_str(bundle).map_err(|e| BundleError::Parse(e.to_string()))?;
    policy.trusted = true;

    let mut list = rotations();
    for rotation in taken {
        if !list.contains(&rotation) {
            list.push(rotation);
        }
    }
    write_rotations(&list)?;
    // A private half of a key that no longer stands for the operator signs
    // nothing anyone accepts; it is not kept.
    if let Ok(private) = read_hex_key(&Paths::signing_key()) {
        if SigningKey::from_bytes(&private).verifying_key().to_bytes() != newest {
            let _ = std::fs::remove_file(Paths::signing_key());
        }
    }
    let write_atomic = |path: PathBuf, text: &str| -> Result<(), BundleError> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    };
    write_atomic(Paths::public_key(), &key)?;
    write_atomic(Paths::signature(), sig_hex.trim())?;
    write_atomic(Paths::bundle(), bundle)?;
    Ok(Rotated::Moved(policy))
}

fn short(key: &str) -> String {
    proto::enroll::fingerprint_hex(key).unwrap_or_else(|| key.chars().take(12).collect())
}

/// A verified immutable bundle. The signing key is deliberately not part of
/// this shape: callers can preview and distribute a signature, never retrieve
/// the key that made it.
#[derive(Debug, Clone)]
pub struct SignedBundle {
    pub toml: String,
    pub sig_hex: String,
    pub pubkey_hex: String,
    pub sha256: String,
    pub policy: Policy,
}

pub fn sha256(bundle: &str) -> String {
    hex::encode(Sha256::digest(bundle.as_bytes()))
}

/// Parse and sign an in-memory policy with this node's already configured key.
/// It neither creates nor replaces a key or a bundle.
pub fn preview(bundle: &str) -> Result<SignedBundle, BundleError> {
    let mut policy: Policy =
        toml::from_str(bundle).map_err(|e| BundleError::Parse(e.to_string()))?;
    let public = read_hex_key(&Paths::public_key()).map_err(|e| match e {
        BundleError::Io(_) => BundleError::NoKey,
        other => other,
    })?;
    let signing =
        SigningKey::from_bytes(&read_hex_key(&Paths::signing_key()).map_err(|e| match e {
            BundleError::Io(_) => BundleError::NoKey,
            other => other,
        })?);
    if signing.verifying_key().to_bytes() != public {
        return Err(BundleError::KeyMismatch);
    }
    policy.trusted = true;
    Ok(SignedBundle {
        toml: bundle.to_string(),
        sig_hex: hex::encode(signing.sign(bundle.as_bytes()).to_bytes()),
        pubkey_hex: hex::encode(public),
        sha256: sha256(bundle),
        policy,
    })
}

/// Create the initial local signing identity and shipped bundle, once.
///
/// This is deliberately an explicit, local operator action. Any pre-existing
/// policy artifact — including a partial prior setup — is a refusal rather than
/// a reason to replace an operator's custom policy or rotate its trust key.
pub fn initialize_shipped() -> Result<SignedBundle, BundleError> {
    let paths = [
        Paths::bundle(),
        Paths::signature(),
        Paths::public_key(),
        Paths::signing_key(),
    ];
    if paths.iter().any(|path| path.exists()) {
        return Err(BundleError::AlreadyConfigured);
    }
    let state_dir = crate::config::Config::state_dir();
    std::fs::create_dir_all(&state_dir)?;
    let initialize_lock = state_dir.join(".policy-initialize.lock");
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&initialize_lock)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                BundleError::AlreadyConfigured
            } else {
                BundleError::Io(error)
            }
        })?;
    drop(lock);
    // Recheck after the cross-process reservation. A manually created artifact
    // wins over setup; keeping the reservation means a later request cannot
    // turn that partial situation into an overwrite.
    if paths.iter().any(|path| path.exists()) {
        return Err(BundleError::AlreadyConfigured);
    }

    let (signing, _) = generate_key();
    write_key(&signing)?;
    let signed = preview(super::WORKING_AGREEMENTS)?;
    let write_atomic = |path: PathBuf, text: &str| -> Result<(), BundleError> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    };
    write_atomic(Paths::signature(), &signed.sig_hex)?;
    write_atomic(Paths::bundle(), &signed.toml)?;
    std::fs::remove_file(initialize_lock)?;
    Ok(signed)
}

/// Read the installed signed bundle as one immutable unit. A caller that wants
/// to replace it must still call [`install`], which verifies before writing.
pub fn current() -> Result<SignedBundle, BundleError> {
    let toml = std::fs::read_to_string(Paths::bundle())?;
    let sig_hex =
        std::fs::read_to_string(Paths::signature()).map_err(|_| BundleError::NoSignature)?;
    let public = read_hex_key(&Paths::public_key()).map_err(|e| match e {
        BundleError::Io(_) => BundleError::NoKey,
        other => other,
    })?;
    verify(&toml, sig_hex.trim(), &public)?;
    let mut policy: Policy =
        toml::from_str(&toml).map_err(|e| BundleError::Parse(e.to_string()))?;
    policy.trusted = true;
    Ok(SignedBundle {
        sha256: sha256(&toml),
        toml,
        sig_hex: sig_hex.trim().to_string(),
        pubkey_hex: hex::encode(public),
        policy,
    })
}

/// Load and verify. Every failure yields `Ok(None)` at the caller's level: the
/// node runs with no policy rather than refusing to start, and no policy means
/// everything is asked.
pub fn load() -> Result<Policy, BundleError> {
    let text = std::fs::read_to_string(Paths::bundle())?;
    let signature_hex =
        std::fs::read_to_string(Paths::signature()).map_err(|_| BundleError::NoSignature)?;
    let key_bytes = read_hex_key(&Paths::public_key()).map_err(|e| match e {
        BundleError::Io(_) => BundleError::NoKey,
        other => other,
    })?;
    verify(&text, signature_hex.trim(), &key_bytes)?;
    let mut policy: Policy =
        toml::from_str(&text).map_err(|e| BundleError::Parse(e.to_string()))?;
    policy.trusted = true;
    Ok(policy)
}

/// Install a bundle that arrived over the mesh. The public key is trusted only
/// if it is the one already installed, or — when none is installed —
/// `trust_new_key` says this is the enrollment handoff, the one moment the
/// operator has just compared fingerprints. Verified and parsed before any
/// file is touched; written through temp files so a crash cannot leave a
/// bundle without its signature.
pub fn install(
    bundle: &str,
    signature_hex: &str,
    public_key_hex: &str,
    trust_new_key: bool,
) -> Result<Policy, BundleError> {
    let offered: [u8; 32] = hex::decode(public_key_hex.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| BundleError::BadKey("expected 32 hex bytes".into()))?;
    match read_hex_key(&Paths::public_key()) {
        Ok(installed) if installed != offered => return Err(BundleError::KeyMismatch),
        Ok(_) => {}
        Err(BundleError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            if !trust_new_key {
                return Err(BundleError::Untrusted);
            }
        }
        Err(e) => return Err(e),
    }
    verify(bundle, signature_hex.trim(), &offered)?;
    let mut policy: Policy =
        toml::from_str(bundle).map_err(|e| BundleError::Parse(e.to_string()))?;
    policy.trusted = true;

    let dir = Paths::bundle();
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let write_atomic = |path: PathBuf, text: &str| -> Result<(), BundleError> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    };
    write_atomic(Paths::public_key(), &hex::encode(offered))?;
    write_atomic(Paths::signature(), signature_hex.trim())?;
    write_atomic(Paths::bundle(), bundle)?;
    Ok(policy)
}

/// What a bundle offered over the mesh is to the one installed here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// Newer than what is installed, or nothing is: [`install`] decides.
    Install,
    /// Exactly the installed bundle. Redelivery writes nothing and is
    /// answered as applied.
    AlreadyInstalled,
    /// Refused, with why: a mesh redelivery never moves this node back to an
    /// older bundle, nor swaps one version's bundle for another.
    Refuse(String),
}

/// Judge an offered bundle, signed by `key`, against `installed` (its
/// version, hash and key). The key is checked first, so a bundle from a key
/// this node does not trust is refused for that, whatever its version says.
pub fn judge_offer(
    installed: Option<(u32, &str, &str)>,
    version: u32,
    sha256: &str,
    key: &str,
) -> Offer {
    match installed {
        None => Offer::Install,
        Some((_, _, trusted)) if !trusted.trim().eq_ignore_ascii_case(key.trim()) => {
            Offer::Refuse(BundleError::KeyMismatch.to_string())
        }
        Some((current, _, _)) if version < current => {
            Offer::Refuse(format!("older than installed v{current}"))
        }
        Some((current, hash, _)) if version == current && hash == sha256 => Offer::AlreadyInstalled,
        Some((current, _, _)) if version == current => {
            Offer::Refuse(format!("conflicting bundle for v{current}"))
        }
        Some(_) => Offer::Install,
    }
}

/// [`judge_offer`] against the verified bundle on disk. Only the mesh receive
/// paths ask: an operator applying or signing locally is acting directly.
/// A bundle that does not parse, or a node whose installed files do not
/// verify, is left to [`install`], as before this check existed.
pub fn offer(bundle: &str, public_key_hex: &str) -> Offer {
    let Ok(offered) = toml::from_str::<Policy>(bundle) else {
        return Offer::Install;
    };
    let installed = current().ok();
    judge_offer(
        installed
            .as_ref()
            .map(|b| (b.policy.version, b.sha256.as_str(), b.pubkey_hex.as_str())),
        offered.version,
        &sha256(bundle),
        public_key_hex,
    )
}

/// The bundle, signature, and public key as this node holds them, for handing
/// to a peer. `None` when this node has no bundle.
pub fn export() -> Option<(String, String, String)> {
    let toml = std::fs::read_to_string(Paths::bundle()).ok()?;
    let sig = std::fs::read_to_string(Paths::signature()).ok()?;
    let key = std::fs::read_to_string(Paths::public_key()).ok()?;
    Some((toml, sig.trim().to_string(), key.trim().to_string()))
}

pub fn verify(bundle: &str, signature_hex: &str, public_key: &[u8; 32]) -> Result<(), BundleError> {
    let key =
        VerifyingKey::from_bytes(public_key).map_err(|e| BundleError::BadKey(e.to_string()))?;
    let raw = hex::decode(signature_hex).map_err(|_| BundleError::BadSignature)?;
    let bytes: [u8; 64] = raw.try_into().map_err(|_| BundleError::BadSignature)?;
    key.verify(bundle.as_bytes(), &Signature::from_bytes(&bytes))
        .map_err(|_| BundleError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Request, Verdict, WORKING_AGREEMENTS};

    /// The key functions read the state directory; a test that writes key
    /// files points it at a directory of its own (nextest runs each test in
    /// a process of its own).
    fn in_state_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("TRACON_STATE_DIR", dir.path());
        dir
    }

    #[test]
    fn a_shared_key_is_kept_only_when_it_is_the_pinned_ones() {
        let _dir = in_state_dir();
        let (signing, verifying) = generate_key();
        let key = hex::encode(signing.to_bytes());
        let public = hex::encode(verifying.to_bytes());
        // Nothing pinned: nothing kept, whatever is offered.
        assert!(matches!(
            keep_shared_key(&key, &public),
            Err(BundleError::Untrusted)
        ));
        std::fs::write(Paths::public_key(), &public).unwrap();
        assert!(!holds_key());
        // Another key, or a private half that is not the pinned key's.
        let (other, other_public) = generate_key();
        assert!(matches!(
            keep_shared_key(
                &hex::encode(other.to_bytes()),
                &hex::encode(other_public.to_bytes())
            ),
            Err(BundleError::KeyMismatch)
        ));
        assert!(matches!(
            keep_shared_key(&hex::encode(other.to_bytes()), &public),
            Err(BundleError::KeyMismatch)
        ));
        assert!(!Paths::signing_key().exists());
        // The pinned key's own private half.
        assert_eq!(keep_shared_key(&key, &public).unwrap(), Kept::Stored);
        assert!(holds_key());
        assert_eq!(private_key_hex().unwrap(), key);
        assert_eq!(keep_shared_key(&key, &public).unwrap(), Kept::AlreadyHeld);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(Paths::signing_key())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Dropped, the pin stays and nothing can sign.
        assert!(drop_key().unwrap());
        assert!(!holds_key());
        assert!(matches!(private_key_hex(), Err(BundleError::NoKey)));
        assert_eq!(public_identity().unwrap(), public);
        assert!(!drop_key().unwrap());
    }

    #[test]
    fn a_rotation_moves_every_member_that_pins_the_old_key_and_no_other() {
        let _dir = in_state_dir();
        let (first, _) = generate_key();
        write_key(&first).unwrap();
        let toml = "version = 3\n";
        install(
            toml,
            &sign(toml).unwrap(),
            &public_identity().unwrap(),
            false,
        )
        .unwrap();
        let first_public = public_identity().unwrap();

        // Rotated twice here: the bundle is signed by the newest key.
        let (one, _) = rotate().unwrap();
        let (two, signed) = rotate().unwrap();
        assert_eq!(one.old, first_public);
        assert_eq!(two.old, one.new);
        assert_eq!(public_identity().unwrap(), two.new);
        assert!(holds_key());
        assert_eq!(signed.pubkey_hex, two.new);
        assert_eq!(current().unwrap().toml, toml);
        assert_eq!(rotations(), vec![one.clone(), two.clone()]);
        assert!(is_rotated_from(&first_public));

        // A member that still pins the first key, and holds it, takes both.
        let chain = rotations();
        std::fs::write(Paths::public_key(), &first_public).unwrap();
        write_key(&first).unwrap();
        std::fs::remove_file(Paths::rotations()).unwrap();
        let policy = match take_rotation(&chain, toml, &signed.sig_hex).unwrap() {
            Rotated::Moved(policy) => policy,
            other => panic!("{other:?}"),
        };
        assert_eq!(policy.version, 3);
        assert_eq!(public_identity().unwrap(), two.new);
        assert!(
            !Paths::signing_key().exists(),
            "the rotated-away key is removed"
        );
        assert_eq!(rotations(), chain);
        // Again: nothing to do.
        assert!(matches!(
            take_rotation(&chain, toml, &signed.sig_hex).unwrap(),
            Rotated::AlreadyCurrent
        ));

        // A chain not from the pinned key, a broken one, or a forged record
        // is refused whole.
        std::fs::write(Paths::public_key(), &first_public).unwrap();
        let (stranger, stranger_public) = generate_key();
        let forged = Rotation {
            old: hex::encode(stranger_public.to_bytes()),
            new: two.new.clone(),
            issued_ms: 1,
            old_sig: String::new(),
            new_sig: String::new(),
        };
        assert!(matches!(
            take_rotation(std::slice::from_ref(&forged), toml, &signed.sig_hex),
            Err(BundleError::BadRotation(_))
        ));
        assert!(matches!(
            take_rotation(
                &[one.clone(), forged.clone(), two.clone()],
                toml,
                &signed.sig_hex
            ),
            Err(BundleError::BadRotation(_))
        ));
        let mut unsigned = one.clone();
        unsigned.new_sig = unsigned.old_sig.clone();
        assert!(matches!(
            take_rotation(&[unsigned], toml, &signed.sig_hex),
            Err(BundleError::BadRotation(_))
        ));
        // Signed by the old key alone, to a key nobody showed they hold.
        let message = Rotation::message(&first_public, &hex::encode(stranger_public.to_bytes()), 9);
        let lone = Rotation {
            old: first_public.clone(),
            new: hex::encode(stranger_public.to_bytes()),
            issued_ms: 9,
            old_sig: hex::encode(first.sign(message.as_bytes()).to_bytes()),
            new_sig: String::new(),
        };
        assert!(matches!(
            take_rotation(
                &[lone],
                toml,
                &hex::encode(stranger.sign(toml.as_bytes()).to_bytes())
            ),
            Err(BundleError::BadRotation(_))
        ));
        // A bundle not signed by the newest key.
        assert!(take_rotation(&chain, toml, &sign_with(&first, toml)).is_err());
        assert_eq!(public_identity().unwrap(), first_public, "nothing moved");
    }

    fn sign_with(key: &SigningKey, text: &str) -> String {
        hex::encode(key.sign(text.as_bytes()).to_bytes())
    }

    #[test]
    fn a_signed_bundle_verifies() {
        let (signing, verifying) = generate_key();
        let sig = hex::encode(signing.sign(WORKING_AGREEMENTS.as_bytes()).to_bytes());
        assert!(verify(WORKING_AGREEMENTS, &sig, &verifying.to_bytes()).is_ok());
    }

    #[test]
    fn a_tampered_bundle_does_not_verify() {
        let (signing, verifying) = generate_key();
        let sig = hex::encode(signing.sign(WORKING_AGREEMENTS.as_bytes()).to_bytes());
        // One rule flipped from deny to allow: exactly the edit signing exists
        // to catch.
        let tampered = WORKING_AGREEMENTS.replacen(
            "id = \"review-before-publish\"\nverdict = \"deny\"",
            "id = \"review-before-publish\"\nverdict = \"allow\"",
            1,
        );
        assert_ne!(
            tampered, WORKING_AGREEMENTS,
            "the test must actually change it"
        );
        assert!(matches!(
            verify(&tampered, &sig, &verifying.to_bytes()),
            Err(BundleError::BadSignature)
        ));
    }

    #[test]
    fn another_key_does_not_verify() {
        let (signing, _) = generate_key();
        let (_, other) = generate_key();
        let sig = hex::encode(signing.sign(WORKING_AGREEMENTS.as_bytes()).to_bytes());
        assert!(verify(WORKING_AGREEMENTS, &sig, &other.to_bytes()).is_err());
    }

    #[test]
    fn a_malformed_signature_is_refused_not_ignored() {
        let (_, verifying) = generate_key();
        for sig in ["", "nothex", "aa"] {
            assert!(
                verify(WORKING_AGREEMENTS, sig, &verifying.to_bytes()).is_err(),
                "{sig}"
            );
        }
    }

    #[test]
    fn an_older_offer_is_refused_and_names_the_installed_version() {
        assert_eq!(
            judge_offer(Some((21, "new", "k")), 18, "old", "k"),
            Offer::Refuse("older than installed v21".into())
        );
    }

    #[test]
    fn the_installed_bundle_offered_again_is_already_installed() {
        assert_eq!(
            judge_offer(Some((21, "same", "k")), 21, "same", "k"),
            Offer::AlreadyInstalled
        );
    }

    #[test]
    fn another_bundle_for_the_installed_version_is_refused() {
        assert_eq!(
            judge_offer(Some((21, "mine", "k")), 21, "theirs", "k"),
            Offer::Refuse("conflicting bundle for v21".into())
        );
    }

    #[test]
    fn a_newer_offer_or_a_first_one_goes_to_install() {
        assert_eq!(
            judge_offer(Some((21, "a", "k")), 22, "b", "k"),
            Offer::Install
        );
        assert_eq!(judge_offer(None, 1, "b", "k"), Offer::Install);
    }

    #[test]
    fn a_bundle_from_another_key_is_refused_for_the_key_whatever_its_version() {
        let mismatch = Offer::Refuse(BundleError::KeyMismatch.to_string());
        assert_eq!(
            judge_offer(Some((21, "new", "ab")), 18, "old", "cd"),
            mismatch
        );
        assert_eq!(
            judge_offer(Some((21, "same", "ab")), 21, "same", "cd"),
            mismatch
        );
        assert_eq!(
            judge_offer(Some((21, "mine", "ab")), 21, "theirs", "cd"),
            mismatch
        );
        assert_eq!(judge_offer(Some((21, "a", "ab")), 22, "b", "cd"), mismatch);
        // The installed key is held as lowercase hex; an offer's case and
        // whitespace do not make it another key.
        assert_eq!(
            judge_offer(Some((21, "same", "ab")), 21, "same", " AB\n"),
            Offer::AlreadyInstalled
        );
    }

    #[test]
    fn a_verified_bundle_still_enforces_its_rules() {
        // Signing is only worth having if what it protects is the thing that
        // decides.
        let p: Policy = toml::from_str(WORKING_AGREEMENTS).unwrap();
        let d = p.decide(&Request {
            channel: "work",
            action: "bash",
            kind: Some("execute"),
            resource: None,
            command: Some("git push origin HEAD"),
            arguments: None,
            doc_kinds: None,
            server_read_hint: false,
        });
        assert_eq!(d.verdict, Verdict::Deny);
    }
}
