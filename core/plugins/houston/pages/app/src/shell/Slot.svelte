<script lang="ts">
  // Fills one slot with the module of that name, found by folder under src/modules.
  import type { Snippet } from 'svelte';
  import type { Module, ModuleContext, Slot } from '../lib/types';

  let { name, ctx, fallback, missing = $bindable(false) }: {
    name: Slot; ctx: ModuleContext; fallback?: Snippet; missing?: boolean;
  } = $props();

  const loaders = import.meta.glob<{ default: Module }>('../modules/*/index.ts');
  let host: HTMLElement;

  $effect(() => {
    const load = loaders[`../modules/${name}/index.ts`];
    let stop: (() => void) | undefined;
    let gone = false;
    missing = !load;
    load?.()
      .then((m) => { if (!gone) stop = m.default.mount(host, ctx); })
      .catch(() => { missing = true; });
    return () => { gone = true; stop?.(); };
  });
</script>

<div class="slot" bind:this={host} hidden={missing}></div>
{#if missing}{@render fallback?.()}{/if}
