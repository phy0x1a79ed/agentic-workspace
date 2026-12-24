//! Place one order on a shop's payment page with a card the agent never sees, or with the card
//! the shop holds. The page must show the total Tony approved, before the card goes in and again
//! right before the order button is pressed. The card goes only into the approved page and the
//! frames of its own site or of a payment company named here.

use std::time::Duration;

use awm_cdp::page::Page;
use awm_cdp::seat::BookError;
use futures_util::future::{join_all, BoxFuture};
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::fill::{eval_in, NO_FORM, PAGE_JS, POLL, SETTLED, TRACES_JS};

/// A card out of the vault. It has no Debug, so no log line can print it.
#[derive(Clone)]
pub struct Card {
    pub holder: String,
    pub number: String,
    pub month: u32,
    /// Four digits.
    pub year: u32,
    pub code: String,
}

/// What one order may do.
pub struct Order {
    /// The host Tony approved.
    pub host: String,
    pub amount: String,
    pub currency: String,
    /// None for the card the shop already holds.
    pub card: Option<Card>,
    pub postcode: Option<String>,
    /// The order button's exact label, for a page whose button awm does not know.
    pub button: Option<String>,
}

/// A tab with the parts of it that other processes run, which are its frames from other sites.
pub trait Tab: Send + Sync {
    fn page(&self) -> &dyn Page;
    fn parts(&self) -> BoxFuture<'_, Result<Vec<Box<dyn Page>>, BookError>>;
}

#[derive(Debug, PartialEq)]
pub enum End {
    /// The shop confirmed the order.
    Placed,
    /// The shop answered the order with an error, in its own words.
    Refused(String),
    /// Nothing was ordered, and why.
    Stuck(String),
}

/// What the page showed as the order button was pressed.
pub struct Pressed {
    bad: String,
    thanks: bool,
    url: Value,
}

const LIMIT: Duration = Duration::from_secs(60);
/// How long a page may show another total, while it still adds it up.
const ADDS_UP: Duration = Duration::from_secs(4);
/// How long the card form's frames may arrive one after the other.
const ARRIVES: Duration = Duration::from_secs(5);

/// Whose frames may take a card on any shop's page.
const PAYMENT: [&str; 21] = [
    "stripe.com", "shopifycs.com", "shopifyinc.com", "adyen.com", "adyenpayments.com", "braintreegateway.com", "braintree-api.com", "paypal.com", "squareup.com", "squarecdn.com", "worldpay.com", "cybersource.com",
    "authorize.net", "checkout.com", "moneris.com", "bambora.com", "globalpay.com", "recurly.com", "chargebee.com", "spreedly.com", "mollie.com",
];

