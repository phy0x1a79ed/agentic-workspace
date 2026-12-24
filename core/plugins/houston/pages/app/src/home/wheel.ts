/**
 * The sessions on the rim of a wheel whose centre is off the left edge, by project, with time along the radius.
 * Rows keep a fixed distance on the rim, so a turn may hold more than a full circle's worth of them. The pie shows the
 * true circle. Only the rows in view have elements.
 */
import { many } from '../lib/format';
import { mod, xy, type Point } from '../lib/geometry';
import { place, sayJoin, type Join, type Leaf, type Model } from './model';

interface Row {
  key: string;
  /** Where the middle of the row lies on the rim, and how much of it the row takes. */
  y: number;
  h: number;
  project: { name: string; color: string };
  kind: 'project' | 'leaf' | 'run';
  leaf?: Leaf;
  /** Of a leaf in a closed run: it has a place and no name. */
  folded?: boolean;
  /** Of a run: the sessions that ended, in the order of the tree. */
  all?: Row[];
  /** The same, in the order of time, while the run is closed. */
  line?: Row[];
  up?: Row;
  of?: Row;
  el?: HTMLElement;
  /** This draw's angle and end of the line. */
  a?: number;
  end?: Point;
  d?: number;
}

export interface Hooks {
  /** A tap on a session while info is off, or on the card's button. */
  open(leaf: Leaf): void;
  select(id: string | null): void;
  /** The card shows this connection. */
  marked(other: string | null): void;
}

const TURNS = 60;
/** The pie's distance from the corner and its radius, while a finger is on it. The styles hold the same sizes. */
const GROWN = 30 + 100;
const TICKS: [string, number][] = [['month', .25], ['week', .55], ['day', .78], ['now', 1]];
const ROW = { live: 42, liveSaid: 54, end: 27, endSaid: 32, opened: 28, project: 42 };

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
const wide = (d: string, attrs: string) => `<path ${attrs} d="${d}" fill="none" stroke="transparent" stroke-width="24" pointer-events="stroke"/>`;

export class Wheel {
  private spin: HTMLElement;
  private stage: HTMLElement;
  private web: SVGElement;
  private axis: SVGElement;
  private haze: HTMLElement;
  private pie: HTMLElement;
  private turner: HTMLElement;
  private none: HTMLElement;

  private model: Model | null = null;
  private rows: Row[] = [];
  private leaves = new Map<string, Row>();
  private slices: { color: string; from: number; to: number }[] = [];
  /** The rim's length, and whether it goes round. */
  private L = 0;
  private loops = false;
  private H = 0;
  private W = 0;
  private R = 1;
  private c: Point = [0, 0];
  private span = 1;
  /** The angle at which the view begins. It is also the time line, and what lies above it is blurred. */
  private cut = 0;
  private now = Date.now();

  private find = '';
  private looking = false;
  /** The selected session, the end of the connection in view, and where the wheel stood before the selection. */
  private sel: string | null = null;
  private lit: string | null = null;
  private before = 0;
  private opened = '';
  private current: string | null = null;
  private info = false;
  /** Room that the connection card takes at the bottom. */
  private card = 0;
  private bottom = 0;

  private touching = false;
  private late: (() => void) | null = null;
  private quiet?: ReturnType<typeof setTimeout>;
  private gliding = 0;
  private stop = new AbortController();
  private sized: ResizeObserver;

  constructor(private root: HTMLElement, private hooks: Hooks) {
    root.insertAdjacentHTML('afterbegin', `<div id="spin"><div id="stage"><svg id="web"></svg><p class="note" hidden>No sessions match</p><div id="haze"></div><svg id="axis"></svg><div id="map" role="slider" tabindex="0" aria-label="Place on the wheel" aria-valuemin="0" aria-valuemax="100"></div></div><div id="turn"></div></div>`);
    const part = <T extends Element>(q: string) => root.querySelector<T>(q)!;
    this.spin = part('#spin'); this.stage = part('#stage'); this.web = part('#web'); this.axis = part('#axis');
    this.haze = part('#haze'); this.pie = part('#map'); this.turner = part('#turn'); this.none = part('.note');
    const on = <K extends keyof HTMLElementEventMap>(el: HTMLElement, type: K, fn: (e: HTMLElementEventMap[K]) => void, passive = true) => el.addEventListener(type, fn, { signal: this.stop.signal, passive });
    on(this.spin, 'scroll', () => { this.turn(); this.busy(); });
    on(this.spin, 'pointerdown', () => { this.touching = true; this.gliding++; });
    on(this.spin, 'wheel', () => { this.gliding++; });
    for (const type of ['pointerup', 'pointercancel', 'pointerleave'] as const) on(this.spin, type, () => { this.touching = false; this.busy(); });
    on(this.stage, 'click', (e) => this.tapped(e));
    on(this.stage, 'pointerdown', (e) => { if (!(e.target as Element).closest('#map')) this.pie.classList.remove('grown'); });
    this.steer();
    this.sized = new ResizeObserver(() => { if (this.spin.clientHeight) this.arrange(); });
    this.sized.observe(this.spin);
  }

