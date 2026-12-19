//! The Sprites API token, from the node's credential store: the credential
//! `[runtime.sprites] credential` names, an `env` credential whose `TOKEN`
//! is the token. Read from the store for each call and resolved node-wide
//! (no channel binding), so a replaced credential is used at once. It is
//! never in `node.toml`, never logged, and sent only to the API's host.

use super::api::{Token, TokenSource};

/// The variable of the credential that holds the token.
pub const TOKEN_VAR: &str = "TOKEN";

pub struct BrokerToken {
    pub credential: String,
}

impl TokenSource for BrokerToken {
    fn token(&self) -> Result<Token, String> {
        let name = self.credential.trim();
        if name.is_empty() {
            return Err(
                "runtime.sprites.credential is not set: name the node credential (kind env) \
                 whose TOKEN is the Sprites API token"
                    .into(),
            );
        }
        let identity = crate::mesh::identity::load()
            .map_err(|e| format!("the node's identity: {e}"))?
            .ok_or("the node has no identity yet, so its credential store cannot be read")?;
        let broker = crate::broker::Broker::load(&identity.credential_store_key())
            .map_err(|e| format!("the node's credential store: {e}"))?;
        from_store(&broker, name, &identity.node_id())
    }
}

/// `name`'s `TOKEN` in `broker`, usable on `node_id`.
pub fn from_store(
    broker: &crate::broker::Broker,
    name: &str,
    node_id: &str,
) -> Result<Token, String> {
    let held = broker.get(name).ok_or_else(|| {
        format!(
            "runtime.sprites.credential {name} is not in the node's credential store: import \
             it with `tracon credential import` (kind env, with TOKEN)"
        )
    })?;
    if !held.allows_node(node_id) {
        return Err(format!(
            "runtime.sprites.credential {name} is not usable on this node"
        ));
    }
    held.env
        .get(TOKEN_VAR)
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(Token::new)
        .ok_or_else(|| format!("runtime.sprites.credential {name} has no {TOKEN_VAR}"))
}
