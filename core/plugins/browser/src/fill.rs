//! Sign in on one page with a login the agent never sees. The caller hands over a tab no agent
//! can reach, and gives it to the agent only once [`traces`] finds no secret on it.
//!
//! The scripts return what the page shows and take no secret, because a script's source stays
//! readable through DevTools. The secret travels as typed input alone.

use std::collections::HashSet;
use std::time::Duration;

use awm_cdp::page::{key, Page};
use awm_cdp::seat::BookError;
use awm_cdp::CdpError;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use tokio::time::Instant;

/// A login out of the vault. It has no Debug, so no log line can print it.
#[derive(Clone)]
pub struct Login {
    pub username: String,
    pub password: String,
}

/// Whether a page on this host may take the login.
pub trait Site: Send + Sync {
    fn check<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<(), String>>;
}

#[derive(Debug, PartialEq)]
pub enum End {
    /// The page took the login and shows no sign-in form any more.
    In,
    /// The page asks for a code.
    Code,
    /// The site refused the login, in its own words.
    Refused(String),
    /// The page took no login, and why.
    Stuck(String),
}

pub const POLL: Duration = Duration::from_millis(250);
pub const SETTLED: Duration = Duration::from_millis(1500);
/// How long a page may show no change after Enter before its button is pressed instead.
const PRESS: Duration = Duration::from_secs(3);
/// How long an emptied password field may wait for the site's answer before it counts as a refusal.
const EMPTIED: Duration = Duration::from_secs(8);
pub const NO_FORM: Duration = Duration::from_secs(12);
const LIMIT: Duration = Duration::from_secs(40);
const ANSWER: Duration = Duration::from_secs(5);

/// What each script over a page starts with: its elements, how to tell what shows, and the site's
/// own words of refusal. `deep` also walks into frames of the page's own origin.
pub const PAGE_JS: &str = r#"
  const all = [], frames = [];
  const walk = (root) => { for (const e of root.querySelectorAll('*')) {
    all.push(e);
    if (e.shadowRoot) walk(e.shadowRoot);
    if (e.tagName === 'IFRAME') { frames.push(e); try { if (deep && e.contentDocument) walk(e.contentDocument); } catch {} }
  } };
  walk(document);
  const shown = (e) => { const r = e.getBoundingClientRect(), s = getComputedStyle(e);
    return r.width > 1 && r.height > 1 && s.visibility !== 'hidden' && !e.closest('[aria-hidden=true]'); };
  const auto = (e) => (e.getAttribute('autocomplete') || '').toLowerCase();
  const words = (e) => [e.name, e.id, e.placeholder, e.getAttribute('aria-label'), ...[...(e.labels || [])].map((l) => l.innerText)].join(' ').toLowerCase();
  const refusal = (said) => all.filter((e) => e.matches('[role=alert],[aria-live],[class*=error i],[class*=alert i],[class*=invalid i],[id*=error i]') && shown(e))
    .map((e) => (e.innerText || '').replace(/\s+/g, ' ').trim()).find((t) => t && t.length < 400 && said.test(t)) || '';
  const active = () => { let a = document.activeElement;
    for (;;) { const next = a && (a.shadowRoot ? a.shadowRoot.activeElement : a.tagName === 'IFRAME' && a.contentDocument ? a.contentDocument.activeElement : null); if (!next) return a; a = next; } };
  const focus = (e) => { e.scrollIntoView({block: 'center'}); e.focus(); if (e.select) e.select(); return active() === e; };
"#;