  destroy(): void {
    this.stop.abort();
    this.sized.disconnect();
    clearTimeout(this.quiet);
    this.root.replaceChildren();
  }

  // --- what the page tells the wheel

  /** New data waits while a finger is on the wheel or it still turns, so that nothing moves under it. */
  setModel(model: Model): void {
    const first = !this.model;
    this.model = model;
    if (first || !(this.touching || this.quiet)) this.arrange();
    else this.late = () => this.arrange();
  }
  setInfo(on: boolean): void { this.info = on; if (!on && this.sel) this.select(null); }
  setCurrent(id: string | null): void { if (this.current === id) return; this.current = id; for (const r of this.leaves.values()) this.dress(r); }
  setBottom(px: number): void { if (px === this.bottom) return; this.bottom = px; this.arrange(); }
  setCard(px: number): void { if (px === this.card) return; this.card = px; this.sizeTurner(); if (this.lit) this.show(this.lit, false); }
  search(text: string | null): void {
    this.sel = null;
    this.looking = text !== null;
    this.find = text?.trim().toLowerCase() ?? '';
    this.hooks.select(null);
    this.arrange(true);
  }

  select(id: string | null): void {
    if (!this.sel && id) this.before = this.middle();
    const back = !id && !!this.sel;
    this.sel = id;
    this.lit = null;
    this.opened = '';
    this.looking = false;
    this.find = '';
    this.hooks.select(id);
    this.arrange(true);
    if (back) this.go(this.before);
    this.mark(this.joined()[0]?.other ?? null, false);
  }

  /** Turns the wheel to a session. A folded one opens its run first. */
  reveal(id: string): void {
    if (this.sel) this.select(null);
    const row = this.leaves.get(id);
    if (row?.of && row.folded) { this.opened = row.of.key; this.arrange(); }
    const at = this.leaves.get(id);
    if (at) this.glide(at.y);
  }

  /** The connections of the selected session, in the order of the wheel. */
  joined(): Join[] {
    if (!this.sel || !this.model) return [];
    const joins = this.model.joins.get(this.sel) ?? [];
    return joins.filter((j) => this.leaves.has(j.other)).sort((a, b) => this.leaves.get(a.other)!.y - this.leaves.get(b.other)!.y);
  }

  mark(other: string | null, smooth: boolean): void {
    this.lit = other;
    for (const r of this.leaves.values()) r.el?.classList.toggle('at', !!other && r.leaf!.id === other);
    this.hooks.marked(other);
    this.turn();
    if (other) this.show(other, smooth);
  }

  // --- the rows

