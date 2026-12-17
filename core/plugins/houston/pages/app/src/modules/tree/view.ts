/** Draws the ring on a canvas and turns touch, mouse and wheel into camera moves and taps. */
import type { RunState } from '../../lib/types.ts';
import { Camera, wrap } from './camera.ts';
import { R_OUT, TAU, fold, radiusAt, type Item, type Kind, type Layout } from './layout.ts';
import { Colors, WAITING_COLOR, dayText, isLive } from './look.ts';

const FONT = 'system-ui,-apple-system,"Segoe UI",Roboto,sans-serif';
const BG = '#0e0e10';
const RING_AGES = [1, 2, 4, 7, 14, 30, 60, 90, 180, 365];
const DAY = 864e5;
const ARC_WIDTH: Record<Kind, number> = { started: 2.8, git: 2.8, cites: 2.2, continues: 1.8, message: 1.3, read: 1.1, similar: 1 };
const REACH_MOUSE = 14;
const REACH_TOUCH = 28;
const NEAR_MAX = 6;

/** A thing under a tap: a session or a fold, with its screen distance. */
export interface Near { group: boolean; index: number; d: number }
export interface Handlers { tap(near: Near[]): void }

export class TreeView {
  readonly cam = new Camera();
  private canvas = document.createElement('canvas');
  private pulses = document.createElement('div');
  private ctx = this.canvas.getContext('2d')!;
  private layout: Layout | null = null;
  private colors = new Colors([]);
  private states = new Map<string, RunState>();
  private selected = -1;
  private group = -1;
  private linked: ReadonlySet<number> = new Set();
  private open: ReadonlySet<number> = new Set();
  private foldValue = 0;
  private dpr = 1;
  private frame = 0;
  private anim = 0;
  private mode: Uint8Array = new Uint8Array(0);
  private pos = new Float32Array(0);
  private pulseEls = new Map<number, HTMLElement>();
  private widths = new Map<string, number>();
  private pointers = new Map<number, [number, number]>();
  private grab: { at: { th: number; r: number }; pinch?: { d: number; z: number } } | null = null;
  private press: { x: number; y: number; t: number; moved: boolean; touch: boolean } | null = null;
  private watch: ResizeObserver;
  private off: (() => void)[] = [];

  constructor(private host: HTMLElement, private on: Handlers) {
    this.canvas.className = 'hx-canvas';
    this.pulses.className = 'hx-pulses';
    host.append(this.canvas, this.pulses);
    this.watch = new ResizeObserver(() => this.resize());
    this.watch.observe(host);
    this.bindInput();
    this.resize();
  }

  destroy() {
    this.watch.disconnect();
    cancelAnimationFrame(this.frame);
    cancelAnimationFrame(this.anim);
    this.off.forEach((f) => f());
    this.canvas.remove();
    this.pulses.remove();
  }

  setLayout(layout: Layout, colors: Colors, keepView: boolean) {
    this.layout = layout;
    this.colors = colors;
    this.mode = new Uint8Array(layout.items.length);
    this.pos = new Float32Array(layout.items.length * 4);
    if (!keepView) this.home();
    this.request();
  }

  setStates(states: Map<string, RunState>) { this.states = states; this.request(); }
  setSelection(selected: number, group: number, linked: ReadonlySet<number>, open: ReadonlySet<number>) {
    this.selected = selected;
    this.group = group;
    this.linked = linked;
    this.open = open;
    this.request();
  }
  setFold(v: number) { this.foldValue = v; this.request(); }

  /** The start view: the whole ring, turned to the largest tree. */
  home() {
    this.cam.home(this.layout?.start ?? 0);
    this.request();
  }

  /** Turns and zooms the view, with a short glide, so that session `i` sits in the upper middle. */
  focus(i: number) {
    const it = this.layout?.items[i];
    if (!it) return;
    const from = { z: this.cam.z, th: this.cam.th, rh: this.cam.rh };
    this.cam.zoomTo(Math.max(from.z, this.cam.zmin * 2.2));
    this.cam.pin(this.cam.w / 2, this.cam.h * 0.4, { th: it.th, r: (it.r0 + it.r1) / 2 });
    const to = { z: this.cam.z, th: this.cam.th, rh: this.cam.rh };
    const t0 = performance.now();
    cancelAnimationFrame(this.anim);
    const step = (t: number) => {
      const q = Math.min(1, (t - t0) / 400), e = 1 - (1 - q) ** 3;
      this.cam.z = from.z + (to.z - from.z) * e;
      this.cam.th = from.th + wrap(to.th - from.th) * e;
      this.cam.rh = from.rh + (to.rh - from.rh) * e;
      this.draw();
      if (q < 1) this.anim = requestAnimationFrame(step);
    };
    this.anim = requestAnimationFrame(step);
  }

