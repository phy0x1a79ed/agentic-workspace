//! Who may read and who may act (DECISIONS.md § deneb-endpoint, § cases/files-and-terminal).
//!
//! alcor does the passkey and signs a grant, and this server checks it offline against alcor's
//! key. A `portal_login` grant signs a browser in for 12 hours, which lets it read. A
//! `houston_act` grant opens that browser's lock, which lets it act until one hour after its last
//! action. Only a digest of a browser's cookie is kept, and locks live in memory, so a restart
//! closes them.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

use awm_trust::grant::{b64u, unb64u, verify_grant, Expect};
use axum::http::{header, HeaderMap};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "__Host-houston";
pub const CALLBACK: &str = "/__auth/portal";
pub const SIGN_IN_S: i64 = 12 * 3600;
pub const LOCK_S: i64 = 3600;
const LOGIN_KIND: &str = "portal_login";
const ACT_KIND: &str = "houston_act";
const SUBJECT: &str = "tony";

/// Epoch seconds, so a test sets the time.
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Why a request may not go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("sign in first")]
    SignIn,
    #[error("the lock is closed")]
    Locked,
    #[error("this page may not call Houston")]
    Origin,
    #[error("{0}")]
    Grant(String),
}

/// One signed-in browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    pub id: String,
    pub until: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Lock {
    pub open: bool,
    /// Epoch seconds at which the lock closes by itself.
    pub until: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SignIn {
    until: i64,
    /// What alcor signs into this browser's unlock grant, so another browser cannot use it.
    nonce: String,
}

#[derive(Default)]
struct State {
    /// By the hex SHA-256 of the cookie.
    sign_ins: HashMap<String, SignIn>,
    locks: HashMap<String, i64>,
    /// Each spent grant, until it expires.
    spent: HashMap<String, i64>,
}

/// Where Houston is reached, and whose grants it takes.
pub struct Config {
    /// The host browsers use, which is the `site` of each grant.
    pub host: String,
    pub node: String,
    /// alcor's approver, `https://auth…`.
    pub approver: String,
    pub grant_key: [u8; 32],
    pub state_file: PathBuf,
}

pub struct Gate {
    config: Config,
    clock: Clock,
    state: Mutex<State>,
}

fn random() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    b64u(&bytes)
}

fn digest(cookie: &str) -> String {
    hex::encode(Sha256::digest(cookie.as_bytes()))
}

fn cookie_of(headers: &HeaderMap) -> Option<&str> {
    let parts = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    parts.filter_map(|kv| kv.trim().split_once('=')).find_map(|(k, v)| (k == COOKIE).then_some(v))
}

/// `raw` when it is a path on this origin, with no query and no fragment.
fn local_path(raw: &str) -> Option<&str> {
    let ok = raw.starts_with('/') && !raw.starts_with("//") && !raw.contains(['\\', '?', '#']) && !raw.chars().any(char::is_control);
    ok.then_some(raw)
}

impl Gate {
    pub fn open(config: Config, clock: Clock) -> anyhow::Result<Gate> {
        let sign_ins = match std::fs::read(&config.state_file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Gate { config, clock, state: Mutex::new(State { sign_ins, ..State::default() }) })
    }