/// One frame's part in a payment. `act` first focuses the field named `arg`, picks option
/// `index` of it, or presses the button labelled `arg`.
const TILL_JS: &str = r#"
  const solid = (e) => shown(e) && getComputedStyle(e).opacity !== '0';
  const inputs = all.filter((e) => e.matches('input,select') && !e.disabled && !e.readOnly && !/^(hidden|checkbox|radio|submit|button)$/.test(e.type) && solid(e));
  const hint = (e) => (words(e) + ' ' + (e.dataset.fieldtype || '') + ' ' + (e.title || '')).toLowerCase();
  const find = (cc, re, not) => inputs.find((e) => auto(e).split(' ').includes(cc)) || inputs.find((e) => !auto(e).includes('cc-') && re.test(hint(e)) && !(not && not.test(hint(e))));
  const fields = {
    number: find('cc-number', /card.?(number|no\b|num)|cc.?num|encryptedcardnumber/, /gift|loyalty|name/),
    exp: find('cc-exp', /expir|exp.?date|mm ?\/ ?yy/, /month|year/),
    month: find('cc-exp-month', /exp\w*.?(month|mm\b)|cc.?month|card.?month/),
    year: find('cc-exp-year', /exp\w*.?(year|yy)|cc.?year|card.?year/, /mm/),
    code: find('cc-csc', /\bcv[vcn]\d?\b|cvv|cvc|csc|security.?code|verification.?value/),
    holder: find('cc-name', /name.?on.?card|card.?holder/),
    postcode: window === top ? undefined : find('postal-code', /postal|post.?code|\bzip/),
  };
  const digits = (s) => String(s).replace(/\D/g, '');
  const label = (e) => (e.innerText || e.value || e.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
  const buttons = all.filter((e) => e.matches('button,input[type=submit],[role=button]') && !e.disabled && e.getAttribute('aria-disabled') !== 'true' && shown(e));
  let did = false;
  if (act === 'focus' && fields[arg]) did = focus(fields[arg]);
  if (act === 'pick' && fields[arg]) { const e = fields[arg]; e.selectedIndex = index;
    for (const t of ['input', 'change']) e.dispatchEvent(new Event(t, {bubbles: true})); did = e.selectedIndex === index; }
  if (act === 'press') { const b = buttons.find((e) => label(e) === arg); if (b) { b.click(); did = true; } }
  const text = document.body ? document.body.innerText : '';
  const sums = [];
  const named = /(?<!sub[- ]?)\b((?:order |grand |estimated )?total(?: due)?(?: today)?|amount due|balance due|due (?:today|now)|to pay|pay)\b/gi;
  const money = /(?:[A-Z]{2,3} ?)?[$€£¥] ?\d[\d.,\u00a0\u202f]*(?: ?[A-Z]{3}\b)?|(?:[A-Z]{3} ?)\d[\d.,\u00a0\u202f]*|\d[\d.,\u00a0\u202f]*(?: ?€| ?[A-Z]{3}\b)|\d[\d.,\u00a0\u202f]*[.,]\d\d\b/;
  const hits = [...text.matchAll(named)];
  hits.forEach((h, i) => { const from = h.index + h[0].length, next = hits[i + 1] ? hits[i + 1].index : text.length;
    const rest = text.slice(from, Math.min(from + 80, next));
    const m = /^\s*(saving|saved|before|without|excl)/i.test(rest) ? null : rest.match(money);
    if (m) sums.push([/due|to pay/i.test(h[0]), m[0].trim()]); });
  const wallet = /paypal|shop ?pay|google|apple|amazon|klarna|affirm|afterpay|\blink\b|shopping/i;
  const order = /^(place (my |your |the )?order\b|submit (order|payment)|complete (my |your )?(order|purchase|payment|booking|checkout)|confirm (and|&) pay|confirm (order|purchase|payment|booking)|finish (order|payment)|pay( now| securely| by card| with (a )?(credit |debit )?card)?( .*\d.*)?$|buy now|purchase( now)?$|order now|subscribe( now)?$|start (my )?(free )?trial|donate( now)?$)/i;
  const labels = [...new Set(buttons.map(label))].filter((t) => t && t.length < 80 && !wallet.test(t));
  const did_read = (e) => ({length: digits(e.value).length, max: e.maxLength > 0 ? e.maxLength : 0, hint: hint(e), empty: !e.value,
    options: e.tagName === 'SELECT' ? [...e.options].map((o) => [o.text.trim(), o.value]) : null});
  return {url: location.href, host: location.hostname, https: location.protocol === 'https:', ready: document.readyState === 'complete', did,
    fields: Object.fromEntries(Object.entries(fields).filter(([, e]) => e).map(([k, e]) => [k, did_read(e)])), sums,
    all_labels: labels, order: labels.filter((t) => order.test(t)), next: labels.filter((t) => /^(continue|next|review)\b/i.test(t) && !/^continue with/i.test(t)),
    bad: refusal(/declin|insufficient|expired|incorrect|invalid|wrong|try again|failed|unable|could not|couldn.t|cannot|denied|required|must|not accepted/i),
    thanks: /thank(s| you)[^.!]{0,40}(order|purchase|payment|subscri|booking|donation)|order (is |has been |was )?(confirmed|placed|received|complete)|payment (is |was |has been )?(successful|received|complete|succeeded)|(purchase|booking|subscription) (is |has been )?(complete|confirmed|active)/i.test(text)
      || /^\s*thank you/im.test(text)};
"#;

/// One frame of the tab and what it shows.
struct Frame {
    part: usize,
    world: i64,
    top: bool,
    host: String,
    https: bool,
    v: Value,
}

/// The tab's processes: the page's own first.
struct Parts<'a> {
    own: &'a dyn Page,
    others: Vec<Box<dyn Page>>,
}

