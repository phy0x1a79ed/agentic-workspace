//! Caller identity tokens (identity.md): minted for an agent call to an `identity = true` verb,
//! handed on as children on this node and as signed links across nodes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use awm_proto::mesh::{Identity, Link, NodeKeys};
use awm_proto::CallContext;
use awm_trust::mesh::{check_chain, link_hash, nonce, now, sign_link, ChainError, Key};

/// The life of a session's token, and so of its links: it gets no fresh link per call yet.
pub const SESSION_TTL_S: u64 = 300;

#[derive(Default)]
pub struct Tokens {
    live: Mutex<HashMap<String, Live>>,
}

struct Live {
    identity: Identity,
    children: Vec<String>,
}

/// A minted call token. Dropping it ends the token and every child of it.
pub struct Minted {
    pub token: String,
    tokens: Arc<Tokens>,
}

impl Drop for Minted {
    fn drop(&mut self) {
        self.tokens.end(&self.token);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("unknown or dead token")]
    Unknown,
    #[error("the token is held by {0}, not the caller")]
    NotHolder(String),
    #[error("only the minting node hands out children")]
    NotMinted,
    #[error("the chain is another token's")]
    OtherToken,
    #[error(transparent)]
    Chain(#[from] ChainError),
}

impl Tokens {
    fn token(node: &str) -> String {
        format!("awmid1.{node}.{}", nonce())
    }

