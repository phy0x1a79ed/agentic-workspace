//! The page driver behind `snapshot`, `click`, `type` and `key`, over any way of reaching a tab.
//!
//! `snapshot` numbers the visible interactive elements by writing `data-awm-ref` on them, so a
//! later `click` finds its element by that number. A navigation drops the numbers.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::seat::{BookError, Cdp, CdpFuture};

/// One tab, reached by page-level DevTools methods.
pub trait Page: Send + Sync {
    fn send<'a>(&'a self, method: &'a str, params: Value) -> CdpFuture<'a>;
}

/// A tab behind a flat session of a browser-level connection.
pub struct FlatPage {
    pub cdp: Arc<dyn Cdp>,
    pub session: String,
}

impl Page for FlatPage {
    fn send<'a>(&'a self, method: &'a str, params: Value) -> CdpFuture<'a> {
        self.cdp.send(method, params, Some(&self.session))
    }
}

const MAX_ELEMENTS: usize = 200;
const MAX_TEXT: usize = 4000;

const SNAPSHOT_JS: &str = r#"(() => {
  const MAX = __MAX__, TEXT = __TEXT__;
  const sel = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=""],[contenteditable=true],[onclick],[tabindex]:not([tabindex="-1"]),'
    + ['button','link','checkbox','radio','tab','menuitem','option','switch','combobox','textbox','searchbox'].map(r => `[role=${r}]`).join(',');
  document.querySelectorAll('[data-awm-ref]').forEach(e => e.removeAttribute('data-awm-ref'));
  const clip = (s, n) => String(s || '').replace(/\s+/g, ' ').trim().slice(0, n);
  const lines = [];
  for (const e of document.querySelectorAll(sel)) {
    if (lines.length >= MAX) break;
    const r = e.getBoundingClientRect(), st = getComputedStyle(e);
    if (r.width < 1 || r.height < 1 || st.visibility === 'hidden' || e.disabled) continue;
    const n = lines.length + 1, tag = e.tagName.toLowerCase();
    e.setAttribute('data-awm-ref', n);
    const kind = e.getAttribute('role') || (tag === 'a' ? 'link' : tag === 'input' ? (e.type || 'text') : tag);
    const secret = tag === 'input' && e.type === 'password';
    const label = clip(e.getAttribute('aria-label') || (e.labels && e.labels[0] && e.labels[0].innerText) || (tag === 'input' || tag === 'textarea' ? '' : e.innerText)
      || e.placeholder || e.title || e.alt || e.getAttribute('name'), 80);
    let line = `[${n}] ${kind} "${label}"`;
    if ((tag === 'input' || tag === 'textarea' || tag === 'select') && e.value && !secret) line += ` value="${clip(e.value, 60)}"`;
    if (e.checked) line += ' checked';
    if (tag === 'a') line += ` -> ${clip(e.getAttribute('href'), 100)}`;
    lines.push(line);
  }
  const text = document.body ? document.body.innerText.replace(/\n{3,}/g, '\n\n') : '';
  return {url: location.href, title: document.title, elements: lines.join('\n'), text: text.slice(0, TEXT),
          truncated: text.length > TEXT || lines.length >= MAX};
})()"#;

fn stale(r: u64) -> BookError {
    BookError::Seat(format!("no element [{r}] on this page: take a new snapshot"))
}

async fn eval(page: &dyn Page, expression: &str) -> Result<Value, BookError> {
    let out = page.send("Runtime.evaluate", json!({"expression": expression, "returnByValue": true, "awaitPromise": true})).await?;
    if let Some(ex) = out.get("exceptionDetails") {
        let msg = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("the page threw");
        return Err(BookError::Seat(msg.to_string()));
    }
    Ok(out["result"]["value"].clone())
}

/// The page's URL, title, numbered interactive elements and visible text.
pub async fn snapshot(page: &dyn Page) -> Result<Value, BookError> {
    let js = SNAPSHOT_JS.replace("__MAX__", &MAX_ELEMENTS.to_string()).replace("__TEXT__", &MAX_TEXT.to_string());
    let mut v = eval(page, &js).await?;
    v["hint"] = json!("click, type and key take the [n] of an element. Take a new snapshot after the page changes.");
    Ok(v)
}