  request() {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => { this.frame = 0; this.draw(); });
  }

  private resize() {
    const r = this.host.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return;
    this.dpr = window.devicePixelRatio || 1;
    this.canvas.width = Math.round(r.width * this.dpr);
    this.canvas.height = Math.round(r.height * this.dpr);
    const first = this.cam.w === 0;
    this.cam.resize(r.width, r.height);
    if (first) this.cam.home(this.layout?.start ?? 0);
    this.request();
  }

  private stateOf(it: Item): RunState {
    return this.states.get(it.node.id) ?? (it.node.live ? it.node.state : 'stopped');
  }

  private textWidth(s: string, weight: number) {
    const key = weight + s;
    let w = this.widths.get(key);
    if (w === undefined) {
      this.ctx.font = `${weight} 12px ${FONT}`;
      w = this.ctx.measureText(s).width;
      this.widths.set(key, w);
    }
    return w;
  }

  private clip(s: string, px: number, weight: number) {
    if (this.textWidth(s, weight) <= px) return s;
    let lo = 0, hi = s.length;
    while (lo < hi) {
      const m = (lo + hi + 1) >> 1;
      if (this.textWidth(s.slice(0, m) + '…', weight) <= px) lo = m; else hi = m - 1;
    }
    return s.slice(0, lo) + '…';
  }

  draw() {
    const { ctx, cam, layout } = this;
    const W = cam.w, H = cam.h;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.fillStyle = BG;
    ctx.fillRect(0, 0, W, H);
    if (!layout) return;
    const { items } = layout;
    const q = [0, 0], centre = [0, 0];
    cam.centre(centre);

    const s = this.foldValue;
    const tau = s < 0.02 ? 0 : s > 0.97 ? Infinity : 8 * 100 ** s;
    const mode = (this.mode = fold(layout, (th, r, out) => cam.map(th, r, out), tau, this.open));
    const pos = this.pos;
    const onScreen = (x: number, y: number, m = 30) => x > -m && x < W + m && y > -m && y < H + m;

    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    const rings = this.drawRings(q);

    for (let i = 0; i < items.length; i++) {
      if (!mode[i]) continue;
      const it = items[i];
      cam.map(it.th, it.r0, q); pos[4 * i] = q[0]; pos[4 * i + 1] = q[1];
      if (mode[i] === 1) { cam.map(it.th, it.r1, q); pos[4 * i + 2] = q[0]; pos[4 * i + 3] = q[1]; }
      else { pos[4 * i + 2] = pos[4 * i]; pos[4 * i + 3] = pos[4 * i + 1]; }
    }

    for (let i = 0; i < items.length; i++) {
      const it = items[i];
      if (!mode[i] || it.parent < 0) continue;
      const via = it.via ?? 'similar', weak = via === 'similar';
      ctx.strokeStyle = weak ? '#8fa0b8' : this.colors.of(it.node.project);
      ctx.globalAlpha = weak ? 0.35 : via === 'read' || via === 'message' ? 0.8 : 0.95;
      ctx.lineWidth = ARC_WIDTH[via];
      ctx.beginPath();
      this.arc(items[it.parent].th, it.th, it.r0, q);
      ctx.stroke();
    }

    for (let i = 0; i < items.length; i++) {
      if (!mode[i] || mode[i] === 2) continue;
      const it = items[i], x0 = pos[4 * i], y0 = pos[4 * i + 1], x1 = pos[4 * i + 2], y1 = pos[4 * i + 3];
      if ((x0 < -40 && x1 < -40) || (x0 > W + 40 && x1 > W + 40) || (y0 < -40 && y1 < -40) || (y0 > H + 40 && y1 > H + 40)) continue;
      const c = this.colors.of(it.node.project);
      ctx.strokeStyle = c;
      ctx.globalAlpha = 0.75;
      ctx.lineWidth = 3.5;
      ctx.beginPath(); ctx.moveTo(x0, y0); ctx.lineTo(x1, y1); ctx.stroke();
      if (it.reach > it.r1) {
        cam.map(it.th, it.reach, q);
        ctx.globalAlpha = 0.5;
        ctx.lineWidth = 1.6;
        ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(q[0], q[1]); ctx.stroke();
      }
    }
    ctx.globalAlpha = 1;

    const boxes: number[][] = [], marks = new Map<number, [number, number]>();
    const cands: { x: number; y: number; text: string; weight: number; fill: string; score: number; fold: boolean }[] = [];
    const level = cam.level(), lv = level < 0.28 ? 0 : level < 0.6 ? 1 : 2;
    const dot = (x: number, y: number, r: number, fill: string, stroke?: string, sw = 0) => {
      ctx.beginPath(); ctx.arc(x, y, r, 0, TAU); ctx.fillStyle = fill; ctx.fill();
      if (stroke) { ctx.strokeStyle = stroke; ctx.lineWidth = sw; ctx.stroke(); }
    };

    for (let i = 0; i < items.length; i++) {
      if (!mode[i]) continue;
      const it = items[i], x = pos[4 * i], y = pos[4 * i + 1], c = this.colors.of(it.node.project);
      if (mode[i] === 2) {
        let waiting = 0, live = 0;
        for (let j = i; j < it.end; j++) {
          const st = this.stateOf(items[j]);
          if (st === 'waiting') waiting++;
          if (isLive(st)) live++;
        }
        const sel = this.group === i;
        if (onScreen(x, y)) {
          dot(x, y, 11, c, sel ? '#fff' : waiting ? WAITING_COLOR : live ? '#fff' : BG, sel || waiting || live ? 2.5 : 1.5);
          ctx.fillStyle = BG; ctx.font = `700 12px ${FONT}`; ctx.textAlign = 'center';
          ctx.fillText(String(it.end - i), x, y + 4.5);
          boxes.push([x - 12, y - 12, x + 12, y + 12]);
          if (waiting) marks.set(i, [x, y]);
          cands.push({ x, y, text: `${this.nameOf(i)} · ${it.end - i}`, weight: 600, fill: c, score: 50 + it.end - i, fold: true });
        }
        continue;
      }
      const st = this.stateOf(it), waiting = st === 'waiting', live = isLive(st);
      const tx = pos[4 * i + 2], ty = pos[4 * i + 3], sel = this.selected === i;
      if (live && onScreen(tx, ty)) {
        if (waiting) { dot(tx, ty, 9, c, WAITING_COLOR, 3); marks.set(i, [tx, ty]); }
        else dot(tx, ty, st === 'busy' ? 6 : 5, BG, st === 'busy' ? '#fff' : '#8b93a1', 2);
        boxes.push([tx - 8, ty - 8, tx + 8, ty + 8]);
      }
      if (!onScreen(x, y)) continue;
      dot(x, y, 4.5, c);
      boxes.push([x - 7, y - 7, x + 7, y + 7]);
      if (sel) { ctx.beginPath(); ctx.arc(x, y, 11, 0, TAU); ctx.strokeStyle = '#fff'; ctx.lineWidth = 2; ctx.stroke(); }
      else if (this.linked.has(i)) {
        ctx.beginPath(); ctx.arc(x, y, 10, 0, TAU); ctx.strokeStyle = '#ffd27a'; ctx.lineWidth = 2; ctx.setLineDash([3, 2]); ctx.stroke(); ctx.setLineDash([]);
      }
      const score = (waiting ? 5 : 0) + (live ? 2 : 0) + (sel ? 9 : 0) + (this.linked.has(i) ? 3 : 0) + it.r0 / R_OUT;
      if (lv === 2 || (lv === 1 && score >= 2) || (lv === 0 && (waiting || sel))) {
        cands.push({ x: live ? tx : x, y: live ? ty : y, text: it.node.title || it.node.id.slice(0, 8), weight: waiting ? 600 : 400, fill: waiting ? '#ffb4a8' : '#e6edf3', score, fold: false });
      }
    }

    this.drawLabels(cands, boxes, rings, centre);
    this.placePulses(marks);
  }

  private nameOf(i: number) {
    const { items } = this.layout!;
    const count = new Map<string, number>(), scopes = new Set<string | null>();
    for (let j = i; j < items[i].end; j++) {
      const n = items[j].node;
      count.set(n.project ?? '', (count.get(n.project ?? '') ?? 0) + 1);
      scopes.add(n.scope);
    }
    const names = [...count].sort((a, b) => b[1] - a[1]).map(([p]) => p);
    if (scopes.size === 1) return (items[i].node.scope || names[0] || '').split('/').pop()!;
    return names.length === 1 ? names[0] : `${names[0]} +${names.length - 1}`;
  }

  /** A polyline along a ring, cut where the view's seam at the far side of the circle would join its ends. */
  private arc(th0: number, th1: number, r: number, q: number[]) {
    const { ctx, cam } = this;
    const n = Math.max(1, Math.min(60, Math.ceil(Math.abs(th1 - th0) / 0.05)));
    let prev = NaN;
    for (let k = 0; k <= n; k++) {
      const th = th0 + ((th1 - th0) * k) / n, w = wrap(th - cam.th);
      cam.map(th, r, q);
      if (k === 0 || Math.abs(w - prev) > Math.PI) ctx.moveTo(q[0], q[1]); else ctx.lineTo(q[0], q[1]);
      prev = w;
    }
  }

  private drawRings(q: number[]) {
    const { ctx, cam, layout } = this;
    const out: { x: number; y: number; text: string }[] = [];
    ctx.strokeStyle = '#202a38';
    ctx.lineWidth = 1;
    ctx.beginPath();
    const ages = [0, ...RING_AGES.filter((a) => a < layout!.days), layout!.days];
    for (const age of ages) {
      const r = radiusAt(age, layout!.days);
      let best: number[] | null = null, bd = 1e9, prev = NaN;
      for (let k = 0; k <= 120; k++) {
        const th = cam.th + (k / 120 - 0.5) * TAU, w = wrap(th - cam.th);
        cam.map(th, r, q);
        if (k === 0 || Math.abs(w - prev) > Math.PI) ctx.moveTo(q[0], q[1]); else ctx.lineTo(q[0], q[1]);
        prev = w;
        if (q[0] < 8 || q[0] > cam.w - 60 || q[1] < 14 || q[1] > cam.h - 8) continue;
        const d = Math.abs(q[0] - (cam.w < 600 ? 26 : 60)) + (q[1] < cam.h * 0.5 ? 0 : 30);
        if (d < bd) { bd = d; best = [q[0], q[1]]; }
      }
      if (best) out.push({ x: best[0], y: best[1], text: age === 0 ? 'now' : dayText(layout!.at - age * DAY) });
    }
    ctx.stroke();
    return out;
  }

  private drawLabels(
    cands: { x: number; y: number; text: string; weight: number; fill: string; score: number; fold: boolean }[],
    boxes: number[][], rings: { x: number; y: number; text: string }[], centre: number[],
  ) {
    const { ctx, cam } = this;
    const W = cam.w, H = cam.h, maxw = W < 600 ? 160 : 280;
    const free = (b: number[]) => b[0] >= 2 && b[2] <= W - 2 && b[1] >= 2 && b[3] <= H - 2
      && !boxes.some((o) => b[0] < o[2] && b[2] > o[0] && b[1] < o[3] && b[3] > o[1]);
    ctx.textAlign = 'left';
    ctx.lineWidth = 3.5;
    ctx.strokeStyle = BG;
    const put = (x: number, y: number, text: string, weight: number, fill: string) => {
      let ux = x - centre[0], uy = y - centre[1];
      const len = Math.hypot(ux, uy) || 1;
      ux /= len; uy /= len;
      const w = this.textWidth(text, weight) + 6;
      for (const [dx, dy] of [[ux * 12, uy * 12], [12, 0], [-12, 0], [0, -14], [0, 16]]) {
        const tx = x + dx, ty = y + dy + 4, left = dx > 4 ? tx : dx < -4 ? tx - w : tx - w / 2;
        const b = [left, ty - 11, left + w, ty + 4];
        if (!free(b)) continue;
        boxes.push(b);
        ctx.font = `${weight} 12px ${FONT}`;
        ctx.strokeText(text, left + 3, ty);
        ctx.fillStyle = fill;
        ctx.fillText(text, left + 3, ty);
        return;
      }
    };
    cands.sort((a, b) => b.score - a.score);
    let placed = 0;
    for (const c of cands) {
      if (!c.fold && placed++ > 90) break;
      put(c.x, c.y, this.clip(c.text, maxw, c.weight), c.weight, c.fill);
    }
    ctx.font = `400 12px ${FONT}`;
    for (const r of rings) {
      const w = this.textWidth(r.text, 400), b = [r.x - 2, r.y - 12, r.x + w + 4, r.y + 4];
      if (!free(b)) continue;
      boxes.push(b);
      ctx.strokeText(r.text, r.x + 1, r.y);
      ctx.fillStyle = '#8a94a3';
      ctx.fillText(r.text, r.x + 1, r.y);
    }
  }

  /** Rings of waiting sessions pulse by CSS, so a redraw does not restart them. */
  private placePulses(marks: Map<number, [number, number]>) {
    for (const [i, el] of this.pulseEls) if (!marks.has(i)) { el.remove(); this.pulseEls.delete(i); }
    for (const [i, [x, y]] of marks) {
      let el = this.pulseEls.get(i);
      if (!el) { el = document.createElement('i'); el.className = 'hx-pulse'; this.pulses.append(el); this.pulseEls.set(i, el); }
      el.style.transform = `translate(${x.toFixed(1)}px,${y.toFixed(1)}px)`;
    }
  }

  /** The sessions and folds nearest to a screen point, nearest first. */
  nearest(x: number, y: number, reach: number): Near[] {
    const { items } = this.layout ?? { items: [] as Item[] };
    const out: Near[] = [], pos = this.pos;
    for (let i = 0; i < items.length; i++) {
      const m = this.mode[i];
      if (!m) continue;
      const ax = pos[4 * i], ay = pos[4 * i + 1], bx = pos[4 * i + 2], by = pos[4 * i + 3];
      let d: number;
      if (m === 2) d = Math.hypot(x - ax, y - ay) - 8;
      else {
        const dx = bx - ax, dy = by - ay, len = dx * dx + dy * dy;
        const t = len ? Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / len)) : 0;
        d = Math.hypot(x - (ax + t * dx), y - (ay + t * dy));
      }
      if (d <= reach) out.push({ group: m === 2, index: i, d });
    }
    return out.sort((a, b) => a.d - b.d).slice(0, NEAR_MAX);
  }

  private bindInput() {
    const c = this.canvas, { cam } = this;
    const at = (e: { clientX: number; clientY: number }): [number, number] => {
      const r = c.getBoundingClientRect();
      return [e.clientX - r.left, e.clientY - r.top];
    };
    const regrab = () => {
      const ps = [...this.pointers.values()];
      if (ps.length === 1) this.grab = { at: cam.unmap(ps[0][0], ps[0][1]) };
      else if (ps.length >= 2) {
        const m = [(ps[0][0] + ps[1][0]) / 2, (ps[0][1] + ps[1][1]) / 2];
        this.grab = { at: cam.unmap(m[0], m[1]), pinch: { d: Math.hypot(ps[0][0] - ps[1][0], ps[0][1] - ps[1][1]), z: cam.z } };
      } else this.grab = null;
    };
    const listen = <K extends keyof HTMLElementEventMap>(k: K, f: (e: HTMLElementEventMap[K]) => void, opt?: AddEventListenerOptions) => {
      c.addEventListener(k, f, opt);
      this.off.push(() => c.removeEventListener(k, f));
    };
    listen('pointerdown', (e) => {
      cancelAnimationFrame(this.anim);
      c.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, at(e));
      regrab();
      this.press = this.pointers.size === 1 ? { x: e.clientX, y: e.clientY, t: performance.now(), moved: false, touch: e.pointerType !== 'mouse' } : null;
    });
    listen('pointermove', (e) => {
      if (!this.pointers.has(e.pointerId)) return;
      this.pointers.set(e.pointerId, at(e));
      const g = this.grab;
      if (!g) return;
      if (this.press && Math.hypot(e.clientX - this.press.x, e.clientY - this.press.y) > 8) this.press.moved = true;
      if (this.press && !this.press.moved) return;
      const ps = [...this.pointers.values()];
      if (g.pinch && ps.length >= 2) {
        const d = Math.hypot(ps[0][0] - ps[1][0], ps[0][1] - ps[1][1]);
        cam.zoomTo(g.pinch.z * (d / g.pinch.d));
        cam.pin((ps[0][0] + ps[1][0]) / 2, (ps[0][1] + ps[1][1]) / 2, g.at);
      } else if (!g.pinch) cam.pin(ps[0][0], ps[0][1], g.at);
      this.request();
    });
    const release = (e: PointerEvent) => {
      const was = this.pointers.size;
      this.pointers.delete(e.pointerId);
      const p = this.press;
      if (e.type === 'pointerup' && p && !p.moved && was === 1 && performance.now() - p.t < 600) {
        const [x, y] = at(e);
        this.on.tap(this.nearest(x, y, p.touch ? REACH_TOUCH : REACH_MOUSE));
      }
      this.press = null;
      regrab();
    };
    listen('pointerup', release);
    listen('pointercancel', release);
    listen('wheel', (e) => {
      e.preventDefault();
      const [x, y] = at(e), w = cam.unmap(x, y);
      cam.zoomTo(cam.z * Math.exp(-e.deltaY * 0.0016));
      cam.pin(x, y, w);
      this.request();
    }, { passive: false });
  }
}
