/** Run with `node --test src/modules/tree/layout.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { Bend } from './bend.ts';
import { buildLayout, countRoom, markFolds, place, position, type Layout } from './layout.ts';
import type { Tree, TreeEdge, TreeNode } from '../../lib/types.ts';

const DAY = 864e5;
const NOW = 100 * DAY;

function node(id: string, daysAgo: number, project: string | null = 'p', live = false): TreeNode {
  const first = NOW - daysAgo * DAY;
  return { id, title: id, node: 'm', platform: 'cc', project, scope: null, first, last: live ? NOW : first + DAY / 4, live, state: 'idle', private: false };
}
const edge = (from: string, to: string, main = true): TreeEdge => ({ from, to, kind: 'cites', main });
const build = (nodes: TreeNode[], edges: TreeEdge[] = [], runningOnly = false) => buildLayout({ nodes, edges, projects: [], at: NOW }, (n) => n.live, runningOnly);
const order = (l: Layout) => l.rows.map((r) => r.node.id).join(' ');

test('an hour, a day, a week and a month take a quarter each', () => {
  assert.deepEqual([0, 1 / 24, 1, 7, 30, 90].map((d) => position(d * DAY)), [1, 0.75, 0.5, 0.25, 0, 0]);
});

test('a child sits below its parent and starts to its right, also when both are past the edge', () => {
  const l = build([node('a', 90), node('b', 80), node('c', 2)], [edge('a', 'b'), edge('b', 'c')]);
  assert.equal(order(l), 'a b c');
  for (const r of l.rows) if (r.up) assert.ok(r.y > r.up.y && r.u0 > r.up.u0 && r.up.reach >= r.u0);
});

test('no branch crosses the line of another session', () => {
  const nodes: TreeNode[] = [], edges: TreeEdge[] = [];
  for (let i = 0; i < 200; i++) {
    nodes.push(node('s' + i, 25 - i * 0.12));
    if (i) edges.push(edge('s' + ((i * 7) % i), 's' + i));
  }
  const { rows } = build(nodes, edges);
  for (const c of rows) if (c.up) for (const r of rows) if (r.y > c.up.y && r.y < c.y) assert.ok(c.u0 <= r.u0 || c.u0 > r.reach);
});

test('projects follow the latest activity, running ones first, and no project comes last', () => {
  const l = build([node('old', 9, 'x'), node('new', 1, 'y'), node('run', 20, 'z', true), node('misc', 5, null, true)]);
  assert.deepEqual(l.groups.map((g) => g.project), ['z', 'y', 'x', null]);
});

test('only a main link places a session', () => {
  const l = build([node('a', 9), node('b', 6), node('c', 3)], [edge('a', 'c', false), edge('b', 'c')]);
  assert.equal(l.byId.get('c')!.up!.node.id, 'b');
  assert.equal(l.byId.get('a')!.up, null);
  assert.deepEqual(l.links.get('c')!.map((x) => [x.id, x.main, x.older]), [['b', true, true], ['a', false, true]]);
});

test('running only keeps the running sessions and their ended ancestors', () => {
  const l = build([node('a', 9), node('b', 6), node('c', 3, 'p', true), node('d', 2)], [edge('a', 'b'), edge('b', 'c'), edge('a', 'd')], true);
  assert.deepEqual(l.rows.map((r) => [r.node.id, r.faint]), [['a', true], ['b', true], ['c', false]]);
});

test('the ring counts old branches, but not one with a newer session, an opened project or the selection', () => {
  const nodes = [node('a', 20), node('b', 19), node('c', 18), node('d', 17), node('up', 16), node('new', 1), node('q1', 20, 'q'), node('q2', 20, 'q')];
  const l = build(nodes, [edge('up', 'new')]);
  const folded = (projects: string[], row?: string) => {
    markFolds(l, () => 1, 6, { projects: new Set(projects), row: row ? l.byId.get(row) : undefined });
    return l.rows.filter((r) => r.folded).map((r) => r.node.id).sort().join('');
  };
  assert.equal(folded(['p']), '');
  assert.equal(folded([], 'a'), 'bcd');
  assert.equal(folded([]), 'abcd');
  const before = order(l), room = countRoom(l, 20, 600);
  place(l, 1, room);
  assert.equal(order(l), before);
  assert.ok(Math.abs((600 * room) / l.total - 20) < 1);
});

test('the rows are straight when zoomed in and close around one point when zoomed out', () => {
  const g = new Bend();
  g.w = 390; g.h = 500; g.total = 100;
  g.fit();
  assert.equal(g.point(1, 3)[0], g.point(1, 60)[0]);
  g.zoom = 0;
  g.fit();
  const [x, y] = g.point(0, 10), [x2, y2] = g.point(0, 70);
  assert.ok(Math.hypot(x - x2, y - y2) < 0.01 && Math.abs(x - 195) < 0.01 && Math.abs(y - 250) < 0.01);
  const a = g.point(1, 0), b = g.point(1, 100);
  assert.ok(Math.hypot(a[0] - b[0], a[1] - b[1]) < 0.01, 'the ring has no gap');
  let last = -Infinity;
  for (g.zoom = 1; g.zoom > 0.01; g.zoom -= 0.02) {
    g.fit();
    const bend = g.bend;
    assert.ok(bend >= last);
    last = bend;
  }
});

test('the rows go round when they do not fit, and stand still when they do', () => {
  const g = new Bend();
  g.w = 390; g.h = 500; g.total = 100;
  g.fit();
  g.at = -2;
  g.fit();
  assert.deepEqual([g.at, g.wrap(97), g.wrap(1)], [98, 97, 101]);
  g.total = 10;
  g.fit();
  assert.deepEqual([g.at, g.wrap(0), g.wrap(9)], [5, 0, 9]);
});
