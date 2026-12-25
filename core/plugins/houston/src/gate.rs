//! A portal login grants one browser a fixed day of Houston access. Alcor decides approvals separately.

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
const SESSION_S: i64 = 24 * 3600;
const LOGIN_KIND: &str = "portal_login";
pub const SUBJECT: &str = "tony";

/// Epoch seconds, so a test sets the time.
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Why a request may not go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("sign in first")]
    SignIn,
    #[error("this page may not call Houston")]
    Origin,
    #[error("{0}")]
    Grant(String),
}

/// One signed-in browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browser {
    id: String,
    pub until: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    // Legacy files keyed read-only sessions directly by digest. Never promote those sessions.
    #[serde(default)]
    sessions: HashMap<String, i64>,
    #[serde(default)]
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
    revoked: tokio::sync::Notify,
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

fn cookie_header(cookie: &str) -> String {
    format!("{COOKIE}={cookie}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={SESSION_S}")
}

/// `raw` when it is a path on this origin, with no query and no fragment.
fn local_path(raw: &str) -> Option<&str> {
    let ok = raw.starts_with('/') && !raw.starts_with("//") && !raw.contains(['\\', '?', '#']) && !raw.chars().any(char::is_control);
    ok.then_some(raw)
}

impl Gate {
    pub fn open(config: Config, clock: Clock) -> anyhow::Result<Gate> {
        let state = match std::fs::read(&config.state_file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Gate { config, clock, state: Mutex::new(state), revoked: Default::default() })
    }

    fn origin(&self) -> String {
        format!("https://{}", self.config.host)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        crate::util::lock(&self.state)
    }

    /// Where a browser with no sign-in goes to visit `path`.
    pub fn sign_in_url(&self, path: &str) -> String {
        let next = format!("{}{}", self.origin(), local_path(path).unwrap_or("/"));
        let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("next", &next).finish();
        format!("{}/signin?{query}", self.config.approver)
    }

