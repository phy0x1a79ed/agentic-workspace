import type { Item, Queued } from '../lib/types';
import type { Delivery } from './draft';

/** A message that this page sent and that the session does not show yet. `before` holds the times of the messages that waited already when it went out. */
export interface Pending { key: number; text: string; dictated: boolean; deliver: Delivery; after: string | null; before: number[]; status: 'sending' | 'sent' | 'feedback' | 'failed'; error?: string }

/** Whether `text` is one of the waiting messages that went in together as `said`. */
export const holds = (said: string, text: string) => `\n\n${said.trim()}\n\n`.includes(`\n\n${text}\n\n`);

const byPerson = (it: Item) => it.kind === 'user' && it.from === 'person';

/** The messages that neither the items after their send nor the queue show. A message shows in one place alone, so it leaves here at once when the session has it, also while its send still waits for the answer. */
export function unsettled(pending: Pending[], items: Item[], queued: Queued[]): Pending[] {
  const taken = new Set<string | number>();
  const take = (id: string | number | undefined) => id !== undefined && !!taken.add(id);
  return pending.filter((p) => {
    if (p.status === 'failed') return true;
    const text = p.text.trim(), from = p.after === null ? 0 : items.findIndex((it) => it.id === p.after) + 1;
    const said = items.slice(from).find((it) => !taken.has(it.id) && (byPerson(it) ? holds((it as { text: string }).text, text) : p.status === 'feedback' && it.kind === 'tool_result' && it.text.includes(text)));
    return !take(said?.id) && !take(queued.find((q) => q.from !== 'agent' && q.text.trim() === text && !taken.has(q.at) && !p.before.includes(q.at))?.at);
  });
}

const LAG_MS = 120_000;
/** The seat's undelivered lines that nothing else shows. The seat lets go of a line only some time after its agent has it. */
export function unshown<T extends { text: string }>(lines: T[], pending: Pending[], items: Item[], queued: Queued[], now = Date.now()): T[] {
  const recent = items.filter((it) => byPerson(it) && it.at > now - LAG_MS) as { text: string }[];
  return lines.filter(({ text }) => {
    const t = text.trim();
    return !pending.some((p) => p.text.trim() === t) && ![...recent, ...queued].some((s) => holds(s.text, t));
  });
}
