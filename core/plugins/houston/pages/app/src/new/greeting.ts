import { app } from '../lib/state.svelte';

let at = -1;
const many = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;

/** The welcome in the empty message box, from what the page already knows. It changes at each opening. */
export function greeting(now = new Date()): string {
  const local = new Date(now.getTime() - 7 * 3600e3);
  const hour = local.getUTCHours();
  const run = app.sessions.filter((s) => s.state === 'busy').length;
  const ask = app.asking.size;
  const quota = app.quota(app.choice.platform, app.choice.model);
  const left = quota ? Math.round(100 - quota.used_percent) : null;
  const lines = [
    hour < 5 ? 'Late. What can’t wait?' : hour < 12 ? 'Morning. What’s first?' : hour < 18 ? 'Afternoon. What’s next?' : 'Evening. One last thing?',
    'I’m all eyes.',
    run && `${many(run, 'agent')} busy. One more?`,
    ask && `${ask === 1 ? '1 agent needs' : `${ask} agents need`} you. More?`,
    left !== null && left > 50 && `${left}% quota left. Think big.`,
    left !== null && left < 20 && `${left}% quota left. Go easy.`,
    local.getUTCDay() % 6 === 0 && 'Weekend? I won’t tell.',
  ].filter((l): l is string => !!l);
  at = at < 0 ? Math.floor(Math.random() * lines.length) : (at + 1) % lines.length;
  return lines[at];
}
