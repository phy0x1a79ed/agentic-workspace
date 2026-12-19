/** Draws the rows on a canvas and turns touch, mouse and wheel into scrolling, bending and taps. */
import type { RunState, TreeNode } from '../../lib/types.ts';
import { Bend, clamp } from './bend.ts';
import { MARKS, countRoom, family, markFolds, place, type Group, type Layout, type Row } from './layout.ts';
import { colorOf, NO_PROJECT, STATE, titleOf } from './look.ts';

const FONT = 'system-ui,-apple-system,"Segoe UI",Roboto,sans-serif';
const BG = '#222220';
const TEXT = '#eceae3';
const MUTED = '#85827a';
const MARKED = '#f4f1e6';
const OPEN = '#6d9ee8';
const READABLE_PX = 6;
const COUNT_PX = 20;
/** Share of the ring's radius at which a count sits. */
const COUNT_AT = 0.55;
const REACH = { mouse: 10, touch: 22 };
/** How far a press may wander and still be a tap. */
const DRAG = { mouse: 6, touch: 12 };
const CUTS_MAX = 5000;
/** Pixels per frame. */
const GLIDE_STOP = 0.2;

export interface Handlers {
  tap(id: string | null): void;
  zoomed(v: number): void;
  shown(): void;
}
type Box = [x: number, y: number, w: number, h: number];

export class TreeView {
  private canvas = document.createElement('canvas');
  private ctx = this.canvas.getContext('2d')!;
  private geo = new Bend();
  private layout: Layout | null = null;
  private projects: string[] = [];
  private fresh = true;
  private state: (n: TreeNode) => RunState = () => 'stopped';
  private selected: string | null = null;
  private open: string | null = null;
  private unfolded = new Set<string | null>();
  private room = 0;
  private cuts = new Map<string, string>();
  private frame = 0;
  private goal: string | null = null;
  private speed = 0;
  private pointers = new Map<number, [number, number]>();
  private pressed: [number, number] = [0, 0];
  private dragging = false;
  private spread = 0;
  private lastMove = 0;
  private watch: ResizeObserver;

  constructor(private host: HTMLElement, private on: Handlers) {
    host.append(this.canvas);
    this.watch = new ResizeObserver(() => this.resize());
    this.watch.observe(host);
    this.bindInput();
  }

  destroy() {
    this.watch.disconnect();
    cancelAnimationFrame(this.frame);
    this.canvas.remove();
  }

  /** Takes new rows. The row under the finger, else the one in the middle, keeps its place on the screen. */
  setLayout(layout: Layout, projects: string[], state: (n: TreeNode) => RunState) {
    this.projects = projects;
    this.state = state;
    this.anchored(() => { this.layout = layout; this.refold(); });
    this.start();
    this.request();
  }

  setMarks(selected: string | null, open: string | null) {
    this.open = open;
    if (selected !== this.selected) {
      this.selected = selected;
      this.anchored(() => this.refold());
    }
    this.request();
  }

  setZoom(v: number, y = this.geo.cy) {
    const g = this.geo, before = (y - g.cy) / g.pitch;
    g.zoom = clamp(v, 0, 1);
    this.anchored();
    g.at += (before - (y - g.cy) / g.pitch) * (1 - g.bend);
    g.fit();
    this.request();
  }

  /** Glides until the session sits in the middle, up and down. */
  find(id: string) {
    this.goal = id;
    this.speed = 0;
    this.request();
  }

  request() {
    this.frame ||= requestAnimationFrame(() => { this.frame = 0; this.step(); this.draw(); });
  }

  private step() {
    const g = this.geo, to = this.goal !== null && this.layout?.byId.get(this.goal);
    if (to) {
      const d = g.wrap(to.y) - g.at;
      if (Math.abs(d) < 0.03) { g.at = to.y; this.goal = null; } else { g.at += d * 0.2; this.request(); }
    } else if (this.speed && !this.pointers.size) {
      this.scroll(this.speed);
      this.speed *= 0.95;
      if (Math.abs(this.speed) * g.pitch < GLIDE_STOP) this.speed = 0; else this.request();
    }
  }

  private scroll(rows: number) {
    if (this.geo.loops) this.geo.at += rows;
  }

  /** The first picture shows the newest project at the top. */
  private start() {
    if (!this.fresh || !this.layout || !this.geo.w) return;
    this.fresh = false;
    this.geo.home();
    this.geo.fit();
  }