impl Parts<'_> {
    fn get(&self, i: usize) -> &dyn Page {
        if i == 0 { self.own } else { self.others[i - 1].as_ref() }
    }

    /// Every frame's part and its own script world. A frame that goes away meanwhile is left out.
    async fn worlds(&self) -> Vec<(usize, i64, bool)> {
        fn ids(tree: &Value, out: &mut Vec<Value>) {
            out.push(tree["frame"]["id"].clone());
            tree["childFrames"].as_array().into_iter().flatten().for_each(|t| ids(t, out));
        }
        let of = |part: usize| async move {
            let pg = self.get(part);
            let Ok(got) = pg.send("Page.getFrameTree", json!({})).await else { return vec![] };
            let mut frames = vec![];
            ids(&got["frameTree"], &mut frames);
            let made = join_all(frames.iter().map(|id| pg.send("Page.createIsolatedWorld", json!({"frameId": id, "worldName": "awm"})))).await;
            made.into_iter().enumerate().filter_map(|(n, w)| Some((part, w.ok()?["executionContextId"].as_i64()?, part == 0 && n == 0))).collect()
        };
        join_all((0..=self.others.len()).map(of)).await.concat()
    }

    async fn look(&self) -> Result<Vec<Frame>, BookError> {
        let seen = join_all(self.worlds().await.into_iter().map(|(part, world, top)| async move { (part, world, top, self.run(part, world, "", "", 0).await) })).await;
        let mut out = vec![];
        for (part, world, top, v) in seen {
            let Some(v) = v? else { continue };
            out.push(Frame { part, world, top, https: v["https"] == json!(true), host: v["host"].as_str().unwrap_or_default().to_string(), v });
        }
        Ok(out)
    }

    /// Whether the frame did `act`.
    async fn did(&self, f: &Frame, act: &str, arg: &str, index: usize) -> Result<bool, BookError> {
        Ok(self.run(f.part, f.world, act, arg, index).await?.is_some_and(|v| v["did"] == json!(true)))
    }

    async fn run(&self, part: usize, world: i64, act: &str, arg: &str, index: usize) -> Result<Option<Value>, BookError> {
        let js = format!("((act, arg, index) => {{ const deep = false; {PAGE_JS} {TILL_JS} }})({}, {}, {index})", json!(act), json!(arg));
        eval_in(self.get(part), Some(world), &js).await
    }
}

async fn parts(tab: &dyn Tab) -> Result<Parts<'_>, BookError> {
    Ok(Parts { own: tab.page(), others: tab.parts().await? })
}

/// Let the tab name its frames from other sites. Do this before the page loads.
pub async fn prepare(pg: &dyn Page) -> Result<(), BookError> {
    pg.send("Target.setAutoAttach", json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true})).await?;
    Ok(())
}

fn under(host: &str, site: &str) -> bool {
    host == site || host.strip_suffix(site).is_some_and(|h| h.ends_with('.'))
}

/// Whether a frame on `host` may take the card on the approved page `page`.
fn may_take(host: &str, page: &str) -> bool {
    under(host, page.strip_prefix("www.").unwrap_or(page)) || PAYMENT.iter().any(|p| under(host, p))
}

/// An amount as a page or an agent writes it, in hundredths.
fn cents(text: &str) -> Option<u64> {
    let t: String = text.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    let t = t.trim_end_matches(['.', ',']);
    let (whole, part) = match t.rfind(['.', ',']) {
        Some(i) if t.len() - i <= 3 => (&t[..i], &t[i + 1..]),
        _ => (t, ""),
    };
    let whole: u64 = whole.replace(['.', ','], "").parse().ok()?;
    let part: u64 = format!("{part:0<2}").parse().ok()?;
    whole.checked_mul(100)?.checked_add(part)
}

