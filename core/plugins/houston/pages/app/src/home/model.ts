/** What the wheel shows, from the server's tree: rows in order round the rim, and the joins of each session. */
import type { EdgeKind, Platform, Session, Tree, TreeEdge, TreeNode } from '../lib/types.ts';

export const LOBBY = 'lobby';
export type Mark = 'ask' | 'run' | 'idle' | 'end';

export interface Leaf {
  id: string; name: string; project: string; scope: string | null; platform: Platform; node: string;
  first: number; last: number; mark: Mark;
  /** The session it came from, in the same project. */
  up: string | null;
}
/** One connection of a session: the other end, how, and when its content was written. */
export interface Join { other: string; how: 'read' | 'from' | 'alike'; out: boolean; at: number; edges: TreeEdge[]; branch: boolean }

export interface Model { leaves: Map<string, Leaf>; projects: { name: string; color: string; ids: string[] }[]; joins: Map<string, Join[]> }

const HOW: Record<EdgeKind, Join['how']> = { continued: 'from', seeded: 'from', cleared: 'from', started: 'from', scope: 'from', cites: 'read', opened: 'read', alike: 'alike' };
export const nameOf = (n: Pick<TreeNode, 'id' | 'title'>) => n.title.replace(/^#+\s*/, '') || n.id.slice(0, 8);

/** Hues spread round the circle, so that projects side by side differ clearly. `shown` are the projects with something live. */
export function colours(order: string[], shown: string[]): Map<string, string> {
  const gcd = (a: number, b: number): number => (b ? gcd(b, a % b) : a);
  const n = Math.max(order.length, 1);
  let step = Math.max(1, Math.round(n / 3));
  while (gcd(step, n) !== 1) step++;
  const hue = new Map(order.map((p, i) => [p, (((i * step) % n) * 360) / n]));
  const apart = (a: number, b: number) => Math.abs(((a - b + 540) % 360) - 180);
  for (let i = 1; i < shown.length; i++) {
    const before = hue.get(shown[i - 1])!, after = shown.length > 2 ? hue.get(shown[(i + 1) % shown.length])! : before;
    for (let k = 0; k < 8 && apart(hue.get(shown[i])!, before) < 45; k++) hue.set(shown[i], (hue.get(shown[i])! + (apart(before + 60, after) < 45 ? 100 : 60)) % 360);
  }
  return new Map([...hue].map(([p, h]) => [p, p === LOBBY ? 'hsl(45 8% 66%)' : `hsl(${Math.round(h)} 52% 68%)`]));
}

export function build(tree: Tree, sessions: Session[], asking: Set<string>): Model {
  const live = new Map(sessions.filter((s) => s.state !== 'stopped').map((s) => [s.id, s]));
  const markOf = (id: string): Mark => {
    const s = live.get(id);
    return !s ? 'end' : asking.has(id) || s.state === 'waiting' ? 'ask' : s.state === 'busy' ? 'run' : 'idle';
  };
  const leaves = new Map<string, Leaf>();
  for (const n of tree.nodes) {
    const s = live.get(n.id);
    leaves.set(n.id, { id: n.id, name: s?.name || nameOf(n), project: n.project ?? LOBBY, scope: s?.scope ?? n.scope, platform: n.platform, node: s?.node ?? n.node, first: n.first, last: s ? Date.now() : n.last, mark: markOf(n.id), up: null });
  }
  // A session that began after the tree was read.
  for (const s of live.values()) {
    if (!leaves.has(s.id)) leaves.set(s.id, { id: s.id, name: s.name || s.id.slice(0, 8), project: s.project ?? LOBBY, scope: s.scope, platform: s.platform, node: s.node, first: s.started_at ?? Date.now(), last: Date.now(), mark: markOf(s.id), up: null });
  }

  const joins = new Map<string, Join[]>();
  const pairs = new Map<string, { who: string; whom: string; how: Join['how']; at: number; edges: TreeEdge[]; branch: boolean }>();
  for (const e of tree.edges) {
    const from = leaves.get(e.from), to = leaves.get(e.to);
    if (!from || !to || from === to) continue;
    const branch = e.main && from.project === to.project;
    if (branch) to.up = from.id;
    const how = HOW[e.kind];
    // The `who` of a reading is the reader, and of a start the session that came of it.
    const key = [e.from, e.to].sort().join(' ');
    const have = pairs.get(key);
    if (!have) pairs.set(key, { who: e.to, whom: e.from, how, at: e.at, edges: [e], branch });
    else {
      have.edges.push(e);
      if (branch || (have.how === 'alike' && how !== 'alike')) Object.assign(have, { how, at: e.at, branch: have.branch || branch, who: e.to, whom: e.from });
    }
  }
  for (const p of pairs.values()) {
    const add = (id: string, j: Join) => joins.get(id)?.push(j) ?? joins.set(id, [j]);
    add(p.who, { other: p.whom, how: p.how, out: true, at: p.at, edges: p.edges, branch: p.branch });
    add(p.whom, { other: p.who, how: p.how, out: false, at: p.at, edges: p.edges, branch: p.branch });
  }

  const rank = (list: string[]) => { const m = new Map(list.map((v, i) => [v, i])); return (v: string) => m.get(v) ?? list.length; };
  const family = rank(tree.order.families), circle = rank(tree.order.projects.map((p) => p || LOBBY));
  const owns = new Map<string, Leaf[]>();
  for (const l of leaves.values()) owns.get(l.project)?.push(l) ?? owns.set(l.project, [l]);
  const names = [...owns.keys()].sort((a, b) => circle(a) - circle(b) || a.localeCompare(b));
  const kids = new Map<string, Leaf[]>();
  for (const l of leaves.values()) if (l.up) kids.get(l.up)?.push(l) ?? kids.set(l.up, [l]);
  const alive = names.filter((p) => owns.get(p)!.some((l) => l.mark !== 'end'));
  const color = colours(names, alive);
  const projects = names.map((name) => {
    const ids: string[] = [], seen = new Set<string>();
    const add = (l: Leaf) => {
      if (seen.has(l.id)) return;
      seen.add(l.id);
      ids.push(l.id);
      // Newest first, so that no branch crosses another.
      (kids.get(l.id) ?? []).sort((a, b) => b.first - a.first).forEach(add);
    };
    const own = owns.get(name)!;
    own.filter((l) => !l.up).sort((a, b) => family(a.id) - family(b.id) || b.first - a.first).forEach(add);
    // Records that go round in a circle have no root.
    own.forEach((l) => { if (!seen.has(l.id)) { l.up = null; add(l); } });
    return { name, color: color.get(name)!, ids };
  });
  return { leaves, projects, joins };
}

const DAY = 86400e3;
const SCALE = [[0, 1], [DAY, .78], [7 * DAY, .55], [30 * DAY, .25], [60 * DAY, 0]];
/** A time as its place on the radius: 0 is long ago and 1 is now. */
export function place(ms: number, now: number): number {
  const age = Math.max(0, now - ms);
  for (let i = 1; i < SCALE.length; i++) {
    const [a, x] = SCALE[i - 1], [b, y] = SCALE[i];
    if (age <= b) return x + ((y - x) * (age - a)) / (b - a);
  }
  return 0;
}

export function sayJoin(j: Join): string {
  if (j.how === 'alike') return 'similar work';
  if (j.how === 'read') return j.out ? 'read by this one' : 'read this one';
  return j.out ? 'led to this one' : 'came from this one';
}
