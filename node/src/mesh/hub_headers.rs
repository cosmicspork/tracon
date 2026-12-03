//! `[mesh] home_headers`: static headers sent with every request to the hub,
//! so the hub (or a home node's listener) can sit behind an access proxy
//! that wants a service token. Each value is a broker credential's `TOKEN`,
//! read when a request is made, so a renewed token is sent without a
//! restart and no value is kept in `node.toml`. The node's signature is
//! still what authorises a request; these only get it past the proxy.

use std::collections::BTreeMap;
use std::sync::RwLock;

use proto::auth::signed_headers;
use proto::keys::Identity;

use crate::broker::SharedBroker;

struct Installed {
    /// Header name to credential name.
    headers: BTreeMap<String, String>,
    broker: Option<SharedBroker>,
    node_id: String,
}

static INSTALLED: RwLock<Option<Installed>> = RwLock::new(None);

/// Send `headers` (header name to credential name) with every hub request
/// from here on, each valued from `broker`. Replaces what was installed.
pub fn install(headers: &BTreeMap<String, String>, broker: Option<SharedBroker>, node_id: &str) {
    if let Ok(mut installed) = INSTALLED.write() {
        *installed = (!headers.is_empty()).then(|| Installed {
            headers: headers.clone(),
            broker,
            node_id: node_id.to_string(),
        });
    }
}

/// The installed headers with their values now. A header whose credential
/// is missing, not usable on this node, or has no `TOKEN` is left out and
/// said so: the request goes on, and the proxy's refusal names it.
pub fn extra() -> Vec<(String, String)> {
    let Ok(installed) = INSTALLED.read() else {
        return Vec::new();
    };
    let Some(installed) = installed.as_ref() else {
        return Vec::new();
    };
    let broker = installed.broker.as_ref().and_then(|b| b.read().ok());
    let mut out = Vec::new();
    for (header, credential) in &installed.headers {
        let token = broker.as_ref().and_then(|broker| {
            let held = broker.get(credential)?;
            if !held.allows_node(&installed.node_id) {
                return None;
            }
            held.env
                .get("TOKEN")
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
        });
        match token {
            Some(token) => out.push((header.clone(), token)),
            None => tracing::warn!(
                %header,
                %credential,
                "[mesh] home_headers: the credential is not in this node's credential store, not usable here, or has no TOKEN; the header is not sent"
            ),
        }
    }
    out
}

/// A signed hub request's headers: the node's signature, and the installed
/// static headers.
pub fn signed(
    identity: &Identity,
    method: &str,
    path: &str,
    body: &[u8],
    timestamp: u64,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = signed_headers(identity, method, path, body, timestamp)
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    out.extend(extra());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_is_valued_from_its_credential_when_the_request_is_made() {
        let broker = crate::broker::Broker::default().shared();
        let mut headers = BTreeMap::new();
        headers.insert(
            "CF-Access-Client-Secret".to_string(),
            "cf-secret".to_string(),
        );
        headers.insert("CF-Access-Client-Id".to_string(), "cf-missing".to_string());
        install(&headers, Some(broker.clone()), "node-a");
        // Not held yet: nothing is sent for either.
        assert!(extra().is_empty());
        let mut held = crate::broker::Credential::default();
        held.env.insert("TOKEN".into(), " s3cret \n".into());
        broker.write().unwrap().put("cf-secret", held);
        assert_eq!(
            extra(),
            vec![("CF-Access-Client-Secret".to_string(), "s3cret".to_string())]
        );
        let (_, identity) = Identity::generate();
        let signed = signed(&identity, "GET", "/v0/members", b"", 1);
        assert_eq!(signed.len(), 4);
        assert!(signed.iter().any(|(k, _)| k == "CF-Access-Client-Secret"));
        install(&BTreeMap::new(), None, "node-a");
        assert!(extra().is_empty());
    }
}
