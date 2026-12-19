/** Colours, words and times shown by the tree. */
import type { RunState, TreeEdge, TreeNode } from '../../lib/types.ts';

export const NO_PROJECT = 'No project';

/** A hue per project, from its place in the server's list, which never changes. */
export const colorOf = (projects: string[], project: string | null) => {
  const i = project === null ? -1 : projects.indexOf(project);
  return i < 0 ? 'hsl(45 6% 68%)' : `hsl(${(i * 137.5 + 205) % 360} 52% 68%)`;
};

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
export const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