/// The page's sign-in state. `act` first focuses the `user`, `pass` or `code` field, or presses
/// the form's button.
const LOOK_JS: &str = r#"
  const inputs = all.filter((e) => e.tagName === 'INPUT' && !e.disabled && !e.readOnly && shown(e));
  const isCode = (e) => auto(e).includes('one-time-code') || (['text', 'tel', 'number', 'password'].includes(e.type)
    && /otp|one.?time|2fa|mfa|totp|passcode|verif\w* ?code|(security|auth\w*|login|access|digit|sms|email) ?code|enter (the |your )?code/.test(words(e)));
  const code = inputs.find(isCode);
  const secrets = inputs.filter((e) => e.type === 'password' && !isCode(e));
  const pass = secrets.find((e) => auto(e).includes('current-password')) || (secrets.length === 1 && !auto(secrets[0]).includes('new-password') ? secrets[0] : undefined);
  const texts = inputs.filter((e) => ['text', 'email', 'tel'].includes(e.type) && !isCode(e));
  const before = pass ? texts.filter((e) => e.form === pass.form && (e.compareDocumentPosition(pass) & 4)) : [];
  const user = texts.find((e) => /username|email/.test(auto(e))) || before[before.length - 1]
    || texts.find((e) => e.type === 'email' || /user|e-?mail|log.?in|account|identifier|phone/.test(words(e)));
  const bad = refusal(/incorrect|invalid|wrong|n.t match|not match|not recogni|n.t recogni|n.t find|no account|not found|try again|failed|locked|too many|denied/i);
  let did = false;
  const field = {user, pass, code}[act];
  if (field) did = focus(field);
  if (act === 'press') {
    const from = pass || code || user, form = from && from.form;
    const buttons = all.filter((e) => e.matches('button,input[type=submit],[role=button]') && !e.disabled && shown(e));
    const b = buttons.find((e) => form && e.form === form && e.type === 'submit')
      || buttons.find((e) => /^(sign ?in|log ?in|continue|next|submit|verify|confirm)\b/i.test((e.innerText || e.value || '').trim()));
    if (b) { b.click(); did = true; }
  }
  return {host: location.hostname, https: location.protocol === 'https:', url: location.href, page: performance.timeOrigin, ready: document.readyState === 'complete',
    user: !!user, pass: !!pass, code: !!code, new_password: !pass && secrets.length > 0, length: field ? field.value.length : pass ? pass.value.length : 0, bad, did,
    captcha: frames.some((f) => shown(f) && /captcha|challenges\.cloudflare/i.test(f.src) && !/size=invisible/.test(f.src))};
"#;

/// Everything a page holds that a later read could show.
pub const TRACES_JS: &str = r#"(() => {
  const out = [location.href, document.title];
  const walk = (root) => { for (const e of root.querySelectorAll('*')) {
    if (typeof e.value === 'string') out.push(e.value);
    if (e.shadowRoot) { out.push(e.shadowRoot.innerHTML); walk(e.shadowRoot); }
    if (e.tagName === 'IFRAME') { try { if (e.contentDocument) { out.push(e.contentDocument.documentElement.outerHTML); walk(e.contentDocument); } } catch {} }
  } };
  out.push(document.documentElement.outerHTML); walk(document);
  for (const s of ['localStorage', 'sessionStorage']) { try { out.push(...Object.values(window[s])); } catch {} }
  return out.join('\n');
})()"#;

const TEXT_JS: &str = "(document.body ? document.body.innerText : '').replace(/\\s+/g, ' ').trim().slice(0, 600)";

/// Run a script. None while the page navigates or a dialog holds it, which this dismisses.
async fn eval(pg: &dyn Page, expression: &str) -> Result<Option<Value>, BookError> {
    eval_in(pg, None, expression).await
}

/// [`eval`] in one frame's own script world, or in the page's.
pub async fn eval_in(pg: &dyn Page, world: Option<i64>, expression: &str) -> Result<Option<Value>, BookError> {
    let mut params = json!({"expression": expression, "returnByValue": true});
    if let Some(w) = world {
        params["contextId"] = json!(w);
    }
    let run = pg.send("Runtime.evaluate", params);
    match tokio::time::timeout(ANSWER, run).await {
        Ok(Ok(out)) if out.get("exceptionDetails").is_none() => Ok(Some(out["result"]["value"].clone())),
        Ok(Ok(_)) | Ok(Err(CdpError::Method { .. })) => Ok(None),
        Ok(Err(e)) => Err(e.into()),
        Err(_) => {
            dismiss(pg).await;
            Ok(None)
        }
    }
}

