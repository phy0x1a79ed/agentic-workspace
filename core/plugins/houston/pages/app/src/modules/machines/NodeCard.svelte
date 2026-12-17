<script lang="ts">
  import { ago } from '../../lib/format';
  import type { FleetNode } from '../../lib/types';
  import { bytes, DISK_WARN, silent, stampMs } from './data';
  import type { Figures } from './store.svelte';
  import Spark from './Spark.svelte';

  let { node, figures, waiting }: { node: FleetNode; figures: Figures | undefined; waiting: boolean } = $props();

  const samples = $derived(figures?.samples ?? []);
  const now = $derived(samples.at(-1));
  const quiet = $derived(silent(node));
  const up = $derived(node.services.filter((s) => s.up).length);
  const memPct = (s: { mem?: { used: number; total: number } }) => (s.mem?.total ? (100 * s.mem.used) / s.mem.total : undefined);
  const peak = (a: (number | undefined)[], floor: number) => Math.max(floor, ...a.filter((v): v is number => v != null));
  const down = $derived(samples.map((s) => s.net?.down));
  const upl = $derived(samples.map((s) => s.net?.up));
  const top = $derived(peak([...down, ...upl], 1024));
  const pct = (n: number) => (Number.isFinite(n) ? n.toFixed(0) : '–');
</script>

<article class="card" class:quiet>
  <header>
    <b>{#if node.portal}<a href={node.portal} target="_blank" rel="noopener">{node.node}</a>{:else}{node.node}{/if}</b>
    <span class="mut sm">{node.role ?? ''}</span>
    <span class="state sm" class:bad={quiet}>{quiet ? `since ${ago(stampMs(node.last_seen)) || 'never'}` : 'online'}</span>
  </header>

  {#if !now}
    <p class="mut sm none">{figures?.err ? `No report: ${figures.err}` : waiting ? 'Waiting for the node…' : ''}</p>
  {:else}
    <section>
      <div class="row"><span class="t">CPU</span><span>{pct(now.cpu ?? NaN)}%</span></div>
      <Spark lines={[{ values: samples.map((s) => s.cpu), color: 'var(--ac)', fill: true }]} max={100} label="CPU load, percent" />
      <div class="row"><span class="t">Memory</span><span>{now.mem ? `${bytes(now.mem.used)} of ${bytes(now.mem.total)}` : '–'}</span></div>
      <Spark lines={[{ values: samples.map(memPct), color: 'var(--ac)', fill: true }]} max={100} label="Memory used, percent" />
      {#if now.cpu_temp != null}<div class="row"><span class="t">CPU temperature</span><span>{now.cpu_temp.toFixed(0)}°C</span></div>{/if}
    </section>

    {#if now.net}
      <section>
        <div class="row"><span class="t">Network</span><span class="mono">{now.net.ip ?? now.net.iface ?? '–'}</span></div>
        <Spark lines={[{ values: down, color: 'var(--ac)', fill: true }, { values: upl, color: 'var(--warn)' }]} max={top} label="Network, download and upload" />
        <div class="row sm"><span><i class="dot dn"></i>Down {bytes(now.net.down, '/s')}</span><span><i class="dot upc"></i>Up {bytes(now.net.up, '/s')}</span><span class="mut">peak {bytes(top, '/s')}</span></div>
      </section>
    {/if}

    {#each now.disks ?? [] as d (d.mount)}
      {@const used = d.total ? (100 * d.used) / d.total : 0}
      <section>
        <div class="row"><span class="t mono">{d.mount}</span><span>{bytes(d.total - d.used)} free of {bytes(d.total)}</span></div>
        <div class="bar" role="img" aria-label="{pct(used)}% used"><i class:warn={used > DISK_WARN} style="width:{used}%"></i></div>
        {#if d.read != null || d.write != null}<div class="row sm mut"><span>Read {bytes(d.read, '/s')}</span><span>Write {bytes(d.write, '/s')}</span></div>{/if}
      </section>
    {/each}

    {#each now.gpus ?? [] as g, i (i)}
      <section>
        <div class="row"><span class="t">{g.name ?? `GPU ${i}`}</span><span>{pct(g.util ?? NaN)}%{g.temp != null ? ` · ${g.temp.toFixed(0)}°C` : ''}</span></div>
        <Spark lines={[{ values: samples.map((s) => s.gpus?.[i]?.util), color: 'var(--ac)', fill: true }]} max={100} label="GPU load, percent" />
        <div class="row sm mut"><span>Memory {bytes(g.mem_used)}{g.mem_total ? ` of ${bytes(g.mem_total)}` : ''}</span></div>
      </section>
    {/each}
  {/if}

  <footer class="sm">
    <span>{node.sessions.all} sessions</span>
    {#if node.sessions.need}<span class="need">· {node.sessions.need} need you</span>{/if}
    <span class="svc" class:bad={up < node.services.length}>{up}/{node.services.length} services</span>
  </footer>
</article>

<style>
  .card { background: var(--s1); border: 1px solid var(--bd); border-radius: 12px; padding: 12px; display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .card.quiet { opacity: .8; }
  header { display: flex; align-items: baseline; gap: 8px; }
  header b { font-size: 16px; }
  header a { color: var(--ac); text-decoration: none; }
  .state { margin-left: auto; color: var(--ok); }
  .state.bad, .svc.bad { color: var(--dng); }
  section { display: flex; flex-direction: column; gap: 4px; padding-top: 8px; border-top: 1px solid var(--bd); }
  .row { display: flex; justify-content: space-between; gap: 10px; font-size: 13.5px; }
  .row .t { color: var(--tx2); font-size: 12px; text-transform: uppercase; letter-spacing: .04em; overflow-wrap: anywhere; }
  .mono { font-family: var(--mono); }
  .row.sm { flex-wrap: wrap; } .row.sm span { white-space: nowrap; }
  .dot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 6px; }
  .dn { background: var(--ac); } .upc { background: var(--warn); }
  .bar { height: 8px; border-radius: 4px; background: var(--s3); overflow: hidden; }
  .bar i { display: block; height: 100%; background: var(--ac); border-radius: 4px; }
  .bar i.warn { background: var(--dng); }
  .none { margin: 0; padding: 14px 0; }
  footer { display: flex; gap: 8px; border-top: 1px solid var(--bd); padding-top: 8px; color: var(--tx2); flex-wrap: wrap; }
  .need { color: var(--warn); }
  .svc { margin-left: auto; }
</style>