/// The currency an amount names, or None when it is a bare `$` or none.
fn currency(text: &str) -> Option<String> {
    let code: String = text.chars().filter(char::is_ascii_uppercase).collect();
    match code.as_str() {
        "US" => Some("USD".into()),
        "C" | "CA" => Some("CAD".into()),
        "A" | "AU" => Some("AUD".into()),
        c if c.len() == 3 => Some(c.into()),
        _ => [('€', "EUR"), ('£', "GBP")].iter().find(|(s, _)| text.contains(*s)).map(|(_, c)| c.to_string()),
    }
}

/// Why the totals on the page are not the approved one, or None when they are. What is due now
/// counts before any other total, as with a trial.
fn total_differs(sums: &[(bool, String)], amount: &str, money: &str) -> Option<String> {
    let due: Vec<&String> = sums.iter().filter(|(d, _)| *d).map(|(_, t)| t).collect();
    let all = if due.is_empty() { sums.iter().map(|(_, t)| t).collect() } else { due };
    let Some(most) = all.into_iter().max_by_key(|t| cents(t)) else { return Some("the page shows no total awm can read".into()) };
    let same = cents(most).is_some() && cents(most) == cents(amount) && currency(most).is_none_or(|c| c == money.to_uppercase());
    (!same).then(|| format!("the page asks for {most}, not {amount} {money}"))
}

fn check_total(frames: &[Frame], page: &str, amount: &str, money: &str) -> Option<String> {
    let sums: Vec<(bool, String)> = frames
        .iter()
        .filter(|f| f.top || may_take(&f.host, page))
        .flat_map(|f| f.v["sums"].as_array().into_iter().flatten())
        .map(|s| (s[0] == json!(true), s[1].as_str().unwrap_or_default().to_string()))
        .collect();
    total_differs(&sums, amount, money)
}

/// Why the page as it stands does not ask for this amount, so no approval is filed for a wrong one.
pub async fn asks_for(tab: &dyn Tab, host: &str, amount: &str, money: &str) -> Result<Option<String>, BookError> {
    prepare(tab.page()).await?;
    tokio::time::sleep(POLL).await;
    Ok(check_total(&parts(tab).await?.look().await?, host, amount, money))
}

/// The option of a month or year list that means `n`.
fn option_of(options: &Value, n: u32) -> Option<usize> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let number = |t: &str| t.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok();
    options.as_array()?.iter().position(|o| {
        let text = o[0].as_str().unwrap_or_default().to_lowercase();
        match number(&text) {
            Some(got) => got == n || n > 99 && got == n % 100,
            None => MONTHS.iter().position(|m| text.starts_with(m)).is_some_and(|m| m as u32 + 1 == n),
        }
    })
}

/// What to type into field `name`, or None when the card has nothing for it.
fn typed(card: &Card, order: &Order, name: &str, field: &Value) -> Option<String> {
    let (max, hint) = (field["max"].as_u64().unwrap_or(0), field["hint"].as_str().unwrap_or_default());
    let short = card.year % 100;
    match name {
        "number" => Some(card.number.clone()),
        "exp" if max == 4 => Some(format!("{:02}{short:02}", card.month)),
        "exp" if hint.contains("yyyy") => Some(format!("{:02}/{}", card.month, card.year)),
        "exp" => Some(format!("{:02}/{short:02}", card.month)),
        "month" => Some(format!("{:02}", card.month)),
        "year" if max == 2 || hint.contains("yy") && !hint.contains("yyyy") => Some(format!("{short:02}")),
        "year" => Some(card.year.to_string()),
        "code" => Some(card.code.clone()).filter(|c| !c.is_empty()),
        "holder" => Some(card.holder.clone()).filter(|h| !h.is_empty()),
        _ => order.postcode.clone(),
    }
}

const FIELDS: [&str; 7] = ["number", "exp", "month", "year", "code", "holder", "postcode"];

fn holder_of<'a>(frames: &'a [Frame], name: &str) -> Option<&'a Frame> {
    frames.iter().find(|f| !f.v["fields"][name].is_null())
}

