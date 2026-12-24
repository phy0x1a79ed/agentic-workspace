// Houston's part of a sealed page. The page around it switches picking on; a tap then sends the spot, and a picture when
// the spot is on a drawing. It talks to its parent alone and changes nothing until it is asked.
(() => {
  'use strict';
  const up = (m) => parent.postMessage({ houston: true, ...m }, '*');
  const WIDE = 480, HIGH = 360, SENTENCE = 300;
  let on = false, box = null, waiting = null;

  const text = (el) => (el.textContent || '').replace(/\s+/g, ' ').trim();
  const cut = (s, n) => (s.length > n ? s.slice(0, n) + '…' : s);

  function selector(el) {
    const parts = [];
    for (let at = el; at && at.nodeType === 1 && at !== document.documentElement && parts.length < 6; at = at.parentElement) {
      if (at.id) { parts.unshift('#' + CSS.escape(at.id)); break; }
      const like = at.parentElement ? [...at.parentElement.children].filter((c) => c.tagName === at.tagName) : [at];
      parts.unshift(at.tagName.toLowerCase() + (like.length > 1 ? `:nth-of-type(${like.indexOf(at) + 1})` : ''));
    }
    return parts.join(' > ');
  }

  /** The sentence under the point, with a little of what is before and after it. */
  function sentence(x, y) {
    const pos = document.caretPositionFromPoint?.(x, y);
    const range = pos ? null : document.caretRangeFromPoint?.(x, y);
    const node = pos ? pos.offsetNode : range?.startContainer;
    if (!node || node.nodeType !== 3) return null;
    const block = node.parentElement.closest('p,li,td,th,h1,h2,h3,h4,h5,h6,blockquote,figcaption,dd,dt,div') || node.parentElement;
    const walk = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    let all = '', at = 0;
    while (walk.nextNode()) { if (walk.currentNode === node) at = all.length + (pos ? pos.offset : range.startOffset); all += walk.currentNode.data; }
    const ends = [0, ...[...all.matchAll(/[.!?](?=\s)/g)].map((m) => m.index + 1), all.length];
    const i = Math.max(1, ends.findIndex((e, n) => n > 0 && at <= e));
    const tidy = (s) => s.replace(/\s+/g, ' ').trim();
    return { quote: cut(tidy(all.slice(ends[i - 1], ends[i])), SENTENCE), before: tidy(all.slice(0, ends[i - 1])).slice(-80), after: tidy(all.slice(ends[i])).slice(0, 80) };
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
      const w = Math.min(WIDE, r.width), h = Math.min(HIGH, r.height);
      const px = Math.max(0, Math.min(r.width - w, x - r.left - w / 2)), py = Math.max(0, Math.min(r.height - h, y - r.top - h / 2));
      const c = document.createElement('canvas'), g = (c.width = w * 2, c.height = h * 2, c.getContext('2d'));
      const natural = [src.naturalWidth || src.width, src.naturalHeight || src.height], kx = natural[0] / r.width, ky = natural[1] / r.height;
      g.fillStyle = '#fff'; g.fillRect(0, 0, c.width, c.height);
      g.drawImage(src, px * kx, py * ky, w * kx, h * ky, 0, 0, c.width, c.height);
      g.strokeStyle = '#3b82f6'; g.lineWidth = 5; g.beginPath(); g.arc((x - r.left - px) * 2, (y - r.top - py) * 2, 22, 0, 7); g.stroke();
      return c.toDataURL('image/png').split(',')[1];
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
    up({ pick: { spot, quote: cut(found.quote, SENTENCE), x, y } , picture: await picture(el, x, y) });
  }

  function plain(el, x, y) {
    const said = sentence(x, y);
    if (said?.quote) return { spot: { kind: 'text', quote: said.quote, before: said.before, after: said.after }, quote: said.quote };
    const drawn = el.closest('svg,canvas,img');
    const data = el.dataset && Object.keys(el.dataset).length ? { ...el.dataset } : undefined;
    const name = el.querySelector?.(':scope > title')?.textContent || el.getAttribute?.('aria-label') || el.getAttribute?.('alt') || cut(text(el), 120) || el.id;
    return { spot: { kind: drawn ? 'drawing' : 'element', data, name: name || undefined }, quote: name || (drawn ? 'a spot in the drawing' : el.tagName.toLowerCase()) };
  }

  // Plotly makes its own click of a touch, with no place in it.
  let down = [0, 0];
  addEventListener('pointerdown', (e) => { down = [e.clientX, e.clientY]; }, true);

  addEventListener('click', (e) => {
    if (!on || !(e.target instanceof Element)) return;
    const el = e.target, [x, y] = e.isTrusted ? [e.clientX, e.clientY] : down, plot = el.closest('.js-plotly-plot');
    if (!plot) { e.preventDefault(); e.stopImmediatePropagation(); void pick(el, x, y, plain(el, x, y)); return; }
    // Plotly says which mark a click is on, a moment after the click.
    if (plot.on && !plot.houston) { plot.houston = true; plot.on('plotly_click', (d) => { if (waiting && d.points?.[0]) { const go = waiting; waiting = null; go(mark(d.points[0])); } }); }
    const go = (found) => void pick(el, x, y, found);
    waiting = go;
    const near = plot._hoverdata?.[0];
    setTimeout(() => { if (waiting === go) { waiting = null; go(near ? mark(near) : plain(el, x, y)); } }, 120);
  }, true);

  addEventListener('pointermove', (e) => {
    if (!on || e.pointerType !== 'mouse' || !(e.target instanceof Element)) return;
    const r = e.target.getBoundingClientRect();
    if (!box) { box = document.createElement('div'); document.documentElement.append(box); }
    box.style.cssText = `position:fixed;z-index:2147483647;pointer-events:none;border-radius:4px;box-shadow:0 0 0 2px #3b82f6;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`;
  }, true);

  addEventListener('message', (e) => {
    if (e.source !== parent || !e.data || e.data.houston !== true) return;
    if ('pick' in e.data) {
      on = !!e.data.pick;
      document.documentElement.style.cursor = on ? 'crosshair' : '';
      if (!on) { box?.remove(); box = null; }
    }
  });
  addEventListener('keydown', (e) => { if (e.key === 'Escape') up({ escape: true }); });
  addEventListener('load', () => up({ ready: true }));
})();
