/** Run with `node --test src/home/model.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { build, colour, place } from './model.ts';
import type { Session, Tree, TreeEdge, TreeNode } from '../lib/types.ts';

const node = (id: string, project: string | null, first: number, live = false) => ({ id, title: id, node: 'oak', platform: 'cc', project, scope: null, first, last: first + 1, live, state: 'idle', private: false }) as TreeNode;
const edge = (from: string, to: string, kind: TreeEdge['kind'], main: boolean) => ({ from, to, kind, main, at: 1, title: null }) as TreeEdge;

test('children follow their parent, newest first, and a branch into another project is a link', () => {
  const tree: Tree = {
    nodes: [node('a', 'p', 1), node('b', 'p', 2), node('c', 'p', 3), node('d', 'q', 4), node('z', 'p', 9)],
    edges: [edge('a', 'b', 'started', true), edge('a', 'c', 'scope', true), edge('a', 'd', 'started', true), edge('b', 'c', 'cites', false), edge('b', 'c', 'opened', false)],
    order: { projects: ['q', 'p'], families: ['a', 'z'] }, at: 0,
  };
  const live = [{ id: 'n', node: 'oak', platform: 'cx', name: 'new', project: null, state: 'busy', started_at: 5 }] as unknown as Session[];
  const m = build(tree, live, new Set());
  assert.deepEqual(m.projects.map((p) => [p.name, p.ids.join('')]), [['q', 'd'], ['p', 'acbz'], ['lobby', 'n']]);
  assert.equal(m.leaves.get('d')!.up, null);
  assert.equal(m.leaves.get('n')!.mark, 'run');
  assert.deepEqual(m.joins.get('d')!.map((j) => [j.other, j.how, j.out, j.branch]), [['a', 'from', true, false]]);
  assert.deepEqual(m.joins.get('b')!.map((j) => [j.other, j.how, j.out, j.edges.length]), [['a', 'from', true, 1], ['c', 'read', false, 2]]);
});

test('a project has the colour that the server keeps for it, whatever else shows', () => {
  assert.equal(colour('garden', { garden: 120 }), 'hsl(120 52% 68%)');
  assert.equal(colour('lobby', { lobby: 120 }), 'hsl(45 8% 66%)');
  assert.equal(colour('new', {}), colour('new', { garden: 120 }));
});

test('the radius marks a day, a week and a month', () => {
  const day = 86400e3;
  assert.deepEqual([0, day, 7 * day, 30 * day, 90 * day].map((a) => place(1e12 - a, 1e12)), [1, .78, .55, .25, 0]);
});
