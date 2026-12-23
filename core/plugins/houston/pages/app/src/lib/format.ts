export const zone = 'Etc/GMT+7';
export const clock = new Intl.DateTimeFormat('en-CA', { timeZone: zone, hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
const day = new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit' });
export const dayName = new Intl.DateTimeFormat('en-CA', { timeZone: zone, month: 'short', day: 'numeric' });

/** Fixed UTC-7 time, all year: the clock for today, the date and clock for another day. */
export function when(ms: number | null): string {
  if (ms == null) return '';
  const d = new Date(ms);
  return day.format(d) === day.format(new Date()) ? clock.format(d) : `${dayName.format(d)}, ${clock.format(d)}`;
}

const spoken = new Intl.DateTimeFormat('en-US', { timeZone: zone, hour: 'numeric', minute: '2-digit' });
export const timeOf = (ms: number): string => spoken.format(ms).toLowerCase();
/** A day and a time as a person says them: `today, 9:40 am`. */
export function dated(ms: number): string {
  const name = [0, 1].map((n) => day.format(Date.now() - n * 86400e3)).indexOf(day.format(ms));
  return `${['today', 'yesterday'][name] ?? dayName.format(ms)}, ${timeOf(ms)}`;
}

export function ago(ms: number | null, now = Date.now()): string {
  if (ms == null) return '';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return 'now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

/** How long something took or runs, in one or two units. */
export function span(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

export const many = (n: number, word: string): string => `${n} ${word}${n === 1 ? '' : 's'}`;

export function tokens(n: number): string {
  return n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);
}

export function store(key: string): { get(): string | null; set(v: string | null): void } {
  return {
    get: () => { try { return localStorage.getItem(key); } catch { return null; } },
    set: (v) => { try { v == null || v === '' ? localStorage.removeItem(key) : localStorage.setItem(key, v); } catch { /* storage full or blocked */ } },
  };
}
