//! Google's consent for a new Drive refresh token, in two steps: the page Tony approves, and the
//! address it returns to. Nothing listens at that address. The browser shows an error page
//! there, and the address itself carries Google's answer.

use awm_plugin_sdk::VerbError;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Result, Urls, SCOPE};

const RETURN: &str = "http://localhost:8765/";

/// A consent under way. The answer to another one does not fit it.
pub struct Consent {
    state: String,
    verifier: String,
}

fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub fn begin(urls: &Urls, client_id: &str) -> (String, Consent) {
    let c = Consent { state: random_token(), verifier: random_token() };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(c.verifier.as_bytes()));
    let params = [
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", RETURN),
        ("scope", SCOPE),
        ("state", &c.state),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
    (format!("{}?{}", urls.auth, query.join("&")), c)
}

/// Google's answer to one token request.
pub async fn grant(http: &reqwest::Client, urls: &Urls, form: &[(&str, &str)]) -> Result<Value> {
    let resp = http.post(&urls.token).form(form).send().await?;
    let ok = resp.status().is_success();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if ok {
        return Ok(body);
    }
    let err = body["error"].as_str().unwrap_or("Google gave no token");
    Err(VerbError::new("RefreshError", body["error_description"].as_str().map_or(err.to_string(), |d| format!("{err}: {d}"))))
}

/// The refresh token behind the address Google returned to.
pub async fn finish(http: &reqwest::Client, urls: &Urls, client_id: &str, client_secret: &str, c: &Consent, answer: &str) -> Result<String> {
    let answer = reqwest::Url::parse(answer.trim()).ok().filter(|u| u.as_str().starts_with(RETURN)).ok_or_else(|| awm_chat::value(format!("the answer is the whole address the page returned to, which starts with {RETURN}")))?;
    let get = |k: &str| answer.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    if get("state").as_deref() != Some(c.state.as_str()) {
        return Err(awm_chat::value("that address answers another reconnect: start again without `answer`"));
    }
    if let Some(e) = get("error") {
        return Err(VerbError::runtime(format!("Google refused: {e}")));
    }
    let code = get("code").ok_or_else(|| awm_chat::value("that address holds no code"))?;
    let form = [("grant_type", "authorization_code"), ("code", &code), ("client_id", client_id), ("client_secret", client_secret), ("redirect_uri", RETURN), ("code_verifier", &c.verifier)];
    let body = grant(http, urls, &form).await?;
    if !body["scope"].as_str().unwrap_or_default().split(' ').any(|s| s == SCOPE) {
        return Err(VerbError::runtime("the sign-in left out access to the drive: start again, and tick it on Google's page"));
    }
    body["refresh_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string).ok_or_else(|| VerbError::runtime("Google gave no lasting token: start again"))
}