    fn origin(&self) -> String {
        format!("https://{}", self.config.host)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where a browser with no sign-in goes to visit `path`.
    pub fn sign_in_url(&self, path: &str) -> String {
        let next = format!("{}{}", self.origin(), local_path(path).unwrap_or("/"));
        let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("next", &next).finish();
        format!("{}/signin?{query}", self.config.approver)
    }

    /// alcor's page for the tap that opens `browser`'s lock.
    pub fn unlock_url(&self, browser: &Browser) -> String {
        let nonce = self.state().sign_ins.get(&browser.id).map(|s| s.nonce.clone()).unwrap_or_default();
        let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("site", &self.config.host).append_pair("nonce", &nonce).finish();
        format!("{}/act?{query}", self.config.approver)
    }

    /// Check a grant in its URL form and spend it.
    fn spend(&self, raw: &str, kind: &str, payload: &Value, now: i64) -> Result<(), Refusal> {
        let refused = |why: &str| Refusal::Grant(why.into());
        let envelope: Value = unb64u(raw).and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| refused("the grant is not readable"))?;
        let expect = Expect { kind: Some(kind), node: Some(&self.config.node), subject: Some(SUBJECT), payload: Some(payload) };
        let body = verify_grant(&envelope, &self.config.grant_key, &expect, now).map_err(|e| refused(&e.to_string()))?;
        let id = body["grant_id"].as_str().filter(|id| !id.is_empty()).ok_or_else(|| refused("the grant has no id"))?;
        let not_after = body["not_after"].as_i64().ok_or_else(|| refused("the grant has no end"))?;
        let mut state = self.state();
        state.spent.retain(|_, end| *end >= now);
        match state.spent.insert(id.into(), not_after) {
            Some(_) => Err(refused("the grant is spent")),
            None => Ok(()),
        }
    }

    /// Alcor's way back: the cookie to set, and the local path to go on to.
    pub fn sign_in(&self, grant: &str, next: &str) -> Result<(String, String), Refusal> {
        let path = local_path(next).ok_or_else(|| Refusal::Grant("next is not a path here".into()))?;
        let now = (self.clock)();
        self.spend(grant, LOGIN_KIND, &json!({"site": self.config.host, "return": path}), now)?;
        let cookie = random();
        let mut state = self.state();
        state.sign_ins.retain(|_, s| s.until > now);
        state.sign_ins.insert(digest(&cookie), SignIn { until: now + SIGN_IN_S, nonce: random() });
        self.save(&state.sign_ins).map_err(|e| Refusal::Grant(format!("the sign-in could not be kept: {e}")))?;
        Ok((format!("{COOKIE}={cookie}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={SIGN_IN_S}"), path.into()))
    }

    fn save(&self, sign_ins: &HashMap<String, SignIn>) -> std::io::Result<()> {
        let tmp = self.config.state_file.with_extension("tmp");
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        file.write_all(&serde_json::to_vec(sign_ins)?)?;
        file.sync_all()?;
        std::fs::rename(tmp, &self.config.state_file)
    }

    /// The signed-in browser behind a request that only reads.
    pub fn may_read(&self, headers: &HeaderMap) -> Result<Browser, Refusal> {
        let id = digest(cookie_of(headers).ok_or(Refusal::SignIn)?);
        let now = (self.clock)();
        let until = self.state().sign_ins.get(&id).map(|s| s.until).filter(|until| *until > now).ok_or(Refusal::SignIn)?;
        Ok(Browser { id, until })
    }

    /// The browser behind a request that changes something here: signed in, and from Houston's own
    /// page, because another page's request carries the cookie too. A WebSocket counts, because no
    /// browser rule keeps another page from reading one.
    pub fn own_page(&self, headers: &HeaderMap) -> Result<Browser, Refusal> {
        let browser = self.may_read(headers)?;
        let own = headers.get(header::ORIGIN).is_some_and(|o| o.as_bytes() == self.origin().as_bytes());
        own.then_some(browser).ok_or(Refusal::Origin)
    }

    /// The browser behind an act. A success moves the lock's end to an hour from now.
    pub fn may_act(&self, headers: &HeaderMap) -> Result<Browser, Refusal> {
        let browser = self.own_page(headers)?;
        let now = (self.clock)();
        let mut state = self.state();
        let until = state.locks.get_mut(&browser.id).filter(|until| **until > now).ok_or(Refusal::Locked)?;
        *until = now + LOCK_S;
        Ok(browser)
    }

    /// An act that arrives on a connection already open: the lock moves to an hour from now, or the answer is false.
    pub fn touch(&self, browser: &Browser) -> bool {
        let now = (self.clock)();
        let mut state = self.state();
        match state.locks.get_mut(&browser.id).filter(|until| **until > now && browser.until > now) {
            Some(until) => {
                *until = now + LOCK_S;
                true
            }
            None => false,
        }
    }

