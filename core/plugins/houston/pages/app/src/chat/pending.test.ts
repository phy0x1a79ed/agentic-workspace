import { test } from 'node:test';
import assert from 'node:assert/strict';

import { unsettled, unshown, type Pending } from './pending.ts';
import type { Item, Queued } from '../lib/types.ts';

const sent = (text: string, more: Partial<Pending> = {}): Pending => ({ key: 1, text, dictated: false, deliver: () => Promise.reject(new Error('')), after: 'a', before: [], status: 'sending', ...more });
const said = (id: string, text: string, at = 0) => ({ id, at, kind: 'user', from: 'person', text }) as Item;
const waits = (text: string, at: number, from: Queued['from'] = 'person'): Queued => ({ text, at, from });
const texts = (ps: { text: string }[]) => ps.map((p) => p.text);

test('a message leaves the pending ones once the session shows it, while its send still runs too', () => {
  const items = [said('a', 'yes'), said('b', 'one\n\ntwo')];
  const cases: [string, Pending[], Queued[], string[]][] = [
    ['queued', [sent('go')], [waits('go', 5)], []],
    ['in the transcript, joined with another', [sent('two')], [], []],
    ['said before the send', [sent('yes')], [], ['yes']],
    ['the same words waited before the send', [sent('go', { before: [5] })], [waits('go', 5)], ['go']],
    ['the same words twice, one of them queued', [sent('go'), sent('go', { key: 2 })], [waits('go', 5)], ['go']],
    ['an agent said it', [sent('go')], [waits('go', 5, 'agent')], ['go']],
    ['a failed one stays', [sent('go', { status: 'failed' })], [waits('go', 5)], ['go']],
  ];
  for (const [why, pending, queued, want] of cases) assert.deepEqual(texts(unsettled(pending, items, queued)), want, why);
});

test("a seat's line shows until the chat has it, and does not come back after", () => {
  const now = 1_000_000, line = [{ text: 'go' }];
  assert.deepEqual(unshown(line, [], [], [], now), line);
  assert.deepEqual(unshown(line, [sent('go')], [], [], now), []);
  assert.deepEqual(unshown(line, [], [], [waits('go', 5)], now), []);
  assert.deepEqual(unshown(line, [], [said('b', 'go', now - 5000)], [], now), []);
  assert.deepEqual(unshown(line, [], [said('b', 'go', now - 500_000)], [], now), line, 'the same words long ago');
});
