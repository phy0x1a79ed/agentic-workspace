//! An order against a real Chrome and made-up shops with a test card number. Without a Chrome
//! the page test says so and passes.

use std::sync::{Arc, Mutex};

use awm_cdp::page::FlatPage;
use awm_cdp::Connection;
use base64::Engine as _;

use super::*;
use crate::fill::tests::{chrome, Conn};

const SHOP: &str = "www.shop.example";

fn visa() -> Card {
    Card { holder: "Ann Lee".into(), number: "4242424242424242".into(), month: 8, year: 2031, code: "123".into() }
}

fn order(card: Option<Card>) -> Order {
    Order { host: SHOP.into(), amount: "45.20".into(), currency: "CAD".into(), card, postcode: None, button: None }
}

/// The frame of a payment company: it answers the shop's page with whether the card is right.
const CARD_FRAME: &str = r#"<input autocomplete=cc-number oninput="this.value = this.value.replace(/\D/g, '').replace(/(.{4})(?=.)/g, '$1 ')">
  <input autocomplete=cc-exp placeholder='MM / YY'><input autocomplete=cc-csc maxlength=4><script>
  onmessage = (e) => { const v = [...document.querySelectorAll('input')].map((i) => i.value).join('|'); e.source.postMessage(v === '4242 4242 4242 4242|08/31|123' ? 'ok' : 'bad ' + v, '*'); };</script>"#;

fn site(url: &str, form: &str) -> String {
    let total = "<table><tr><td>Subtotal</td><td>$40.36</td></tr><tr><td>Total (1 item)</td><td>CA$45.20</td></tr></table>";
    let framed = |src: &str, more: &str| {
        format!("{total}<iframe src='{src}' width=500 height=200></iframe><button id=b>Place order</button><button>Pay with PayPal</button><script>
            b.onclick = () => frames[0].postMessage('pay', '*'); onmessage = (e) => {{ location = '/done?' + e.data; }};{more}</script>")
    };
    let own = "<input name=n placeholder='Card number'><select name=m aria-label='Expiry month'><option>Month<option>01 - Jan<option>08 - Aug</select>
        <select name=y aria-label='Expiry year'><option>Year<option>2030<option>2031</select><input name=c type=password aria-label='Security code'><input name=h aria-label='Name on card'>";
    let good = form.contains("n=4242424242424242&m=08+-+Aug&y=2031&c=123&h=Ann+Lee");
    match url.split_once("://").unwrap().1 {
        "www.shop.example/framed" => framed("https://js.stripe.com/card", ""),
        "www.shop.example/same" => framed("https://pay.shop.example/card", ""),
        "www.shop.example/stranger" => framed("https://evil.example/card", ""),
        "js.stripe.com/card" | "pay.shop.example/card" | "evil.example/card" => CARD_FRAME.into(),
        // A fee that appears once the card is in.
        "www.shop.example/fee" => framed("https://js.stripe.com/card", "addEventListener('blur', () => setTimeout(() => { document.querySelector('table').innerHTML += '<tr><td>Order total</td><td>$47.00</td></tr>'; }, 300));"),
        "www.shop.example/done?ok" => "<h1>Thank you for your order</h1>Order number 1001".into(),
        "www.shop.example/own" => format!("{total}<form method=post action=/review>{own}<button>Continue</button></form>"),
        "www.shop.example/review" if good => format!("{total}<form method=post action='/done?ok'><button>Place your order</button></form>"),
        "www.shop.example/declines" => format!("{total}<form method=post action=/no>{own}<button>Pay $45.20</button></form>"),
        "www.shop.example/no" if good => format!("<div role=alert>Your card was declined.</div>{total}<form>{own}<button>Pay $45.20</button></form>"),
        "www.shop.example/saved" => format!("{total}Visa ending 4242<form method=post action='/done?ok'><button>Place order</button></form>"),
        "www.shop.example/silent" => format!("{total}Visa ending 4242<button>Place order</button>"),
        "www.shop.example/two" => format!("{total}<button>Pay now</button><button>Buy now</button>"),
        other => format!("nothing at {other} for {form}"),
    }
}

type Kids = Arc<Mutex<Vec<(String, String)>>>;

struct TestTab {
    page: FlatPage,
    conn: Arc<Connection>,
    kids: Kids,
}

impl Tab for TestTab {
    fn page(&self) -> &dyn Page {
        &self.page
    }
    fn parts(&self) -> BoxFuture<'_, Result<Vec<Box<dyn Page>>, BookError>> {
        let kids = self.kids.lock().unwrap().iter().filter(|(p, _)| *p == self.page.session).map(|(_, s)| Box::new(FlatPage { cdp: Arc::new(Conn(self.conn.clone())), session: s.clone() }) as Box<dyn Page>).collect();
        Box::pin(async move { Ok(kids) })
    }
}

