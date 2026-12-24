//! The sign-in against a real Chrome (`RLM_CHROME_BIN`, or one on PATH) and made-up sites that
//! this test answers itself. Without a Chrome it says so and passes.

use std::sync::Arc;

use awm_cdp::page::FlatPage;
use awm_cdp::seat::{Cdp, CdpFuture};
use awm_cdp::Connection;
use base64::Engine as _;

use super::*;

const PASS: &str = "s3&cr<et \"q";

pub struct Conn(pub Arc<Connection>);

impl Cdp for Conn {
    fn send<'a>(&'a self, method: &'a str, params: Value, session: Option<&'a str>) -> CdpFuture<'a> {
        Box::pin(self.0.send(method, params, session))
    }
}

struct Bank;

impl Site for Bank {
    fn check<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { if host.ends_with("bank.example") { Ok(()) } else { Err(format!("not the login's site: {host}")) } })
    }
}

/// The made-up sites: the page for an address and a posted form.
fn site(path: &str, form: &str) -> String {
    let good = form.contains(&format!("p={}", urlencoding::encode(PASS).replace("%20", "+")));
    let home = "<h1>Welcome</h1><a href=/out>Sign out</a>";
    let form_of = |to: &str, fields: &str| format!("<form method=post action='{to}'>{fields}<button type=submit>Sign in</button></form>");
    let (user, pass) = ("<label>Email<input name=u type=email></label>", "<label>Password<input name=p type=password></label>");
    match path {
        "/plain" => form_of("/plain-in", &format!("<input name=q type=search placeholder=Search>{user}{pass}")),
        "/plain-in" if good && form.contains("u=ann%40bank.example") => home.into(),
        "/plain-in" => format!("<div role=alert>Incorrect email or password.</div>{}", form_of("/plain-in", &format!("{user}{pass}"))),
        "/steps" => form_of("/steps-pass", user),
        "/steps-pass" => form_of("/steps-code", pass),
        "/steps-code" if good => format!("We sent a code to a***@bank.example{}", form_of("/steps-in", "<label>Verification code<input name=c inputmode=numeric></label>")),
        "/steps-in" if form == "c=123456" => home.into(),
        "/steps-in" => format!("<div class=error>That code is invalid.</div>{}", form_of("/steps-in", "<label>Verification code<input name=c></label>")),
        "/echo" => form_of("/echo-in", &format!("{user}{pass}")),
        "/echo-in" => format!("{home}<pre>{}</pre>", PASS.replace('&', "&amp;").replace('<', "&lt;")),
        "/moves" => form_of("https://evil.example/pass", user),
        "/pass" => form_of("/x", pass),
        "/dialog" => format!("{}<script>document.forms[0].onsubmit = (e) => {{ e.preventDefault(); alert('no'); document.body.insertAdjacentHTML('afterbegin', '<p role=alert>Wrong password</p>'); }}</script>", form_of("/x", &format!("{user}{pass}"))),
        // No form element, a shadow root, and a password the page keeps in a hidden field.
        "/app" => "<div id=h></div><script>const r = h.attachShadow({mode: 'open'});
            r.innerHTML = '<input id=u aria-label=Username><input id=p type=password><button>Log in</button>';
            r.querySelector('button').onclick = () => setTimeout(() => { r.querySelector('#p').style.display = 'none'; r.querySelector('#u').remove();
              r.innerHTML += '<input autocomplete=one-time-code>'; const k = document.createElement('input'); k.type = 'hidden'; k.value = window.kept; document.body.append(k); }, 200);
            r.querySelector('#p').oninput = (e) => { window.kept = e.target.value; };</script>".into(),
        "/signup" => form_of("/x", &format!("{user}<input type=password autocomplete=new-password><input type=password autocomplete=new-password>")),
        _ => "nothing here".into(),
    }
}

async fn serve(conn: Arc<Connection>, mut events: tokio::sync::mpsc::UnboundedReceiver<Value>) {
    while let Some(e) = events.recv().await {
        if e["method"] != "Fetch.requestPaused" {
            continue;
        }
        let p = &e["params"];
        let url = p["request"]["url"].as_str().unwrap();
        let path = format!("/{}", url.splitn(4, '/').nth(3).unwrap_or(""));
        fulfil(&conn, &e, site(&path, p["request"]["postData"].as_str().unwrap_or("")));
    }
}

/// Answer a paused request with a page.
pub fn fulfil(conn: &Arc<Connection>, e: &Value, page: String) {
    let body = base64::engine::general_purpose::STANDARD.encode(format!("<!doctype html><title>t</title><body>{page}"));
    let answer = json!({"requestId": e["params"]["requestId"], "responseCode": 200, "responseHeaders": [{"name": "content-type", "value": "text/html"}], "body": body});
    let (conn, session) = (conn.clone(), e["sessionId"].as_str().unwrap().to_string());
    tokio::spawn(async move { conn.send("Fetch.fulfillRequest", answer, Some(&session)).await });
}