async fn dismiss(pg: &dyn Page) {
    let _ = tokio::time::timeout(ANSWER, pg.send("Page.handleJavaScriptDialog", json!({"accept": true}))).await;
}

/// Send the form. An alert the page raises on it holds the key press until it is dismissed.
async fn enter(pg: &dyn Page) -> Result<(), BookError> {
    match tokio::time::timeout(ANSWER, key(pg, "Enter")).await {
        Ok(r) => r.map(|_| ()),
        Err(_) => {
            dismiss(pg).await;
            Ok(())
        }
    }
}

async fn look(pg: &dyn Page, act: &str) -> Result<Option<Value>, BookError> {
    eval(pg, &format!("((act) => {{ const deep = true; {PAGE_JS} {LOOK_JS} }})({})", json!(act))).await
}

/// Type `text` into a field. False when the page did not take it, or moved to another host.
async fn put(pg: &dyn Page, host: &str, field: &str, text: &str) -> Result<bool, BookError> {
    let there = |v: &Option<Value>| v.as_ref().is_some_and(|v| v["did"] == json!(true) && v["https"] == json!(true) && v["host"] == json!(host));
    if !there(&look(pg, field).await?) {
        return Ok(false);
    }
    pg.send("Input.insertText", json!({"text": text})).await?;
    let after = look(pg, field).await?;
    Ok(there(&after) && after.is_some_and(|v| v["length"].as_u64() == Some(text.encode_utf16().count() as u64)))
}

/// Ready a fresh tab: input reaches it in the background, and no service worker answers for the site.
pub async fn prepare(pg: &dyn Page) -> Result<(), BookError> {
    pg.send("Page.enable", json!({})).await?;
    pg.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true})).await?;
    pg.send("Network.enable", json!({})).await?;
    pg.send("Network.setBypassServiceWorker", json!({"bypass": true})).await?;
    Ok(())
}

#[derive(PartialEq, Clone, Copy)]
enum Step {
    Start,
    User,
    Sent,
}

