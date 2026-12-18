/** Colours, words and times shown by the tree. */
import { clock, dayName } from '../../lib/format.ts';
import type { RunState, TreeNode } from '../../lib/types.ts';
import type { Kind } from './layout.ts';

export const WAITING_COLOR = '#ff5d4d';
const NO_PROJECT = '#8b93a1';
const PALETTE = ['#3b82f6', '#a855f7', '#10b981', '#f59e0b', '#ec4899', '#14b8a6', '#f97316', '#84cc16', '#06b6d4', '#e11d48', '#8b5cf6', '#eab308'];

export class Colors {
  private by = new Map<string, string>();
  counts = new Map<string, number>();

  constructor(nodes: TreeNode[]) {
    for (const n of nodes) if (n.project) this.counts.set(n.project, (this.counts.get(n.project) ?? 0) + 1);
    [...this.counts].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).forEach(([p], i) => this.by.set(p, PALETTE[i % PALETTE.length]));
  }

  of(project: string | null) { return (project && this.by.get(project)) || NO_PROJECT; }
}

export const STATE_WORD: Record<RunState, string> = {
  busy: 'running', waiting: 'waiting for you', idle: 'idle', stopped: 'ended', unknown: 'unknown',
};
export const isLive = (s: RunState) => s === 'busy' || s === 'waiting' || s === 'idle';

/** How a session names its link to an older session (`in`) or to a newer one (`out`). */
export const LINK_WORD: Record<Kind, { in: string; out: string }> = {
  started: { in: 'started by', out: 'started' },
  cites: { in: 'cites', out: 'cited by' },
  read: { in: 'read journals of', out: 'journals read by' },
  message: { in: 'messaged', out: 'messaged by' },
  git: { in: 'merged with', out: 'merged with' },
  continues: { in: 'continues', out: 'continued by' },
  similar: { in: 'similar to', out: 'similar to' },
};

export function dayText(ms: number) {
  const o: Record<string, string> = {};
  for (const p of dayName.formatToParts(ms)) o[p.type] = p.value;
  return `${o.month} ${o.day}`;
}
export const clockText = (ms: number) => `${dayText(ms)} ${clock.format(ms)}`;

export const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