  /** Runs `change`, lays out again, and moves the view so that the row at hand stays where it was. */
  private anchored(change = () => {}) {
    const g = this.geo, finger = [...this.pointers.values()][0];
    const y = g.at + (finger && g.bend < 0.3 ? (finger[1] - g.cy) / g.pitch : 0);
    const rows = this.layout?.rows ?? [];
    const near = rows.filter((r) => !r.folded || g.bend < 0.5).map((r) => ({ id: r.node.id, off: g.wrap(r.y) - g.at, far: Math.abs(g.wrap(r.y) - y) })).sort((a, b) => a.far - b.far).slice(0, 20);
    change();
    this.arrange();
    for (const n of near) {
      const now = this.layout!.byId.get(n.id);
      if (now) { g.at = now.y - n.off; break; }
    }
    g.fit();
  }

  private arrange() {
    if (!this.layout) return;
    const g = this.geo;
    g.fit();
    place(this.layout, g.fold, this.room);
    g.total = this.layout.total;
  }

  /** Chooses what the ring counts instead of drawing. It depends on the size and the rows, never on the zoom. */
  private refold() {
    const L = this.layout, g = this.geo;
    if (!L) return;
    place(L, 0, 0);
    g.total = L.total;
    g.fit();
    markFolds(L, (u) => g.ringPitch(u), READABLE_PX, { projects: this.unfolded, row: this.selected ? L.byId.get(this.selected) : undefined });
    this.room = countRoom(L, COUNT_PX, 2 * Math.PI * g.ring * COUNT_AT);
  }

  private resize() {
    const r = this.host.getBoundingClientRect(), g = this.geo;
    if (r.width < 1 || r.height < 1) { g.w = 0; return; }
    const k = window.devicePixelRatio || 1, hidden = g.w === 0;
    this.canvas.width = Math.round(r.width * k);
    this.canvas.height = Math.round(r.height * k);
    g.w = r.width;
    g.h = r.height;
    this.anchored(() => this.refold());
    this.start();
    this.draw();
    if (hidden) this.on.shown();
  }

  // --- Drawing ---

  private color(project: string | null) { return colorOf(this.projects, project); }

  private arc(u: number, y0: number, y1: number) {
    const { ctx, geo: g } = this;
    const n = g.rho ? Math.max(2, Math.ceil((Math.abs(y1 - y0) * g.pitch) / g.rho / 0.05)) : 1;
    for (let i = 0; i <= n; i++) {
      const [x, y] = g.point(u, y0 + ((y1 - y0) * i) / n);
      if (i) ctx.lineTo(x, y); else ctx.moveTo(x, y);
    }
  }

  private line(u0: number, u1: number, y: number) {
    const { ctx } = this, a = this.geo.point(u0, y), b = this.geo.point(u1, y);
    ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  }

  private dot(x: number, y: number, r: number, fill: string | null, stroke: string | null) {
    const { ctx } = this;
    ctx.beginPath(); ctx.arc(x, y, r, 0, 7);
    if (fill) { ctx.fillStyle = fill; ctx.fill(); }
    if (stroke) { ctx.strokeStyle = stroke; ctx.stroke(); }
  }

  /** `s` cut to `px` pixels in the current font. */
  private cut(s: string, px: number) {
    const { ctx } = this, key = `${ctx.font} ${Math.round(px)} ${s}`;
    let text = this.cuts.get(key);
    if (text !== undefined) return text;
    text = s;
    if (ctx.measureText(s).width > px) {
      let lo = 0, hi = s.length;
      while (lo < hi) {
        const m = (lo + hi + 1) >> 1;
        if (ctx.measureText(s.slice(0, m) + '…').width <= px) lo = m; else hi = m - 1;
      }
      text = lo ? s.slice(0, lo) + '…' : '';
    }
    if (this.cuts.size > CUTS_MAX) this.cuts.clear();
    this.cuts.set(key, text);
    return text;
  }