    /// A call token for `holder`, carrying the identity of the agent `ctx` names. It ends when
    /// the call returns, or after `ttl`, the verb's own timeout, if the call never does.
    pub fn mint(self: &Arc<Self>, node: &str, holder: &str, ctx: &CallContext, ttl: std::time::Duration) -> Minted {
        let c = &ctx.caller;
        let identity = Identity {
            node: node.to_string(),
            session: c.session.clone(),
            name: c.name.clone(),
            kind: c.kind.clone(),
            scope: c.scope.clone(),
            trust: c.trust.clone(),
            mode: ctx.mode.clone(),
            surface: Some(ctx.surface.as_str().to_string()),
            holder: holder.to_string(),
            via: vec![],
            expires: now() + ttl.as_secs() as i64 + 1,
        };
        let token = Self::token(node);
        self.lock().insert(token.clone(), Live { identity, children: vec![] });
        Minted { token, tokens: self.clone() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Live>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn end(&self, token: &str) {
        let mut live = self.lock();
        let mut doomed = vec![token.to_string()];
        while let Some(t) = doomed.pop() {
            if let Some(l) = live.remove(&t) {
                doomed.extend(l.children);
            }
        }
    }

    pub fn resolve(&self, token: &str) -> Result<Identity, TokenError> {
        let live = self.lock();
        let l = live.get(token).filter(|l| l.identity.expires >= now()).ok_or(TokenError::Unknown)?;
        Ok(l.identity.clone())
    }

    /// A child of `token` for the local plugin `to`, asked by `asker`, its holder.
    pub fn child(&self, node: &str, token: &str, asker: &str, to: &str) -> Result<String, TokenError> {
        if token.split('.').nth(1) != Some(node) {
            return Err(TokenError::NotMinted);
        }
        let parent = self.resolve(token)?;
        if parent.holder != asker {
            return Err(TokenError::NotHolder(parent.holder));
        }
        let mut identity = parent.clone();
        identity.via.push(parent.holder);
        identity.holder = to.to_string();
        let child = Self::token(node);
        let mut live = self.lock();
        live.get_mut(token).ok_or(TokenError::Unknown)?.children.push(child.clone());
        live.insert(child.clone(), Live { identity, children: vec![] });
        Ok(child)
    }

    /// `chain` with a link from `asker` on this node to `to` on `to_node`. With no chain this
    /// must be the minting node, and `asker` the token's holder. A chain must check against
    /// `keys` and end at `asker` on this node. A link lives as long as the call it is linked for:
    /// a first link until its token's end, a later one until its parent link's.
    #[allow(clippy::too_many_arguments)]
    pub fn link(&self, key: &Key, keys: &NodeKeys, node: &str, token: &str, chain: Vec<Link>, asker: &str, to: &str, to_node: &str) -> Result<Vec<Link>, TokenError> {
        let now = now();
        let (prev, identity, exp) = match chain.last() {
            None => {
                if token.split('.').nth(1) != Some(node) {
                    return Err(TokenError::NotMinted);
                }
                let identity = self.resolve(token)?;
                if identity.holder != asker {
                    return Err(TokenError::NotHolder(identity.holder));
                }
                (None, serde_json::to_value(&identity).expect("json"), identity.expires)
            }
            Some(last) => {
                check_chain(&chain, keys, &last.signer, &last.holder, &format!("{node}/{asker}"), now)?;
                if last.token != token {
                    return Err(TokenError::OtherToken);
                }
                (Some(link_hash(last)), last.identity.clone(), last.exp)
            }
        };
        let link = Link {
            token: token.to_string(),
            prev,
            signer: node.to_string(),
            holder: format!("{node}/{asker}"),
            audience: to.to_string(),
            audience_node: to_node.to_string(),
            identity,
            iat: now,
            exp,
            sig: String::new(),
        };
        let mut chain = chain;
        chain.push(sign_link(key, link));
        Ok(chain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_proto::mesh::NodeKeys;
    use awm_proto::{Caller, Surface};

    fn agent() -> CallContext {
        let mut ctx = CallContext::local("home", Surface::Mcp);
        ctx.caller = Caller { session: Some("cc1".into()), trust: Some("trusted".into()), ..ctx.caller };
        ctx
    }

    #[test]
    fn a_token_resolves_until_its_call_returns_and_takes_its_children_with_it() {
        let tokens = Arc::new(Tokens::default());
        let minted = tokens.mint("home", "journal", &agent(), std::time::Duration::from_secs(3600));
        let id = tokens.resolve(&minted.token).unwrap();
        assert!(id.expires >= now() + 3600, "a slow verb's token lives as long as the verb may run");
        assert_eq!((id.holder.as_str(), id.session.as_deref(), id.surface.as_deref()), ("journal", Some("cc1"), Some("mcp")));
        assert!(matches!(tokens.child("home", &minted.token, "board", "x"), Err(TokenError::NotHolder(_))), "only the holder hands on");
        let child = tokens.child("home", &minted.token, "journal", "search").unwrap();
        let c = tokens.resolve(&child).unwrap();
        assert_eq!((c.holder.as_str(), c.via.clone()), ("search", vec!["journal".to_string()]));
        let token = minted.token.clone();
        drop(minted);
        assert!(tokens.resolve(&token).is_err() && tokens.resolve(&child).is_err());
    }

    #[test]
    fn links_chain_across_nodes_and_check() {
        let (home, far) = (Key::generate(), Key::generate());
        let keys: NodeKeys = [("home".to_string(), home.public()), ("far".to_string(), far.public())].into();
        let at_home = Arc::new(Tokens::default());
        let minted = at_home.mint("home", "journal", &agent(), std::time::Duration::from_secs(3600));
        let chain = at_home.link(&home, &keys, "home", &minted.token, vec![], "journal", "relay", "far").unwrap();
        let id = awm_trust::mesh::check_chain(&chain, &keys, "home", "home/journal", "far/relay", now()).unwrap();
        assert_eq!(id["session"], "cc1");

        let at_far = Tokens::default();
        let link = |chain: Vec<Link>, asker: &str| at_far.link(&far, &keys, "far", &minted.token, chain, asker, "notes", "home");
        assert!(matches!(link(chain.clone(), "other"), Err(TokenError::Chain(ChainError::WrongEnd))));
        let mut forged = chain.clone();
        forged[0].identity["trust"] = "untrusted".into();
        assert!(matches!(link(forged, "relay"), Err(TokenError::Chain(ChainError::Signature(0)))));
        assert!(matches!(link(vec![], "relay"), Err(TokenError::NotMinted)));
        let chain = link(chain, "relay").unwrap();
        awm_trust::mesh::check_chain(&chain, &keys, "far", "far/relay", "home/notes", now()).unwrap();
        // A slow far verb hands on well past five minutes: each link lives as long as its call.
        assert!(chain[0].exp >= now() + 3600 && chain[1].exp == chain[0].exp, "{chain:?}");
        awm_trust::mesh::check_chain(&chain, &keys, "far", "far/relay", "home/notes", now() + 1800).unwrap();
        assert!(awm_trust::mesh::check_chain(&chain, &keys, "far", "far/relay", "home/notes", now() + 3602).is_err(), "and no longer");
    }
}
