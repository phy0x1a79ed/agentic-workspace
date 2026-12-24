/** What the Systems views derive from the server's answers: pure functions, run under `node --test`. */
import type { Coarse, Drive, Fleet, FleetNode, FleetService, Group, History, Job, Link, Provider, Stamp } from '../lib/types.ts';

export const SLOTS = 120;
const MIN = 60_000;

/** A roster time in epoch milliseconds: seconds or an ISO string. */
export function stampMs(v: Stamp | undefined): number | null {
  if (v == null || v === '') return null;
  const ms = typeof v === 'number' ? v * 1000 : Date.parse(v);
  return Number.isFinite(ms) && ms > 0 ? ms : null;
}

/** Since when a machine sends nothing, or null while it does. 0 says that no time is known. */
export function silentSince(n: FleetNode): number | null {
  const down = stampMs(n.down), seen = stampMs(n.last_seen);
  return down ?? (seen === null ? 0 : null);
}
/** Quiet for an hour or more, so it is off and not in trouble. */
export const isOff = (n: FleetNode, now: number) => { const s = silentSince(n); return s !== null && now - s >= 60 * MIN; };

// --- Resources

export function mergeHistory(held: History | null, fresh: History): History {
  if (!held) return fresh;
  const from = fresh.at - 65 * MIN;
  const nodes: History['nodes'] = {};
  for (const name of new Set([...Object.keys(held.nodes), ...Object.keys(fresh.nodes)])) {
    const old = held.nodes[name]?.samples ?? [], last = old.at(-1)?.at ?? 0, now = fresh.nodes[name];
    nodes[name] = { samples: [...old, ...(now?.samples ?? []).filter((s) => s.at > last)].filter((s) => s.at > from), seen: now?.seen ?? held.nodes[name]?.seen ?? null };
  }
  return { at: fresh.at, step_s: fresh.step_s, nodes };
}

export interface Tiers { jobs: number; agents: number; rest: number; total: number; at: number | null }
/** A load in three parts, in percent of the machine: outsourced jobs, agents and awm, and what is left of all that was measured. */
export function tiers(total: number, jobs: number, agents: number, at: number | null): Tiers {
  const all = Math.min(100, Math.max(0, total)), first = Math.min(all, jobs), second = Math.min(all - first, agents);
  return { jobs: first, agents: second, rest: all - first - second, total, at };
}

/** The hour as one place per 30 s, oldest first, with a hole where no sample came. */
export function hour(samples: Coarse[], at: number): (Coarse | null)[] {
  const out: (Coarse | null)[] = Array(SLOTS).fill(null), step = (60 * MIN) / SLOTS;
  for (const s of samples) {
    const i = SLOTS - 1 - Math.floor((at - s.at) / step);
    if (i >= 0 && i < SLOTS) out[i] = s;
  }
  // Two samples can fall in one place and leave the next one empty.
  for (let i = 1; i < SLOTS - 1; i++) if (!out[i] && out[i - 1] && out[i + 1]) out[i] = out[i - 1];
  // The newest sample can still be on its way.
  for (let i = SLOTS - 1, k = 0; i > SLOTS - 4 && !out[i]; i--, k++) if (out[i - 1]) for (let j = i; j < SLOTS; j++) out[j] = out[i - 1];
  return out;
}

export const pct = (part?: number, all?: number): number | null => (part == null || !all ? null : (100 * part) / all);
export const flow = (d: Drive): number | null => (d.read == null && d.write == null ? null : (d.read ?? 0) + (d.write ?? 0));

/** The mean of the last five minutes up to a place. */
export function lately(v: (number | null)[], i: number): number | null {
  const got = v.slice(Math.max(0, i - 9), i + 1).filter((x): x is number => x !== null);
  return got.length ? got.reduce((a, b) => a + b, 0) / got.length : null;
}

/** Holes at the end of the hour, as a share of it. */
export const lost = (v: (Coarse | null)[]): number => { let i = v.length; while (i > 0 && !v[i - 1]) i--; return (v.length - i) / v.length; };

