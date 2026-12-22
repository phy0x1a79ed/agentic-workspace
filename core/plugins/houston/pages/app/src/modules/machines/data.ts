/** What the Machines page derives from alcor's answers: pure functions, run under `node --test`. */
import type { Fleet, FleetNode, MeshEntry, NodeFigures, Sample, Stamp } from '../../lib/types.ts';

export const KEEP = 90;
export const DISK_WARN = 85;

/** A roster time in epoch milliseconds: seconds or an ISO string. */
export function stampMs(v: Stamp | undefined): number | null {
  if (v == null || v === '') return null;
  const ms = typeof v === 'number' ? v * 1000 : Date.parse(v);
  return Number.isFinite(ms) && ms > 0 ? ms : null;
}

export const silent = (n: FleetNode): boolean => stampMs(n.last_seen) == null || stampMs(n.down) != null;

export function bytes(v: number | undefined, unit = ''): string {
  if (v == null) return '–';
  const k = ['B', 'K', 'M', 'G', 'T'];
  let i = 0;
  while (v >= 1000 && i < k.length - 1) { v /= 1024; i++; }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)}${k[i]}${unit}`;
}

/** The samples newer than the last one held, appended to `held` and cut to the newest KEEP. */
export function merge(held: Sample[], fresh: Sample[] | undefined): Sample[] {
  const after = held.at(-1)?.ts ?? 0;
  const add = (fresh ?? []).filter((s) => s.ts > after);
  return add.length ? [...held, ...add].slice(-KEEP) : held;
}

export interface Problem { level: 'bad' | 'warn'; node: string; text: string }

export function problems(fleet: Fleet | null, figures: Map<string, NodeFigures & { err?: string | null }>, ago: (ms: number | null) => string): Problem[] {
  const out: Problem[] = [];
  for (const n of fleet?.nodes ?? []) {
    const quiet = silent(n);
    if (quiet) out.push({ level: 'bad', node: n.node, text: `not reporting since ${ago(stampMs(n.last_seen)) || 'ever'}` });
    for (const s of n.services) if (s.enabled && !s.up) out.push({ level: 'bad', node: n.node, text: `${s.service} is enabled but not running` });
    const f = figures.get(n.node);
    if (f?.err && !quiet) out.push({ level: 'warn', node: n.node, text: `no machine report: ${f.err}` });
    for (const d of f?.samples.at(-1)?.disks ?? []) {
      const pct = d.total ? (100 * d.used) / d.total : 0;
      if (pct > DISK_WARN) out.push({ level: 'warn', node: n.node, text: `disk ${d.mount} is ${pct.toFixed(0)}% full` });
    }
  }
  for (const s of fleet?.services ?? []) if (s.health === 'down') out.push({ level: 'bad', node: s.host, text: `singleton ${s.service ?? s.tool} is down` });
  return out;
}

export interface Arrow { from: string; to: string; verbs: string[]; soft: boolean; contract: string | null; missing: boolean; n: number }

/** One arrow per declared call to each plugin that answers it. A call that resolves nowhere ends at its callee's name, marked missing. */
export function arrows(mesh: Fleet['mesh'] | undefined): Arrow[] {
  const plugins = new Map<string, { calls: Map<string, { tool?: string; contract?: string; verbs: Set<string>; soft: boolean }> }>();
  const owner = new Map<string, string>();
  const providers = new Map<string, Set<string>>();
  const entries: MeshEntry[] = (mesh?.nodes ?? []).flatMap((n) => n.entries ?? []);
  for (const e of entries) {
    let p = plugins.get(e.plugin);
    if (!p) plugins.set(e.plugin, (p = { calls: new Map() }));
    owner.set(e.tool, e.plugin);
    for (const k of e.implements ?? []) (providers.get(k) ?? providers.set(k, new Set()).get(k)!).add(e.plugin);
    for (const c of e.calls ?? []) {
      const key = c.tool ?? c.contract ?? '';
      let have = p.calls.get(key);
      if (!have) p.calls.set(key, (have = { tool: c.tool, contract: c.contract, verbs: new Set(), soft: true }));
      for (const v of c.verbs ?? []) have.verbs.add(v);
      have.soft &&= !!c.soft;
    }
  }
  const traffic = new Map<string, number>();
  for (const c of mesh?.calls ?? []) {
    const callee = owner.get(c.tool);
    if (plugins.has(c.caller) && callee) traffic.set(`${c.caller}>${callee}`, (traffic.get(`${c.caller}>${callee}`) ?? 0) + c.n);
  }
  const out: Arrow[] = [];
  for (const [from, p] of plugins) {
    for (const [callee, c] of p.calls) {
      const to = c.tool ? (owner.has(c.tool) ? [owner.get(c.tool)!] : []) : [...(providers.get(c.contract ?? '') ?? [])];
      const base = { from, verbs: [...c.verbs].sort(), soft: c.soft, contract: c.contract ?? null };
      if (!to.length) out.push({ ...base, to: callee, missing: true, n: 0 });
      for (const t of to) if (t !== from) out.push({ ...base, to: t, missing: false, n: traffic.get(`${from}>${t}`) ?? 0 });
    }
  }
  return out.sort((a, b) => a.from.localeCompare(b.from) || a.to.localeCompare(b.to));
}