async fn serve(conn: Arc<Connection>, mut events: tokio::sync::mpsc::UnboundedReceiver<Value>, kids: Kids) {
    while let Some(e) = events.recv().await {
        let (p, session) = (&e["params"], e["sessionId"].as_str().unwrap_or_default().to_string());
        match e["method"].as_str().unwrap_or_default() {
            "Target.attachedToTarget" if p["targetInfo"]["type"] == "iframe" => kids.lock().unwrap().push((session, p["sessionId"].as_str().unwrap().into())),
            "Target.detachedFromTarget" => kids.lock().unwrap().retain(|(_, s)| p["sessionId"] != json!(s)),
            "Fetch.requestPaused" => {
                let body = format!("<!doctype html><title>t</title><body>{}", site(p["request"]["url"].as_str().unwrap(), p["request"]["postData"].as_str().unwrap_or("")));
                let answer = json!({"requestId": p["requestId"], "responseCode": 200, "responseHeaders": [{"name": "content-type", "value": "text/html"}],
                    "body": base64::engine::general_purpose::STANDARD.encode(body)});
                let conn = conn.clone();
                tokio::spawn(async move { conn.send("Fetch.fulfillRequest", answer, Some(&session)).await });
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_chrome_orders_only_what_tony_approved() {
    let Some((_chrome, _dir, conn, events)) = chrome().await else { return };
    let kids = Kids::default();
    tokio::spawn(serve(conn.clone(), events, kids.clone()));
    let go = |path: &'static str, order: Order| {
        let (conn, kids) = (conn.clone(), kids.clone());
        async move {
            let t = conn.send("Target.createTarget", json!({"url": "about:blank", "background": true}), None).await.unwrap();
            let s = conn.send("Target.attachToTarget", json!({"targetId": t["targetId"], "flatten": true}), None).await.unwrap();
            let page = FlatPage { cdp: Arc::new(Conn(conn.clone())), session: s["sessionId"].as_str().unwrap().into() };
            page.send("Fetch.enable", json!({"patterns": [{"urlPattern": "https://*"}]})).await.unwrap();
            crate::fill::prepare(&page).await.unwrap();
            prepare(&page).await.unwrap();
            page.send("Page.navigate", json!({"url": format!("https://{SHOP}{path}")})).await.unwrap();
            let (tab, at) = (TestTab { page, conn, kids }, Instant::now());
            let end = match place(&tab, &order).await.unwrap() {
                Ok(pressed) => outcome(&tab, &pressed, Duration::from_secs(6)).await,
                Err(end) => Some(end),
            };
            eprintln!("{path}: {end:?} in {:.1?}", at.elapsed());
            (tab, end)
        }
    };
    let with = || order(Some(visa()));
    let (framed, same, stranger, fee, own, declines, saved, silent, two) = tokio::join!(
        go("/framed", with()), go("/same", with()), go("/stranger", with()), go("/fee", with()), go("/own", with()), go("/declines", with()), go("/saved", order(None)), go("/silent", order(None)), go("/two", order(None))
    );
    for (name, (tab, end)) in [("framed", &framed), ("same", &same), ("own", &own), ("saved", &saved)] {
        assert_eq!(*end, Some(End::Placed), "{name}");
        assert!(!traces(tab, &visa()).await.unwrap(), "{name}: the page after an order holds no card");
    }
    let stuck = |end: &Option<End>, word: &str| assert!(matches!(end, Some(End::Stuck(w)) if w.contains(word)), "{end:?} says {word}");
    stuck(&stranger.1, "evil.example");
    stuck(&fee.1, "asks for $47.00, not 45.20 CAD");
    assert!(traces(&fee.0, &visa()).await.unwrap(), "a card left in a payment company's frame is found");
    stuck(&two.1, "Pay now, Buy now");
    assert_eq!(declines.1, Some(End::Refused("Your card was declined.".into())));
    assert_eq!(silent.1, None, "a shop that never confirms leaves the order in doubt");
}

#[test]
fn a_page_must_ask_for_exactly_the_approved_total() {
    let differs = |sums: &[(bool, &str)], amount: &str, money: &str| total_differs(&sums.iter().map(|(d, t)| (*d, t.to_string())).collect::<Vec<_>>(), amount, money);
    for (sums, amount, money, same) in [
        (&[(false, "$45.20")][..], "45.20", "CAD", true),
        (&[(false, "$1,245.20")], "1245.20", "CAD", true),
        (&[(false, "1.245,20 €")], "1245.20", "EUR", true),
        (&[(false, "¥4,500")], "4500", "JPY", true),
        (&[(false, "US$45.20")], "45.20", "CAD", false),
        (&[(false, "45.20 USD")], "45.20", "USD", true),
        (&[(false, "$45.20"), (false, "$47.00")], "45.20", "CAD", false),
        (&[(false, "$5.20"), (false, "$45.20")], "45.20", "CAD", true),
        // A trial: nothing is due today, and a later total stands beside it.
        (&[(true, "$0.00"), (false, "$15.00")], "0.00", "CAD", true),
        (&[], "45.20", "CAD", false),
    ] {
        assert_eq!(differs(sums, amount, money).is_none(), same, "{sums:?} for {amount} {money}: {:?}", differs(sums, amount, money));
    }
}

#[test]
fn a_card_goes_only_to_the_shops_own_frames_and_known_payment_companies() {
    for (host, want) in [("www.shop.example", true), ("pay.shop.example", true), ("js.stripe.com", true), ("stripe.com.evil.example", false), ("evilstripe.com", false), ("evil.example", false)] {
        assert_eq!(may_take(host, SHOP), want, "{host}");
    }
    let text = redact("card 4242 4242 4242 4242 code 123, or 4242424242424242", &visa());
    assert!(!text.contains("4242"), "{text}");
}