/** One path per stretch without a hole, in a box as wide as the list and 100 high. */
export function area(v: (number | null)[]): string {
  let d = '', open = false;
  v.forEach((y, i) => {
    if (y !== null) { const top = 100 - Math.max(.5, Math.min(100, y)); d += `${open ? 'L' : `M${i} 100L`}${i} ${top.toFixed(1)}L${i + 1} ${top.toFixed(1)}`; open = true; }
    if (open && (y === null || i === v.length - 1)) { d += `L${y === null ? i : i + 1} 100Z`; open = false; }
  });
  return d;
}
export function line(v: (number | null)[]): string {
  let d = '', open = false;
  v.forEach((y, i) => { if (y !== null) d += `${open ? 'L' : 'M'}${i + .5} ${(98 - Math.max(0, Math.min(100, y)) * .96).toFixed(1)}`; open = y !== null; });
  return d;
}

export function bytes(v: number | null | undefined): string {
  if (v == null) return '';
  const k = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (v >= 1000 && i < k.length - 1) { v /= i ? 1024 : 1000; i++; }
  return `${v >= 10 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${k[i]}`;
}

// --- Network

export const GROUPS: [Group, string][] = [['service', 'Service'], ['personal', 'Personal'], ['lab', 'Lab'], ['hpc', 'HPC']];

export interface Place {
  name: string;
  group: Group;
  /** Missing for a machine that awm does not run on: a cluster or a lab machine. */
  node?: FleetNode;
  provider?: Provider;
  state: '' | 'down' | 'login' | 'off';
}
export interface Way { from: string; to: string; key: Link['key']; state: Link['state']; detail: string | null }

export const ways = (fleet: Fleet | null): Way[] => (fleet?.nodes ?? []).flatMap((n) => (n.links ?? []).map((l) => ({ from: n.node, to: l.to, key: l.key, state: l.state, detail: l.detail })));

