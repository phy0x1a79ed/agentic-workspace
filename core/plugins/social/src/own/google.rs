//! One Google sign-in: a refresh token, the access token it gives, and the consent that replaces
//! it. Drive and calendar share the client, and each keeps a token of its own that opens one scope.
//!
//! Consent takes two steps: the page Tony approves, and the address it returns to. Nothing listens
//! at that address. The browser shows an error page there, and the address itself carries
//! Google's answer.
//!
//! The Google URLs come from `AWM_GOOGLE_TOKEN_URL` and `AWM_GOOGLE_AUTH_URL` when set.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use awm_plugin_sdk::VerbError;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, VerbError>;

const RETURN: &str = "http://localhost:8765/";
/// Refresh an access token this long before Google says it expires.
const TOKEN_MARGIN: Duration = Duration::from_secs(60);

/// What one sign-in opens.
#[derive(Debug)]
pub struct Access {
    /// What it opens, in words: `drive`.
    pub what: &'static str,
    pub scope: &'static str,
    /// What Google's page asks for, completing "Go on only while Google asks for".
    pub asks: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
    /// Empty until the first sign-in.
    pub refresh_token: String,
    /// Where the refresh token is kept, for a reconnect to replace. None when it stands in the config.
    pub token_file: Option<PathBuf>,
}

