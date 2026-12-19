/**
 * Layout tests, run with `node --test src/modules/tree/layout.test.ts`
 * (Node type-stripping; layout.ts has only type imports).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { buildLayout, chain, fold, type Layout, type Project } from './layout.ts';
import type { Tree, TreeEdge, TreeNode } from '../../lib/types.ts';

const DAY = 864e5;
const NOW = 100 * DAY;

function node(id: string, daysAgo: number, project = 'p'): TreeNode {
  const first = NOW - daysAgo * DAY;
  return { id, title: id, node: 'm', platform: 'cc', project, scope: null, first, last: first + DAY / 4, live: false, state: 'idle', private: false };
}
const edge = (from: string, to: string, kind: TreeEdge['kind'] = 'started'): TreeEdge => ({ from, to, kind });
const tree = (nodes: TreeNode[], edges: TreeEdge[]): Tree => ({ nodes, edges, at: NOW });

function sample(): Tree {
  const nodes = [node('a', 20), node('b', 15), node('c', 12), node('d', 9, 'q'), node('e', 6, 'q'), node('f', 3), node('g', 1), node('lone', 5)];
  return tree(nodes, [edge('a', 'b'), edge('a', 'c', 'cites'), edge('b', 'f', 'git'), edge('d', 'e', 'continues'), edge('c', 'g', 'similar'), edge('a', 'f', 'similar')]);
}

const flat: Project = (th, r, out) => { out[0] = th * 100; out[1] = r; };

test('a child starts after its parent, on its parent\'s stem, and each line is a stem or an arc', () => {
  const { items } = buildLayout(sample());
  assert.equal(items.length, 7);
  items.forEach((it, i) => {
    assert.ok(it.r1 >= it.r0 && it.reach >= it.r1);
    if (it.parent < 0) return;
    const up = items[it.parent];
    assert.ok(it.parent < i && i < up.end);
    assert.ok(it.r0 > up.r0 && it.r0 <= up.reach, 'the arc leaves the parent between its first sign and its reach');
    assert.notEqual(it.th, up.th);
  });
});

test('no branch arc crosses the stem of another session', () => {
  const nodes: TreeNode[] = [], edges: TreeEdge[] = [];
  for (let i = 0; i < 200; i++) {
    nodes.push(node('s' + i, 30 - i * 0.14, 'p' + (i % 5)));
    if (i > 0) edges.push(edge('s' + ((i * 7) % i), 's' + i, i % 4 ? 'similar' : 'git'));
  }
  const { items } = buildLayout(tree(nodes, edges));
  for (const c of items) {
    if (c.parent < 0) continue;
    const lo = Math.min(c.th, items[c.parent].th), hi = Math.max(c.th, items[c.parent].th);
    for (const j of items) if (j.th > lo && j.th < hi) assert.ok(c.r0 < j.r0 || c.r0 > j.reach, 'crossing');
  }
});

test('the parent comes from the strongest kind, then the latest older session', () => {
  const t = tree(
    [node('a', 10), node('b', 8), node('c', 6), node('d', 4), node('e', 2)],
    [edge('a', 'e', 'git'), edge('b', 'e', 'git'), edge('c', 'e', 'similar'), edge('a', 'd', 'similar'), edge('c', 'd', 'cites')],
  );
  const l = buildLayout(t);
  const parentOf = (id: string) => l.items[l.items[l.index.get(id)!].parent]?.node.id;
  assert.equal(parentOf('e'), 'b');
  assert.equal(parentOf('d'), 'c');
});

test('a session without any relation goes to the tray once it has ended', () => {
  const t = sample();
  t.nodes.push({ ...node('lone-live', 4), live: true });
  const l = buildLayout(t);
  assert.deepEqual(l.tray.map((x) => x.id), ['lone']);
  assert.equal(l.index.has('lone'), false);
  assert.equal(l.items[l.index.get('lone-live')!].parent, -1);
});

test('a cycle or a reversed edge does no harm', () => {
  const t = tree([node('a', 9), node('b', 6), node('c', 3)], [edge('a', 'b'), edge('b', 'c'), edge('c', 'a'), edge('b', 'a', 'cites'), edge('c', 'c'), edge('c', 'ghost')]);
  const l = buildLayout(t);
  assert.equal(l.items.length, 3);
  assert.equal(new Set(l.items.map((i) => i.node.id)).size, 3);
  l.items.forEach((it, i) => assert.ok(it.parent < i));
  assert.deepEqual(chain(l, 2).map((i) => l.items[i].node.id), ['c', 'b', 'a']);
});

test('zero and one session', () => {
  const none = buildLayout(tree([], []));
  assert.equal(none.items.length, 0);
  assert.equal(fold(none, flat, 50).length, 0);
  const one = buildLayout(tree([node('a', 2)], []));
  assert.equal(one.items.length, 0);
  assert.equal(one.tray.length, 1);
  const pair = buildLayout(tree([node('a', 2), node('b', 1)], [edge('a', 'b')]));
  assert.equal(pair.items.length, 2);
  assert.ok(Number.isFinite(pair.start));
});

test('folding counts every session once, at any threshold', () => {
  const l = buildLayout(sample());
  for (const tau of [0, 1, 40, 300, 1e9]) {
    const mode = fold(l, flat, tau);
    let shown = 0;
    mode.forEach((m, i) => { if (m === 1) shown += 1; else if (m === 2) shown += l.items[i].end - i; });
    assert.equal(shown, l.items.length, `tau ${tau}`);
    mode.forEach((m, i) => { if (m === 2) for (let j = i + 1; j < l.items[i].end; j++) assert.equal(mode[j], 0); });
  }
});

test('an open subtree does not fold, its folds inside it may', () => {
  const l: Layout = buildLayout(sample());
  const root = 0;
  assert.equal(fold(l, flat, 1e9)[root], 2);
  assert.notEqual(fold(l, flat, 1e9, new Set([root]))[root], 2);
});

test('600 sessions lay out and fold in a few milliseconds', () => {
  const nodes: TreeNode[] = [], edges: TreeEdge[] = [];
  for (let i = 0; i < 600; i++) {
    nodes.push(node('s' + i, 30 - i * 0.05, 'p' + (i % 8)));
    if (i > 0 && i % 7) edges.push(edge('s' + (i - 1 - (i % 3)), 's' + i, i % 5 ? 'similar' : 'cites'));
  }
  const t = tree(nodes, edges);
  const t0 = performance.now();
  const l = buildLayout(t);
  const t1 = performance.now();
  for (let k = 0; k < 20; k++) fold(l, flat, 30);
  const t2 = performance.now();
  assert.ok(t1 - t0 < 50, `layout ${t1 - t0} ms`);
  assert.ok((t2 - t1) / 20 < 5, `fold ${(t2 - t1) / 20} ms`);
});