    pub fn unlock(&self, browser: &Browser, grant: &str) -> Result<Lock, Refusal> {
        let now = (self.clock)();
        let nonce = self.state().sign_ins.get(&browser.id).map(|s| s.nonce.clone()).ok_or(Refusal::SignIn)?;
        self.spend(grant, ACT_KIND, &json!({"site": self.config.host, "nonce": nonce}), now)?;
        self.state().locks.insert(browser.id.clone(), now + LOCK_S);
        Ok(self.lock_of(browser))
    }

    pub fn close_lock(&self, browser: &Browser) -> Lock {
        self.state().locks.remove(&browser.id);
        self.lock_of(browser)
    }

    pub fn lock_of(&self, browser: &Browser) -> Lock {
        let now = (self.clock)();
        let until = self.state().locks.get(&browser.id).copied().filter(|until| *until > now && browser.until > now);
        Lock { open: until.is_some(), until }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use awm_trust::grant::{payload_digest, sign_envelope};
    use axum::http::HeaderValue;
    use ed25519_dalek::SigningKey;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    const HOST: &str = "houston.example.test";

    /// A gate at a clock the test moves, with the key alcor would sign with.
    pub struct Rig {
        pub gate: Gate,
        pub now: Arc<AtomicI64>,
        key: SigningKey,
        _dir: tempfile::TempDir,
    }

    impl Rig {
        pub fn new() -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let key = SigningKey::from_bytes(&[7; 32]);
            let now = Arc::new(AtomicI64::new(1_000_000));
            let config = Config {
                host: HOST.into(),
                node: "here".into(),
                approver: "https://auth.example.test".into(),
                grant_key: key.verifying_key().to_bytes(),
                state_file: dir.path().join("sign-ins.json"),
            };
            let at = now.clone();
            Rig { gate: Gate::open(config, Box::new(move || at.load(Ordering::SeqCst))).unwrap(), now, key, _dir: dir }
        }

        fn grant(&self, id: &str, kind: &str, node: &str, payload: Value) -> String {
            let now = self.now.load(Ordering::SeqCst);
            let body = json!({"grant_id": id, "request_id": "", "kind": kind, "node": node, "subject": SUBJECT,
                              "payload_sha256": payload_digest(&payload), "not_before": now, "not_after": now + 60, "approved_by_device": "d"});
            b64u(serde_json::to_string(&sign_envelope(&self.key, "grant", body)).unwrap().as_bytes())
        }

        fn login(&self, id: &str, site: &str) -> String {
            self.grant(id, LOGIN_KIND, "here", json!({"site": site, "return": "/"}))
        }

        /// The headers of a browser that signed in, as its own page sends them.
        pub fn signed_in(&self, id: &str) -> HeaderMap {
            let (cookie, next) = self.gate.sign_in(&self.login(id, HOST), "/").unwrap();
            assert_eq!(next, "/");
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, HeaderValue::from_str(cookie.split(';').next().unwrap()).unwrap());
            headers.insert(header::ORIGIN, HeaderValue::from_static("https://houston.example.test"));
            headers
        }

        /// The grant alcor's page would hand this browser after a tap.
        pub fn act_grant(&self, id: &str, headers: &HeaderMap) -> String {
            let url = self.gate.unlock_url(&self.gate.may_read(headers).unwrap());
            let nonce = url::Url::parse(&url).unwrap().query_pairs().find(|(k, _)| k == "nonce").unwrap().1.into_owned();
            self.grant(id, ACT_KIND, "here", json!({"site": HOST, "nonce": nonce}))
        }