/// The environment's `key` as a base URL, or `default`.
pub fn url_from_env(key: &str, default: &str) -> String {
    match std::env::var(key) {
        Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
        _ => default.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct Urls {
    pub token: String,
    pub auth: String,
}

impl Urls {
    pub fn from_env() -> Self {
        Self {
            token: url_from_env("AWM_GOOGLE_TOKEN_URL", "https://oauth2.googleapis.com/token"),
            auth: url_from_env("AWM_GOOGLE_AUTH_URL", "https://accounts.google.com/o/oauth2/auth"),
        }
    }
}

#[derive(Default)]
struct Tokens {
    refresh: String,
    /// The access token the refresh token gave, and when it ends.
    live: Option<(String, Instant)>,
}

/// A consent under way. The answer to another one does not fit it.
struct Consent {
    state: String,
    verifier: String,
}

pub struct Google {
    name: String,
    access: &'static Access,
    client_id: String,
    client_secret: String,
    token_file: Option<PathBuf>,
    urls: Urls,
    pub http: reqwest::Client,
    tokens: Mutex<Tokens>,
    consent: Mutex<Option<Consent>>,
}

fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

fn save_token(file: &Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let new = file.with_extension("new");
    std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&new)?.write_all(format!("{token}\n").as_bytes())?;
    std::fs::rename(new, file)
}

async fn http_error(resp: Response) -> VerbError {
    let status = resp.status();
    let url = resp.url().to_string();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let reason = body["error"]["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("").to_string());
    VerbError::new("HttpError", format!("<HttpError {} when requesting {url} returned \"{reason}\">", status.as_u16()))
}

impl Google {
    /// The sign-in of the account table `name`. Nothing is checked until it is used.
    pub fn new(name: &str, access: &'static Access, c: Credentials, urls: Urls) -> anyhow::Result<Self> {
        Ok(Self {
            name: name.to_string(),
            access,
            client_id: c.client_id,
            client_secret: c.client_secret,
            token_file: c.token_file,
            urls,
            http: reqwest::Client::builder().build()?,
            tokens: Mutex::new(Tokens { refresh: c.refresh_token, live: None }),
            consent: Mutex::default(),
        })
    }

    /// Send with a bearer token, refreshing it once on a 401. A non-2xx (but 308) is `HttpError`.
    pub async fn send(&self, build: impl Fn() -> RequestBuilder) -> Result<Response> {
        let tok = self.token(None).await?;
        let mut resp = build().bearer_auth(&tok).send().await?;
        if resp.status() == StatusCode::UNAUTHORIZED {
            let fresh = self.token(Some(&tok)).await?;
            resp = build().bearer_auth(&fresh).send().await?;
        }
        if resp.status().is_success() || resp.status() == StatusCode::PERMANENT_REDIRECT {
            Ok(resp)
        } else {
            Err(http_error(resp).await)
        }
    }

    /// A live access token. `stale` is one the API just refused, so it is never handed back.
    async fn token(&self, stale: Option<&str>) -> Result<String> {
        let mut slot = self.tokens.lock().await;
        if let Some((tok, until)) = slot.live.as_ref() {
            if Some(tok.as_str()) != stale && Instant::now() < *until {
                return Ok(tok.clone());
            }
        }
        if slot.refresh.is_empty() {
            return Err(VerbError::runtime(format!("{} {:?} is not signed in: `reconnect` it", self.access.what, self.name)));
        }
        let form = [("grant_type", "refresh_token"), ("client_id", &self.client_id), ("client_secret", &self.client_secret), ("refresh_token", &slot.refresh)];
        let body = self.grant(&form).await?;
        let Some(tok) = body["access_token"].as_str() else {
            return Err(VerbError::new("RefreshError", "No access token in response."));
        };
        let ttl = Duration::from_secs(body["expires_in"].as_u64().unwrap_or(3600));
        slot.live = Some((tok.to_string(), Instant::now() + ttl.saturating_sub(TOKEN_MARGIN)));
        Ok(tok.to_string())
    }

    /// Google's answer to one token request.
    async fn grant(&self, form: &[(&str, &str)]) -> Result<Value> {
        let resp = self.http.post(&self.urls.token).form(form).send().await?;
        let ok = resp.status().is_success();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if ok {
            return Ok(body);
        }
        let err = body["error"].as_str().unwrap_or("Google gave no token");
        Err(VerbError::new("RefreshError", body["error_description"].as_str().map_or(err.to_string(), |d| format!("{err}: {d}"))))
    }

    /// Use another refresh token, and give back the one it replaces.
    async fn swap_refresh(&self, refresh: String) -> String {
        std::mem::replace(&mut *self.tokens.lock().await, Tokens { refresh, live: None }).refresh
    }

    /// Without `answer`, the page Tony approves. With it, the sign-in replaces the old one once
    /// `probe` answers with it.
    pub async fn reconnect(&self, answer: Option<&str>, probe: impl Future<Output = Result<()>>) -> Result<Value> {
        let what = self.access.what;
        let file = self.token_file.as_ref().ok_or_else(|| VerbError::runtime(format!("{what} {:?} keeps its token inside social.toml, where nothing can replace it", self.name)))?;
        let mut consent = self.consent.lock().await;
        let Some(answer) = answer else {
            let (url, new) = self.begin();
            *consent = Some(new);
            return Ok(json!({"url": url, "next": format!("Open `url` in Tony's browser on alcor, in the Google account that owns this {what}. Go on only while Google asks for {}, and leave the approval to Tony. The page then goes to an address that fails to load, which is expected. Call reconnect again with that whole address as `answer`.", self.access.asks)}));
        };
        let under_way = consent.as_ref().ok_or_else(|| awm_chat::value("no reconnect is under way: start one without `answer`"))?;
        let token = self.finish(under_way, answer).await?;
        *consent = None;
        let old = self.swap_refresh(token.clone()).await;
        if let Err(e) = probe.await {
            self.swap_refresh(old).await;
            return Err(VerbError::runtime(format!("that sign-in does not open this {what}, so the old one stays. Is it the right Google account? {}", e.message)));
        }
        save_token(file, &token).map_err(|e| VerbError::runtime(format!("the {what} works until social restarts, and its new token was not saved to {}: {e}", file.display())))?;
        Ok(json!({"ok": true, "connected": self.name}))
    }

    fn begin(&self) -> (String, Consent) {
        let c = Consent { state: random_token(), verifier: random_token() };
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(c.verifier.as_bytes()));
        let params = [
            ("response_type", "code"),
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", RETURN),
            ("scope", self.access.scope),
            ("state", &c.state),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
        (format!("{}?{}", self.urls.auth, query.join("&")), c)
    }

    /// The refresh token behind the address Google returned to.
    async fn finish(&self, c: &Consent, answer: &str) -> Result<String> {
        let answer = reqwest::Url::parse(answer.trim()).ok().filter(|u| u.as_str().starts_with(RETURN)).ok_or_else(|| awm_chat::value(format!("the answer is the whole address the page returned to, which starts with {RETURN}")))?;
        let get = |k: &str| answer.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
        if get("state").as_deref() != Some(c.state.as_str()) {
            return Err(awm_chat::value("that address answers another reconnect: start again without `answer`"));
        }
        if let Some(e) = get("error") {
            return Err(VerbError::runtime(format!("Google refused: {e}")));
        }
        let code = get("code").ok_or_else(|| awm_chat::value("that address holds no code"))?;
        let form = [("grant_type", "authorization_code"), ("code", &code), ("client_id", &self.client_id), ("client_secret", &self.client_secret), ("redirect_uri", RETURN), ("code_verifier", &c.verifier)];
        let body = self.grant(&form).await?;
        if !body["scope"].as_str().unwrap_or_default().split(' ').any(|s| s == self.access.scope) {
            return Err(VerbError::runtime(format!("the sign-in left out access to the {}: start again, and tick it on Google's page", self.access.what)));
        }
        body["refresh_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string).ok_or_else(|| VerbError::runtime("Google gave no lasting token: start again"))
    }
}
