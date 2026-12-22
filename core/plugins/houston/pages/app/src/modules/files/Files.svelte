<script lang="ts">
  import { onMount } from 'svelte';
  import { fact } from '../../lib/facts.svelte';
  import type { ModuleContext } from '../../lib/types';
  import Changes from './Changes.svelte';
  import FileList from './FileList.svelte';
  import { dirname } from '../../lib/paths';
  import Viewer from './Viewer.svelte';

  let { ctx }: { ctx: ModuleContext } = $props();
  const selected = fact(ctx.space, 'selected');
  const sessions = fact(ctx.space, 'sessions');

  let sub = $state<'files' | 'changes' | 'term'>('files');
  let node = $state('');
  let folder = $state('~');
  let open = $state<string | null>(null);
  let seen = '';

  const session = $derived(selected.value ? sessions.value?.sessions.find((s) => s.node === selected.value!.node && s.id === selected.value!.id) : undefined);

  // A session opens its own folder, once.
  $effect(() => {
    const key = selected.value ? `${selected.value.node}/${selected.value.id}` : '';
    if (key === seen) return;
    const s = session;
    if (selected.value && !s) return;
    seen = key;
    if (s) { node = s.node; folder = s.cwd ?? '~'; open = null; sub = 'files'; }
  });

  onMount(() => ctx.space.listen('open_file', ({ node: n, path }) => {
    node = n; folder = dirname(path); open = path; sub = 'files';
  }));

  const tabs = [['files', 'Files'], ['changes', 'Changes'], ['term', 'Terminal']] as const;
</script>

<div class="files">
  {#if !node}
    <p class="empty">Choose a session to see its files</p>
  {:else}
    <div class="sub"><div class="seg">
      {#each tabs as [id, label] (id)}
        <button class:on={sub === id} onclick={() => (sub = id)}>{label}</button>
      {/each}
    </div></div>
    <div class="body">
      {#if sub === 'files'}
        {#if open}
          <Viewer {ctx} {node} path={open} onback={() => (open = null)} />
        {:else}
          <FileList {ctx} {node} bind:folder onopen={(p) => (open = p)} />
        {/if}
      {:else if sub === 'changes'}
        <Changes {ctx} {node} {folder} />
      {:else}
        {#await import('./Terminal.svelte')}
          <p class="empty">Loading the terminal</p>
        {:then m}
          <m.default {ctx} {node} cwd={folder} />
        {:catch}
          <p class="empty">The terminal did not load</p>
        {/await}
      {/if}
    </div>
  {/if}
</div>

<style>
  .files { flex: 1; min-height: 0; display: flex; flex-direction: column; position: relative; }
  .sub { flex: none; padding: 8px 10px 0; }
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; }
</style>