        pub fn unlock(&self, id: &str, headers: &HeaderMap) -> Result<Lock, Refusal> {
            let browser = self.gate.may_read(headers).unwrap();
            self.gate.unlock(&browser, &self.act_grant(id, headers))
        }
    }

    #[test]
    fn a_sign_in_takes_one_fresh_grant_for_this_site() {
        let rig = Rig::new();
        assert_eq!(rig.gate.may_read(&HeaderMap::new()), Err(Refusal::SignIn));
        let grant = rig.login("g1", HOST);
        assert!(rig.gate.sign_in(&grant, "/other").is_err(), "a grant for another path");
        assert!(rig.gate.sign_in(&grant, "//evil.test").is_err(), "a path that leaves the site");
        assert!(rig.gate.sign_in(&grant, "/").is_ok());
        assert_eq!(rig.gate.sign_in(&grant, "/"), Err(Refusal::Grant("the grant is spent".into())));
        assert!(rig.gate.sign_in(&rig.login("g2", "other.test"), "/").is_err(), "a grant for another site");
        assert!(rig.gate.sign_in(&rig.grant("g3", LOGIN_KIND, "elsewhere", json!({"site": HOST, "return": "/"})), "/").is_err());
        let late = rig.login("g4", HOST);
        rig.now.fetch_add(3600, Ordering::SeqCst);
        assert!(rig.gate.sign_in(&late, "/").is_err(), "an expired grant");
    }

    #[test]
    fn a_sign_in_lasts_twelve_hours_and_survives_a_restart() {
        let rig = Rig::new();
        let headers = rig.signed_in("g1");
        let again = std::fs::read_to_string(&rig.gate.config.state_file).unwrap();
        let cookie = cookie_of(&headers).unwrap();
        assert!(!again.contains(cookie), "the file holds no cookie");
        let kept: HashMap<String, SignIn> = serde_json::from_str(&again).unwrap();
        assert!(kept.contains_key(&digest(cookie)));
        rig.now.fetch_add(SIGN_IN_S - 1, Ordering::SeqCst);
        assert!(rig.gate.may_read(&headers).is_ok());
        rig.now.fetch_add(1, Ordering::SeqCst);
        assert_eq!(rig.gate.may_read(&headers), Err(Refusal::SignIn));
    }

    #[test]
    fn acting_needs_this_browsers_own_tap_and_ends_an_hour_after_the_last_act() {
        let rig = Rig::new();
        let (phone, desktop) = (rig.signed_in("g1"), rig.signed_in("g2"));
        assert_eq!(rig.gate.may_act(&phone), Err(Refusal::Locked));
        let desktop_browser = rig.gate.may_read(&desktop).unwrap();
        assert!(rig.gate.unlock(&desktop_browser, &rig.act_grant("g3", &phone)).is_err(), "the phone's tap on the desktop");
        assert!(rig.gate.unlock(&desktop_browser, &rig.login("g4", HOST)).is_err(), "a sign-in is not a tap");
        assert!(rig.unlock("g5", &phone).unwrap().open);
        assert_eq!(rig.gate.may_act(&desktop), Err(Refusal::Locked));
        for _ in 0..3 {
            rig.now.fetch_add(LOCK_S - 1, Ordering::SeqCst);
            assert!(rig.gate.may_act(&phone).is_ok(), "each act moves the end");
        }
        rig.now.fetch_add(LOCK_S, Ordering::SeqCst);
        assert_eq!(rig.gate.may_act(&phone), Err(Refusal::Locked));
        assert!(rig.unlock("g6", &phone).unwrap().open);
        let browser = rig.gate.may_read(&phone).unwrap();
        assert_eq!(rig.gate.close_lock(&browser), Lock { open: false, until: None });
        assert_eq!(rig.gate.may_act(&phone), Err(Refusal::Locked));
    }

    #[test]
    fn another_pages_request_is_refused_though_it_carries_the_cookie() {
        let rig = Rig::new();
        let mut headers = rig.signed_in("g1");
        rig.unlock("g2", &headers).unwrap();
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
        assert_eq!(rig.gate.may_act(&headers), Err(Refusal::Origin));
        headers.remove(header::ORIGIN);
        assert_eq!(rig.gate.own_page(&headers), Err(Refusal::Origin));
        assert!(rig.gate.may_read(&headers).is_ok());
    }
}
