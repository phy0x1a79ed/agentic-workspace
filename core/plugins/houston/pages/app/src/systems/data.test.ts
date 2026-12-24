/** Run with `node --test src/systems/data.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { area, hour, jobRow, line, lost, mergeHistory, pairs, places, SLOTS, tiers } from './data.ts';
import type { Coarse, Fleet, FleetNode, Job } from '../lib/types.ts';

const AT = 1e12;
const s = (age_s: number, cpu = 1) => ({ at: AT - age_s * 1000, cpu }) as Coarse;

test('the hour has a place per sample, forgives jitter, and shows where a machine stopped', () => {
  const steady = Array.from({ length: SLOTS }, (_, i) => s(i * 30 + (i % 3) * 7 + 20));
  assert.equal(lost(hour(steady, AT)), 0);
  assert.equal(hour(steady, AT).slice(1).filter((v) => !v).length, 0);
  const dead = steady.filter((v) => v.at < AT - 720e3);
  assert.ok(Math.abs(lost(hour(dead, AT)) - .2) < .02);
  assert.equal(lost(hour([], AT)), 1);
});

test('a hole splits the drawing', () => {
  assert.equal(area([10, null, 20]).match(/M/g)!.length, 2);
  assert.equal(area([10, null, 20]).match(/Z/g)!.length, 2);
  assert.equal(line([10, 10, null, 20]).match(/M/g)!.length, 2);
});

test('fresh samples join the held ones once', () => {
  const held = { at: AT, step_s: 30, nodes: { oak: { samples: [s(60), s(30)], seen: 1 }, fern: { samples: [s(4000)], seen: 1 } } };
  const got = mergeHistory(held, { at: AT + 1, step_s: 30, nodes: { oak: { samples: [s(30), s(0)], seen: 2 } } });
  assert.equal(got.nodes.oak.samples.length, 3);
  assert.equal(got.nodes.fern.samples.length, 0);
});

const node = (name: string, role: string, more: Partial<FleetNode> = {}) => ({ node: name, role, last_seen: AT / 1000, down: null, services: [], plugins: [], providers: [], links: [], ...more }) as unknown as FleetNode;

test('machines, clusters and lab machines land in their groups, with their state', () => {
  const link = (to: string, key: string, state: string) => ({ to, key, state, detail: null, checked_at: null });
  const fleet = { nodes: [
    node('oak', 'homebase', { links: [link('fern', 'user', 'up'), link('beech', 'user', 'signed_out'), link('bench', 'user', 'up')] as never }),
    node('fern', 'work', { links: [link('oak', 'service', 'up')] as never, providers: [{ id: 'beech', slots: 4, running: 0 }] }),
    node('pine', 'desktop', { down: AT / 1000 - 7200 }), node('elm', 'desktop', { down: AT / 1000 - 300 }),
  ] } as unknown as Fleet;
  const got = places(fleet, { elm: 'lab' }, AT);
  assert.deepEqual(got.map((p) => [p.name, p.group, p.state]), [['oak', 'service', ''], ['fern', 'personal', ''], ['pine', 'personal', 'off'], ['bench', 'lab', ''], ['elm', 'lab', 'down'], ['beech', 'hpc', 'login']]);
  const all = fleet.nodes.flatMap((n) => n.links!.map((l) => ({ from: n.node, to: l.to, key: l.key, state: l.state, detail: null })));
  assert.deepEqual(pairs(all), [{ a: 'fern', b: 'oak', key: 'user', ba: 'user', ab: 'service' }, { a: 'bench', b: 'oak', key: 'user', ba: 'user' }]);
});

test('a job says its time against the estimate', () => {
  const job = { id: '1', title: 't', node: 'oak', caller: null, provider: 'beech', provider_node: 'fern', phase: 'started', asked_at: 0, started_at: AT - 600e3, ended_at: null, estimate_s: 1200 } as Job;
  const at = (j: Partial<Job>, names = ['beech']) => { const r = jobRow({ ...job, ...j }, AT, new Set(names)); return [r.to, Math.round(r.share), r.say]; };
  assert.deepEqual(at({}), ['beech', 50, '10 min left']);
  assert.deepEqual(at({ estimate_s: 300 }, []), ['fern', 100, '5 min over its estimate']);
  assert.deepEqual(at({ started_at: null }), ['beech', 0, 'waiting for a slot']);
  assert.deepEqual(at({ estimate_s: null }), ['beech', 0, '10 min so far']);
});

test('a load splits into jobs, agents and the rest, and never past what was measured', () => {
  assert.deepEqual(tiers(60, 25, 15, null), { jobs: 25, agents: 15, rest: 20, total: 60, at: null });
  assert.deepEqual(tiers(30, 25, 15, 1), { jobs: 25, agents: 5, rest: 0, total: 30, at: 1 });
});
