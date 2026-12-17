import type { Platform, RunState } from './types';

const zone = 'Etc/GMT+7';
const clock = new Intl.DateTimeFormat('en-CA', { timeZone: zone, hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
const day = new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit' });
const dayName = new Intl.DateTimeFormat('en-CA', { timeZone: zone, month: 'short', day: 'numeric' });

/** Fixed UTC-7 time, all year: the clock for today, the date and clock for another day. */
export function when(ms: number | null): string {
  if (ms == null) return '';
  const d = new Date(ms);
  return day.format(d) === day.format(new Date()) ? clock.format(d) : `${dayName.format(d)}, ${clock.format(d)}`;
}

export function ago(ms: number | null, now = Date.now()): string {
  if (ms == null) return '';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return 'now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

export const harnessLabel: Record<Platform, string> = { cc: 'Claude Code', cx: 'Codex', ds: 'DeepSeek' };

export const stateLabel: Record<RunState, string> = {
  idle: 'Idle', busy: 'Working', waiting: 'Waiting', stopped: 'Stopped', unknown: 'Unknown',
};

export function tokens(n: number): string {
  return n >= 1000 ? `${Math.round(n / 100) / 10}k` : String(n);
}

export function basename(path: string): string {
  return path.replace(/\/+$/, '').split('/').pop() || path;
}

export function store(key: string): { get(): string | null; set(v: string | null): void } {
  return {
    get: () => { try { return localStorage.getItem(key); } catch { return null; } },
    set: (v) => { try { v == null || v === '' ? localStorage.removeItem(key) : localStorage.setItem(key, v); } catch { /* storage full or blocked */ } },
  };
}