    /// Check a grant in its URL form and spend it.
    fn spend(&self, raw: &str, payload: &Value, now: i64) -> Result<(), Refusal> {
        let refused = |why: &str| Refusal::Grant(why.into());
        let envelope: Value = unb64u(raw).and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| refused("the grant is not readable"))?;
        let expect = Expect { kind: Some(LOGIN_KIND), node: Some(&self.config.node), subject: Some(SUBJECT), payload: Some(payload) };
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
        self.spend(grant, &json!({"site": self.config.host, "return": path}), now)?;
        let cookie = random();
        let mut state = self.state();
        state.sessions.retain(|_, end| *end > now);
        state.sessions.insert(digest(&cookie), now + SESSION_S);
        self.save(&state).map_err(|e| Refusal::Grant(format!("the sign-in could not be kept: {e}")))?;
        Ok((cookie_header(&cookie), path.into()))
    }

    fn save(&self, state: &State) -> std::io::Result<()> {
        let tmp = self.config.state_file.with_extension("tmp");
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        file.write_all(&serde_json::to_vec(state)?)?;
        file.sync_all()?;
        std::fs::rename(tmp, &self.config.state_file)
    }

    /// The signed-in browser behind a request that only reads.
    pub fn may_read(&self, headers: &HeaderMap) -> Result<Browser, Refusal> {
        let id = digest(cookie_of(headers).ok_or(Refusal::SignIn)?);
        let now = (self.clock)();
        let until = self.state().sessions.get(&id).copied().filter(|until| *until > now).ok_or(Refusal::SignIn)?;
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

    /// What stands for this browser's sign-in on the path of `what`, where no cookie arrives. It ends with the sign-in,
    /// and nothing keeps it: each check works it out again.
    pub fn ticket(&self, browser: &Browser, what: &str) -> String {
        digest(&format!("{what}\n{}", browser.id))
    }

    /// Whether `ticket` is a signed-in browser's for `what`. Digests are compared, so the time taken says nothing.
    pub fn admits(&self, ticket: &str, what: &str) -> bool {
        let (now, given) = ((self.clock)(), digest(ticket));
        self.state().sessions.iter().any(|(id, until)| *until > now && digest(&digest(&format!("{what}\n{id}"))) == given)
    }

    /// Revoke just this browser before expiring its cookie.
    pub fn sign_out(&self, browser: &Browser) -> Result<String, Refusal> {
        let mut state = self.state();
        state.sessions.remove(&browser.id);
        self.revoked.notify_waiters();
        self.save(&state).map_err(|e| Refusal::Grant(format!("could not save sign-out: {e}")))?;
        Ok(format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0"))
    }

    /// Drop an open connection when its session ends.
    pub async fn while_signed_in(&self, browser: &Browser, connection: impl std::future::Future<Output = ()>) {
        tokio::select! {
            biased;
            _ = self.ended(browser) => {},
            _ = connection => {},
        }
    }

    /// Stop a stream on expiry or revocation, including sign-out during the upgrade.
    pub async fn ended(&self, browser: &Browser) {
        loop {
            let revoked = self.revoked.notified();
            let remaining = browser.until - (self.clock)();
            if remaining <= 0 || !self.state().sessions.contains_key(&browser.id) {
                return;
            }
            if tokio::time::timeout(std::time::Duration::from_secs(remaining as u64), revoked).await.is_err() {
                return;
            }
        }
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
        pub dir: tempfile::TempDir,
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
            Rig { gate: Gate::open(config, Box::new(move || at.load(Ordering::SeqCst))).unwrap(), now, key, dir }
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
    }

    #[test]
    fn a_sign_in_takes_one_fresh_grant_for_this_site() {
        let rig = Rig::new();
        assert_eq!(rig.gate.may_read(&HeaderMap::new()), Err(Refusal::SignIn));
        let grant = rig.login("g1", HOST);
        assert!(rig.gate.sign_in(&grant, "/other").is_err(), "a grant for another path");
        assert!(rig.gate.sign_in(&grant, "//evil.test").is_err(), "a path that leaves the site");
        let (cookie, _) = rig.gate.sign_in(&grant, "/").unwrap();
        assert!(cookie.starts_with("__Host-houston="));
        assert!(cookie.ends_with("; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=86400"));
        assert_eq!(rig.gate.sign_in(&grant, "/"), Err(Refusal::Grant("the grant is spent".into())));
        assert!(rig.gate.sign_in(&rig.login("g2", "other.test"), "/").is_err(), "a grant for another site");
        assert!(rig.gate.sign_in(&rig.grant("g3", LOGIN_KIND, "elsewhere", json!({"site": HOST, "return": "/"})), "/").is_err());
        let late = rig.login("g4", HOST);
        rig.now.fetch_add(3600, Ordering::SeqCst);
        assert!(rig.gate.sign_in(&late, "/").is_err(), "an expired grant");
    }

    #[tokio::test(start_paused = true)]
    async fn actions_and_connections_expire_one_day_after_sign_in() {
        let rig = Rig::new();
        let headers = rig.signed_in("g1");
        let again = std::fs::read_to_string(&rig.gate.config.state_file).unwrap();
        let cookie = cookie_of(&headers).unwrap();
        assert!(!again.contains(cookie), "the file holds no cookie");
        let kept: State = serde_json::from_str(&again).unwrap();
        assert!(kept.sessions.contains_key(&digest(cookie)));
        rig.now.fetch_add(SESSION_S - 1, Ordering::SeqCst);
        let browser = rig.gate.own_page(&headers).unwrap();
        let start = tokio::time::Instant::now();
        rig.gate.while_signed_in(&browser, std::future::pending()).await;
        assert_eq!(start.elapsed(), std::time::Duration::from_secs(1));
        rig.now.fetch_add(1, Ordering::SeqCst);
        assert_eq!(rig.gate.may_read(&headers), Err(Refusal::SignIn));
    }

    #[test]
    fn sign_out_survives_restart_and_old_sessions_cannot_gain_access() {
        let rig = Rig::new();
        let phone = rig.signed_in("g1");
        let desktop = rig.signed_in("g2");
        let restarted = || {
            let config = Config { host: HOST.into(), node: "here".into(), approver: String::new(), grant_key: rig.gate.config.grant_key, state_file: rig.gate.config.state_file.clone() };
            let at = rig.now.clone();
            Gate::open(config, Box::new(move || at.load(Ordering::SeqCst))).unwrap()
        };
        let gate = restarted();
        let browser = gate.own_page(&phone).unwrap();
        gate.sign_out(&browser).unwrap();
        assert_eq!(restarted().may_read(&phone), Err(Refusal::SignIn));
        assert!(restarted().own_page(&desktop).is_ok());
        let legacy = json!({(browser.id): {"until": browser.until, "nonce": "old"}});
        std::fs::write(&rig.gate.config.state_file, legacy.to_string()).unwrap();
        assert_eq!(restarted().may_read(&phone), Err(Refusal::SignIn));
    }

    #[test]
    fn another_pages_request_is_refused_though_it_carries_the_cookie() {
        let rig = Rig::new();
        let mut headers = rig.signed_in("g1");
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://evil.test"));
        assert_eq!(rig.gate.own_page(&headers), Err(Refusal::Origin));
        headers.remove(header::ORIGIN);
        assert_eq!(rig.gate.own_page(&headers), Err(Refusal::Origin));
        assert!(rig.gate.may_read(&headers).is_ok());
    }
}