  private draw() {
    const { ctx, geo: g } = this, k = window.devicePixelRatio || 1;
    ctx.setTransform(k, 0, 0, k, 0, 0);
    ctx.clearRect(0, 0, g.w, g.h);
    if (!this.layout || !g.w) return;
    this.arrange();
    const L = this.layout, b = g.bend, fold = g.fold;
    const span = g.h / g.pitch, near = (y: number) => b > 0.3 || Math.abs(y - g.at) < span;
    const at = this.selected ? L.byId.get(this.selected) : undefined;
    const kin = at && family(at);
    ctx.lineCap = 'round';
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'left';

    ctx.lineWidth = 1;
    ctx.strokeStyle = 'rgba(236,234,227,.07)';
    const half = Math.min(g.loops ? L.total / 2 : L.total, b > 0.9 ? Infinity : span);
    for (const m of MARKS) { ctx.beginPath(); this.arc(m.u, g.at - half, g.at + half); ctx.stroke(); }

    for (const r of L.rows) {
      const y = g.wrap(r.y), up = r.up && y + r.up.y - r.y, other = r.up && g.wrap(r.up.y);
      const apart = other !== up && b < 0.9;
      if (!near(y) && !(up !== null && Math.min(y, up) < g.at + span && Math.max(y, up) > g.at - span) && !(apart && near(other!))) continue;
      const seen = (kin && !kin.has(r) ? 0.6 : 1) * (r.faint ? 0.45 : r.live ? 1 : 0.65) * (r.folded ? 1 - fold : 1);
      if (!seen) continue;
      ctx.strokeStyle = this.color(r.node.project);
      ctx.lineWidth = (kin?.has(r) ? 2.6 : 1.7) * (1 - 0.35 * b);
      if (!r.up && b > 0.02) { ctx.globalAlpha = 0.16 * b * seen; this.line(0, r.u0, y); }
      ctx.globalAlpha = seen;
      if (up !== null) { ctx.beginPath(); this.arc(r.u0, up, y); ctx.stroke(); }
      // The parent shows on the other side of where the rows close, so the branch leaves it there too.
      if (apart) { ctx.beginPath(); this.arc(r.u0, other!, other! + y - up!); ctx.stroke(); }
      this.line(r.u0, r.u1, y);
      if (r.reach > r.u1) { ctx.globalAlpha = seen * 0.4; ctx.lineWidth = 1; this.line(r.u1, r.reach, y); }
    }
    if (at) this.drawOtherLinks(L, at);

    for (const r of L.rows) {
      const alpha = r.folded ? 1 - fold : 1;
      if (!near(g.wrap(r.y)) || !alpha) continue;
      const [x, y] = g.point(r.u1, g.wrap(r.y)), c = STATE[this.state(r.node)].color, size = (r.live ? 4.6 : r.faint ? 2.2 : 2.8) * (1 - 0.3 * b);
      ctx.globalAlpha = alpha;
      ctx.lineWidth = 1.4;
      this.dot(x, y, size, c ?? BG, c ?? this.color(r.node.project));
      const mark = r === at ? MARKED : r.node.id === this.open ? OPEN : null;
      if (mark) this.dot(x, y, size + 3.6, null, mark);
    }
    if (fold) this.drawCounts(L, fold);
    this.drawNames(L, at, near, b > 0.55 ? this.drawProjects(L, (b - 0.55) / 0.45) : []);
    if (b < 0.4) this.drawAxis(1 - b / 0.4);
    ctx.globalAlpha = 1;
  }

  /** The links that do not place the selected session, or that it does not place. */
  private drawOtherLinks(L: Layout, at: Row) {
    const { ctx, geo: g } = this;
    ctx.strokeStyle = ctx.fillStyle = MARKED;
    ctx.lineWidth = 1.2;
    ctx.globalAlpha = 0.9;
    for (const l of L.links.get(at.node.id) ?? []) {
      const other = l.main ? undefined : L.byId.get(l.id);
      if (!other) continue;
      const [older, newer] = l.older ? [other, at] : [at, other];
      const u = Math.min(newer.u0, older.u1), y0 = g.wrap(older.y), y1 = g.wrap(newer.y);
      const a = g.point(u, y0), b = g.point(newer.u0, y1), m = g.point(Math.max(0, u - 0.09), (y0 + y1) / 2);
      ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.quadraticCurveTo(m[0], m[1], b[0], b[1]); ctx.stroke();
      this.dot(a[0], a[1], 2.4, MARKED, null);
    }
  }

  private countPoint(q: Group) { return this.geo.point(this.geo.unshare(COUNT_AT), this.geo.wrap(q.count)); }

  private drawCounts(L: Layout, fold: number) {
    const { ctx, geo: g } = this;
    ctx.font = `600 10px ${FONT}`;
    for (const q of L.groups) {
      if (!q.folded) continue;
      const [x, y] = this.countPoint(q), c = g.point(0, g.wrap(q.count)), color = this.color(q.project);
      ctx.globalAlpha = 0.35 * fold;
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.5;
      ctx.beginPath(); ctx.moveTo(c[0], c[1]); ctx.lineTo(x, y); ctx.stroke();
      ctx.globalAlpha = fold;
      this.dot(x, y, COUNT_PX / 2 - 1, BG, color);
      ctx.fillStyle = TEXT;
      ctx.textAlign = 'center';
      ctx.fillText(String(q.folded), x, y + 0.5);
    }
    ctx.textAlign = 'left';
  }