/// A prepared tab whose requests all pause for the test.
pub async fn blank(conn: &Arc<Connection>) -> FlatPage {
    let t = conn.send("Target.createTarget", json!({"url": "about:blank", "background": true}), None).await.unwrap();
    let s = conn.send("Target.attachToTarget", json!({"targetId": t["targetId"], "flatten": true}), None).await.unwrap();
    let pg = FlatPage { cdp: Arc::new(Conn(conn.clone())), session: s["sessionId"].as_str().unwrap().into() };
    pg.send("Fetch.enable", json!({"patterns": [{"urlPattern": "https://*"}]})).await.unwrap();
    prepare(&pg).await.unwrap();
    pg
}

async fn tab(conn: &Arc<Connection>, path: &str) -> FlatPage {
    let pg = blank(conn).await;
    pg.send("Page.navigate", json!({"url": format!("https://www.bank.example{path}")})).await.unwrap();
    pg
}

/// A Chrome of the test's own. None where there is none.
pub async fn chrome() -> Option<(tokio::process::Child, tempfile::TempDir, Arc<Connection>, tokio::sync::mpsc::UnboundedReceiver<Value>)> {
    let Some(bin) = awm_cdp::find_chrome() else {
        eprintln!("skipped: no Chrome here");
        return None;
    };
    let (port, dir) = (awm_cdp::free_port().unwrap(), tempfile::tempdir().unwrap());
    let chrome = tokio::process::Command::new(bin)
        .args(["--headless=new", "--no-sandbox", "--no-first-run", "--disable-gpu", "--site-per-process"])
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", dir.path().display()))
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    awm_cdp::wait_ready(&base, Duration::from_secs(20)).await.unwrap();
    let (conn, events) = Connection::connect_with_events(&awm_cdp::browser_ws(&base).await.unwrap()).await.unwrap();
    Some((chrome, dir, Arc::new(conn), events))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_chrome_signs_in_and_keeps_no_trace_of_the_password() {
    let Some((_chrome, _dir, conn, events)) = chrome().await else { return };
    tokio::spawn(serve(conn.clone(), events));

    let login = |password: &str| Login { username: "ann@bank.example".into(), password: password.into() };
    let go = |path: &'static str, password: &'static str| {
        let (conn, login) = (conn.clone(), login(password));
        async move {
            let pg = tab(&conn, path).await;
            let at = Instant::now();
            let end = tokio::time::timeout(LIMIT + ANSWER, sign_in(&pg, &Bank, &login, None)).await.unwrap_or_else(|_| panic!("{path} hung")).unwrap();
            eprintln!("{path}: {end:?} in {:.1?}", at.elapsed());
            (pg, end)
        }
    };
    let (plain, wrong, steps, echo, moves, dialog, app, signup, none) = tokio::join!(
        go("/plain", PASS), go("/plain", "nope"), go("/steps", PASS), go("/echo", PASS), go("/moves", PASS), go("/dialog", PASS), go("/app", PASS), go("/signup", PASS), go("/none", PASS)
    );

    assert_eq!(plain.1, End::In);
    assert!(!traces(&plain.0, PASS).await.unwrap(), "the page after a sign-in holds no password");
    plain.0.send("Page.resetNavigationHistory", json!({})).await.unwrap();
    let history = plain.0.send("Page.getNavigationHistory", json!({})).await.unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), 1, "no way back to the filled form: {history}");

    assert_eq!(wrong.1, End::Refused("Incorrect email or password.".into()));

    assert_eq!(steps.1, End::Code);
    assert!(text(&steps.0).await.unwrap().contains("We sent a code to a***"));
    let bad = sign_in(&steps.0, &Bank, &login(PASS), Some("999")).await.unwrap();
    assert_eq!(bad, End::Stuck("the site refused the code: That code is invalid.".into()));
    assert_eq!(sign_in(&steps.0, &Bank, &login(PASS), Some("123456")).await.unwrap(), End::In);

    assert_eq!(echo.1, End::In);
    assert!(traces(&echo.0, PASS).await.unwrap(), "a page that prints the password is caught");

    assert_eq!(moves.1, End::Stuck("not the login's site: evil.example".into()));
    assert_eq!(dialog.1, End::Refused("Wrong password".into()));

    assert_eq!(app.1, End::Code, "a page with no form, in a shadow root, whose button is pressed");
    assert!(traces(&app.0, PASS).await.unwrap(), "a hidden field that keeps the password is caught");

    assert!(matches!(&signup.1, End::Stuck(w) if w.contains("new password")), "{:?}", signup.1);
    assert!(matches!(&none.1, End::Stuck(w) if w.contains("no sign-in form")), "{:?}", none.1);
}
