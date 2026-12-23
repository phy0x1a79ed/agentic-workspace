/** The shapes of the network ring, in a box 360 wide with its centre at 180. */
import type { Group } from '../lib/types.ts';
import type { pairs, Place } from './data.ts';

type Point = [number, number];
type Pair = ReturnType<typeof pairs>[number];
/** The space between groups, as a share of a machine's slice. */
const GAP = .5;
const TAU = 2 * Math.PI;

export const pol = (r: number, a: number): Point => [180 + r * Math.cos(a), 180 + r * Math.sin(a)];
export const xy = (p: Point): string => `${p[0].toFixed(1)} ${p[1].toFixed(1)}`;
export const bend = (r: number, a: number, b: number): string => `M${xy(pol(r, a))}A${r} ${r} 0 ${Math.abs(b - a) > Math.PI ? 1 : 0} ${b > a ? 1 : 0} ${xy(pol(r, b))}`;
const turn = (a: number) => ((a % TAU) + TAU) % TAU;

const runs = (at: Place[]) => {
  const out: { group: Group; n: number }[] = [];
  for (const p of at) { const last = out.at(-1); if (last?.group === p.group) last.n++; else out.push({ group: p.group, n: 1 }); }
  return out;
};
const sliceOf = (at: Place[]) => TAU / (at.length + GAP * runs(at).length || 1);

/** The first group sits in the middle of the top. */
export function arcs(at: Place[]): { group: Group; a: number; b: number }[] {
  const slice = sliceOf(at), l = runs(at);
  let a = -Math.PI / 2 - ((l[0]?.n ?? 0) * slice) / 2;
  return l.map(({ group, n }) => { const arc = { group, a, b: a + n * slice }; a = arc.b + GAP * slice; return arc; });
}

/** Where each machine is, and the two ends of each line. Each line has its own place on a machine's slice. */
export function ring(at: Place[], lines: Pair[]): { at: Map<string, number>; slice: number; wires: (Pair & { u: number; v: number })[] } {
  const slice = sliceOf(at), where = new Map<string, number>();
  let i = 0;
  for (const arc of arcs(at)) for (let k = 0; arc.a + (k + .5) * slice < arc.b; k++) where.set(at[i++].name, arc.a + (k + .5) * slice);
  const wires = lines.map((p) => ({ ...p, u: 0, v: 0 }));
  for (const [name, a] of where) {
    const other = (w: Pair) => where.get(w.a === name ? w.b : w.a)!;
    const own = wires.filter((w) => w.a === name || w.b === name).sort((p, q) => turn(other(q) - a) - turn(other(p) - a));
    own.forEach((w, k) => { w[w.a === name ? 'u' : 'v'] = a + ((k + .5) / own.length - .5) * slice * .8; });
  }
  return { at: where, slice, wires };
}

/** A line between two places on the ring. It bends less toward the middle the further they are apart, and one that leads thickens toward its end. */
export function wire(u: number, v: number, leads: boolean): string {
  const s = pol(124, u), e = pol(124, v), far = Math.min(turn(u - v), turn(v - u)) / Math.PI, m = .75 - .6 * far;
  const c = [0, 1].map((j) => 180 + ((s[j] + e[j]) / 2 - 180) * m) as Point;
  const side = (t: number, w: number): string => {
    const p = (j: number) => (1 - t) ** 2 * s[j] + 2 * t * (1 - t) * c[j] + t * t * e[j], d = (j: number) => 2 * (1 - t) * (c[j] - s[j]) + 2 * t * (e[j] - c[j]);
    const len = Math.hypot(d(0), d(1)) || 1, h = w * (leads ? .5 + 2 * t ** 4 : .7);
    return xy([p(0) - (d(1) / len) * h, p(1) + (d(0) / len) * h]);
  };
  const ts = Array.from({ length: 21 }, (_, i) => i / 20);
  return `M${[...ts.map((t) => side(t, 1)), ...ts.reverse().map((t) => side(t, -1))].join('L')}Z`;
}

/** The bend of a job's line. Jobs side by side fan out. */
export function middle(p: Point, q: Point, nth: number): Point {
  const d = Math.hypot(q[0] - p[0], q[1] - p[1]) || 1;
  return [180 + ((p[1] - q[1]) / d) * 30 * nth, 180 + ((q[0] - p[0]) / d) * 30 * nth];
}