  /** `fresh` gives up the place, because other rows show now. Without it the row in the middle stays where it is. */
  private arrange(fresh = false): void {
    this.late = null;
    const m = this.model;
    if (!m) return;
    this.H = this.spin.clientHeight - this.bottom;
    this.W = this.spin.clientWidth;
    if (this.H <= 0) return;
    const held = fresh ? null : this.anchor();
    this.now = Date.now();

    const related = this.sel ? new Map((m.joins.get(this.sel) ?? []).map((j) => [j.other, j])) : null;
    const wants = (l: Leaf) => (related ? l.id === this.sel || related.has(l.id) : !this.find || `${l.project}/${l.scope ?? ''} ${l.name}`.toLowerCase().includes(this.find));
    const named = !!related || !!this.find;
    const old = new Map(this.rows.map((r) => [r.key, r.el]));
    this.rows = [];
    this.leaves = new Map();
    this.slices = [];
    let y = 0;
    for (const p of m.projects) {
      const got = p.ids.map((id) => m.leaves.get(id)!).filter(wants);
      // A project with nothing live shows only in a search or a selection.
      if (!got.length || (!named && got.every((l) => l.mark === 'end'))) continue;
      const from = y;
      this.rows.push({ key: `p ${p.name}`, kind: 'project', project: p, y: y + 24, h: ROW.project });
      y += ROW.project;
      let run: Row | null = null;
      const own: Row[] = [];
      for (const leaf of got) {
        const row: Row = { key: leaf.id, kind: 'leaf', project: p, leaf, y: 0, h: 0, up: leaf.up ? this.leaves.get(leaf.up) : undefined };
        this.leaves.set(leaf.id, row);
        if (named || leaf.mark !== 'end') run = null;
        else {
          if (!run) own.push(run = { key: `r ${leaf.id}`, kind: 'run', project: p, all: [], y: 0, h: 0 });
          run.all!.push(row);
          row.of = run;
        }
        own.push(row);
      }
      for (const row of own) {
        if (row.of && row.of.key !== this.opened) continue;
        if (row.kind === 'run') {
          const all = row.all!, n = all.length, closed = row.key !== this.opened;
          row.h = closed ? Math.min(64, 30 + n) : ROW.opened;
          // A closed run stands in the order of time, so that its line goes one way, from its oldest session to its newest.
          if (closed) {
            row.line = [...all].sort((a, b) => a.leaf!.last - b.leaf!.last);
            row.line.forEach((r, k) => { r.folded = true; r.y = y + 9 + (n > 1 ? k / (n - 1) : .5) * (row.h - 18); });
          }
        } else row.h = row.leaf!.mark === 'end' ? (related ? ROW.endSaid : ROW.end) : related ? ROW.liveSaid : ROW.live;
        row.y = y + row.h / 2;
        y += row.h;
      }
      this.rows.push(...own);
      this.slices.push({ color: p.color, from, to: y });
    }
    for (const r of this.rows) { if (r.folded) continue; r.el = old.get(r.key); if (r.el) { old.delete(r.key); this.dress(r); } }
    for (const el of old.values()) el?.remove();
    this.none.hidden = !!this.rows.length;

    this.loops = y > this.H * 1.25;
    // A short list starts below the time line, clear of the buttons.
    if (!this.loops) { for (const r of this.rows) r.y += 90; y += 90; }
    this.L = y;
    this.R = this.H * 1.7;
    const x = Math.min(395, this.W) * .38;
    this.c = [x - this.R, this.H / 2];
    this.span = x - 36;
    this.cut = Math.asin(((this.looking ? 112 : 64) - this.H / 2) / this.R);
    this.stage.style.height = `${this.H}px`;
    this.pie.hidden = !this.loops;
    this.sizeTurner();
    this.still();
    const at = held && this.rows.find((r) => r.key === held.key);
    this.go(at ? at.y + held.off : (this.leaves.get(this.sel ?? '')?.y ?? this.leaves.get(this.current ?? '')?.y ?? this.rows[0]?.y ?? 0));
    this.turn();
  }

  private sizeTurner(): void {
    this.turner.style.height = `${(this.loops ? this.L * TURNS : Math.max(0, this.L - this.H) + (this.card ? this.card + 60 : 0)) + this.bottom}px`;
  }

  /** The row nearest to the middle, and how far off it is. */
  private anchor(): { key: string; off: number } | null {
    if (!this.rows.length || !this.L) return null;
    const mid = this.middle();
    let best = this.rows[0], off = Infinity;
    for (const r of this.rows) {
      if (r.folded) continue;
      const d = this.loops ? mod(mid - r.y + this.L / 2, this.L) - this.L / 2 : mid - r.y;
      if (Math.abs(d) < Math.abs(off)) { best = r; off = d; }
    }
    return { key: best.key, off };
  }

  // --- turning

  /** The place on the rim that sits in the middle of the view. */
  private middle(): number { return this.loops ? mod(this.spin.scrollTop, this.L) : Math.min(this.L, this.H) / 2 + this.spin.scrollTop; }

  private go(y: number): void {
    const e = this.spin, L = this.L;
    if (!this.loops) { e.scrollTop = y - this.H / 2; return; }
    const d = mod(y - e.scrollTop + L / 2, L) - L / 2;
    // Near an end of the long scroll it moves back to the middle of it.
    e.scrollTop = e.scrollTop < L || e.scrollTop > L * (TURNS - 2) ? (L * TURNS) / 2 + mod(y, L) : e.scrollTop + d;
  }

