import { many } from '../lib/format.ts';
import type { AgentEvent, Item } from '../lib/types';

type Tool = Extract<Item, { kind: 'tool' }>;
type Result = Extract<Item, { kind: 'tool_result' }>;

/** One step of agent work: a tool call with its result, or a message the harness put in. */
export interface Step { id: string; title: string; tool?: Tool; result?: Result; note?: string }

export type Row =
  | { kind: 'message'; key: string; item: Extract<Item, { kind: 'user' | 'text' }>; live?: boolean }
  | { kind: 'fold'; key: string; steps: Step[] }
  | { kind: 'file'; key: string; item: Extract<Item, { kind: 'file' }> }
  /** An exhibit the agent put up: a question, a doc or, with no id, its plan. */
  | { kind: 'ask'; key: string; id?: string; title: string }
  | { kind: 'agent'; key: string; title: string; event: AgentEvent; text: string }
  | { kind: 'notice'; key: string; item: Extract<Item, { kind: 'notice' }> };

const isPlan = (it: Tool) => /^exit_?plan_?mode$/i.test(it.tool);
const isAsk = (it: Tool) => /(^|__)basic$/.test(it.tool) && /"verb"\s*:\s*"(ask|show)"/.test(it.input);
/** The input is cut, so it may not parse as JSON. */
const askTitle = (it: Tool) => { try { return JSON.parse(`"${/"title"\s*:\s*"((?:[^"\\]|\\.)*)/.exec(it.input)?.[1] ?? ''}"`) as string; } catch { return it.title; } };
const ENTRY = /\be[0-9a-f]{12}\b/;
/** Houston's own message that carries the answer to a question. The question's line shows it. */
const ANSWER = /^Answer to ".*" \((e[0-9a-f]{12})\): /s;

/** What the person said when they sent a proposed plan back, from the result each harness gives its plan tool. */
function feedback(step: Step | undefined, result: Result): string | null {
  if (!step?.tool || !isPlan(step.tool)) return null;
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
  const asks = new Map<string, Extract<Row, { kind: 'ask' }>>();
  const asked = new Set<string>();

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
    } else if (it.kind === 'tool' && isAsk(it)) {
      steps = null;
      const row: Row = { kind: 'ask', key: it.id, title: askTitle(it) };
      asks.set(it.id, row);
      rows.push(row);
    } else if (it.kind === 'tool_result' && asks.has(it.for)) {
      const row = asks.get(it.for)!;
      row.id = ENTRY.exec(it.text)?.[0];
      if (row.id) asked.add(row.id);
      // A call that failed put up nothing.
      else rows.splice(rows.indexOf(row), 1);
    } else if (it.kind === 'user' && it.from === 'person' && asked.has(ANSWER.exec(it.text)?.[1] ?? '')) {
      steps = null;
    } else if (it.kind === 'tool') {
      const step: Step = { id: it.id, title: it.title || it.tool, tool: it };
      byTool.set(it.id, step);
      if (isPlan(it)) {
        steps = null;
        // One line for the plan, where it was last proposed.
        const old = rows.findIndex((r) => r.kind === 'ask' && !r.id && r.key.startsWith('plan:'));
        if (old >= 0) rows.splice(old, 1);
        rows.push({ kind: 'ask', key: `plan:${it.id}`, title: 'Plan' });
        continue;
      }
      fold().push(step);
    } else if (it.kind === 'tool_result') {
      const step = byTool.get(it.for);
      if (step) step.result = it;
      else fold().push({ id: it.id, title: 'Result', result: it });
      const said = feedback(step, it);
      if (said && step) {
        // Sent back is an answer, not a failure.
        step.result = { ...it, error: false };
        steps = null;
        rows.push({ kind: 'message', key: it.id, item: { id: it.id, at: it.at, kind: 'user', from: 'person', text: said } });
      }
    } else if (it.kind === 'user' && systemNote(it)) {
      fold().push({ id: it.id, title: 'System message', note: it.text });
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

/** What the agent does now: the last step of the last fold. */
export function stepOf(rows: Row[]): string {
  const r = rows.at(-1);
  return (r?.kind === 'fold' ? r.steps.at(-1)?.title : undefined) ?? 'Thinking';
}

/** The items with `news` in place. `index` holds where each id is, and is brought up to date. */
export function mergeItems(items: Item[], news: Item[], index = new Map(items.map((it, i) => [it.id, i]))): Item[] {
  const out = [...items];
  for (const it of news) {
    const at = index.get(it.id);
    if (at === undefined) { index.set(it.id, out.length); out.push(it); } else out[at] = it;
  }
  return out;
}

/** What the common tools of the three harnesses do, in words. */
const DOES: [RegExp, (n: number) => string][] = [
  [/^(read|view_image|notebookread)$/i, (n) => `read ${many(n, 'file')}`],
  [/^(edit|multiedit|write|notebookedit|apply_patch|patch)$/i, (n) => `changed ${many(n, 'file')}`],
  [/^(bash|bashoutput|shell|exec|exec_command|write_stdin|local_shell)$/i, (n) => `ran ${many(n, 'command')}`],
  [/^(grep|glob|ls|list|find|toolsearch)$/i, (n) => (n === 1 ? 'searched the files' : `searched the files ${n} times`)],
  [/^(websearch|web_search|webfetch|web_fetch)$/i, (n) => `looked at the web${n === 1 ? '' : ` ${n} times`}`],
  [/^(todowrite|taskcreate|taskupdate|tasklist|update_plan)$/i, () => 'updated its list'],
];
const LISTED = 4;

/** What a fold's steps did, the most frequent first. What does not fit is counted. */
export function summarize(steps: Step[], running = false): string {
  const counts = new Map<number | string, number>();
  for (const { tool } of steps) {
    if (!tool) continue;
    const known = DOES.findIndex(([names]) => names.test(tool.tool));
    // `mcp__awm__reflection` reads as `awm reflection`.
    const what = known >= 0 ? known : tool.tool.replace(/^mcp__/, '').replace(/__/g, ' ');
    counts.set(what, (counts.get(what) ?? 0) + 1);
  }
  if (!counts.size) return steps.length === 1 ? steps[0].title : many(steps.length, 'message');
  const all = [...counts].sort((a, b) => b[1] - a[1]);
  const shown = all.length > LISTED ? all.slice(0, LISTED - 1) : all;
  const parts = shown.map(([what, n]) => (typeof what === 'number' ? DOES[what][1](n) : `used ${what}${n === 1 ? '' : ` ${n} times`}`));
  if (shown.length < all.length) parts.push(`used ${all.length - shown.length} other tools`);
  const failed = steps.filter((s) => s.result?.error).length;
  const text = parts.join(', ');
  return `${running ? `So far ${text}` : `${text[0].toUpperCase()}${text.slice(1)}`}${failed ? `, ${failed} failed` : ''}`;
}