  /** Project names around the ring, the largest first, clear of the running sessions. A name that finds no place stays out. */
  private drawProjects(L: Layout, alpha: number): Box[] {
    const { ctx, geo: g } = this, put: Box[] = [];
    const dots = L.rows.filter((r) => r.live).map((r) => g.point(r.u1, g.wrap(r.y)));
    ctx.font = `600 12px ${FONT}`;
    ctx.globalAlpha = alpha;
    for (const q of [...L.groups].sort((a, b) => b.y1 - b.y0 - (a.y1 - a.y0))) {
      const [x0, y0, a] = g.point(1, g.wrap((q.y0 + q.y1) / 2)), c = Math.cos(a), s = Math.sin(a);
      if (x0 < 0 || x0 > g.w || y0 < 0 || y0 > g.h) continue;
      const text = q.project ?? NO_PROJECT, w = ctx.measureText(text).width;
      for (const [out, dy] of [[13, 0], [13, 15], [13, -15], [26, 0], [26, 15], [26, -15]]) {
        const px = x0 + c * out, y = clamp(y0 + s * (out + 2) + dy, 8, g.h - 8);
        const x = clamp(c > 0.25 ? px : c < -0.25 ? px - w : px - w / 2, 4, g.w - w - 4);
        if (put.some((o) => x < o[0] + o[2] + 6 && o[0] < x + w + 6 && Math.abs(o[1] - y) < 15)
          || dots.some((d) => x < d[0] + 8 && d[0] < x + w + 8 && Math.abs(d[1] - y) < 13)) continue;
        put.push([x, y, w, 14]);
        ctx.fillStyle = this.color(q.project);
        ctx.fillText(text, x, y);
        break;
      }
    }
    return put;
  }

  private drawNames(L: Layout, at: Row | undefined, near: (y: number) => boolean, taken: Box[]) {
    const { ctx, geo: g } = this, b = g.bend, fits = clamp((g.pitch - 12) / 6, 0, 1), size = clamp(g.pitch * 0.75, 9, 14);
    if (!fits) return;
    if (b < 0.4) {
      ctx.font = `600 13px ${FONT}`;
      for (const q of L.groups) {
        const head = g.wrap(q.head);
        if (!near(head)) continue;
        const [x, y, a] = g.point(0, head);
        ctx.save();
        ctx.translate(x, y);
        ctx.rotate(a);
        ctx.globalAlpha = fits * (1 - b / 0.4);
        ctx.fillStyle = this.color(q.project);
        ctx.fillText(q.project ?? NO_PROJECT, 0, 2);
        ctx.restore();
      }
    }
    for (const r of L.rows) {
      const bold = r === at || r.node.id === this.open, ended = !r.live && r !== at;
      const alpha = fits * (ended ? 0.6 * clamp((0.75 - b) / 0.2, 0, 1) : 1);
      if (!alpha || (r.faint && r !== at) || !near(g.wrap(r.y))) continue;
      const [x, y, a] = g.point(1, g.wrap(r.y)), c = Math.cos(a), s = Math.sin(a);
      const edge = Math.min(c > 0 ? (g.w - x) / c : c < 0 ? -x / c : Infinity, s > 0 ? (g.h - y) / s : s < 0 ? -y / s : Infinity) - 17;
      if (edge < 24) continue;
      ctx.font = `${bold ? 600 : 400} ${size}px ${FONT}`;
      const text = this.cut(titleOf(r.node), b > 0.3 ? Math.min(150, edge) : edge), w = ctx.measureText(text).width;
      let clear = true;
      for (let d = 13; clear && taken.length && d <= 13 + w; d += 6) {
        const px = x + c * d, py = y + s * d;
        clear = !taken.some((o) => px > o[0] - 6 && px < o[0] + o[2] + 6 && Math.abs(py - o[1]) < 14);
      }
      if (!clear) continue;
      ctx.save();
      ctx.translate(x, y);
      ctx.rotate(c < 0 ? a + Math.PI : a);
      ctx.textAlign = c < 0 ? 'right' : 'left';
      ctx.globalAlpha = alpha;
      ctx.fillStyle = TEXT;
      ctx.fillText(text, c < 0 ? -13 : 13, 0);
      ctx.restore();
    }
  }