  /** Turns the short way to a place. A touch or the mouse wheel stops it. */
  private glide(y: number): void {
    const e = this.spin, from = e.scrollTop, mine = ++this.gliding;
    const by = this.loops ? mod(y - from + this.L / 2, this.L) - this.L / 2 : Math.max(0, Math.min(y - this.H / 2, e.scrollHeight - e.clientHeight)) - from;
    const t0 = performance.now();
    const step = (t: number) => {
      if (mine !== this.gliding || !e.isConnected) return;
      const k = Math.min(1, Math.max(0, (t - t0) / 450));
      e.scrollTop = from + by * (1 - (1 - k) ** 3);
      if (k < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  private busy(): void {
    clearTimeout(this.quiet);
    this.quiet = setTimeout(() => { this.quiet = undefined; if (!this.touching) this.late?.(); }, 400);
  }

  /** Turns the wheel so that both ends of a connection show between the time line and the card. */
  private show(other: string, smooth: boolean): void {
    const a = this.leaves.get(other), b = this.leaves.get(this.sel ?? '');
    if (!a || !b) return;
    if (this.loops) return this.glide(a.y + this.H / 5);
    const at = (r: Row) => this.H / 2 + r.y - this.spin.scrollTop - Math.min(this.L, this.H) / 2;
    const lo = 130, hi = this.H - this.card - 40, y = at(a), top = Math.min(y, at(b)), low = Math.max(y, at(b));
    let d = low > hi ? low - hi : top < lo ? top - lo : 0;
    if (low - top > hi - lo) d = y > hi ? y - hi : y < lo ? y - lo : 0;
    if (d) this.spin.scrollTo({ top: this.spin.scrollTop + d, behavior: smooth ? 'smooth' : 'instant' });
  }

  /** The pie: a drag turns the wheel and shrinks the pie at its end. A tap leaves it large for a second tap on a slice. */
  private steer(): void {
    const m = this.pie, opts = { signal: this.stop.signal };
    let from: Point | null = null, dragged = false, open = false;
    // Measured from the corner, because the pie is still moving when the drag begins.
    const jump = (e: PointerEvent) => {
      const b = this.stage.getBoundingClientRect();
      this.go(mod((Math.atan2(e.clientY - b.bottom + GROWN, e.clientX - b.right + GROWN) + Math.PI / 2) / 2 / Math.PI, 1) * this.L);
    };
    m.addEventListener('pointerdown', (e) => { m.setPointerCapture(e.pointerId); from = [e.clientX, e.clientY]; dragged = false; open = m.classList.contains('grown'); m.classList.add('grown'); if (open) jump(e); }, opts);
    m.addEventListener('pointermove', (e) => { if (!from || (!dragged && Math.hypot(e.clientX - from[0], e.clientY - from[1]) < 6)) return; dragged = true; jump(e); }, opts);
    m.addEventListener('pointerup', () => { if (open || dragged) m.classList.remove('grown'); from = null; }, opts);
    m.addEventListener('pointercancel', () => { m.classList.remove('grown'); from = null; }, opts);
    m.addEventListener('keydown', (e) => { const by = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (by) { e.preventDefault(); this.glide(this.middle() + by * this.H / 2); } }, opts);
  }

  private tapped(e: MouseEvent): void {
    const t = e.target as Element, of = (q: string) => t.closest<HTMLElement>(`[data-${q}]`)?.dataset[q];
    const other = of('k'), id = of('s'), run = of('r');
    if (other) return this.mark(other, true);
    if (run) { this.opened = this.opened === run ? '' : run; return this.arrange(); }
    if (id) {
      const leaf = this.leaves.get(id)!.leaf!;
      if (this.info && id !== this.sel) return this.select(id);
      this.opened = '';
      return this.hooks.open(leaf);
    }
    if (t.closest('#map') || this.find) return;
    if (this.sel) this.select(null);
    else if (this.opened) { this.opened = ''; this.arrange(); }
  }

  // --- drawing

  private element(r: Row): HTMLElement {
    const el = document.createElement(r.kind === 'project' ? 'div' : 'button');
    if (r.kind === 'project') { el.className = 'pj'; el.textContent = r.project.name; }
    else if (r.kind === 'run') { el.className = 'run'; el.dataset.r = r.key; }
    else el.dataset.s = r.key;
    this.stage.insertBefore(el, this.haze);
    r.el = el;
    this.dress(r);
    return el;
  }

  /** Brings an element up to date with its row. */
  private dress(r: Row): void {
    const el = r.el;
    if (!el) return;
    if (r.kind === 'run') {
      el.textContent = many(r.all!.length, 'session');
      el.setAttribute('aria-expanded', String(r.key === this.opened));
    } else if (r.kind === 'leaf') {
      const l = r.leaf!, end = l.mark === 'end', chosen = l.id === this.sel;
      const join = this.sel && !chosen ? this.model!.joins.get(this.sel)?.find((j) => j.other === l.id) : undefined;
      const said = !this.sel ? '' : chosen ? '<small>tap again to open</small>' : join ? `<small data-k="${l.id}">${sayJoin(join)} ›</small>` : '';
      el.className = `ss${end ? ' end' : ''}${!end && l.id === (this.sel ?? this.current) ? ' me2' : ''}${this.lit === l.id ? ' at' : ''}`;
      const html = end ? `<span>${esc(l.name)}</span>${said}` : `<b><span>${esc(l.name)}</span></b>${said}`;
      if (el.dataset.html !== html) { el.innerHTML = html; el.dataset.html = html; }
    }
  }

  /** The place of a time from 0 to 1 on the radius. */
  private rad(t: number): number { return this.R - this.span * (1 - t); }

  /** What stays while the wheel turns: the time line, the blur above it, and the slices of the pie. */
  private still(): void {
    const { H, W, R, c, cut } = this;
    if (!this.rows.length) { this.axis.innerHTML = ''; return; }
    const at = (r: number, t = 0) => xy([c[0] + r * Math.cos(cut) + t * Math.sin(cut), c[1] + r * Math.sin(cut) - t * Math.cos(cut)]);
    const left = -c[0] / Math.cos(cut);
    this.axis.innerHTML = `<path d="M${at(left - 20)}L${at(R + W)}${TICKS.map(([, t]) => `M${at(this.rad(t))}L${at(this.rad(t), 7)}`).join('')}" fill="none" stroke="var(--tx3)" stroke-width="1.5"/>` +
      // A name whose place is off the screen is left out.
      TICKS.filter(([, t]) => this.rad(t) > left + 12).map(([n, t]) => `<text class="t" text-anchor="middle" transform="translate(${at(this.rad(t), 12)}) rotate(${((cut * 180) / Math.PI).toFixed(2)})">${n}</text>`).join('');
    const edge = (x: number) => c[1] + (x - c[0]) * Math.tan(cut);
    // On a wide column the line leaves through the top, so the corners above it lie outside the box.
    this.haze.style.clipPath = `polygon(0 ${-H}px,100% ${-H}px,100% ${edge(W)}px,0 ${edge(0)}px)`;
    if (!this.loops) return;
    const wedge = (s: { color: string; from: number; to: number }) => `<path d="M56 56L${this.rim(42, s.from)}A42 42 0 ${s.to - s.from > this.L / 2 ? 1 : 0} 1 ${this.rim(42, s.to)}Z" fill="${s.color}" stroke="var(--bg)" stroke-width="3"/>`;
    this.pie.innerHTML = `<svg viewBox="0 0 112 112">${this.slices.length > 1 ? this.slices.map(wedge).join('') : `<circle cx="56" cy="56" r="42" fill="${this.slices[0].color}"/>`}<path fill="none" stroke="#fff" stroke-width="7" stroke-linecap="round"/></svg>`;
  }

  private turn(): void {
    if (!this.rows.length || !this.H) { this.web.innerHTML = ''; return; }
    const { H, W, R, L, c, span, loops, cut } = this;
    const mid = this.middle(), off = (y: number) => (loops ? mod(y - mid + L / 2, L) - L / 2 : y - mid);
    const far = R * Math.asin(H / 2 / R) + 30;
    const time = (ms: number) => this.rad(place(ms, this.now));
    const P = (r: number, a: number): Point => [c[0] + r * Math.cos(a), c[1] + r * Math.sin(a)];

    // The name of the project in view stays under the time line, until the next one pushes it out.
    const stick = cut * R + 24;
    let pin: number | null = null;
    // What lies near the time line is parallel to it, and turns to its own radius of the wheel further down.
    const tilt = (d: number) => cut + (d / R - cut) * Math.max(0, Math.min(1, (d - stick) / 140));
    this.rows.filter((r) => r.kind === 'project').forEach((r, n) => {
      r.d = off(r.y);
      const len = this.slices[n].to - this.slices[n].from, past = loops ? mod(mid + stick - r.y, L) : mid + stick - r.y;
      if (past >= 0 && past < len) pin = r.d = Math.min(stick, stick + len - past - 28);
    });

    let bands = '', lines = '', branches = '', dots = '', frozen = '';
    for (const r of this.rows) {
      const color = r.project.color;
      if (r.kind === 'project') {
        // A band in the project's colour, darkened for the white name. Its round end stops at now, clear of the tree.
        if (Math.abs(r.d!) > far) continue;
        const band = `<path d="M${xy(P(R + 12, r.d! / R))}l${W * 1.2 * Math.cos(tilt(r.d!))} ${W * 1.2 * Math.sin(tilt(r.d!))}" stroke="color-mix(in srgb,${color} 48%,var(--bg))" stroke-width="24" stroke-linecap="round"/>`;
        // The one that stays covers the nodes that pass under it.
        if (r.d === pin) frozen = band; else bands += band;
      } else if (r.line) {
        const d = off(r.y);
        if (Math.abs(d) > far + 40) continue;
        const spot = (l: Row, ms = l.leaf!.last) => P(time(ms), (d + l.y - r.y) / R);
        const oldest = r.line[0], points = r.line.map((l) => spot(l));
        points.unshift(P(Math.min(time(oldest.leaf!.first), time(oldest.leaf!.last) - span * .07), (d + oldest.y - r.y) / R));
        const half = (p: Point, q: Point): Point => [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2];
        let path = `M${xy(points[0])}`;
        for (let k = 1; k < points.length - 1; k++) path += `Q${xy(points[k])} ${xy(half(points[k], points[k + 1]))}`;
        path += `L${xy(points[points.length - 1])}`;
        lines += `<path d="${path}" fill="none" stroke="${color}" stroke-width="1.6" stroke-linecap="round" opacity=".55"/>${wide(path, `data-r="${r.key}"`)}`;
      } else if (r.kind === 'leaf') {
        const [line, dot] = this.branch(r, off, far, time, P);
        branches += line; dots += dot;
      }
    }
    const rings = TICKS.slice(0, 3).map(([, t]) => `<circle cx="${c[0]}" cy="${c[1]}" r="${this.rad(t)}" fill="none" stroke="var(--s3)"/>`).join('');
    // The dots go over every line and arc, so none crosses a ring, and leave taps to what lies under them.
    this.web.innerHTML = rings + bands + lines + branches + this.arcs(time, P) + `<g pointer-events="none">${dots}</g>` + frozen;

    for (const r of this.rows) {
      if (r.folded) continue;
      const d = r.kind === 'project' ? r.d! : off(r.y);
      const on = Math.abs(d) < far && (!r.of || r.of.key === this.opened) && (r.kind === 'project' || pin === null || Math.abs(d - pin) > 24);
      if (!on) { r.el?.remove(); r.el = undefined; continue; }
      const el = r.el ?? this.element(r), [x, y] = P(R + 10, d / R);
      const room = W - x - 8 - ((loops && y > H - 84) || (!this.looking && y < 236) ? 58 : 0);
      const lift = r.kind !== 'leaf' ? 12 : r.leaf!.mark === 'end' ? 13 : r.h > 50 ? 22 : 18;
      el.style.transform = `translate(${x.toFixed(1)}px,${(y - lift).toFixed(1)}px) rotate(${tilt(d).toFixed(4)}rad)`;
      el.style.maxWidth = `${room}px`;
    }
    if (loops) this.drawPie(mid, cut * R, far - 30);
  }

  /** A session's own line, from its parent's line to its last activity. The shape at the end is its state: a small dot is done, a full dot needs the person, a ring is fine alone. */
  private branch(r: Row, off: (y: number) => number, far: number, time: (ms: number) => number, P: (r: number, a: number) => Point): [string, string] {
    r.end = undefined;
    const up = r.up;
    if (r.folded && (!up || up.of === r.of)) return ['', ''];
    const base = r.folded ? r.of! : r;
    const d = off(base.y) + r.y - base.y, from = up ? d - (r.y - up.y) : d;
    if (Math.min(d, from) > far || Math.max(d, from) < -far) return ['', ''];
    const { R } = this, l = r.leaf!, end = l.mark === 'end', color = r.project.color;
    const a = d / R, r0 = time(l.first), r1 = Math.max(time(l.last), r0), gap = 8;
    let path = `M${xy(P(r0, a))}`;
    if (up) {
      const b = from / R, side = Math.sign(a - b);
      path = `M${up.folded ? `${xy(P(time(up.leaf!.last), b))}L` : ''}${xy(P(r0, b))}A${r0} ${r0} 0 ${Math.abs(a - b) > Math.PI ? 1 : 0} ${side > 0 ? 1 : 0} ${xy(P(r0, a - (side * gap) / r0))}Q${xy(P(r0, a))} ${xy(P(r0 + gap, a))}`;
    }
    path += `L${xy(P(r1, a))}`;
    const touches = !!this.sel && !!up && (l.id === this.sel || up.leaf!.id === this.sel), other = l.id === this.sel ? up?.leaf!.id : l.id;
    let out = `<path d="${path}" fill="none" stroke="${color}" stroke-width="${end ? 1.2 : 2.4}" stroke-linecap="round" opacity="${end ? .4 : 1}"${touches && other === this.lit ? ' class="lit"' : ''}/>`;
    if (touches) out += wide(path, `data-k="${other}"`);
    r.a = a;
    r.end = P(r1, a);
    if (r.folded) return [out, ''];
    const [cx, cy] = r.end.map((v) => v.toFixed(1)), asks = l.mark === 'ask';
    return [out, end ? `<circle cx="${cx}" cy="${cy}" r="3" fill="${color}" opacity=".55"/>`
      : `<circle cx="${cx}" cy="${cy}" r="${asks ? 7 : 5.5}" fill="${asks ? color : 'var(--bg)'}" stroke="${asks ? 'var(--bg)' : color}" stroke-width="2.4"/>`];
  }

  /** The selected session's connections that are not branches. Each is an arc at the time its content was written, with a dot on the line of the session that wrote it. Where a line had not begun or had already ended, a thin stem joins the two. */
  private arcs(time: (ms: number) => number, P: (r: number, a: number) => Point): string {
    const me = this.leaves.get(this.sel ?? '');
    if (!me?.end) return '';
    return this.joined().filter((j) => !j.branch).map((j): [boolean, string] => {
      const it = this.leaves.get(j.other)!;
      if (!it.end) return [false, ''];
      const lit = j.other === this.lit, r = time(j.at);
      const stem = (w: Row) => xy(P(time(Math.min(Math.max(j.at, w.leaf!.first), w.leaf!.last)), w.a!));
      const path = `M${stem(me)}L${xy(P(r, me.a!))}A${r} ${r} 0 0 ${it.a! > me.a! ? 1 : 0} ${xy(P(r, it.a!))}L${stem(it)}`;
      const by = P(r, (j.out ? it : me).a!);
      return [lit, `<g${lit ? '' : ' opacity=".4"'}><path d="${path}" fill="none" stroke="#fff" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"${lit ? ' class="lit"' : ''}/>${j.how === 'alike' ? '' : `<circle cx="${by[0].toFixed(1)}" cy="${by[1].toFixed(1)}" r="${lit ? 4.5 : 3}" fill="#fff"/>`}</g>${wide(path, `data-k="${j.other}"`)}`];
      // The one in view is drawn last, over the dim ones.
    }).sort((a, b) => Number(a[0]) - Number(b[0])).map((v) => v[1]).join('');
  }

  /** A place on the pie. */
  private rim(r: number, y: number): string {
    const a = (y / this.L) * 2 * Math.PI - Math.PI / 2;
    return `${(56 + r * Math.cos(a)).toFixed(2)} ${(56 + r * Math.sin(a)).toFixed(2)}`;
  }

  /** Moves the pie's white arc over the part in view. */
  private drawPie(mid: number, top: number, half: number): void {
    this.pie.setAttribute('aria-valuenow', String(Math.round((mid / this.L) * 100)));
    this.pie.querySelector('path:last-child')!.setAttribute('d', `M${this.rim(52, mid + top)}A52 52 0 ${half - top > this.L / 2 ? 1 : 0} 1 ${this.rim(52, mid + half)}`);
  }
}
