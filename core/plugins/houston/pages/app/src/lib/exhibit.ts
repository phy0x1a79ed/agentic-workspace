import { kindOf } from './attached.ts';
import type { EventEntry, EventKind, Exhibit } from './types.ts';
import type { IconName } from './icons.ts';

export const kindName: Record<EventKind, string> = { question: 'Question', report: 'Doc', review: 'Review', plan: 'Plan', approval: 'Approval' };
export const iconOf = (kind: EventKind): IconName => (kind === 'question' ? 'ask' : kind === 'plan' ? 'plan' : kind === 'approval' ? 'key' : 'file');

/** How an exhibit was settled, in words. Empty while it is open. */
export function answerOf(e: EventEntry): string {
  if (e.state === 'open') return '';
  if (e.state === 'withdrawn') return e.kind === 'plan' ? 'Dropped' : e.kind === 'question' ? 'Withdrawn, you answered in the chat' : 'Withdrawn';
  if (e.answer) return e.answer;
  if (e.state === 'dismissed') return e.kind === 'question' ? 'No answer needed' : '';
  return e.kind === 'plan' || e.kind === 'review' || e.kind === 'approval' ? 'Approved' : '';
}

/** How a file or an exhibit shows. A live site is a page. */
export const shownAs = (path: string, x?: Exhibit | null) => (x?.site ? 'page' : kindOf(path));
/** Whether what shows takes taps itself, so that a comment on a spot needs a button. */
export const takesTaps = (path: string, x?: Exhibit | null): boolean => shownAs(path, x) === 'page' || !!x?.parts?.some((p) => p.link);
