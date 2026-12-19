/** Run with `node --test src/modules/chat/fold.test.ts`. */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { buildRows, summarize } from './fold.ts';
import type { Item } from '../../lib/types.ts';

const steps = (tools: string[], failed: number[] = []) => {
  const items = tools.flatMap((tool, i) => [
    { id: `t${i}`, at: i, kind: 'tool', tool, title: tool, input: '' },
    { id: `r${i}`, at: i, kind: 'tool_result', for: `t${i}`, text: '', error: failed.includes(i) },
  ]) as Item[];
  const row = buildRows(items)[0];
  assert.equal(row.kind, 'fold');
  return row.kind === 'fold' ? row.steps : [];
};

test('a fold names its tools, and lumps them together only from the sixth on', () => {
  const cases: [string[], number[], string][] = [
    [['mcp__awm__reflection'], [], 'Ran awm reflection'],
    [['Read'], [0], 'Ran Read, failed'],
    [['Read', 'Bash', 'Bash', 'Bash'], [2], 'Ran Bash 3 times, Read once, 1 failed'],
    [['A', 'B', 'C', 'D', 'E'], [], 'Ran A once, B once, C once, D once, E once'],
    [['A', 'B', 'C', 'D', 'E', 'F', 'F'], [], 'Ran F 2 times, A once, B once, C once, and 2 other tools'],
  ];
  for (const [tools, failed, want] of cases) assert.equal(summarize(steps(tools, failed)), want);
  assert.equal(summarize(steps(['Bash', 'Bash']), true), 'Working, ran Bash 2 times');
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
