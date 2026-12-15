//! Who a remote agent is (`[remote]`): agentgateway authenticates the agent,
//! then signs a short-lived ES256 JWT naming itself (`iss`) and the agent
//! (`sub`, and `client` when it knows one). The node verifies that signature
//! against the gateway's configured key and believes nothing else about the
//! caller: no header it could set itself, and not where the request came
//! from.
//!
//! The token is parsed by hand rather than by a general JWT library, so
//! there is exactly one algorithm and nothing to confuse it with: a header
//! whose `alg` is anything but `ES256` (`none` included) is refused before a
//! key is looked at.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use serde_json::Value;

use crate::config::Remote;

/// The DER an SPKI P-256 public key starts with, before its 65-byte
/// uncompressed point: `SEQUENCE { SEQUENCE { id-ecPublicKey, prime256v1 },
/// BIT STRING`.
const SPKI_P256_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// How far ahead of the node's clock a token's `iat` may be.
pub const CLOCK_SKEW_SECS: i64 = 30;

/// The longest `sub` taken.
pub const SUBJECT_MAX: usize = 200;

/// The longest token read at all.
const TOKEN_MAX: usize = 8 * 1024;

/// A remote agent, as its gateway's verified token names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The configured gateway's `name`.
    pub gateway: String,
    pub subject: String,
    /// The `client` claim, when the gateway sends one.
    pub client: Option<String>,
}

impl Identity {
    /// `remote:<gateway>/<subject>`: built from verified claims, so, unlike
    /// an external harness's label, things may be owned by it.
    pub fn lane(&self) -> String {
        lane(&self.gateway, &self.subject)
    }
}

/// The lane of `subject` behind `gateway`.
pub fn lane(gateway: &str, subject: &str) -> String {
    format!("{LANE_PREFIX}{gateway}/{subject}")
}

/// What every remote lane starts with.
pub const LANE_PREFIX: &str = "remote:";

/// The gateway and subject a remote lane names.
pub fn parse_lane(lane: &str) -> Option<(&str, &str)> {
    let rest = lane.strip_prefix(LANE_PREFIX)?;
    let (gateway, subject) = rest.split_once('/')?;
    (!gateway.is_empty() && !subject.is_empty()).then_some((gateway, subject))
}

/// Why a token was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Not a token this node can believe: `401`.
    Unauthenticated(String),
    /// A gateway's agent asking for what the gateway does not admit: `403`.
    Forbidden(String),
}

/// Read an SPKI PEM holding a P-256 public key.
pub fn public_key(pem: &str) -> Result<VerifyingKey, String> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != "-----BEGIN PUBLIC KEY-----")
        .skip(1)
        .take_while(|l| *l != "-----END PUBLIC KEY-----")
        .collect();
    if body.is_empty() {
        return Err("not a PEM public key (BEGIN PUBLIC KEY)".into());
    }
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|e| format!("not a PEM public key: {e}"))?;
    let point = der
        .strip_prefix(&SPKI_P256_PREFIX[..])
        .filter(|p| p.len() == 65)
        .ok_or(
            "not a P-256 (prime256v1) public key; make one with `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256`",
        )?;
    VerifyingKey::from_sec1_bytes(point).map_err(|e| format!("not a P-256 point: {e}"))
}

/// `key` as an SPKI PEM, as [`public_key`] reads it.
pub fn public_key_pem(key: &VerifyingKey) -> String {
    let mut der = SPKI_P256_PREFIX.to_vec();
    der.extend_from_slice(key.to_encoded_point(false).as_bytes());
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END PUBLIC KEY-----\n");
    out
}

fn unauthenticated(why: impl Into<String>) -> Refusal {
    Refusal::Unauthenticated(why.into())
}

fn segment(part: &str, what: &str) -> Result<Vec<u8>, Refusal> {
    // URL-safe base64 with no padding, as RFC 7515 has it; padding is a
    // different encoding of the same bytes and is refused, so one token has
    // one spelling.
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| unauthenticated(format!("the token's {what} is not base64url")))
}

