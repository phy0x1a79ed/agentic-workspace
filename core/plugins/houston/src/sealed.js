// Houston's part of a sealed page. The page around it switches picking on; a tap then sends the spot, and a picture when
// the spot is on a drawing. A click with Alt held does so at any time. It talks to its parent alone and changes nothing until it is asked. files.rs wraps it in a function
// together with spots.js.
const up = (m, ports = []) => parent.postMessage({ houston: true, ...m }, '*', ports);
const tell = (frame) => frame?.postMessage({ houston: true, pick: on }, '*');
let on = false, box = null, waiting = null;

// A browser keeps no files of a sealed frame between two opens. The page around it does, so a live site gets its files from
// there. That page names the frame when it can, and a frame of the site asks through the site.
const site = location.href.match(/^[^?#]*?\/live\/[^/]+\//)?.[0], kept = !!site && (window.name === 'houston' || parent !== top);
if (kept) {
  const direct = window.fetch.bind(window);
  window.fetch = async (what, init) => {
    const request = new Request(what, init), { url, signal } = request;
    if (request.method !== 'GET' || !url.startsWith(site) || request.cache !== 'default' || [...request.headers].length) return direct(request);
    signal.throwIfAborted();
    const { port1, port2 } = new MessageChannel();
    const got = await new Promise((ok, no) => {
      port1.onmessage = (e) => ok(e.data);
      signal.addEventListener('abort', () => no(signal.reason), { once: true });
      up({ get: url }, [port2]);
    });
    return got ? Object.defineProperty(new Response(got.body, got), 'url', { value: url }) : direct(request);
  };
}

function selector(el) {
  const parts = [];
  for (let at = el; at && at.nodeType === 1 && at !== document.documentElement && parts.length < 6; at = at.parentElement) {
    if (at.id) { parts.unshift('#' + CSS.escape(at.id)); break; }
    const like = at.parentElement ? [...at.parentElement.children].filter((c) => c.tagName === at.tagName) : [at];
    parts.unshift(at.tagName.toLowerCase() + (like.length > 1 ? `:nth-of-type(${like.indexOf(at) + 1})` : ''));
  }
  return parts.join(' > ');
}

const image = (src) => new Promise((ok, no) => { const i = new Image(); i.onload = () => ok(i); i.onerror = no; i.src = src; });

/** A PNG of the part of a drawing around the point, with a ring at the point. None when the browser refuses. */
async function picture(el, x, y) {
  try {
    const plot = el.closest('.js-plotly-plot'), draw = plot || el.closest('canvas') || el.closest('img') || topSvg(el);
    if (!draw) return null;
    const r = draw.getBoundingClientRect();
    let src = draw;
    if (plot && window.Plotly) src = await image(await window.Plotly.toImage(plot, { format: 'png', width: r.width, height: r.height, scale: 2 }));
    else if (draw.namespaceURI?.endsWith('svg')) {
      const copy = draw.cloneNode(true);
      copy.setAttribute('width', r.width); copy.setAttribute('height', r.height); copy.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
      const rules = [...document.styleSheets].flatMap((s) => { try { return [...s.cssRules].map((c) => c.cssText); } catch { return []; } }).join('\n');
      if (rules) { const style = document.createElementNS('http://www.w3.org/2000/svg', 'style'); style.textContent = rules; copy.prepend(style); }
      src = await image('data:image/svg+xml;charset=utf-8,' + encodeURIComponent(new XMLSerializer().serializeToString(copy)));
    }
    return around(src, [r.width, r.height], [x - r.left, y - r.top]);
  } catch { return null; }
}
function topSvg(el) { let svg = el.closest('svg'); while (svg?.parentElement?.closest('svg')) svg = svg.parentElement.closest('svg'); return svg; }

const simple = (v) => { try { return JSON.parse(JSON.stringify(v ?? null)); } catch { return null; } };
/** What a mark of a Plotly figure stands for. A figure puts its data row's id first in customdata. */
function mark(p) {
  const row = simple(Array.isArray(p.customdata) ? p.customdata[0] : p.customdata);
  const spot = { kind: 'mark', row, x: simple(p.x), y: simple(p.y), z: simple(p.z), trace: p.data?.name ?? p.fullData?.name ?? null, point: p.pointNumber ?? p.pointIndex ?? null, label: simple(p.text ?? p.label) };
  const say = [spot.trace, spot.label ?? (row !== null && typeof row !== 'object' ? row : null), [spot.x, spot.y].filter((v) => v !== null).join(', ')].filter(Boolean).join(' · ');
  return { spot, quote: String(say) };
}

async function pick(el, x, y, found) {
  const spot = { ...found.spot, element: selector(el), at: [Math.round(x + scrollX), Math.round(y + scrollY)], page: [document.documentElement.scrollWidth, document.documentElement.scrollHeight] };
  up({ pick: { spot, quote: cut(found.quote, 300), x, y }, picture: await picture(el, x, y) });
}

function plain(el, x, y) {
  const said = sentenceAt(x, y);
  if (said) return { spot: { kind: 'text', quote: said.quote, before: said.before, after: said.after }, quote: said.quote };
  const drawn = el.closest('svg,canvas,img');
  const data = el.dataset && Object.keys(el.dataset).length ? { ...el.dataset } : undefined;
  const name = el.querySelector?.(':scope > title')?.textContent || el.getAttribute?.('aria-label') || el.getAttribute?.('alt') || cut(tidy(el.textContent || ''), 120) || el.id;
  return { spot: { kind: drawn ? 'drawing' : 'element', data, name: name || undefined }, quote: name || (drawn ? 'a spot in the drawing' : el.tagName.toLowerCase()) };
}

const picks = (e) => on || e.altKey;
const plotOf = (e) => (e.target instanceof Element ? e.target.closest('.js-plotly-plot') : null);
const stop = (e) => { e.preventDefault(); e.stopImmediatePropagation(); };

// Safari on a phone makes no click of a tap on plain text, so the press itself is the tap. A scroll cancels it.
let down = [0, 0], press = null, took = 0, plotted = false;
addEventListener('pointerdown', (e) => {
  down = [e.clientX, e.clientY];
  press = null;
  // Plotly covers the page while a button is down, so the release of a press on a figure lands outside it.
  plotted = !!plotOf(e);
  if (!picks(e) || e.button || !e.isPrimary || plotted || !(e.target instanceof Element)) return;
  press = e.target;
  stop(e);
}, true);
addEventListener('pointercancel', () => { press = null; }, true);
addEventListener('pointerup', (e) => {
  const el = press;
  press = null;
  if (!el) return;
  stop(e);
  took = e.timeStamp;
  const [x, y] = down;
  if (Math.hypot(e.clientX - x, e.clientY - y) < 12) void pick(el, x, y, plain(el, x, y));
}, true);
// The page hears nothing of a press that picks.
for (const name of ['mousedown', 'mouseup', 'click']) addEventListener(name, (e) => { if (!plotted && (picks(e) || e.timeStamp - took < 500)) stop(e); }, true);
for (const name of ['touchstart', 'touchmove']) addEventListener(name, (e) => { if (on && !plotted) e.stopImmediatePropagation(); }, { capture: true, passive: true });

// Plotly says which mark a click is on, a moment after the click. Of a touch it makes a click of its own, with no place in it.
addEventListener('click', (e) => {
  const plot = plotOf(e);
  if (!plot || !picks(e)) return;
  const el = e.target, [x, y] = e.isTrusted ? [e.clientX, e.clientY] : down;
  if (plot.on && !plot.houston) { plot.houston = true; plot.on('plotly_click', (d) => { if (waiting && d.points?.[0]) { const go = waiting; waiting = null; go(mark(d.points[0])); } }); }
  const go = (found) => void pick(el, x, y, found);
  waiting = go;
  const near = plot._hoverdata?.[0];
  setTimeout(() => { if (waiting === go) { waiting = null; go(near ? mark(near) : plain(el, x, y)); } }, 120);
}, true);

function aim(shown) {
  document.documentElement.style.cursor = shown ? 'crosshair' : '';
  if (!shown) { box?.remove(); box = null; }
}
addEventListener('pointermove', (e) => {
  if (e.pointerType !== 'mouse' || !(e.target instanceof Element)) return;
  if (!picks(e)) { if (box) aim(false); return; }
  const r = e.target.getBoundingClientRect();
  if (!box) { aim(true); box = document.createElement('div'); document.documentElement.append(box); }
  box.style.cssText = `position:fixed;z-index:2147483647;pointer-events:none;border-radius:4px;box-shadow:0 0 0 2px #3b82f6;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`;
}, true);

// What the page keeps in Houston. Another page or an agent can change it too.
const heard = [];
const asked = (what) => new Promise((ok, no) => {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = (e) => (e.data?.error ? no(new Error(e.data.error)) : ok(e.data));
  up({ state: what }, [port2]);
});
let first = null;
const all = () => (first ??= asked('read').then((got) => ({ __proto__: null, ...got.values }), () => ({ __proto__: null })));
window.houston = { state: {
  get: async (key, otherwise = null) => (await all())[key] ?? otherwise,
  async set(key, value) { (await all())[key] = value; await asked({ [key]: value }); },
  on(key, fn) { heard.push([key, fn]); void all().then((now) => { if (now[key] != null) fn(now[key]); }); },
} };
async function changed(set) {
  const now = await all();
  Object.assign(now, set);
  for (const [key, fn] of heard) if (key in set) fn(set[key]);
}

addEventListener('message', (e) => {
  if (!e.data || e.data.houston !== true) return;
  if (e.source === parent && e.data.state) {
    void changed(e.data.state);
    for (const f of document.querySelectorAll('iframe')) f.contentWindow?.postMessage({ houston: true, state: e.data.state }, '*');
    return;
  }
  if (e.source === parent && 'pick' in e.data) {
    on = !!e.data.pick;
    aim(on);
    for (const f of document.querySelectorAll('iframe')) tell(f.contentWindow);
    return;
  }
  // A live site may hold frames of its own, each with this script. What one says goes on up, with the place in this page.
  const inner = [...document.querySelectorAll('iframe')].find((f) => f.contentWindow === e.source);
  if (!inner) return;
  if (e.data.ready) return tell(e.source);
  if (e.data.get && !kept) return e.ports[0].postMessage(null);
  const { left, top } = inner.getBoundingClientRect(), p = e.data.pick;
  up(p ? { ...e.data, pick: { ...p, x: p.x + left + inner.clientLeft, y: p.y + top + inner.clientTop } } : e.data, e.ports);
});
up({ ready: true });
addEventListener('keydown', (e) => { if (e.key === 'Escape') up({ escape: true }); });
// A bare Alt would move the focus to the browser's menu.
addEventListener('keyup', (e) => { if (e.key === 'Alt') { e.preventDefault(); if (!on) aim(false); } });
