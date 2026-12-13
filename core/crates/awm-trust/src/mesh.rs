//! The mesh's keys, caller proof and token links (`docs/mcp-curation/mesh-wire.md`,
//! `identity.md`). A check here is data plus a fixed rule, so every SDK release enforces the
//! rules the gateway's files carry today.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

use awm_proto::mesh::{Asked, CallerList, Hello, Link, NodeKeys, Op, HELLO_WINDOW_S, MESH_VERSION};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

/// One Ed25519 key, as a key file holds it.
#[derive(Clone)]
pub struct Key(SigningKey);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Key({})", self.public())
    }
}

impl Key {
    pub fn generate() -> Self {
        Key(SigningKey::from_bytes(&random::<32>()))
    }

    pub fn from_seed(seed: &str) -> Option<Self> {
        let bytes: [u8; 32] = B64.decode(seed.trim()).ok()?.try_into().ok()?;
        Some(Key(SigningKey::from_bytes(&bytes)))
    }

    /// The key at `path`, made there (mode 0600) when the file is missing.
    pub fn load_or_create(path: &Path) -> std::io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Key::from_seed(&text).ok_or_else(|| std::io::Error::other(format!("{}: not a key", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = Key::generate();
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
                std::io::Write::write_all(&mut f, B64.encode(key.0.to_bytes()).as_bytes())?;
                Ok(key)
            }
            Err(e) => Err(e),
        }
    }

    pub fn public(&self) -> String {
        B64.encode(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, text: &str) -> String {
        B64.encode(self.0.sign(text.as_bytes()).to_bytes())
    }
}

/// Whether `sig` signs `text` under the public key `public`.
pub fn verify(public: &str, text: &str, sig: &str) -> bool {
    let Some(key) = B64.decode(public).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()).and_then(|b| VerifyingKey::from_bytes(&b).ok()) else {
        return false;
    };
    let Some(sig) = B64.decode(sig).ok().and_then(|b| <[u8; 64]>::try_from(b).ok()) else { return false };
    key.verify(text.as_bytes(), &Signature::from_bytes(&sig)).is_ok()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut out)).expect("/dev/urandom");
    out
}

pub fn nonce() -> String {
    B64.encode(random::<16>())
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A signed hello for one exchange.
pub fn hello(key: &Key, node: &str, plugin: &str, to: &str, op: Op, body_line: &str) -> Hello {
    let (ts, nonce) = (now(), nonce());
    let text = Hello::signed_text(node, plugin, to, op, ts, &nonce, &sha256_hex(body_line.as_bytes()));
    Hello { mesh: MESH_VERSION, node: node.into(), plugin: plugin.into(), to: to.into(), op, ts, nonce, sig: key.sign(&text) }
}

/// Why a callee refused a hello.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("mesh version {0} is not {MESH_VERSION}")]
    Version(u32),
    #[error("the hello is addressed to {0}")]
    WrongService(String),
    #[error("the hello's clock is off by more than {HELLO_WINDOW_S}s")]
    Clock,
    #[error("the hello's nonce was already used")]
    Replay,
    #[error("{0} may not call this")]
    NotAllowed(String),
}

/// The nonces a callee saw inside the window, so a hello is never admitted twice.
#[derive(Default)]
pub struct Nonces(Mutex<HashMap<String, i64>>);

impl Nonces {
    fn fresh(&self, nonce: &str, ts: i64, now: i64) -> bool {
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        seen.retain(|_, at| now - *at <= HELLO_WINDOW_S);
        seen.insert(nonce.to_string(), ts).is_none()
    }
}

/// Admit a hello against the service's caller list: the version, the address, the clock, a
/// fresh nonce, a listed key that signed it, and an entry that names what the body asks for.
pub fn admit(hello: &Hello, body_line: &str, service: &str, callers: &CallerList, asked: Asked, nonces: &Nonces) -> Result<(), Refusal> {
    if hello.mesh != MESH_VERSION {
        return Err(Refusal::Version(hello.mesh));
    }
    if hello.to != service {
        return Err(Refusal::WrongService(hello.to.clone()));
    }
    let now = now();
    if (now - hello.ts).abs() > HELLO_WINDOW_S {
        return Err(Refusal::Clock);
    }
    let caller = format!("{}/{}", hello.node, hello.plugin);
    let text = Hello::signed_text(&hello.node, &hello.plugin, &hello.to, hello.op, hello.ts, &hello.nonce, &sha256_hex(body_line.as_bytes()));
    let signed = callers.callers.iter().find(|c| c.node == hello.node && c.plugin == hello.plugin && verify(&c.key, &text, &hello.sig));
    let Some(entry) = signed else { return Err(Refusal::NotAllowed(caller)) };
    if !callers.admits(&entry.node, &entry.plugin, &entry.key, asked) {
        return Err(Refusal::NotAllowed(caller));
    }
    if !nonces.fresh(&hello.nonce, hello.ts, now) {
        return Err(Refusal::Replay);
    }
    Ok(())
}