/// Verify `token` as one of `remote`'s gateways signed it for `channel`, at
/// `now` (seconds since the epoch).
pub fn verify(remote: &Remote, token: &str, channel: &str, now: i64) -> Result<Identity, Refusal> {
    if token.len() > TOKEN_MAX {
        return Err(unauthenticated("the token is too long"));
    }
    let parts: Vec<&str> = token.split('.').collect();
    let [header, claims, signature] = parts[..] else {
        return Err(unauthenticated("the token is not a compact JWS"));
    };
    let header: Value = serde_json::from_slice(&segment(header, "header")?)
        .map_err(|_| unauthenticated("the token's header is not JSON"))?;
    if header.get("alg").and_then(Value::as_str) != Some("ES256") {
        return Err(unauthenticated("the token must be signed with ES256"));
    }
    if header.get("crit").is_some() {
        return Err(unauthenticated(
            "the token names critical header parameters this node does not read",
        ));
    }
    let claims_bytes = segment(claims, "claims")?;
    let claims: Value = serde_json::from_slice(&claims_bytes)
        .map_err(|_| unauthenticated("the token's claims are not JSON"))?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let issuer = text("iss").ok_or_else(|| unauthenticated("the token names no iss"))?;
    let gateway = remote
        .gateway_by_issuer(issuer)
        .ok_or_else(|| unauthenticated("the token's iss is no gateway this node trusts"))?;
    let key = gateway
        .key
        .as_ref()
        .ok_or_else(|| unauthenticated("the gateway's key was not loaded"))?;
    let signature = Signature::from_slice(&segment(signature, "signature")?)
        .map_err(|_| unauthenticated("the token's signature is not an ES256 signature"))?;
    let signed = &token[..token.len() - parts[2].len() - 1];
    key.verify(signed.as_bytes(), &signature)
        .map_err(|_| unauthenticated("the token's signature does not verify"))?;

    // Signed by the gateway: now what it says.
    let audience_matches = match claims.get("aud") {
        Some(Value::String(a)) => *a == gateway.audience,
        Some(Value::Array(list)) => list
            .iter()
            .any(|a| a.as_str() == Some(gateway.audience.as_str())),
        _ => false,
    };
    if !audience_matches {
        return Err(unauthenticated("the token is not for this node's audience"));
    }
    let number = |name: &str| claims.get(name).and_then(Value::as_i64);
    let exp = number("exp").ok_or_else(|| unauthenticated("the token names no exp"))?;
    let iat = number("iat").ok_or_else(|| unauthenticated("the token names no iat"))?;
    if exp <= now {
        return Err(unauthenticated("the token has expired"));
    }
    if iat > now + CLOCK_SKEW_SECS {
        return Err(unauthenticated("the token was issued in the future"));
    }
    if exp - iat > gateway.max_ttl_secs as i64 {
        return Err(unauthenticated(format!(
            "the token lives longer than this gateway's max_ttl_secs ({})",
            gateway.max_ttl_secs
        )));
    }
    let subject = text("sub")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| unauthenticated("the token names no sub"))?;
    if subject.chars().count() > SUBJECT_MAX || subject.chars().any(char::is_control) {
        return Err(unauthenticated(
            "the token's sub is not one this node takes",
        ));
    }
    let client = text("client")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| c.chars().filter(|c| !c.is_control()).take(200).collect());
    if !gateway.serves(channel) {
        return Err(Refusal::Forbidden(format!(
            "gateway {} does not list channel {channel}",
            gateway.name
        )));
    }
    if !gateway.admits(subject) {
        return Err(Refusal::Forbidden(format!(
            "gateway {} does not list this subject",
            gateway.name
        )));
    }
    Ok(Identity {
        gateway: gateway.name.clone(),
        subject: subject.to_string(),
        client,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RemoteGateway;
    use p256::ecdsa::{signature::Signer, SigningKey};
    use serde_json::json;

    fn key() -> SigningKey {
        SigningKey::from_slice(&[7u8; 32]).unwrap()
    }

    fn remote(key: &SigningKey) -> Remote {
        Remote {
            enabled: true,
            gateways: vec![RemoteGateway {
                name: "homelab".into(),
                issuer: "gw".into(),
                audience: "tracon-remote".into(),
                channels: vec!["personal".into()],
                key: Some(*key.verifying_key()),
                ..RemoteGateway::default()
            }],
            ..Remote::default()
        }
    }

    fn sign(key: &SigningKey, header: Value, claims: Value) -> String {
        let h = URL_SAFE_NO_PAD.encode(header.to_string());
        let c = URL_SAFE_NO_PAD.encode(claims.to_string());
        let signed = format!("{h}.{c}");
        let sig: Signature = key.sign(signed.as_bytes());
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }

    fn claims() -> Value {
        json!({"iss": "gw", "aud": "tracon-remote", "sub": "ana", "iat": 1000, "exp": 1200})
    }

    fn es256() -> Value {
        json!({"alg": "ES256", "typ": "JWT"})
    }

    #[test]
    fn a_signed_token_names_the_agent() {
        let k = key();
        let mut c = claims();
        c["client"] = json!("claude-code");
        let id = verify(&remote(&k), &sign(&k, es256(), c), "personal", 1100).unwrap();
        assert_eq!(id.gateway, "homelab");
        assert_eq!(id.subject, "ana");
        assert_eq!(id.client.as_deref(), Some("claude-code"));
        assert_eq!(id.lane(), "remote:homelab/ana");
        assert_eq!(parse_lane(&id.lane()), Some(("homelab", "ana")));
    }

    #[test]
    fn anything_but_es256_is_refused_before_a_key_is_read() {
        let k = key();
        let r = remote(&k);
        for alg in ["none", "HS256", "RS256", "ES384"] {
            let token = sign(&k, json!({"alg": alg}), claims());
            assert!(matches!(
                verify(&r, &token, "personal", 1100),
                Err(Refusal::Unauthenticated(_))
            ));
        }
        // An unsigned token of the `none` shape.
        let unsigned = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(json!({"alg":"none"}).to_string()),
            URL_SAFE_NO_PAD.encode(claims().to_string())
        );
        assert!(verify(&r, &unsigned, "personal", 1100).is_err());
    }

    #[test]
    fn each_bad_part_is_refused() {
        let k = key();
        let r = remote(&k);
        let other = SigningKey::from_slice(&[9u8; 32]).unwrap();
        let unauth = |token: &str, now| {
            matches!(
                verify(&r, token, "personal", now),
                Err(Refusal::Unauthenticated(_))
            )
        };
        assert!(unauth("", 1100));
        assert!(unauth("a.b", 1100));
        assert!(unauth("a.b.c.d", 1100));
        assert!(
            unauth(&sign(&other, es256(), claims()), 1100),
            "bad signature"
        );
        let with = |f: &dyn Fn(&mut Value)| {
            let mut c = claims();
            f(&mut c);
            sign(&k, es256(), c)
        };
        assert!(unauth(&with(&|c| c["iss"] = json!("elsewhere")), 1100));
        assert!(unauth(&with(&|c| c["aud"] = json!("someone-else")), 1100));
        assert!(unauth(
            &with(&|c| {
                c.as_object_mut().unwrap().remove("sub");
            }),
            1100
        ));
        assert!(unauth(&with(&|c| c["sub"] = json!("")), 1100));
        assert!(unauth(&with(&|c| c["sub"] = json!(7)), 1100));
        assert!(unauth(&with(&|c| c["sub"] = json!("x".repeat(201))), 1100));
        assert!(unauth(&with(&|c| c["exp"] = json!("1200")), 1100));
        // Expired, issued in the future, too long-lived.
        assert!(unauth(&sign(&k, es256(), claims()), 1200));
        assert!(unauth(
            &with(&|c| {
                c["iat"] = json!(1200);
                c["exp"] = json!(1300);
            }),
            1100
        ));
        assert!(unauth(&with(&|c| c["exp"] = json!(1000 + 301)), 1100));
        // An audience list holding ours is ours.
        assert!(!unauth(
            &with(&|c| c["aud"] = json!(["x", "tracon-remote"])),
            1100
        ));
        // Padded base64 is another spelling, refused.
        let good = sign(&k, es256(), claims());
        let (head, rest) = good.split_once('.').unwrap();
        assert!(unauth(&format!("{head}=.{rest}"), 1100));
    }

    #[test]
    fn a_channel_or_subject_the_gateway_does_not_list_is_forbidden() {
        let k = key();
        let mut r = remote(&k);
        let token = sign(&k, es256(), claims());
        assert!(matches!(
            verify(&r, &token, "work", 1100),
            Err(Refusal::Forbidden(_))
        ));
        r.gateways[0].subjects = vec!["bo".into()];
        assert!(matches!(
            verify(&r, &token, "personal", 1100),
            Err(Refusal::Forbidden(_))
        ));
        r.gateways[0].subjects.push("ana".into());
        assert!(verify(&r, &token, "personal", 1100).is_ok());
    }

    #[test]
    fn a_public_key_reads_back_from_its_pem() {
        let k = key();
        let pem = public_key_pem(k.verifying_key());
        assert_eq!(public_key(&pem).unwrap(), *k.verifying_key());
        assert!(public_key("hello").is_err());
        assert!(
            public_key("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n").is_err()
        );
    }
}
