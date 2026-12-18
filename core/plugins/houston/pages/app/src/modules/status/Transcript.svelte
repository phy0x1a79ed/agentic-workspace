<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError } from '../../lib/api';
  import type { Item, ModuleContext } from '../../lib/types';
  import { buildRows } from '../chat/fold';
  import Row from '../chat/Row.svelte';

  let { ctx, node, id, work }: { ctx: ModuleContext; node: string; id: string; work: string } = $props();

  let items = $state.raw<Item[]>([]);
  let loaded = $state(false);
  let error = $state('');
  let box: HTMLElement | undefined = $state();
  let closed = false;
  onDestroy(() => { closed = true; });

  const rows = $derived(buildRows(items));

  function merge(news: Item[]) {
    const next = [...items];
    const index = new Map(next.map((x, i) => [x.id, i]));
    for (const it of news) {
      const at = index.get(it.id);
      if (at === undefined) { index.set(it.id, next.length); next.push(it); } else next[at] = it;
    }
    items = next;
  }

  const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

  // Read the last page, then wait for each change. The loop ends when the transcript closes.
  async function follow() {
    while (!closed) {
      try {
        const page = await ctx.api.readWork(node, id, work, { limit: 60 });
        items = page.items;
        loaded = true;
        error = '';
        let after = page.end;
        while (!closed) {
          const news = await ctx.api.readWork(node, id, work, { after, limit: 200, wait_s: 20 });
          after = news.end;
          if (news.items.length) {
            const near = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 80;
            merge(news.items);
            if (near) queueMicrotask(() => box && (box.scrollTop = box.scrollHeight));
          }
        }
      } catch (e) {
        if (e instanceof ApiError && e.status === 501) { error = 'Not available for this harness'; loaded = true; return; }
        if (!(e instanceof ApiError && e.code === 'stale_cursor')) {
          error = e instanceof ApiError ? e.detail || e.code : 'Could not read';
          loaded = true;
          await pause(4000);
        }
      }
    }
  }
  void follow();
</script>

<p class="mut sm note">Read only. You do not write to a subagent.</p>
<div class="msgs" bind:this={box}>
  {#if !loaded}
    <p class="empty">Loading</p>
  {:else if error && !rows.length}
    <p class="empty">{error}</p>
  {:else}
    {#each rows as r (r.key)}
      <div class="rw"><Row row={r} {ctx} {node} /></div>
    {:else}
      <p class="empty">No messages yet</p>
    {/each}
  {/if}
</div>

<style>
  .note { margin: 0; }
  .msgs { display: flex; flex-direction: column; gap: 8px; overflow-y: auto; flex: 1; min-height: 240px; padding: 4px 0; }
  .rw { display: flex; flex-direction: column; }
</style>
