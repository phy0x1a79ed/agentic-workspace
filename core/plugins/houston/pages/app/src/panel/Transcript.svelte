<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { ApiError, problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Item } from '../lib/types';
  import { buildRows, mergeItems, stepOf } from '../chat/fold';
  import Row from '../chat/Row.svelte';

  let { node, id, work, box = $bindable() }: { node: string; id: string; work: string; box?: HTMLElement } = $props();

  let items = $state.raw<Item[]>([]);
  let loaded = $state(false);
  let error = $state('');
  let closed = false;
  onDestroy(() => { closed = true; });

  const rows = $derived(buildRows(items));
  const running = $derived(app.running.some((w) => w.id === work));
  const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

  // Read the last page, then wait for each change. The loop ends when the transcript closes.
  async function follow() {
    while (!closed) {
      try {
        const page = await app.api.readWork(node, id, work, { limit: 60 });
        items = page.items;
        loaded = true;
        error = '';
        let after = page.end;
        void tick().then(() => box && (box.scrollTop = box.scrollHeight));
        while (!closed) {
          const news = await app.api.readWork(node, id, work, { after, limit: 200, wait_s: 20 });
          after = news.end;
          if (news.items.length) {
            const near = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 80;
            items = mergeItems(items, news.items);
            if (near) queueMicrotask(() => box && (box.scrollTop = box.scrollHeight));
          }
        }
      } catch (e) {
        if (e instanceof ApiError && e.status === 501) { error = 'Not available for this harness'; loaded = true; return; }
        if (!(e instanceof ApiError && e.code === 'stale_cursor')) {
          error = problem(e, 'Could not read');
          loaded = true;
          await pause(4000);
        }
      }
    }
  }
  void follow();
</script>

<div id="smsgs" bind:this={box}>
  {#each rows as r (r.key)}
    <div class="rw"><Row row={r} {node} /></div>
  {:else}
    <p class="note">{error || (loaded ? 'No messages yet' : 'Loading')}</p>
  {/each}
  {#if running}<div class="work"><i class="beat"></i><span>{stepOf(rows)}</span></div>{/if}
</div>
