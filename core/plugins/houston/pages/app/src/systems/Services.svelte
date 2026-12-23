<script lang="ts">
  import { ago, when } from '../lib/format';
  import { app } from '../lib/state.svelte';
  import type { FleetNode, FleetService } from '../lib/types';
  import SwitchDialog from '../ui/SwitchDialog.svelte';
  import { GROUPS, isKey, markOf, places, serviceName, serviceRows, stampMs, type Mark } from './data';
  import { facts } from './facts.svelte';

  // Switching one of these off can take Houston, or the way back to it, with it.
  const BREAKS = new Set(['telemetry', 'telemetry-node', 'operations', 'trilium', 'reflection', 'auth']);
  const DOT: Record<Mark, string> = { up: 'u', down: 'd', off: 'o', none: 'n' };
  const WORD: Record<Mark, string> = { up: 'up', down: 'down', off: 'off', none: 'not there' };

  let picking = $state(false);
  let open = $state('');
  let column = $state('');
  let asking = $state.raw<{ node: string; service: string; on: boolean; risky: boolean } | null>(null);

  const groups = $derived.by(() => {
    const at = places(app.fleet, facts.settings.groups, facts.now).filter((p) => p.node);
    return GROUPS.map(([g, name]) => ({ name, nodes: at.filter((p) => p.group === g).map((p) => p.node!) })).filter((g) => g.nodes.length);
  });
  const nodes = $derived(groups.flatMap((g) => g.nodes));
  const rows = $derived(serviceRows(app.fleet));
  const on = (n: FleetNode, s: string): FleetService | undefined => n.services.find((x) => x.service === s);
  const mark = (n: FleetNode, s: string) => markOf(n, on(n, s), facts.now);
  const down = (s: string) => nodes.some((n) => mark(n, s) === 'down');
  const hidden = $derived(rows.filter((s) => facts.settings.hidden.includes(s)));
  const seen = $derived(rows.filter((s) => !facts.settings.hidden.includes(s)));
  const bad = $derived(hidden.filter(down).length);
  const backups = $derived((app.fleet?.nodes ?? []).flatMap((n) => (n.backups ?? []).map((b) => ({ ...b, node: n.node }))));

  function tap(e: MouseEvent, s: string) {
    const node = (e.target as Element).closest<HTMLElement>('[data-node]')?.dataset.node;
    if (node) column = column === node ? '' : node;
    else open = open === s ? '' : s;
  }
  function ask(n: FleetNode, s: FleetService) {
    const core = nodes.some((x) => x.plugins.some((p) => p.core && p.name === s.plugin));
    asking = { node: n.node, service: s.service, on: !s.enabled, risky: core || BREAKS.has(s.service) };
  }
  function said(b: (typeof backups)[number]): string {
    const ran = b.last_run ? `ran ${ago(b.last_run)}` : 'never ran';
    return !b.enabled ? `off, ${ran}` : b.ok === false ? `failed ${b.last_run ? when(b.last_run) : ''}` : ran;
  }
</script>

{#snippet row(s: string)}
  <button class="mx" class:bad={down(s)} aria-expanded={open === s} onclick={(e) => tap(e, s)}>
    <span>{serviceName(s)}</span>
    <span class="dots">{#each groups as g (g.name)}<span>{#each g.nodes as n (n.node)}<span class="dot" class:lit={column === n.node} data-node={n.node}><i class={DOT[mark(n, s)]}></i></span>{/each}</span>{/each}</span>
  </button>
  {#if open === s}
    <div class="where">
      {#each nodes as n (n.node)}
        {@const it = on(n, s)}
        {#if it}
          <div class="sv"><i class={DOT[mark(n, s)]}></i>{n.node}<span>{WORD[mark(n, s)]}{it.up && stampMs(it.since) ? `, started ${ago(stampMs(it.since))}` : ''}</span>
            <button class="tog" role="switch" aria-checked={it.enabled} aria-label="{serviceName(s)} on {n.node}" disabled={s === 'reflection' && it.enabled} onclick={() => ask(n, it)}><i></i></button></div>
        {/if}
      {/each}
    </div>
  {/if}
{/snippet}

{#if picking}
  <div class="when pin"><span>Services to show</span><button onclick={() => (picking = false)}>Done</button></div>
  {#each rows as s, i (s)}
    {#if i && isKey(rows[i - 1]) && !isKey(s)}<div class="gap"></div>{/if}
    <button class="mx tog" role="switch" aria-checked={!facts.settings.hidden.includes(s)} onclick={() => facts.toggle(s)}><span>{serviceName(s)}</span><i></i></button>
  {/each}
{:else if app.fleet}
  <div class="mx"><button class="edit" aria-label="Choose services to show" onclick={() => (picking = true)}>Edit</button>
    <span class="dots">{#each groups as g (g.name)}{@const named = g.nodes.find((n) => n.node === column)}<span class="gn" class:lit={!!named} style:width="{g.nodes.length * 20}px">{named?.node ?? g.name}</span>{/each}</span></div>
  {#each seen as s, i (s)}
    {#if i && isKey(seen[i - 1]) && !isKey(s)}<div class="gap"></div>{/if}
    {@render row(s)}
  {/each}
  {#if hidden.length}<button class="mx more2" onclick={() => (picking = true)}><span>{hidden.length} hidden{#if bad}<b>, {bad} down</b>{/if}</span></button>{/if}
  {#if backups.length}
    <h4 class="grp">Backups</h4>
    {#each backups as b (b.node + b.name)}<div class="sv" class:bad={b.enabled && b.ok === false} class:idle={!b.enabled} title={b.error}><i></i>{b.name}<span>{said(b)}</span></div>{/each}
  {/if}
{:else}<p class="note">Loading</p>{/if}
{#if asking}<SwitchDialog {...asking} onclose={() => { asking = null; void app.loadFacts(); }} />{/if}
