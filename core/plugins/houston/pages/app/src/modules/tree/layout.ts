/**
 * Orders the sessions into rows: a child below its parent, sessions without a parent grouped by
 * project. Pure: no DOM, no clock. `bend.ts` puts the rows on the screen.
 */
import type { Tree, TreeEdge, TreeNode } from '../../lib/types.ts';

const HOUR = 36e5;
/** Where an age sits between the oldest edge (0) and now (1): an hour, a day, a week and a month each take a quarter. */
export const MARKS: readonly { age: number; u: number; name: string }[] = [
  { age: 0, u: 1, name: 'now' }, { age: HOUR, u: 0.75, name: 'hour' }, { age: 24 * HOUR, u: 0.5, name: 'day' },
  { age: 168 * HOUR, u: 0.25, name: 'week' }, { age: 720 * HOUR, u: 0, name: 'month' },
];
const CHILD_STEP = 0.035;
const MIN_LENGTH = 0.02;
const ENDED_MAX = 0.985;
const GAP = 0.35;
const FAINT = 0.5;
const FOLD_OLDER_THAN = 0.25;
const FOLD_MIN = 3;

export interface Row {
  node: TreeNode;
  up: Row | null;
  group: Group;
  live: boolean;
  /** An ended ancestor that "Running only" keeps as a thin line. */
  faint: boolean;
  /** Start, last sign, and the start of the latest child, from 0 (oldest) to 1 (now). */
  u0: number;
  u1: number;
  reach: number;
  /** Old enough to disappear into the group's count in the ring. */
  folded: boolean;
  y: number;
}

export interface Group {
  project: string | null;
  rows: Row[];
  folded: number;
  /** Middle of the heading, then of the count, in rows. */
  head: number;
  count: number;
  y0: number;
  y1: number;
}

export interface Link { id: string; kind: TreeEdge['kind']; main: boolean; older: boolean }

export interface Layout {
  groups: Group[];
  rows: Row[];
  byId: Map<string, Row>;
  links: Map<string, Link[]>;
  total: number;
}

export function position(age: number): number {
  for (let i = 1; i < MARKS.length; i++) {
    const a = MARKS[i - 1], b = MARKS[i];
    if (age <= b.age) return a.u + ((b.u - a.u) * (Math.max(age, 0) - a.age)) / (b.age - a.age);
  }
  return 0;
}

export function buildLayout(tree: Tree, live: (n: TreeNode) => boolean, runningOnly: boolean): Layout {
  const nodes = new Map(tree.nodes.map((n) => [n.id, n]));
  const links = new Map<string, Link[]>(tree.nodes.map((n) => [n.id, []]));
  const parent = new Map<string, string>();
  for (const e of tree.edges) {
    const a = nodes.get(e.from), b = nodes.get(e.to);
    // A parent is always the older one, so the input cannot make a cycle.
    if (!a || !b || a.first > b.first || (a.first === b.first && a.id >= b.id)) continue;
    if (e.main) parent.set(b.id, a.id);
    links.get(a.id)!.push({ id: b.id, kind: e.kind, main: e.main, older: false });
    links.get(b.id)!.push({ id: a.id, kind: e.kind, main: e.main, older: true });
  }
  for (const l of links.values()) l.sort((p, q) => +q.older - +p.older || +q.main - +p.main);

  const keep = new Set<string>();
  for (const n of nodes.values()) {
    if (!runningOnly) keep.add(n.id);
    else if (live(n)) for (let id: string | undefined = n.id; id && !keep.has(id); id = parent.get(id)) keep.add(id);
  }

  const kids = new Map<string, TreeNode[]>();
  const roots: TreeNode[] = [];
  for (const id of keep) {
    const n = nodes.get(id)!, up = parent.get(id);
    if (up === undefined) roots.push(n);
    else if (!kids.get(up)?.push(n)) kids.set(up, [n]);
  }
  // Running sessions rank by their start, so a finished turn does not reorder the rows.
  const rank = (n: TreeNode): number => Math.max(live(n) ? 1e15 + n.first : n.last, ...(kids.get(n.id) ?? []).map(rank));
  const ranked = roots.map((n) => ({ n, r: rank(n) })).sort((a, b) => b.r - a.r || (a.n.id < b.n.id ? -1 : 1));

  const groups = new Map<string | null, Group>();
  const byId = new Map<string, Row>();
  const walk = (node: TreeNode, up: Row | null, group: Group): Row => {
    const on = live(node);
    const u0 = Math.min(0.96, Math.max(position(tree.at - node.first), up ? up.u0 + CHILD_STEP : 0));
    const u1 = on ? 1 : Math.min(ENDED_MAX, Math.max(position(tree.at - node.last), u0 + MIN_LENGTH));
    const row: Row = { node, up, group, live: on, faint: runningOnly && !on, u0, u1, reach: u1, folded: false, y: 0 };
    group.rows.push(row);
    byId.set(node.id, row);
    // The latest child comes first, so no branch crosses the line of an older sibling.
    for (const k of (kids.get(node.id) ?? []).sort((a, b) => b.first - a.first)) row.reach = Math.max(row.reach, walk(k, row, group).u0);
    return row;
  };
  for (const { n } of ranked) {
    let g = groups.get(n.project);
    if (!g) groups.set(n.project, (g = { project: n.project, rows: [], folded: 0, head: 0, count: 0, y0: 0, y1: 0 }));
    walk(n, null, g);
  }
  const list = [...groups.values()].sort((a, b) => +(a.project === null) - +(b.project === null));
  const layout: Layout = { groups: list, rows: list.flatMap((g) => g.rows), byId, links, total: 0 };
  place(layout, 0, 0);
  return layout;
}

