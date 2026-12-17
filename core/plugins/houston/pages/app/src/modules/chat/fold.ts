import type { Item } from '../../lib/types';

type Tool = Extract<Item, { kind: 'tool' }>;
type Result = Extract<Item, { kind: 'tool_result' }>;

/** One step of agent work: a tool call with its result, or a message the harness put in. */
export interface Step { id: string; title: string; at: number; tool?: Tool; result?: Result; note?: string }

export type Row =
  | { kind: 'message'; key: string; item: Extract<Item, { kind: 'user' | 'text' }>; live?: boolean }
  | { kind: 'fold'; key: string; steps: Step[] }
  | { kind: 'file'; key: string; item: Extract<Item, { kind: 'file' }> }
  | { kind: 'notice'; key: string; item: Extract<Item, { kind: 'notice' }> };

const systemNote = (it: Extract<Item, { kind: 'user' }>) => it.from === 'system';

/** Consecutive tool calls, their results and system messages become one fold. */
export function buildRows(items: Item[]): Row[] {
  const rows: Row[] = [];
  let steps: Step[] | null = null;
  const byTool = new Map<string, Step>();

  const fold = (): Step[] => {
    if (!steps) {
      steps = [];
      rows.push({ kind: 'fold', key: '', steps });
    }
    return steps;
  };

  for (const it of items) {
    if (it.kind === 'tool') {
      const step: Step = { id: it.id, title: it.title || it.tool, at: it.at, tool: it };
      byTool.set(it.id, step);
      fold().push(step);
    } else if (it.kind === 'tool_result') {
      const step = byTool.get(it.for);
      if (step) step.result = it;
      else fold().push({ id: it.id, title: 'Result', at: it.at, result: it });
    } else if (it.kind === 'user' && systemNote(it)) {
      fold().push({ id: it.id, title: 'System message', at: it.at, note: it.text });
    } else {
      steps = null;
      if (it.kind === 'user' || it.kind === 'text') rows.push({ kind: 'message', key: it.id, item: it });
      else if (it.kind === 'file') rows.push({ kind: 'file', key: it.id, item: it });
      else rows.push({ kind: 'notice', key: it.id, item: it });
    }
  }
  for (const r of rows) if (r.kind === 'fold') r.key = `f:${r.steps[0].id}`;
  return rows;
}