  private drawAxis(alpha: number) {
    const { ctx, geo: g } = this;
    ctx.globalAlpha = alpha;
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, g.w, 22);
    ctx.fillStyle = MUTED;
    ctx.font = `11px ${FONT}`;
    ctx.textAlign = 'center';
    let free = Infinity;
    for (const m of MARKS) {
      const w = ctx.measureText(m.name).width / 2, x = Math.max(w + 2, g.point(m.u, g.at)[0]);
      if (x + w > free) continue;
      ctx.fillText(m.name, x, 12);
      free = x - w - 3;
    }
    ctx.textAlign = 'left';
  }

  // --- Input ---

  private pick(x: number, y: number, reach: number): Row | Group | null {
    const L = this.layout, g = this.geo;
    if (!L) return null;
    if (g.bend > 0.85) for (const q of L.groups) {
      const p = this.countPoint(q);
      if (q.folded && Math.hypot(p[0] - x, p[1] - y) < Math.max(reach, COUNT_PX) / 1.6) return q;
    }
    let best: Row | null = null, bd = Math.max(reach, g.pitch * 0.6);
    for (const r of L.rows) {
      if (r.folded && g.bend > 0.85) continue;
      const at = g.wrap(r.y), a = g.point(r.u0, at), b = g.point(1, at);
      const dx = b[0] - a[0], dy = b[1] - a[1], t = clamp(((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy || 1), 0, 1.6);
      const d = g.rho ? Math.hypot(a[0] + dx * t - x, a[1] + dy * t - y) : Math.abs(b[1] - y);
      if (d < bd) { bd = d; best = r; }
    }
    return best;
  }

  private tap(x: number, y: number, touch: boolean) {
    const hit = this.pick(x, y, touch ? REACH.touch : REACH.mouse);
    if (hit && 'rows' in hit) {
      this.unfolded.add(hit.project);
      this.anchored(() => this.refold());
      this.request();
    } else this.on.tap(hit?.node.id ?? null);
  }

  private bindInput() {
    const c = this.canvas, g = this.geo;
    const at = (e: MouseEvent): [number, number] => { const r = c.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    c.onpointerdown = (e) => {
      c.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, at(e));
      this.pressed = at(e);
      this.dragging = this.pointers.size > 1;
      this.spread = this.speed = 0;
      this.goal = null;
    };
    c.onpointermove = (e) => {
      const from = this.pointers.get(e.pointerId), to = at(e);
      if (!from) {
        const hit = this.pick(...to, REACH.mouse);
        c.title = hit && 'node' in hit ? `${titleOf(hit.node)}\n${hit.node.project ?? NO_PROJECT} · ${STATE[this.state(hit.node)].word}` : '';
        c.style.cursor = hit ? 'pointer' : '';
        return;
      }
      this.pointers.set(e.pointerId, to);
      if (this.pointers.size === 2) {
        const [a, b] = [...this.pointers.values()], d = Math.hypot(a[0] - b[0], a[1] - b[1]);
        if (this.spread) this.zoomBy(Math.log(d / this.spread) * 0.45, (a[1] + b[1]) / 2);
        this.spread = d;
        return;
      }
      this.dragging ||= Math.hypot(to[0] - this.pressed[0], to[1] - this.pressed[1]) > (e.pointerType === 'mouse' ? DRAG.mouse : DRAG.touch);
      if (!this.dragging) return;
      const rows = g.dragged(from, to), dt = Math.max(1, e.timeStamp - this.lastMove);
      this.lastMove = e.timeStamp;
      this.scroll(rows);
      this.speed = dt > 80 ? 0 : this.speed * 0.6 + (rows / dt) * 16 * 0.4;
      this.request();
    };
    c.onpointerup = c.onpointercancel = (e) => {
      if (!this.pointers.delete(e.pointerId)) return;
      this.spread = 0;
      if (this.pointers.size) return;
      if (e.timeStamp - this.lastMove > 80) this.speed = 0;
      if (!this.dragging && e.type === 'pointerup') this.tap(...at(e), e.pointerType !== 'mouse');
      else this.request();
    };
    c.addEventListener('wheel', (e) => {
      e.preventDefault();
      this.goal = null;
      this.speed = 0;
      if (e.ctrlKey || e.metaKey) this.zoomBy(-e.deltaY * 0.003, at(e)[1]);
      else { this.scroll((e.deltaY * (e.deltaMode ? 30 : 1)) / g.pitch); this.request(); }
    }, { passive: false });
  }

  private zoomBy(d: number, y: number) {
    this.setZoom(this.geo.zoom + d, y);
    this.on.zoomed(this.geo.zoom);
  }
}
