/**
 * Places a session tree on a ring. Radius is time (the rim is now), angle puts
 * related sessions side by side. Every line is a stem at a constant angle or an
 * arc at a constant radius. Pure: no DOM, no clock.
 */
import type { Tree, TreeEdge, TreeNode } from '../../lib/types.ts';

export type Kind = TreeEdge['kind'];
/** Strongest first. A session takes its parent from the strongest kind it has. */
export const KINDS: readonly Kind[] = ['started', 'cites', 'read', 'message', 'git', 'continues', 'similar'];

export const TAU = Math.PI * 2;
export const R_OUT = 400;
export const R_IN = 110;
const DAY = 864e5;
const STEP_SAME_PROJECT = 1;
const STEP_OTHER_PROJECT = 2;
const SEAM = 2;
const MIN_FOLD = 3;

export interface Link {
  id: string;
  kind: Kind;
  /** The other session is the older one of the two. */
  older: boolean;
}

/** One session, in preorder: its subtree is the items from its own index up to `end`. */
export interface Item {
  node: TreeNode;
  parent: number;
  via: Kind | null;
  end: number;
  th: number;
  /** Radius of the first and of the last sign of the session. */
  r0: number;
  r1: number;
  /** Radius to which the stem is drawn: past `r1` it reaches the latest child. */
  reach: number;
}

export interface Layout {
  items: Item[];
  index: Map<string, number>;
  /** Ended sessions with no relation to any other. */
  tray: TreeNode[];
  links: Map<string, Link[]>;
  /** Epoch ms of the rim. */
  at: number;
  /** Age in days at the inner ring. */
  days: number;
  /** Angle of the middle of the largest tree. */
  start: number;
}

export function radiusAt(age: number, days: number): number {
  return R_IN + (R_OUT - R_IN) * (1 - Math.sqrt(Math.min(Math.max(age, 0), days) / days));
}

const byTime = (a: TreeNode, b: TreeNode) => a.first - b.first || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

export function buildLayout(tree: Tree): Layout {
  const seen = new Map<string, TreeNode>();
  for (const n of tree.nodes) if (!seen.has(n.id)) seen.set(n.id, n);
  const nodes = [...seen.values()].sort(byTime);
  const n = nodes.length;
  const rank = new Map(nodes.map((x, i) => [x.id, i]));

  // An edge's direction comes from the clock, so a cycle in the input cannot make a cycle here.
  const strength = new Map(KINDS.map((k, i) => [k, i]));
  const pairs = new Map<number, { a: number; b: number; k: number }>();
  for (const e of tree.edges) {
    const x = rank.get(e.from), y = rank.get(e.to), k = strength.get(e.kind);
    if (x === undefined || y === undefined || x === y || k === undefined) continue;
    const a = Math.min(x, y), b = Math.max(x, y), key = a * n + b, old = pairs.get(key);
    if (!old || k < old.k) pairs.set(key, { a, b, k });
  }

  const parent = new Int32Array(n).fill(-1);
  const via = new Int8Array(n).fill(-1);
  const related = new Uint8Array(n);
  const links = new Map<string, Link[]>();
  const link = (from: number, to: number, k: number, older: boolean) => {
    const list = links.get(nodes[from].id) ?? [];
    list.push({ id: nodes[to].id, kind: KINDS[k], older });
    links.set(nodes[from].id, list);
  };
  for (const { a, b, k } of pairs.values()) {
    related[a] = related[b] = 1;
    link(a, b, k, false);
    link(b, a, k, true);
    if (via[b] < 0 || k < via[b] || (k === via[b] && a > parent[b])) { parent[b] = a; via[b] = k; }
  }
  for (const list of links.values()) list.sort((p, q) => KINDS.indexOf(p.kind) - KINDS.indexOf(q.kind));

  const children: number[][] = nodes.map(() => []);
  const roots: number[] = [];
  const tray: TreeNode[] = [];
  for (let i = 0; i < n; i++) {
    if (!related[i] && !nodes[i].live) tray.push(nodes[i]);
    else if (parent[i] < 0) roots.push(i);
    else children[parent[i]].push(i);
  }
  // The latest child sits next to its parent, so no arc crosses the stem of an older sibling's subtree.
  for (const c of children) c.sort((p, q) => q - p);

  const projectOf = (i: number) => nodes[i].project ?? '';
  const firstOfProject = new Map<string, number>();
  for (const r of roots) if (!firstOfProject.has(projectOf(r))) firstOfProject.set(projectOf(r), r);
  roots.sort((p, q) => firstOfProject.get(projectOf(p))! - firstOfProject.get(projectOf(q))! || p - q);

  const order: number[] = [];
  const slotOf: number[] = [];
  let slot = 0;
  roots.forEach((r, k) => {
    if (k > 0) slot += projectOf(r) === projectOf(roots[k - 1]) ? STEP_SAME_PROJECT : STEP_OTHER_PROJECT;
    const stack = [r];
    while (stack.length) {
      const i = stack.pop()!;
      order.push(i);
      slotOf.push(slot++);
      const kids = children[i];
      for (let j = kids.length - 1; j >= 0; j--) stack.push(kids[j]);
    }
  });

  const pos = new Int32Array(n).fill(-1);
  order.forEach((i, p) => { pos[i] = p; });
  const size = new Int32Array(order.length).fill(1);
  for (let p = order.length - 1; p >= 0; p--) if (parent[order[p]] >= 0) size[pos[parent[order[p]]]] += size[p];

  const now = tree.at;
  const days = Math.max(3, ...nodes.map((x) => (now - x.first) / DAY));
  const step = TAU / (slot + SEAM);
  const items: Item[] = order.map((i, p) => {
    const x = nodes[i];
    const r0 = radiusAt((now - x.first) / DAY, days) + 0.002 * i;
    const r1 = Math.max(r0, radiusAt((now - x.last) / DAY, days));
    return { node: x, parent: parent[i] < 0 ? -1 : pos[parent[i]], via: via[i] < 0 ? null : KINDS[via[i]], end: p + size[p], th: slotOf[p] * step, r0, r1, reach: r1 };
  });
  for (const it of items) if (it.parent >= 0) items[it.parent].reach = Math.max(items[it.parent].reach, it.r0);

  let big = 0;
  for (let p = 0; p < items.length; p++) if (items[p].parent < 0 && size[p] > size[big]) big = p;
  const start = items.length ? items[big].th + (size[big] / 2) * step : 0;

  return { items, index: new Map(items.map((it, p) => [it.node.id, p])), tray, links, at: now, days, start };
}

