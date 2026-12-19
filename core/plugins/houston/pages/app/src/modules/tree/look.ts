/** Colours, words and times shown by the tree. */
import { clock, dayName } from '../../lib/format.ts';
import type { RunState, TreeEdge, TreeNode } from '../../lib/types.ts';

export const NO_PROJECT = 'No project';

/** A hue per project, in the order the projects first appeared, so that a new one leaves the others alone. */
export class Colors {
  private hue = new Map<string, number>();

  constructor(nodes: TreeNode[]) {
    for (const n of [...nodes].sort((a, b) => a.first - b.first)) {
      if (n.project && !this.hue.has(n.project)) this.hue.set(n.project, (this.hue.size * 137.5 + 205) % 360);
    }
  }

  of(project: string | null, light = 66) {
    const h = project === null ? undefined : this.hue.get(project);
    return h === undefined ? `hsl(45 6% ${light}%)` : `hsl(${h} 52% ${light}%)`;
  }
}

export const STATE: Record<RunState, { word: string; color: string | null }> = {
  waiting: { word: 'waiting for you', color: '#e5b04c' },
  busy: { word: 'working', color: '#6d9ee8' },
  idle: { word: 'idle', color: '#8fbf7f' },
  unknown: { word: 'unknown', color: '#8fbf7f' },
  stopped: { word: 'ended', color: null },
};

/** How a session names its link to an older session (`in`) or to a newer one (`out`). */
export const LINK_WORD: Record<TreeEdge['kind'], { in: string; out: string }> = {
  cites: { in: 'cites', out: 'cited by' },
  opened: { in: 'opened a journal of', out: 'journal opened by' },
  started: { in: 'started by', out: 'started' },
  continues: { in: 'same scope as', out: 'same scope as' },
};

export const titleOf = (n: TreeNode) => n.title.replace(/^#+\s*/, '') || n.id.slice(0, 8);
export const clockText = (ms: number) => `${dayName.format(ms)} ${clock.format(ms)}`;
export const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