/// Fill the login, or the `code` a page that already took the login waits for, and send it.
pub async fn sign_in(pg: &dyn Page, site: &dyn Site, login: &Login, code: Option<&str>) -> Result<End, BookError> {
    let stuck = |why: &str| Ok(End::Stuck(why.to_string()));
    let (start, mut allowed) = (Instant::now(), HashSet::<String>::new());
    let (mut step, mut code) = (if code.is_some() { Step::Sent } else { Step::Start }, code);
    // The page as it was when the last field went in, and since when.
    let (mut sent, mut since, mut pressed) = (Value::Null, start, false);
    let (mut same, mut same_since) = (Value::Null, start);
    let mut captcha = false;
    while start.elapsed() < LIMIT {
        tokio::time::sleep(POLL).await;
        let Some(v) = look(pg, "").await? else { continue };
        let on = |k: &str| v[k] == json!(true);
        if v["url"].as_str().is_some_and(|u| u == "about:blank") || !on("ready") {
            continue;
        }
        captcha = on("captcha");
        let now = json!([v["url"], v["page"], v["user"], v["pass"], v["code"]]);
        if now != same {
            (same, same_since) = (now, Instant::now());
        }
        let host = v["host"].as_str().unwrap_or_default().to_string();
        let wants = on("code") && step != Step::Start || on("pass") && step != Step::Sent || on("user") && step == Step::Start;
        if wants && !allowed.contains(&host) {
            if !on("https") {
                return stuck("the page is not https");
            }
            if let Err(why) = site.check(&host).await {
                return Ok(End::Stuck(why));
            }
            allowed.insert(host.clone());
        }
        let bad = v["bad"].as_str().unwrap_or_default();
        let moved = v["page"] != sent["page"];
        let news = !bad.is_empty() && (moved || v["bad"] != sent["bad"]);
        let refusal = |bad: &str| {
            let busy = ["too many", "captcha", "robot"].iter().any(|w| bad.to_lowercase().contains(w));
            Ok(if busy { End::Stuck(bad.to_string()) } else { End::Refused(bad.to_string()) })
        };

        if on("new_password") && step != Step::Sent {
            return stuck("the page asks for a new password, not for a sign-in");
        }
        if on("code") && step != Step::Start {
            let Some(c) = code.take() else {
                if sent["code"] == json!(true) {
                    // The page still shows a code field after a code went in.
                    if since.elapsed() < SETTLED {
                        continue;
                    }
                    if news {
                        return Ok(End::Stuck(format!("the site refused the code: {bad}")));
                    }
                    if !moved && since.elapsed() < PRESS * 2 {
                        if since.elapsed() >= PRESS && !pressed {
                            pressed = true;
                            look(pg, "press").await?;
                        }
                        continue;
                    }
                }
                return Ok(End::Code);
            };
            if !put(pg, &host, "code", c).await? {
                return stuck("the page did not take the code");
            }
            (sent, since, pressed) = (v.clone(), Instant::now(), false);
            enter(pg).await?;
            continue;
        }
        if step == Step::Sent && !on("pass") {
            if same_since.elapsed() >= SETTLED && since.elapsed() >= SETTLED {
                return Ok(End::In);
            }
            continue;
        }
        if step != Step::Sent && on("pass") {
            if on("user") && step == Step::Start && !login.username.is_empty() && !put(pg, &host, "user", &login.username).await? {
                return stuck("the page did not take the user name");
            }
            if !put(pg, &host, "pass", &login.password).await? {
                return stuck("the page did not take the password");
            }
            (step, sent, since, pressed) = (Step::Sent, v.clone(), Instant::now(), false);
            enter(pg).await?;
            continue;
        }
        if step == Step::Start && on("user") {
            if !put(pg, &host, "user", &login.username).await? {
                return stuck("the page did not take the user name");
            }
            (step, sent, since, pressed) = (Step::User, v.clone(), Instant::now(), false);
            enter(pg).await?;
            continue;
        }
        if step == Step::Start {
            if start.elapsed() >= NO_FORM {
                return stuck("the page shows no sign-in form awm can fill");
            }
            continue;
        }
        // The form is still there after it was sent.
        if since.elapsed() >= SETTLED && news {
            return refusal(bad);
        }
        if since.elapsed() >= PRESS {
            if step == Step::Sent && (moved || (v["length"] == json!(0) && since.elapsed() >= EMPTIED)) {
                return Ok(End::Refused("the site showed its sign-in form again".into()));
            }
            if !pressed {
                pressed = true;
                look(pg, "press").await?;
            }
        }
    }
    stuck(if captcha { "the page shows a captcha" } else { "the page did not finish the sign-in in time" })
}

/// Whether the page still holds `secret`, as text, in HTML or in an address.
pub async fn traces(pg: &dyn Page, secret: &str) -> Result<bool, BookError> {
    let Some(Value::String(all)) = eval(pg, TRACES_JS).await? else { return Ok(true) };
    let html = secret.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let url = urlencoding::encode(secret).into_owned();
    let forms = [secret.to_string(), html.replace('"', "&quot;"), html, url.replace("%20", "+"), url, serde_json::to_string(secret).unwrap_or_default().trim_matches('"').to_string()];
    Ok(forms.iter().any(|f| all.contains(f.as_str())))
}

/// The page's visible text. The caller cuts the secret out.
pub async fn text(pg: &dyn Page) -> Result<String, BookError> {
    let v = eval(pg, TEXT_JS).await?;
    Ok(v.as_ref().and_then(Value::as_str).unwrap_or_default().to_string())
}

#[cfg(test)]
#[path = "fill_tests.rs"]
pub mod tests;