export type Project = (th: number, r: number, out: number[]) => void;

/**
 * Chooses what to draw when sessions sit closer than `tau` pixels. A subtree whose
 * screen box is smaller than that folds into one node at its root, when it holds
 * at least three sessions. `open` lists
 * subtrees that must stay unfolded. Mode 1 is a plain session, 2 the root of a
 * fold, 0 a session inside one.
 */
export function fold(layout: Layout, project: Project, tau: number, open?: ReadonlySet<number>): Uint8Array {
  const { items } = layout;
  const n = items.length, mode = new Uint8Array(n).fill(1);
  if (tau <= 0 || n === 0) return mode;
  const x0 = new Float64Array(n).fill(Infinity), y0 = new Float64Array(n).fill(Infinity);
  const x1 = new Float64Array(n).fill(-Infinity), y1 = new Float64Array(n).fill(-Infinity);
  const q = [0, 0];
  for (let i = n - 1; i >= 0; i--) {
    const it = items[i];
    for (const r of [it.r0, it.reach]) {
      project(it.th, r, q);
      if (q[0] < x0[i]) x0[i] = q[0];
      if (q[0] > x1[i]) x1[i] = q[0];
      if (q[1] < y0[i]) y0[i] = q[1];
      if (q[1] > y1[i]) y1[i] = q[1];
    }
    const p = it.parent;
    if (p >= 0) {
      if (x0[i] < x0[p]) x0[p] = x0[i];
      if (x1[i] > x1[p]) x1[p] = x1[i];
      if (y0[i] < y0[p]) y0[p] = y0[i];
      if (y1[i] > y1[p]) y1[p] = y1[i];
    }
  }
  for (let i = 0; i < n;) {
    const it = items[i];
    if (it.end - i >= MIN_FOLD && !open?.has(i) && Math.hypot(x1[i] - x0[i], y1[i] - y0[i]) < tau) {
      mode[i] = 2;
      mode.fill(0, i + 1, it.end);
      i = it.end;
    } else i++;
  }
  return mode;
}

/** The item itself and every ancestor. */
export function chain(layout: Layout, i: number): number[] {
  const out: number[] = [];
  for (let p = i; p >= 0; p = layout.items[p].parent) out.push(p);
  return out;
}