/** Every machine of the ring, group by group. A machine that nobody placed gets a group from what it is. */
export function places(fleet: Fleet | null, groups: Record<string, Group>, now: number): Place[] {
  const nodes = new Map((fleet?.nodes ?? []).map((n) => [n.node, n]));
  const providers = new Map((fleet?.nodes ?? []).flatMap((n) => n.providers ?? []).map((p) => [p.id, p]));
  const all = ways(fleet);
  const names = [...new Set([...nodes.keys(), ...providers.keys(), ...all.map((w) => w.to)])];
  const out = names.map((name): Place => {
    const node = nodes.get(name), provider = providers.get(name);
    const group = groups[name] ?? (node ? (['standby', 'homebase', 'admin'].includes(node.role ?? '') ? 'service' : 'personal') : provider ? 'hpc' : 'lab');
    let state: Place['state'] = '';
    if (node) state = silentSince(node) === null ? '' : isOff(node, now) ? 'off' : 'down';
    else {
      const to = all.filter((w) => w.to === name);
      if (to.length && !to.some((w) => w.state === 'up')) state = to.some((w) => w.state === 'signed_out') ? 'login' : to.some((w) => w.state === 'down') ? 'down' : 'off';
    }
    return { name, group, node, provider, state };
  });
  const rank = (p: Place) => GROUPS.findIndex(([g]) => g === p.group);
  return out.sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

/** One line per pair with a connection that works. SSH either way makes it an SSH line. */
export function pairs(all: Way[]): { a: string; b: string; ab?: Link['key']; ba?: Link['key']; key: Link['key'] }[] {
  const out = new Map<string, { a: string; b: string; ab?: Link['key']; ba?: Link['key']; key: Link['key'] }>();
  for (const w of all) {
    if (w.state !== 'up' || w.from === w.to) continue;
    const [a, b] = [w.from, w.to].sort(), key = `${a} ${b}`;
    const p = out.get(key) ?? { a, b, key: 'service' as const };
    const side = w.from === a ? 'ab' : 'ba';
    if (p[side] !== 'user') p[side] = w.key;
    if (w.key === 'user') p.key = 'user';
    out.set(key, p);
  }
  return [...out.values()];
}

const DONE = ['settled', 'failed'];
export interface JobRow { job: Job; from: string; to: string; share: number; waiting: boolean; say: string }
export const openJobs = (jobs: Job[]): Job[] => jobs.filter((j) => !DONE.includes(j.phase));
export function jobRow(job: Job, now: number, names: Set<string>): JobRow {
  const waiting = !job.started_at, took = waiting ? 0 : now - job.started_at!, est = job.estimate_s ? job.estimate_s * 1000 : null;
  const min = (ms: number) => { const m = Math.max(1, Math.round(ms / MIN)); return m < 120 ? `${m} min` : `${(m / 60).toFixed(m < 600 ? 1 : 0)} h`; };
  return {
    job, waiting, from: job.caller?.node ?? job.node, to: names.has(job.provider) ? job.provider : job.provider_node ?? '',
    share: est && !waiting ? Math.min(100, (100 * took) / est) : 0,
    say: waiting ? 'waiting for a slot' : !est ? `${min(took)} so far` : took < est ? `${min(est - took)} left` : `${min(took - est)} over its estimate`,
  };
}

// --- Services

const NAMES: Record<string, string> = {
  auth: 'sign-in', operations: 'approvals', '2fa': '2FA', kb: 'journal and search', stt: 'speech to text', genai: 'local models', reflection: 'sessions', houston: 'Houston',
  telemetry: 'machine figures', 'telemetry-node': 'machine reports', cch: 'Claude Code', cxh: 'Codex', dsh: 'DeepSeek', 'houston-node': 'files and terminal', vpn: 'VPN', ssh: 'SSH logins',
  'ssh-arbiter': 'SSH approvals', outsource: 'outsourced work', scopes: 'projects', dvc: 'data', rt: 'live updates', social: 'messages', trilium: 'notes', wake: 'wake a machine',
};
const KEY = ['auth', 'operations', '2fa', 'kb', 'stt', 'genai', 'reflection', 'houston', 'telemetry'];
export const serviceName = (s: string): string => NAMES[s] ?? s;
export const isKey = (s: string): boolean => KEY.includes(s);

export type Mark = 'up' | 'down' | 'off' | 'none';
export function markOf(n: FleetNode, s: FleetService | undefined, now: number): Mark {
  if (!s) return 'none';
  if (!s.enabled || isOff(n, now)) return 'off';
  return s.up && silentSince(n) === null ? 'up' : 'down';
}
/** Key services first, then the rest by name. */
export function serviceRows(fleet: Fleet | null): string[] {
  const all = [...new Set((fleet?.nodes ?? []).flatMap((n) => n.services.map((s) => s.service)))];
  return all.sort((a, b) => Number(isKey(b)) - Number(isKey(a)) || (isKey(a) ? KEY.indexOf(a) - KEY.indexOf(b) : serviceName(a).localeCompare(serviceName(b))));
}

// --- What is wrong

export interface Problem { bad: boolean; name: string; text: string }
export function problems(fleet: Fleet | null, at: Place[], now: number): Problem[] {
  const out: Problem[] = [];
  for (const p of at) {
    if (p.state === 'down') out.push({ bad: true, name: p.name, text: p.node ? `does not answer, ${Math.max(1, Math.round((now - (silentSince(p.node) || now)) / MIN))} min` : 'does not answer' });
    if (p.state === 'login') out.push({ bad: false, name: p.name, text: 'needs a new login' });
  }
  for (const n of fleet?.nodes ?? []) {
    if (silentSince(n) !== null) continue;
    const down = n.services.filter((s) => s.enabled && !s.up).map((s) => serviceName(s.service));
    if (down.length) out.push({ bad: true, name: n.node, text: `${down.slice(0, 2).join(', ')}${down.length > 2 ? ` and ${down.length - 2} more` : ''} down` });
  }
  return out;
}
