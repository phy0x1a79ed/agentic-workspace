import type { EventEntry, EventKind } from './types.ts';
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
