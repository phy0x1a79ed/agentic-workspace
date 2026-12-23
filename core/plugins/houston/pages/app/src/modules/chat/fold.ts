import type { AgentEvent, Item } from '../../lib/types';

type Tool = Extract<Item, { kind: 'tool' }>;
type Result = Extract<Item, { kind: 'tool_result' }>;

/** One step of agent work: a tool call with its result, or a message the harness put in. */
export interface Step { id: string; title: string; at: number; tool?: Tool; result?: Result; note?: string }

export type Row =
  | { kind: 'message'; key: string; item: Extract<Item, { kind: 'user' | 'text' }>; live?: boolean }
  | { kind: 'fold'; key: string; steps: Step[] }
  | { kind: 'file'; key: string; item: Extract<Item, { kind: 'file' }> }
  | { kind: 'agent'; key: string; title: string; event: AgentEvent; text: string }
  | { kind: 'notice'; key: string; item: Extract<Item, { kind: 'notice' }> };

/** What the person said when they sent a proposed plan back, from the result each harness gives its plan tool. */
function feedback(step: Step | undefined, result: Result): string | null {
  if (!step?.tool || !/^exit_?plan_?mode$/i.test(step.tool.tool)) return null;
  const m = /(?:the user said:\n|their feedback: )([\s\S]+)$/.exec(result.text);
  return m?.[1].trim() || null;
}

const systemNote = (it: Extract<Item, { kind: 'user' }>) => it.from === 'system';

const COMPACTED = 'The conversation was compacted';
export const isCompact = (text: string) => /^\/compact\b/.test(text.trim());
const isBoundary = (it: Item) => it.kind === 'notice' && it.text === COMPACTED;
const callsCompact = (it: Item) => it.kind === 'tool' && /(^|__)(reflection|harness-cc)$/.test(it.tool) && it.title.endsWith(' compact');

/** Whether the session asked for a compaction of its own since the last one before `end`. */
export function compactsItself(items: Item[], end = items.length): boolean {
  for (let i = end - 1; i >= 0 && !isBoundary(items[i]); i--) if (callsCompact(items[i])) return true;
  return false;
}

/** Claude Code records `/compact` after the compaction it caused. Put it before, or leave it out when the session sent it itself. */
function settleCompactions(items: Item[]): Item[] {
  const out: Item[] = [];
  let boundary = -1;
  for (const it of items) {
    if (it.kind === 'user' && isCompact(it.text) && boundary >= 0 && it.at <= out[boundary].at) {
      if (!compactsItself(out, boundary)) out.splice(boundary, 0, it);
      boundary = -1;
      continue;
    }
    if (isBoundary(it)) boundary = out.length;
    out.push(it);
  }
  return out;
}

/** Consecutive tool calls, their results and system messages become one fold. A subagent's start and end stand on their own. */
export function buildRows(items: Item[]): Row[] {
  const rows: Row[] = [];
  let steps: Step[] | null = null;
  const byTool = new Map<string, Step>();
  const agents = new Map<string, string>();

  const fold = (): Step[] => {
    if (!steps) {
      steps = [];
      rows.push({ kind: 'fold', key: '', steps });
    }
    return steps;
  };

  for (const it of settleCompactions(items)) {
    if (it.kind === 'agent') {
      steps = null;
      rows.push({ kind: 'agent', key: it.id, title: it.title, event: it.event, text: it.text });
    } else if (it.kind === 'tool' && it.agent) {
      steps = null;
      agents.set(it.id, it.title);
      rows.push({ kind: 'agent', key: it.id, title: it.title, event: 'started', text: it.input });
    } else if (it.kind === 'tool_result' && agents.has(it.for)) {
      // An agent that goes on in the background ends with an item of its own.
      if (it.launched) continue;
      steps = null;
      rows.push({ kind: 'agent', key: it.id, title: agents.get(it.for)!, event: it.error ? 'failed' : 'finished', text: it.text });
    } else if (it.kind === 'tool') {
      const step: Step = { id: it.id, title: it.title || it.tool, at: it.at, tool: it };
      byTool.set(it.id, step);
      fold().push(step);
    } else if (it.kind === 'tool_result') {
      const step = byTool.get(it.for);
      if (step) step.result = it;
      else fold().push({ id: it.id, title: 'Result', at: it.at, result: it });
      const said = feedback(step, it);
      if (said && step) {
        // Sent back is an answer, not a failure.
        step.result = { ...it, error: false };
        steps = null;
        rows.push({ kind: 'message', key: it.id, item: { id: it.id, at: it.at, kind: 'user', from: 'person', text: said } });
      }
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

const LISTED = 5;

/** `mcp__awm__reflection` reads as `awm reflection`. */
const toolName = (tool: string) => tool.replace(/^mcp__/, '').replace(/__/g, ' ');

/** What a fold's steps ran, by tool, the most used first. From a sixth tool on, the fifth place counts the rest. */
export function summarize(steps: Step[], running = false): string {
  const counts = new Map<string, number>();
  for (const { tool } of steps) if (tool) counts.set(toolName(tool.tool), (counts.get(toolName(tool.tool)) ?? 0) + 1);
  if (!counts.size) return steps.length === 1 ? steps[0].title : `${steps.length} messages`;
  const tools = [...counts].sort((a, b) => b[1] - a[1]);
  const shown = tools.length > LISTED ? tools.slice(0, LISTED - 1) : tools;
  const alone = tools.length === 1 && tools[0][1] === 1;
  const parts = shown.map(([name, n]) => (alone ? name : `${name} ${n === 1 ? 'once' : `${n} times`}`));
  if (shown.length < tools.length) parts.push(`and ${tools.length - shown.length} other tools`);
  const failed = steps.filter((s) => s.result?.error).length;
  return `${running ? 'Working, ran' : 'Ran'} ${parts.join(', ')}${failed ? `, ${alone ? '' : `${failed} `}failed` : ''}`;
}