/// Scroll element `r` into view and return its centre in viewport pixels.
async fn centre(page: &dyn Page, r: u64) -> Result<(f64, f64), BookError> {
    let js = format!(
        "(() => {{ const e = document.querySelector('[data-awm-ref=\"{r}\"]'); if (!e) return null; e.scrollIntoView({{block: 'center', inline: 'center'}}); \
         const b = e.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; }})()"
    );
    let xy = eval(page, &js).await?;
    match (xy[0].as_f64(), xy[1].as_f64()) {
        (Some(x), Some(y)) => Ok((x, y)),
        _ => Err(stale(r)),
    }
}

/// Click element `r` with the mouse, as a person does.
pub async fn click(page: &dyn Page, r: u64) -> Result<Value, BookError> {
    let (x, y) = centre(page, r).await?;
    wake(page).await?;
    page.send("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    for kind in ["mousePressed", "mouseReleased"] {
        page.send("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1})).await?;
    }
    Ok(json!({"clicked": r}))
}

/// Chrome drops input to a page that has never painted, as in a tab opened in the background.
/// Focus emulation makes the page paint and take input while the tab stays where it is. It lasts
/// until the debugger detaches, so a menu that one click opens is still open for the next.
async fn wake(page: &dyn Page) -> Result<(), BookError> {
    page.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true})).await?;
    Ok(())
}

/// Replace the text of field `r` with `text`, then press Enter when `submit`.
pub async fn type_text(page: &dyn Page, r: u64, text: &str, submit: bool) -> Result<Value, BookError> {
    click(page, r).await?;
    let select = format!(
        "(() => {{ const e = document.querySelector('[data-awm-ref=\"{r}\"]'); if (!e) return false; e.focus(); \
         if (typeof e.select === 'function') e.select(); else {{ const g = document.createRange(); g.selectNodeContents(e); const s = getSelection(); s.removeAllRanges(); s.addRange(g); }} return true; }})()"
    );
    if eval(page, &select).await? != json!(true) {
        return Err(stale(r));
    }
    page.send("Input.insertText", json!({"text": text})).await?;
    if submit {
        key(page, "Enter").await?;
    }
    Ok(json!({"typed": r, "submitted": submit}))
}

/// The DevTools fields of a named key: key, code, Windows key code and the text it types.
fn key_fields(name: &str) -> Option<(String, String, i64, Option<String>)> {
    let named = |code: &str, vk: i64, text: Option<&str>| Some((name.to_string(), code.to_string(), vk, text.map(str::to_string)));
    match name {
        "Enter" => named("Enter", 13, Some("\r")),
        "Tab" => named("Tab", 9, None),
        "Escape" => named("Escape", 27, None),
        "Backspace" => named("Backspace", 8, None),
        "Delete" => named("Delete", 46, None),
        "Space" | " " => Some((" ".into(), "Space".into(), 32, Some(" ".into()))),
        "ArrowUp" => named("ArrowUp", 38, None),
        "ArrowDown" => named("ArrowDown", 40, None),
        "ArrowLeft" => named("ArrowLeft", 37, None),
        "ArrowRight" => named("ArrowRight", 39, None),
        "Home" => named("Home", 36, None),
        "End" => named("End", 35, None),
        "PageUp" => named("PageUp", 33, None),
        "PageDown" => named("PageDown", 34, None),
        _ => {
            let mut chars = name.chars();
            let (c, None) = (chars.next()?, chars.next()) else { return None };
            let code = match c {
                'a'..='z' | 'A'..='Z' => format!("Key{}", c.to_ascii_uppercase()),
                '0'..='9' => format!("Digit{c}"),
                _ => String::new(),
            };
            let vk = if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() as i64 } else { 0 };
            Some((c.to_string(), code, vk, Some(c.to_string())))
        }
    }
}

