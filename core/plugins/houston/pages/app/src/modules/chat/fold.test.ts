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
