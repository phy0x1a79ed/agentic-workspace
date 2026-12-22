<script lang="ts">
  import { ago } from '../../lib/format';
  import type { Api } from '../../lib/api';
  import type { FleetNode, FleetService } from '../../lib/types';
  import { stampMs } from './data';
  import SwitchDialog from './SwitchDialog.svelte';
  import type { Store } from './store.svelte';

  let { store, api }: { store: Store; api: Api } = $props();
  type Cell = { kind: 'host' | 'lib' | 'up' | 'off' | 'down'; svc?: FleetService; core: boolean; version?: string };
  const marks = { up: ['●', 'running'], off: ['○', 'stopped'], down: ['✕', 'failed'], lib: ['▪', 'library, no service'], host: ['◆', 'singleton host'] } as const;
  // Switching one of these off can take the Control panel, or the way back to it, with it.
  const BREAKS_OPS = new Set(['telemetry', 'telemetry-node', 'operations', 'trilium', 'reflection', 'auth']);

  const nodes = $derived(store.fleet?.nodes ?? []);
  const singles = $derived(store.fleet?.services ?? []);
  const names = $derived([...new Set(nodes.flatMap((n) => n.plugins.map((p) => p.name)))].sort());
  const core = $derived(new Set(nodes.flatMap((n) => n.plugins.filter((p) => p.core).map((p) => p.name))));
  let asking = $state.raw<{ node: string; svc: FleetService; on: boolean; risky: boolean } | null>(null);

  function cell(name: string, n: FleetNode): Cell | null {
    const plugin = n.plugins.find((p) => p.name === name);
    if (!plugin) return null;
    const isCore = core.has(name);
    if (singles.some((s) => s.host === n.node && s.service === name)) return { kind: 'host', core: isCore };
    const svc = n.services.find((s) => s.plugin === name || s.service === name);
    if (!svc) return { kind: 'lib', core: isCore, version: plugin.version };
    return { kind: svc.enabled === false ? 'off' : svc.up ? 'up' : 'down', svc, core: isCore };
  }

  const switchable = (name: string, c: Cell) => !!c.svc && !(name === 'reflection' && c.svc.enabled);

  async function closed() {
    asking = null;
    await store.loadFleet();
  }
</script>

<div class="panel">
  {#if store.fleet}
    <h3>Singletons</h3>
    <div class="sgs">
      {#each singles as s (s.tool)}
        <div class="sg"><span class="state {s.health}" title={s.health}>{s.health === 'up' ? '●' : s.health === 'down' ? '✕' : '?'}</span>
          <span class="mono">{s.service ?? s.tool}</span><span class="tag">{s.host}</span>
          {#if s.last_response}<span class="mut sm">answered {ago(stampMs(s.last_response))}</span>{/if}</div>
      {:else}<p class="mut sm">No singletons in the roster.</p>{/each}
    </div>

    <h3>{names.length} plugins across {nodes.length} nodes</h3>
    <div class="legend sm mut">{#each Object.entries(marks) as [k, [m, t]] (k)}<span><span class="m {k}">{m}</span> {t}</span>{/each}</div>
    <div class="wrap"><table>
      <thead><tr><th class="p">plugin</th>{#each nodes as n (n.node)}<th>{n.node}</th>{/each}</tr></thead>
      <tbody>{#each names as name (name)}
        <tr><th class="p">{name}{#if core.has(name)}<small>core</small>{/if}</th>
          {#each nodes as n (n.node)}
            {@const c = cell(name, n)}
            <td>{#if c}
              {#if switchable(name, c)}
                <button class="sw" title="{marks[c.kind][1]}: switch {c.svc!.enabled ? 'off' : 'on'}"
                  aria-label="{name} on {n.node} is {marks[c.kind][1]}. Switch {c.svc!.enabled ? 'off' : 'on'}"
                  onclick={() => (asking = { node: n.node, svc: c.svc!, on: !c.svc!.enabled, risky: c.core || BREAKS_OPS.has(c.svc!.service) })}>
                  <span class="m {c.kind}">{marks[c.kind][0]}</span></button>
              {:else}<span class="m {c.kind}" title={c.version ?? marks[c.kind][1]}>{marks[c.kind][0]}</span>{/if}
            {/if}</td>
          {/each}</tr>
      {/each}</tbody>
    </table></div>
  {:else}
    <p class="empty">{store.failed || 'Reading the roster…'}</p>
  {/if}
</div>
{#if asking}
  <SwitchDialog {api} node={asking.node} service={asking.svc.service} on={asking.on} risky={asking.risky} onclose={() => void closed()} />
{/if}

<style>
  .panel { padding: 12px; display: flex; flex-direction: column; gap: 12px; }
  h3 { margin: 6px 0 0; font-size: 13px; color: var(--tx2); text-transform: uppercase; letter-spacing: .05em; }
  .sgs { display: flex; flex-direction: column; gap: 6px; }
  .sg { background: var(--s1); border: 1px solid var(--bd); border-radius: 10px; padding: 8px 12px; display: flex; gap: 8px; align-items: baseline; flex-wrap: wrap; }
  .state.up { color: var(--ok); } .state.down { color: var(--dng); } .state.unknown { color: var(--tx3); }
  .tag { background: var(--s3); border-radius: 6px; padding: 1px 7px; font-size: 12px; }
  .mono { font-family: var(--mono); }
  .legend { display: flex; flex-wrap: wrap; gap: 4px 14px; }
  .wrap { overflow: auto; border: 1px solid var(--bd); border-radius: 10px; max-height: 70vh; }
  table { border-collapse: collapse; font-size: 13px; width: 100%; }
  th, td { padding: 2px 6px; text-align: center; border-bottom: 1px solid var(--bd); white-space: nowrap; }
  thead th { position: sticky; top: 0; background: var(--s1); z-index: 1; padding: 8px 6px; }
  th.p { text-align: left; position: sticky; left: 0; background: var(--s1); font-weight: 500; padding: 6px 10px; z-index: 2; }
  th small { color: var(--tx3); font-size: 11px; margin-left: 6px; }
  .sw { background: none; border: 0; min-height: 44px; min-width: 44px; padding: 0; border-radius: 8px; }
  .m.up { color: var(--ok); } .m.down { color: var(--dng); } .m.off { color: var(--tx3); } .m.lib { color: var(--tx3); } .m.host { color: var(--ac); }
</style>