/// Press a key on the focused element: a name such as `Enter` or `a`, with `+`-joined
/// modifiers such as `Control+a`.
pub async fn key(page: &dyn Page, combo: &str) -> Result<Value, BookError> {
    let mut parts: Vec<&str> = combo.split('+').collect();
    let last = if combo.ends_with("++") || combo == "+" {
        parts.retain(|p| !p.is_empty());
        "+"
    } else {
        parts.pop().unwrap_or("")
    };
    let mut modifiers = 0;
    for m in parts {
        modifiers |= match m {
            "Alt" => 1,
            "Control" | "Ctrl" => 2,
            "Meta" | "Command" => 4,
            "Shift" => 8,
            other => return Err(BookError::Usage(format!("unknown modifier {other:?}: use Alt, Control, Meta or Shift"))),
        };
    }
    let (k, code, vk, text) = key_fields(last).ok_or_else(|| BookError::Usage(format!("unknown key {last:?}: name one such as Enter, Tab, Escape, ArrowDown or a single character")))?;
    let text = text.filter(|_| modifiers & 0b0111 == 0);
    let mut down = json!({"type": if text.is_some() { "keyDown" } else { "rawKeyDown" }, "key": k, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers});
    if let Some(t) = &text {
        down["text"] = json!(t);
    }
    wake(page).await?;
    page.send("Input.dispatchKeyEvent", down).await?;
    page.send("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": k, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers})).await?;
    Ok(json!({"pressed": combo}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers every evaluate with `value` and records each call.
    struct FakePage {
        value: Value,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl Page for FakePage {
        fn send<'a>(&'a self, method: &'a str, params: Value) -> CdpFuture<'a> {
            self.calls.lock().unwrap().push((method.into(), params));
            let out = if method == "Runtime.evaluate" { json!({"result": {"value": self.value}}) } else { json!({}) };
            Box::pin(async move { Ok(out) })
        }
    }

    fn page(value: Value) -> FakePage {
        FakePage { value, calls: Mutex::default() }
    }

    fn input(p: &FakePage) -> Vec<String> {
        p.calls.lock().unwrap().iter().filter(|(m, _)| m.starts_with("Input.") || m.starts_with("Emulation.") || m.starts_with("Page.")).map(|(m, a)| format!("{m} {}", a["type"].as_str().unwrap_or("-"))).collect()
    }

    #[tokio::test]
    async fn click_moves_presses_and_releases_at_the_centre_and_a_stale_ref_asks_for_a_snapshot() {
        let p = page(json!([10.5, 20.0]));
        click(&p, 3).await.unwrap();
        assert_eq!(input(&p), ["Emulation.setFocusEmulationEnabled -", "Input.dispatchMouseEvent mouseMoved", "Input.dispatchMouseEvent mousePressed", "Input.dispatchMouseEvent mouseReleased"]);
        assert_eq!(p.calls.lock().unwrap()[2].1["x"], 10.5);
        let gone = page(Value::Null);
        match click(&gone, 3).await {
            Err(BookError::Seat(m)) => assert!(m.contains("take a new snapshot"), "{m}"),
            other => panic!("{other:?}"),
        }
        assert!(input(&gone).is_empty());
    }

    #[tokio::test]
    async fn keys_carry_text_only_without_a_command_modifier() {
        let p = page(json!(true));
        key(&p, "Enter").await.unwrap();
        key(&p, "Control+a").await.unwrap();
        key(&p, "Shift+A").await.unwrap();
        let calls = p.calls.lock().unwrap();
        let downs: Vec<_> = calls.iter().filter(|(m, a)| m == "Input.dispatchKeyEvent" && a["type"] != "keyUp").map(|(_, a)| (a["type"].clone(), a.get("text").cloned(), a["modifiers"].clone())).collect();
        assert_eq!(downs, [(json!("keyDown"), Some(json!("\r")), json!(0)), (json!("rawKeyDown"), None, json!(2)), (json!("keyDown"), Some(json!("A")), json!(8))]);
        drop(calls);
        assert!(matches!(key(&p, "Hyper+x").await, Err(BookError::Usage(_))));
        assert!(matches!(key(&p, "F13").await, Err(BookError::Usage(_))));
    }
}