/**
 * Marks the old ended branches of each project that the ring shows as one count: older than a week
 * and, at `pitch(u)` pixels between neighbours, too small to read. `open` holds what must stay.
 */
export function markFolds(layout: Layout, pitch: (u: number) => number, readable: number, open: { projects: ReadonlySet<string | null>; row: Row | undefined }) {
  for (const g of layout.groups) {
    for (const r of g.rows) r.folded = !open.projects.has(g.project) && !r.live && !r.faint && r.u1 < FOLD_OLDER_THAN && pitch(r.u1) < readable;
    for (let i = g.rows.length - 1; i >= 0; i--) if (!g.rows[i].folded && g.rows[i].up) g.rows[i].up!.folded = false;
    for (let r: Row | null = open.row ?? null; r; r = r.up) r.folded = false;
    g.folded = g.rows.filter((r) => r.folded).length;
    if (g.folded < FOLD_MIN) { g.folded = 0; for (const r of g.rows) r.folded = false; }
  }
}

/** Sets each row's middle. At `fold` 1 the folded rows take no room, and each count takes `countRoom` rows. */
export function place(layout: Layout, fold: number, countRoom: number) {
  let y = 0;
  for (const g of layout.groups) {
    g.head = y + GAP + 0.5;
    y += GAP + 1;
    g.y0 = y;
    for (const r of g.rows) {
      const w = (r.faint ? FAINT : 1) * (r.folded ? 1 - fold : 1);
      r.y = y + w / 2;
      y += w;
    }
    const room = g.folded ? fold * countRoom : 0;
    g.count = y + room / 2;
    y += room;
    g.y1 = y;
  }
  layout.total = y + GAP;
}

/** Room for a count, in rows, so that it spans `size` pixels of a circle of `around` pixels that all rows share. */
export function countRoom(layout: Layout, size: number, around: number): number {
  const counts = layout.groups.filter((g) => g.folded).length;
  if (!counts) return 0;
  place(layout, 1, 0);
  return (size * layout.total) / Math.max(around - size * counts, around / 2);
}

/** The row, its ancestors and everything below it. */
export function family(layout: Layout, row: Row): Set<Row> {
  const below = new Set([row]);
  for (const r of row.group.rows) if (r.up && below.has(r.up)) below.add(r);
  for (let r = row.up; r; r = r.up) below.add(r);
  return below;
}
