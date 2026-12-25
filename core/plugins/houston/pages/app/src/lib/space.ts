/** The geometry of the canvas around an open exhibit: where its windows stand, and the lines, loops and tabs between them. */
export interface Box { l: number; t: number; r: number; b: number }
/** A window on the canvas. The first one, the seed, has no `from`. `at` is how far its link is below the top of the window it is in. */
export interface Slot { id: number; from: number | null; side: number; x: number; y: number; w: number; h: number; z: number; at: number; moved: boolean }
/** A handle of a covered window. It runs on from where it shows to its window, behind what covers that. */
export interface Tab { id: number; side: 'top' | 'low' | 'left' | 'right'; box: Box; z: number }

const GAP = 24, ASIDE = 110, TAB = 30;
/** How far below its top a window's line ends. */
export const HEAD = 20;
const meet = (a: Box, b: Box) => a.l < b.r && b.l < a.r && a.t < b.b && b.t < a.b;
export const boxOf = (s: Slot): Box => ({ l: s.x, t: s.y, r: s.x + s.w, b: s.y + s.h });

/** A window and those it came from, up to the seed. */
export function chain<T extends { id: number; from: number | null }>(all: T[], id: number | null): T[] {
  const w = all.find((o) => o.id === id);
  return w ? [w, ...chain(all, w.from)] : [];
}

/** Lines up the windows on each side in the order of their links, so that the lines between them do not cross. Each stays as near
    to its link as its neighbours allow. A window that was dragged keeps its place. */
export function lineUp(all: Slot[]): void {
  const cols = new Map<number, Slot[]>(), parent = (s: Slot) => all.find((o) => o.id === s.from)!;
  for (const s of all) if (s.from !== null) { const k = chain(all, s.id).length * 10 + s.side; cols.set(k, [...(cols.get(k) ?? []), s]); }
  for (const [, col] of [...cols].sort((a, b) => a[0] - b[0])) {
    const list = col.filter((s) => !s.moved).map((s) => ({ s, p: parent(s), want: parent(s).y + s.at - HEAD }));
    list.sort((a, b) => a.p.y - b.p.y || a.want - b.want);
    // Windows that would touch form a block, and a block sits at the mean of the places its windows want.
    const blocks: { list: typeof list; h: number; sum: number; y: number }[] = [];
    for (const one of list) {
      let b = { list: [one], h: one.s.h, sum: one.want, y: one.want };
      for (let o = blocks.at(-1); o && o.y + o.h + GAP > b.y; o = blocks.at(-1)) {
        blocks.pop();
        b = { list: [...o.list, ...b.list], sum: o.sum + b.sum - (o.h + GAP) * b.list.length, h: o.h + GAP + b.h, y: 0 };
        b.y = b.sum / b.list.length;
      }
      blocks.push(b);
    }
    for (const b of blocks) {
      let y = b.y;
      for (const { s, p } of b.list) {
        s.x = s.side > 0 ? p.x + p.w + ASIDE : p.x - ASIDE - s.w;
        s.y = y;
        y += s.h + GAP;
      }
    }
  }
}

/** The rows of a link, from the boxes of its pieces. A sentence can wrap over several. */
export function rows(pieces: Box[]): Box[] {
  const out: Box[] = [];
  for (const p of pieces) {
    const b = { l: p.l - 6, t: p.t - 3, r: p.r + 6, b: p.b + 3 }, o = out.at(-1);
    if (o && Math.abs(o.t - b.t) < 6) { o.l = Math.min(o.l, b.l); o.r = Math.max(o.r, b.r); } else out.push(b);
  }
  return out;
}
/** The row that lies nearest to a side, where the line meets it. */
export const nearest = (rs: Box[], side: number): Box => rs.reduce((m, n) => ((side > 0 ? n.r > m.r : n.l < m.l) ? n : m));

/** A closed line through the points, with round corners. */
function round(p: [number, number][], r: number): string {
  return p.map((b, i) => {
    const near = (q: [number, number]) => { const d = Math.hypot(q[0] - b[0], q[1] - b[1]) || 1, k = Math.min(r, d / 2) / d; return [b[0] + (q[0] - b[0]) * k, b[1] + (q[1] - b[1]) * k]; };
    return `${i ? 'L' : 'M'}${near(p.at(i - 1)!)} Q${b} ${near(p[(i + 1) % p.length])}`;
  }).join(' ') + 'Z';
}
/** A loop around the rows. Two rows that share no width get a loop each. */
export function loops(rs: Box[]): string[] {
  const sets: Box[][] = [];
  for (const r of rs) { const s = sets.at(-1), o = s?.at(-1); if (s && o && r.l < o.r - 12 && o.l < r.r - 12) s.push(r); else sets.push([r]); }
  return sets.map((s) => {
    const mid = (i: number) => (s[i].b + s[i + 1].t) / 2, right: [number, number][] = [], left: [number, number][] = [];
    s.forEach((r, i) => { const t = i ? mid(i - 1) : r.t, b = i < s.length - 1 ? mid(i) : r.b; right.push([r.r, t], [r.r, b]); left.unshift([r.l, b], [r.l, t]); });
    const p = [...right, ...left];
    return round(p.filter((q, i) => { const o = p.at(i - 1)!; return Math.hypot(q[0] - o[0], q[1] - o[1]) > 0.5; }), 8);
  });
}

/** A window whose title lies under another has a tab. It shows at the first edge where it is in the clear. */
export function tabs(all: Slot[], wide: (id: number) => number): Tab[] {
  const taken: Box[] = [], out: Tab[] = [];
  for (const s of all) {
    if (s.from === null) continue;
    const a = boxOf(s), above = all.filter((o) => o.z > s.z).map(boxOf).filter((b) => meet(a, b));
    if (!above.some((b) => Math.min(a.r, b.r) - Math.max(a.l, b.l) > (a.r - a.l) / 2 && Math.min(a.t + 40, b.b) - Math.max(a.t, b.t) > 16)) continue;
    const W = wide(s.id), top = Math.min(a.t, ...above.map((b) => b.t)), low = Math.max(a.b, ...above.map((b) => b.b)), left = Math.min(a.l, ...above.map((b) => b.l)), right = Math.max(a.r, ...above.map((b) => b.r));
    const at: { side: Tab['side']; see: Box; box: Box }[] = [], xs: number[] = [], ys: number[] = [];
    for (let x = a.l + 16; x + W < a.r - 16; x += 40) xs.push(x);
    for (let y = a.t + 16; y + TAB < a.b - 10; y += 34) ys.push(y);
    for (const x of xs) at.push({ side: 'top', see: { l: x, r: x + W, t: top - TAB, b: top }, box: { l: x, r: x + W, t: top - TAB, b: a.t + 1 } });
    for (const x of xs) at.push({ side: 'low', see: { l: x, r: x + W, t: low, b: low + TAB }, box: { l: x, r: x + W, t: a.b - 1, b: low + TAB } });
    for (const y of ys) at.push({ side: 'left', see: { l: left - W, r: left, t: y, b: y + TAB }, box: { l: left - W, r: a.l + 1, t: y, b: y + TAB } }, { side: 'right', see: { l: right, r: right + W, t: y, b: y + TAB }, box: { l: a.r - 1, r: right + W, t: y, b: y + TAB } });
    const free = at.find((c) => !all.some((o) => o !== s && meet(c.see, boxOf(o))) && !taken.some((o) => meet(c.see, o))), c = free ?? at[0];
    if (!c) continue;
    taken.push(c.see);
    out.push({ id: s.id, side: c.side, box: c.box, z: free ? s.z : 99999 });
  }
  return out;
}
