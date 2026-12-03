//! The notice that a mesh moved from a hub to a home node: the new address
//! and when, signed by the operator key. A hub keeps it and hands it to
//! every member that contacts it; a member follows it only if the operator
//! key it pins signed it.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

/// The bytes the operator key signs for a move to `to` at `issued_ms`.
pub fn message(to: &str, issued_ms: i64) -> String {
    format!("tracon-mesh-move/v1\n{to}\n{issued_ms}\n")
}

/// Whether `sig_hex` is `operator_key`'s signature of a move to `to` at
/// `issued_ms`.
pub fn verifies(to: &str, issued_ms: i64, sig_hex: &str, operator_key: &[u8; 32]) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(operator_key) else {
        return false;
    };
    let Some(bytes) = hex::decode(sig_hex.trim())
        .ok()
        .and_then(|b| <[u8; 64]>::try_from(b).ok())
    else {
        return false;
    };
    key.verify(
        message(to, issued_ms).as_bytes(),
        &Signature::from_bytes(&bytes),
    )
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn a_move_verifies_only_under_the_key_that_signed_it_for_that_address() {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let other = SigningKey::from_bytes(&[4u8; 32]);
        let sig = hex::encode(
            key.sign(message("https://mesh.example.org", 7).as_bytes())
                .to_bytes(),
        );
        let public = key.verifying_key().to_bytes();
        assert!(verifies("https://mesh.example.org", 7, &sig, &public));
        assert!(!verifies("https://evil.example.org", 7, &sig, &public));
        assert!(!verifies("https://mesh.example.org", 8, &sig, &public));
        assert!(!verifies(
            "https://mesh.example.org",
            7,
            &sig,
            &other.verifying_key().to_bytes()
        ));
        assert!(!verifies("https://mesh.example.org", 7, "zz", &public));
    }
}
