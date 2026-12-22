/** Run with `node --test src/modules/machines/data.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { arrows, merge, stampMs } from './data.ts';
import type { Sample } from '../../lib/types.ts';

test('a roster time is seconds or an ISO string', () => {
  assert.equal(stampMs(1_700_000_000), 1_700_000_000_000);
  assert.equal(stampMs('2026-12-17T12:00:00Z'), Date.parse('2026-12-17T12:00:00Z'));
  assert.equal(stampMs(null), null);
  assert.equal(stampMs('never'), null);
});

test('only samples newer than the held ones are kept, and the newest 90', () => {
  const s = (ts: number): Sample => ({ ts });
  assert.deepEqual(merge([s(1), s(2)], [s(2), s(3)]).map((x) => x.ts), [1, 2, 3]);
  const many = merge([], Array.from({ length: 120 }, (_, i) => s(i + 1)));
  assert.equal(many.length, 90);
  assert.equal(many[0].ts, 31);
});

test('arrows join a call to the plugin that serves its tool or contract, and mark one that resolves nowhere', () => {
  const mesh = {
    nodes: [{ node: 'n1', connected: true, entries: [
      { tool: 'chat', plugin: 'chat', calls: [{ tool: 'store', verbs: ['put'] }, { tool: 'ghost', verbs: ['x'], soft: true }, { contract: 'harness@1', verbs: ['list'] }] },
      { tool: 'store', plugin: 'store' },
      { tool: 'h', plugin: 'harness-a', implements: ['harness@1'] },
    ] }],
    calls: [{ node: 'n1', caller: 'chat', tool: 'store', n: 7 }],
  };
  const got = arrows(mesh).map((a) => `${a.from}>${a.to}${a.missing ? '!' : ''}${a.soft ? '~' : ''}:${a.n}`);
  assert.deepEqual(got, ['chat>ghost!~:0', 'chat>harness-a:0', 'chat>store:7']);
});