/// Put the card in. Some is why it did not go in.
async fn fill(p: &Parts<'_>, frames: &[Frame], order: &Order, card: &Card) -> Result<Option<String>, BookError> {
    for name in FIELDS {
        let Some(f) = holder_of(frames, name) else { continue };
        let field = &f.v["fields"][name];
        let refused = || Ok(Some(format!("the page did not take the card's {name}")));
        if !f.https || !may_take(&f.host, &order.host) {
            return Ok(Some(format!("the card form comes from {}, which awm does not know as a payment company", f.host)));
        }
        if !field["options"].is_null() {
            let n = if name == "month" { card.month } else { card.year };
            let Some(i) = option_of(&field["options"], n) else { return Ok(Some(format!("the card's {name} is not in the page's list"))) };
            if !p.did(f, "pick", name, i).await? {
                return refused();
            }
            continue;
        }
        let Some(text) = typed(card, order, name, field) else {
            match name {
                "postcode" => return Ok(Some("the card form asks for the billing postal code: give it as `postcode`".into())),
                "code" => return Ok(Some("the shop asks for the card's security code, and the vault item has none".into())),
                _ => continue,
            }
        };
        if !p.did(f, "focus", name, 0).await? {
            return refused();
        }
        // Chrome sends typed input to the focused frame, whichever process runs it.
        p.own.send("Input.insertText", json!({"text": text})).await?;
        let digits = text.chars().filter(char::is_ascii_digit).count() as u64;
        let after = p.run(f.part, f.world, "", "", 0).await?.unwrap_or_default();
        let got = &after["fields"][name];
        let kept = match name {
            "holder" | "postcode" => got["empty"] == json!(false),
            // A form that moves on by itself may swap a filled field for its last digits.
            _ => got.is_null() || got["length"].as_u64() == Some(digits),
        };
        if !kept {
            return refused();
        }
    }
    Ok(None)
}

/// Fill the card and press the order button. An error or [`End`] here means nothing was ordered.
pub async fn place(tab: &dyn Tab, order: &Order) -> Result<Result<Pressed, End>, BookError> {
    let stuck = |why: &str| Ok(Err(End::Stuck(why.to_string())));
    let (start, mut filled, mut steps) = (Instant::now(), order.card.is_none(), 0);
    let mut differs: Option<Instant> = None;
    let mut calm = start;
    while start.elapsed() < LIMIT {
        tokio::time::sleep(POLL).await;
        let p = parts(tab).await?;
        let frames = p.look().await?;
        let Some(top) = frames.iter().find(|f| f.top) else { continue };
        if top.v["url"] == json!("about:blank") || top.v["ready"] != json!(true) {
            continue;
        }
        if !top.https || top.host != order.host {
            return stuck(&format!("the page moved to {}, and Tony approved {}", top.host, order.host));
        }
        if !filled {
            let expiry = holder_of(&frames, "exp").is_some() || holder_of(&frames, "month").is_some() && holder_of(&frames, "year").is_some();
            if holder_of(&frames, "number").is_none() || !expiry {
                if start.elapsed() >= NO_FORM {
                    return stuck("the page shows no card form awm can fill. Get the checkout to its payment step first, in a page that keeps your cart when it opens in a new tab");
                }
                continue;
            }
            if holder_of(&frames, "code").is_none() && start.elapsed() < ARRIVES {
                continue;
            }
        } else if calm.elapsed() < SETTLED {
            continue;
        }
        if let Some(why) = check_total(&frames, &order.host, &order.amount, &order.currency) {
            if differs.get_or_insert_with(Instant::now).elapsed() >= ADDS_UP {
                return stuck(&why);
            }
            continue;
        }
        differs = None;
        if let (false, Some(card)) = (filled, &order.card) {
            if let Some(why) = fill(&p, &frames, order, card).await? {
                return stuck(&why);
            }
            (filled, calm) = (true, Instant::now());
            continue;
        }
        if order.card.is_none() && holder_of(&frames, "code").is_some() {
            return stuck("the shop asks for the saved card's security code: name a card of the vault instead");
        }
        let mine: Vec<&Frame> = frames.iter().filter(|f| f.https && may_take(&f.host, &order.host)).collect();
        let named = |key: &str| -> Vec<(&Frame, String)> {
            let mut out: Vec<(&Frame, String)> = vec![];
            for f in &mine {
                for l in f.v[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !out.iter().any(|(_, o)| o == l) {
                        out.push((f, l.to_string()));
                    }
                }
            }
            out
        };
        let buttons = match &order.button {
            Some(b) => named("all_labels").into_iter().filter(|(_, l)| l == b).collect(),
            None => named("order"),
        };
        match buttons.as_slice() {
            [(f, label)] => {
                let was = Pressed { bad: top.v["bad"].as_str().unwrap_or_default().into(), thanks: top.v["thanks"] == json!(true), url: top.v["url"].clone() };
                // From here on an answer that does not come leaves the order in doubt.
                if let Ok(Some(v)) = p.run(f.part, f.world, "press", label, 0).await {
                    if v["did"] != json!(true) {
                        return stuck("the order button went away");
                    }
                }
                return Ok(Ok(was));
            }
            [] => {}
            many => {
                let all: Vec<&str> = many.iter().map(|(_, l)| l.as_str()).collect();
                return stuck(&format!("the page shows several order buttons: {}. Name one as `button`", all.join(", ")));
            }
        }
        // Some shops show the order once more before its last button.
        match named("next").as_slice() {
            [(f, label), ..] if steps < 2 => {
                steps += 1;
                p.run(f.part, f.world, "press", label, 0).await?;
                calm = Instant::now();
            }
            _ if calm.elapsed() >= NO_FORM => return stuck("the page shows no order button awm knows. Name its label as `button`"),
            _ => {}
        }
    }
    stuck("the page did not get ready for the order in time")
}

