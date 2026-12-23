import { zone } from './format.ts';
import type { QuotaRow } from './types.ts';

const weekday = new Intl.DateTimeFormat('en-CA', { timeZone: zone, weekday: 'long' });
const hour = new Intl.DateTimeFormat('en-US', { timeZone: zone, hour: 'numeric' });

export interface Forecast { used: number; ahead: number; hot: boolean; say: string; why: string; outlook: string; pace: string; reset: string }

/** A week's quota in words and in the two parts of its bar: what is used, and up to where the week will end. */
export function forecast(q: QuotaRow | undefined): Forecast | null {
  if (!q) return null;
  const used = Math.round(q.used_percent);
  const end = q.projected_percent === null ? used : Math.round(q.projected_percent);
  const hot = end > 105;
  // How much faster or slower the rest of the week may go to end at the limit.
  const factor = end > used ? (100 - used) / (end - used) : null;
  const times = factor !== null && factor < 10 ? ` to ${factor.toFixed(1)}x` : '';
  const say = q.advice === 'slower' ? `Slow down${times}` : q.advice === 'faster' ? `Speed up${times}` : 'On track';
  const why = q.basis === 'weeks' && q.ratio !== null ? `${q.ratio.toFixed(1)}x your usual pace` : '';
  const day = weekday.format(q.resets_at_ms);
  const reset = `${day} ${hour.format(q.resets_at_ms).toLowerCase()}`;
  return {
    used, ahead: Math.max(0, Math.min(100, end) - used), hot, say, why, reset,
    outlook: `Quota ${used}% used, ${hot ? 'runs out before' : `heading for ${end}% by`} ${day}'s reset`,
    pace: `${why ? `${why[0].toUpperCase()}${why.slice(1)}. ` : ''}${hot ? 'At this pace it runs out before' : `At this pace you reach ${end}% by`} the reset, ${reset}.`,
  };
}
