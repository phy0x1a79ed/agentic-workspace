/** Run with `node --test src/modules/chat/fold.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { buildRows, compactsItself, summarize } from './fold.ts';
import type { Item } from '../lib/types.ts';

const steps = (tools: string[], failed: number[] = []) => {
  const items = tools.flatMap((tool, i) => [
    { id: `t${i}`, at: i, kind: 'tool', tool, title: tool, input: '' },
    { id: `r${i}`, at: i, kind: 'tool_result', for: `t${i}`, text: '', error: failed.includes(i) },
  ]) as Item[];
  const row = buildRows(items)[0];
  assert.equal(row.kind, 'fold');
  return row.kind === 'fold' ? row.steps : [];
};

test('a fold says what its tools did, and counts what does not fit', () => {
  const cases: [string[], number[], string][] = [
    [['mcp__awm__reflection'], [], 'Used awm reflection'],
    [['Read'], [0], 'Read 1 file, 1 failed'],
    [['Read', 'Bash', 'Bash', 'exec_command'], [2], 'Ran 3 commands, read 1 file, 1 failed'],
    [['A', 'B', 'C', 'D', 'E', 'F', 'F'], [], 'Used F 2 times, used A, used B, used 3 other tools'],
  ];
  for (const [tools, failed, want] of cases) assert.equal(summarize(steps(tools, failed)), want);
  assert.equal(summarize(steps(['Bash', 'Bash']), true), 'So far ran 2 commands');
});

test('a question is one line with its id, its answer is not said twice, and a failed one leaves nothing', () => {
  const ask = (id: string, text: string) => [
    { id, at: 1, kind: 'tool', tool: 'mcp__awm__basic', title: 'ask', input: '{"verb":"ask","args":{"title":"Which \\"date\\"?","text":"' },
    { id: `${id}r`, at: 2, kind: 'tool_result', for: id, text, error: false },
  ];
  const answer = { id: 'u', at: 3, kind: 'user', from: 'person', text: 'Answer to "Which "date"?" (e0123456789ab): The average' };
  const rows = buildRows([...ask('a', '{"ok":true,"id":"e0123456789ab"}'), ...ask('b', 'refused'), answer] as Item[]);
  assert.deepEqual(rows, [{ kind: 'ask', key: 'a', title: 'Which "date"?', id: 'e0123456789ab' }]);
});

test('feedback on a plan shows as a message of the person, in the words each harness wraps it in', () => {
  const cases: [string, string, string | null][] = [
    ['ExitPlanMode', 'The tool use was rejected. To tell you how to proceed, the user said:\nuse notes.txt', 'use notes.txt'],
    ['exit_plan_mode', 'The user chose to keep planning; their feedback: split step 1', 'split step 1'],
    ['ExitPlanMode', 'User has approved your plan.', null],
    ['Bash', 'the user said:\nno', null],
  ];
  for (const [tool, text, want] of cases) {
    const items = [{ id: 't', at: 1, kind: 'tool', tool, title: tool, input: '' }, { id: 'r', at: 2, kind: 'tool_result', for: 't', text, error: false }] as Item[];
    const row = buildRows(items)[1];
    assert.equal(row?.kind === 'message' && row.item.kind === 'user' ? row.item.text : null, want);
  }
});

test('a subagent that starts or ends stands outside the fold', () => {
  const agent = (id: string, title: string) => ({ id, at: 1, kind: 'tool', tool: 'Agent', title, input: 'task', cut: false, agent: true });
  const items = [
    { id: 'b1', at: 1, kind: 'tool', tool: 'Bash', title: 'ls', input: '' },
    agent('a1', 'behind'),
    agent('a2', 'waited for'),
    { id: 'r0', at: 2, kind: 'tool_result', for: 'b1', text: 'out', error: false },
    { id: 'r1', at: 2, kind: 'tool_result', for: 'a1', text: 'launched', error: false, launched: true },
    { id: 'r2', at: 3, kind: 'tool_result', for: 'a2', text: 'report', error: false },
    { id: 'b2', at: 4, kind: 'tool', tool: 'Bash', title: 'ls', input: '' },
    { id: 'n1', at: 5, kind: 'agent', title: 'behind', event: 'stopped', text: '' },
  ] as Item[];
  const got = buildRows(items).map((r) => (r.kind === 'agent' ? `${r.event} ${r.title}` : r.kind));
  assert.deepEqual(got, ['fold', 'started behind', 'started waited for', 'finished waited for', 'fold', 'stopped behind']);
});

test('a compaction shows after the /compact that caused it, and only a person\'s /compact shows', () => {
  const boundary = (id: string, at: number) => ({ id, at, kind: 'notice', text: 'The conversation was compacted' });
  const typed = (id: string, at: number) => ({ id, at, kind: 'user', from: 'person', text: '/compact' });
  const call = { id: 'c', at: 1, kind: 'tool', tool: 'mcp__awm__reflection', title: 'reflection compact', input: '', cut: false };
  const keys = (items: unknown[]) => buildRows(items as Item[]).map((r) => r.key);
  assert.deepEqual(keys([boundary('b', 9), typed('u', 2)]), ['u', 'b']);
  assert.deepEqual(keys([call, boundary('b', 9), typed('u', 2)]), ['f:c', 'b']);
  assert.deepEqual(keys([call, boundary('b', 9), typed('u', 2), boundary('b2', 20), typed('u2', 12)]), ['f:c', 'b', 'u2', 'b2']);
  assert.equal(compactsItself([call] as Item[]), true);
  assert.equal(compactsItself([call, boundary('b', 9)] as Item[]), false);
});