/// What the shop answers to a pressed order within `wait`. None while it has not said.
pub async fn outcome(tab: &dyn Tab, was: &Pressed, wait: Duration) -> Option<End> {
    let start = Instant::now();
    let mut bad_since: Option<(String, Instant)> = None;
    while start.elapsed() < wait {
        tokio::time::sleep(POLL).await;
        // The order is sent, so a page that fails to answer is no verdict on it.
        let Ok(p) = parts(tab).await else { continue };
        let Ok(frames) = p.look().await else { continue };
        let Some(top) = frames.iter().find(|f| f.top && f.v["ready"] == json!(true)) else { continue };
        let form = holder_of(&frames, "number").is_some();
        if top.v["thanks"] == json!(true) && !form && (!was.thanks || top.v["url"] != was.url) {
            return Some(End::Placed);
        }
        let bad = frames.iter().filter_map(|f| f.v["bad"].as_str()).find(|b| !b.is_empty() && *b != was.bad);
        match (bad, &bad_since) {
            (Some(b), Some((old, at))) if b == old => {
                if at.elapsed() >= SETTLED {
                    return Some(End::Refused(b.to_string()));
                }
            }
            (Some(b), _) => bad_since = Some((b.to_string(), Instant::now())),
            (None, _) => bad_since = None,
        }
    }
    None
}

/// `text` with the card's number and security code cut out.
pub fn redact(text: &str, card: &Card) -> String {
    let four: Vec<String> = card.number.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    let words = [card.number.clone(), four.join(" "), four.join("-")];
    let cut = words.iter().fold(text.to_string(), |t, w| t.replace(w.as_str(), "…"));
    if card.code.is_empty() { cut } else { cut.split(' ').map(|w| if w == card.code { "…" } else { w }).collect::<Vec<_>>().join(" ") }
}

/// Whether any frame still holds the card's number, or a field its security code.
pub async fn traces(tab: &dyn Tab, card: &Card) -> Result<bool, BookError> {
    let p = parts(tab).await?;
    for (part, world, _) in p.worlds().await {
        let Some(Value::String(all)) = eval_in(p.get(part), Some(world), TRACES_JS).await? else { return Ok(true) };
        let bare: String = all.chars().filter(|c| !matches!(c, ' ' | '-' | '\u{a0}')).collect();
        if bare.contains(&card.number) || !card.code.is_empty() && all.lines().any(|l| l.trim() == card.code) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "pay_tests.rs"]
mod tests;