/// Sign a link with the signer's node key.
pub fn sign_link(key: &Key, mut link: Link) -> Link {
    link.sig = key.sign(&link.signed_text());
    link
}

/// The hash a following link names as its `prev`.
pub fn link_hash(link: &Link) -> String {
    sha256_hex(format!("{}\n{}", link.signed_text(), link.sig).as_bytes())
}

/// Why a token's chain does not check.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChainError {
    #[error("the chain is empty")]
    Empty,
    #[error("link {0} is not signed by a known node's key")]
    Signature(usize),
    #[error("link {0} breaks the chain")]
    Broken(usize),
    #[error("the chain expired")]
    Expired,
    #[error("the chain does not end at this call")]
    WrongEnd,
}

/// Check a chain arriving at `callee` (`<node>/<plugin>`) from `caller` (`<node>/<plugin>`) on a
/// connection from `from_node` (`identity.md` § Resolution, item 5). Returns the identity the
/// last link carries.
pub fn check_chain(chain: &[Link], keys: &NodeKeys, from_node: &str, caller: &str, callee: &str, now: i64) -> Result<serde_json::Value, ChainError> {
    let first = chain.first().ok_or(ChainError::Empty)?;
    let minted_on = first.token.split('.').nth(1).unwrap_or("");
    for (i, link) in chain.iter().enumerate() {
        let signed = keys.get(&link.signer).is_some_and(|k| verify(k, &link.signed_text(), &link.sig));
        if !signed {
            return Err(ChainError::Signature(i));
        }
        if link.exp < now {
            return Err(ChainError::Expired);
        }
        if link.token != first.token || link.identity != first.identity {
            return Err(ChainError::Broken(i));
        }
        match i {
            0 if link.signer != minted_on || link.prev.is_some() => return Err(ChainError::Broken(0)),
            0 => {}
            _ => {
                let before = &chain[i - 1];
                let follows = link.prev.as_deref() == Some(link_hash(before).as_str())
                    && link.signer == before.audience_node
                    && link.holder == format!("{}/{}", before.audience_node, before.audience)
                    && link.exp <= before.exp;
                if !follows {
                    return Err(ChainError::Broken(i));
                }
            }
        }
    }
    let last = chain.last().expect("checked above");
    let (callee_node, callee_plugin) = callee.split_once('/').unwrap_or(("", callee));
    if last.signer != from_node || last.holder != caller || last.audience != callee_plugin || last.audience_node != callee_node {
        return Err(ChainError::WrongEnd);
    }
    Ok(last.identity.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use awm_proto::mesh::CallerEntry;

    fn list(key: &Key, verbs: &[&str]) -> CallerList {
        CallerList {
            service: "journal".into(),
            callers: vec![CallerEntry {
                node: "mizar".into(),
                plugin: "search".into(),
                key: key.public(),
                verbs: verbs.iter().map(|v| v.to_string()).collect(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_listed_key_is_admitted_once_for_what_its_entry_names() {
        let key = Key::generate();
        let body = r#"{"tool":"journal","verb":"get"}"#;
        let h = hello(&key, "mizar", "search", "journal", Op::Call, body);
        let nonces = Nonces::default();
        assert_eq!(admit(&h, body, "journal", &list(&key, &["get"]), Asked::Verb("get"), &nonces), Ok(()));
        assert_eq!(admit(&h, body, "journal", &list(&key, &["get"]), Asked::Verb("get"), &nonces), Err(Refusal::Replay));
        let h = hello(&key, "mizar", "search", "journal", Op::Call, body);
        assert!(matches!(admit(&h, body, "journal", &list(&key, &["post"]), Asked::Verb("get"), &Nonces::default()), Err(Refusal::NotAllowed(_))));
    }

    #[test]
    fn a_hello_signed_by_another_key_or_over_another_body_is_refused() {
        let (key, other) = (Key::generate(), Key::generate());
        let body = "{}";
        let h = hello(&other, "mizar", "search", "journal", Op::Call, body);
        assert!(matches!(admit(&h, body, "journal", &list(&key, &["*"]), Asked::Verb("get"), &Nonces::default()), Err(Refusal::NotAllowed(_))));
        let h = hello(&key, "mizar", "search", "journal", Op::Call, body);
        assert!(matches!(admit(&h, "{\"x\":1}", "journal", &list(&key, &["*"]), Asked::Verb("get"), &Nonces::default()), Err(Refusal::NotAllowed(_))));
        assert!(matches!(admit(&h, body, "search", &list(&key, &["*"]), Asked::Verb("get"), &Nonces::default()), Err(Refusal::WrongService(_))));
    }

    /// `testdata/mesh_golden.json`, which the Python SDK's `test_mesh.py` checks too, so both
    /// SDKs sign and check byte for byte alike.
    #[test]
    fn the_golden_vectors_sign_and_check_as_the_python_sdk_does() {
        let g: serde_json::Value = serde_json::from_str(include_str!("../testdata/mesh_golden.json")).unwrap();
        let s = |v: &serde_json::Value| v.as_str().unwrap().to_string();
        let key = Key::from_seed(&s(&g["key"]["seed"])).unwrap();
        assert_eq!(key.public(), s(&g["key"]["public"]));
        let h: Hello = serde_json::from_value(g["hello"].clone()).unwrap();
        let body = s(&g["hello"]["body"]);
        let text = Hello::signed_text(&h.node, &h.plugin, &h.to, h.op, h.ts, &h.nonce, &sha256_hex(body.as_bytes()));
        assert_eq!(text, s(&g["hello"]["signed_text"]));
        assert_eq!(key.sign(&text), h.sig);

        let c = &g["chain"];
        let keys: NodeKeys = serde_json::from_value(c["nodes"].clone()).unwrap();
        let chain: Vec<Link> = serde_json::from_value(c["links"].clone()).unwrap();
        for (i, link) in chain.iter().enumerate() {
            let signer = Key::from_seed(&s(&c["seeds"][&link.signer])).unwrap();
            assert_eq!(signer.public(), keys[&link.signer]);
            assert_eq!(sign_link(&signer, Link { sig: String::new(), ..link.clone() }).sig, link.sig, "link {i}");
            assert_eq!(link_hash(link), s(&c["hashes"][i]), "link {i}");
        }
        let now = c["now"].as_i64().unwrap();
        let identity = check_chain(&chain, &keys, &s(&c["from_node"]), &s(&c["caller"]), &s(&c["callee"]), now).unwrap();
        assert_eq!(identity, chain[1].identity);
    }

    #[test]
    fn keys_round_trip_through_their_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k/node.key");
        let a = Key::load_or_create(&path).unwrap();
        let b = Key::load_or_create(&path).unwrap();
        assert_eq!(a.public(), b.public());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    fn link(token: &str, signer: &str, holder: &str, audience: &str, audience_node: &str, exp: i64) -> Link {
        Link {
            token: token.into(),
            prev: None,
            signer: signer.into(),
            holder: holder.into(),
            audience: audience.into(),
            audience_node: audience_node.into(),
            identity: serde_json::json!({"session": "s1", "trust": "trusted"}),
            iat: 0,
            exp,
            sig: String::new(),
        }
    }

    #[test]
    fn a_chain_checks_link_by_link() {
        let (mizar, altair) = (Key::generate(), Key::generate());
        let keys: NodeKeys = [("mizar".to_string(), mizar.public()), ("altair".to_string(), altair.public())].into();
        let now = now();
        let token = "awmid1.mizar.abc";
        let first = sign_link(&mizar, link(token, "mizar", "mizar/scope", "scope", "altair", now + 60));
        let chain = vec![first.clone()];
        assert!(check_chain(&chain, &keys, "mizar", "mizar/scope", "altair/scope", now).is_ok());
        assert_eq!(check_chain(&chain, &keys, "altair", "mizar/scope", "altair/scope", now), Err(ChainError::WrongEnd));

        // altair's scope hands on to alcor's journal: altair signs the next link.
        let mut next = link(token, "altair", "altair/scope", "journal", "alcor", now + 30);
        next.prev = Some(link_hash(&first));
        let chain = vec![first.clone(), sign_link(&altair, next.clone())];
        assert!(check_chain(&chain, &keys, "altair", "altair/scope", "alcor/journal", now).is_ok());

        // A node that is not the previous audience's may not extend it, outlive it, nor swap its identity.
        let forged = vec![first.clone(), sign_link(&mizar, Link { signer: "mizar".into(), ..next.clone() })];
        assert_eq!(check_chain(&forged, &keys, "mizar", "altair/scope", "alcor/journal", now), Err(ChainError::Broken(1)));
        let longer = vec![first.clone(), sign_link(&altair, Link { exp: now + 600, ..next.clone() })];
        assert_eq!(check_chain(&longer, &keys, "altair", "altair/scope", "alcor/journal", now), Err(ChainError::Broken(1)));
        let swapped = vec![first.clone(), sign_link(&altair, Link { identity: serde_json::json!({"session": "s2", "trust": "trusted"}), ..next.clone() })];
        assert_eq!(check_chain(&swapped, &keys, "altair", "altair/scope", "alcor/journal", now), Err(ChainError::Broken(1)));

        // Only the minting node signs the first link.
        let minted_elsewhere = vec![sign_link(&altair, link(token, "altair", "altair/scope", "journal", "alcor", now + 60))];
        assert_eq!(check_chain(&minted_elsewhere, &keys, "altair", "altair/scope", "alcor/journal", now), Err(ChainError::Broken(0)));
        let expired = vec![sign_link(&mizar, link(token, "mizar", "mizar/scope", "scope", "altair", now - 1))];
        assert_eq!(check_chain(&expired, &keys, "mizar", "mizar/scope", "altair/scope", now), Err(ChainError::Expired));
    }
}
