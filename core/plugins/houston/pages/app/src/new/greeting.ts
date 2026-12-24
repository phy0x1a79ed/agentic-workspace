import { many, store } from '../lib/format';
import { app } from '../lib/state.svelte';

const ANY = [
  'I’m all eyes.', 'What are we building?', 'What’s bugging you?', 'Go on, I’m listening.', 'Got a hunch?', 'What broke?',
  'Say the word.', 'Start anywhere.', 'Half an idea is fine.', 'Big or small?', 'What’s the itch?', 'Surprise me.',
  'Point me at it.', 'What’s the plan?', 'No plan? Even better.', 'Something new?', 'What should exist?', 'Where were we?',
  'Fix, build or break?', 'Dump it here.', 'Ask me something odd.', 'What did we forget?', 'Give me the hard one.', 'Give me the boring one.',
  'Ready when you are.', 'Blank page. Your move.', 'What’s worth doing?', 'Houston here. Go ahead.', 'I didn’t blink. You?',
];
const DAYS = ['Sunday. No rush.', 'Monday. Ease in?', 'Tuesday. Real work?', 'Wednesday. Halfway.', 'Thursday. Nearly there.', 'Friday. Ship it?', 'Weekend? I won’t tell.'];
/** How many openings pass before a line can come back. */
const REST = 20;
const seen = store('greetings');

/** The welcome in the empty message box: half the time a line from what the page already knows, else one that is always true. */
export function greeting(now = new Date()): string {
  const local = new Date(now.getTime() - 7 * 3600e3);
  const hour = local.getUTCHours();
  const run = app.sessions.filter((s) => s.state === 'busy').length;
  const ask = app.asking.size;
  const quota = app.quota(app.choice.platform, app.choice.model);
  const left = quota ? Math.round(100 - quota.used_percent) : 0;
  const reset = quota ? (quota.resets_at_ms - now.getTime()) / 3600e3 : 0;
  const last = app.sessions.filter((s) => s.project && !s.private).sort((a, b) => (b.active_at ?? 0) - (a.active_at ?? 0))[0]?.project;
  /** The key stays the same while the numbers in a line change. */
  const facts = Object.entries({
    hour: hour < 5 ? 'Late. What can’t wait?' : hour < 12 ? 'Morning. What’s first?' : hour < 18 ? 'Afternoon. What’s next?' : 'Evening. One last thing?',
    day: DAYS[local.getUTCDay()],
    run: run ? `${many(run, 'agent')} busy. One more?` : 'All quiet. Shall we?',
    ask: ask && `${ask === 1 ? '1 agent needs' : `${ask} agents need`} you. More?`,
    much: left > 50 && `${left}% quota left. Think big.`,
    little: quota && left < 20 && `${left}% quota left. Go easy.`,
    reset: left > 20 && reset > 0 && reset < 24 && `Quota resets in ${Math.ceil(reset)} h. Use it.`,
    last: last && `More ${last}, or new?`,
  }).filter((l): l is [string, string] => !!l[1]);
  const rested = (seen.get() ?? '').split('\n');
  const fresh = (lines: [string, string][]) => lines.filter(([k]) => !rested.includes(k));
  const any = fresh(ANY.map((l) => [l, l])), known = fresh(facts);
  const from = known.length && Math.random() < .5 ? known : any;
  const [key, line] = from[Math.floor(Math.random() * from.length)];
  seen.set([key, ...rested].slice(0, REST).join('\n'));
  return line;
}
