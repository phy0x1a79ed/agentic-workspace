//! What Tony sees while an agent works his tab: a soft gradient frame around the page while
//! commands run, and a box on the element a click or type is about to hit.
//!
//! Both live in a closed shadow root on `<html>`, take no pointer events and carry no text a
//! snapshot reads. The colour comes from the settings, which hold it as `#rrggbb` only. A navigation clears them, and the next command draws them again. A page
//! that runs no script, such as Chrome's PDF viewer, shows none.

use awm_cdp::page::Page;
use awm_cdp::seat::BookError;
use serde_json::{json, Value};

use crate::seats::DesktopPage;

const CUE_JS: &str = r#"(() => {
  if (!window.__awmCue) {
    const host = document.createElement('awm-cue');
    host.style.cssText = 'all: initial; position: fixed; inset: 0; pointer-events: none; z-index: 2147483647;';
    const root = host.attachShadow({mode: 'closed'});
    root.innerHTML = `<style>
      :host { --c: __COLOR__; }
      .frame { position: fixed; inset: 0; padding: 3px; border-radius: 0; opacity: 0;
        background: linear-gradient(120deg, var(--c), color-mix(in srgb, var(--c) 45%, #ffd2a8), var(--c), color-mix(in srgb, var(--c) 45%, #ffd2a8));
        background-size: 300% 300%; animation: drift 6s linear infinite;
        -webkit-mask: linear-gradient(#000 0 0) content-box, linear-gradient(#000 0 0); -webkit-mask-composite: xor; mask-composite: exclude;
        transition: opacity .25s ease; }
      .glow { position: fixed; inset: 0; opacity: 0; transition: opacity .25s ease;
        box-shadow: inset 0 0 28px color-mix(in srgb, var(--c) 28%, transparent); }
      .on .frame, .on .glow { opacity: 1; }
      .fade .frame, .fade .glow { transition-duration: .8s; }
      .box { position: fixed; border-radius: 7px; opacity: 0; transform: scale(1.06);
        outline: 2px solid var(--c); outline-offset: 2px;
        background: color-mix(in srgb, var(--c) 8%, transparent);
        box-shadow: 0 0 0 6px color-mix(in srgb, var(--c) 14%, transparent);
        transition: opacity .15s ease, transform .15s ease; }
      .box.shown { opacity: 1; transform: scale(1); }
      .tag { position: absolute; left: -4px; top: -24px; padding: 2px 7px; border-radius: 6px;
        font: 600 11px/16px system-ui, -apple-system, 'Segoe UI', sans-serif; letter-spacing: .02em;
        color: #fff; background: var(--c); white-space: nowrap; }
      @keyframes drift { from { background-position: 0% 50%; } to { background-position: 300% 50%; } }
    </style><div class="wrap"><div class="glow"></div><div class="frame"></div></div>`;
    document.documentElement.appendChild(host);
    const wrap = root.querySelector('.wrap');
    let idle = 0;
    window.__awmCue = {
      host, root,
      pulse() {
        if (!host.isConnected) document.documentElement.appendChild(host);
        wrap.classList.remove('fade'); wrap.classList.add('on');
        clearTimeout(idle);
        idle = setTimeout(() => { wrap.classList.add('fade'); wrap.classList.remove('on'); }, 2000);
      },
      box(ref, label) {
        const e = document.querySelector(`[data-awm-ref="${ref}"]`);
        if (!e) return;
        e.scrollIntoView({block: 'center', inline: 'center'});
        const b = document.createElement('div');
        b.className = 'box';
        b.innerHTML = '<span class="tag"></span>';
        b.firstChild.textContent = label;
        root.appendChild(b);
        const until = performance.now() + 1600;
        const place = () => {
          const r = e.getBoundingClientRect();
          Object.assign(b.style, {left: r.left + 'px', top: r.top + 'px', width: r.width + 'px', height: r.height + 'px'});
          if (performance.now() < until && e.isConnected) requestAnimationFrame(place);
          else { b.classList.remove('shown'); setTimeout(() => b.remove(), 200); }
        };
        place();
        requestAnimationFrame(() => b.classList.add('shown'));
      },
      hide() {
        clearTimeout(idle); wrap.classList.remove('on', 'fade');
        root.querySelectorAll('.box').forEach(b => b.remove());
      },
    };
  }
  window.__awmCue.host.style.setProperty('--c', '__COLOR__');
  __CALL__;
  return true;
})()"#;

/// Run `expression` in a tab and return its value.
async fn eval(pg: &DesktopPage, expression: &str) -> Result<Value, BookError> {
    let out = pg.send("Runtime.evaluate", json!({"expression": expression, "returnByValue": true, "awaitPromise": true})).await?;
    match out.get("exceptionDetails") {
        Some(ex) => Err(BookError::Seat(ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("the page threw").to_string())),
        None => Ok(out["result"]["value"].clone()),
    }
}

/// Draw a cue. The page keeps the cue code until it navigates, so only a page without it gets
/// the whole script. A page that refuses scripts only loses the cue, never the command.
async fn cue(pg: &DesktopPage, color: &str, call: &str) {
    let short = format!("window.__awmCue ? (window.__awmCue.host.style.setProperty('--c', '{color}'), {call}, true) : false");
    let drawn = match eval(pg, &short).await {
        Ok(Value::Bool(true)) => Ok(Value::Bool(true)),
        Ok(_) => eval(pg, &CUE_JS.replace("__COLOR__", color).replace("__CALL__", call)).await,
        Err(e) => Err(e),
    };
    if let Err(e) = drawn {
        tracing::debug!(error = ?e, "no cue on this page");
    }
}

/// The frame: an agent is working this tab.
pub async fn pulse(pg: &DesktopPage, color: &str) {
    cue(pg, color, "window.__awmCue.pulse()").await
}

/// A box on element `r`, labelled with what is about to happen to it.
pub async fn target(pg: &DesktopPage, color: &str, r: u64, action: &str) {
    cue(pg, color, &format!("window.__awmCue.box({r}, {})", json!(format!("[{r}] {action}")))).await
}

/// Clear every cue, so a screenshot shows the page alone.
pub async fn hide(pg: &DesktopPage) {
    let _ = eval(pg, "window.__awmCue && window.__awmCue.hide()").await;
}
