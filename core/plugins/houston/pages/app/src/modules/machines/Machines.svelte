<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { fact } from '../../lib/facts.svelte';
  import type { ModuleContext } from '../../lib/types';
  import ConnectionsPanel from './ConnectionsPanel.svelte';
  import MachinesPanel from './MachinesPanel.svelte';
  import ServicesPanel from './ServicesPanel.svelte';
  import { Store } from './store.svelte';

  let { ctx }: { ctx: ModuleContext } = $props();
  const panels = [{ id: 'machines', label: 'Machines' }, { id: 'services', label: 'Services' }, { id: 'connections', label: 'Connections' }] as const;
  let panel = $state<(typeof panels)[number]['id']>('machines');
  const store = new Store(ctx.api);
  const view = fact(ctx.space, 'view');
  let visible = $state(!document.hidden);

  // Figures run only while this page shows and the browser tab is in front.
  $effect(() => { store.set(view.value === 'machines' && visible); });
  onMount(() => {
    const seen = () => { visible = !document.hidden; };
    document.addEventListener('visibilitychange', seen);
    return () => document.removeEventListener('visibilitychange', seen);
  });
  onDestroy(() => store.stop());
</script>

<div class="mp">
  <div class="tabs" role="tablist">
    {#each panels as p (p.id)}
      <button role="tab" class="tb" class:on={panel === p.id} aria-selected={panel === p.id} onclick={() => (panel = p.id)}>{p.label}</button>
    {/each}
  </div>
  <div class="body">
    {#if panel === 'machines'}<MachinesPanel {store} />
    {:else if panel === 'services'}<ServicesPanel {store} api={ctx.api} />
    {:else}<ConnectionsPanel {store} />{/if}
  </div>
</div>

<style>
  .mp { display: flex; flex-direction: column; flex: 1; min-height: 0; min-width: 0; }
  .tabs { display: flex; border-bottom: 1px solid var(--bd); flex: none; }
  .tb { flex: 1; background: none; border: 0; border-bottom: 3px solid transparent; border-radius: 0; color: var(--tx2); min-height: 46px; padding: 0 4px; font-size: 14px; }
  .tb.on { color: var(--tx); border-bottom-color: var(--ac); font-weight: 600; }
  .body { flex: 1; min-height: 0; overflow-y: auto; }
</style>
