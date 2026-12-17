<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { fact } from '../../lib/facts.svelte';
  import { when } from '../../lib/format';
  import type { EventEntry, ModuleContext } from '../../lib/types';
  import Entry from './Entry.svelte';

  let { ctx, scoped }: { ctx: ModuleContext; scoped: boolean } = $props();
  const live = fact(ctx.space, 'events');
  const selected = fact(ctx.space, 'selected');

  let fetched = $state.raw<EventEntry[]>([]);
  let failed = $state('');
  let opened = $state<string | null>(null);
  let history = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  const mine = (e: EventEntry) => !scoped || (e.node === selected.value?.node && e.session === selected.value?.id);
  const open = $derived((live.value ?? fetched.filter((e) => e.state === 'open')).filter(mine));
  const closed = $derived(fetched.filter((e) => e.state !== 'open' && mine(e)));

  async function load() {
    try {
      fetched = (await ctx.api.events(50)).entries;
      failed = '';
    } catch {
      failed = 'Could not load the list';
    }
  }

  function soon() {
    clearTimeout(timer);
    timer = setTimeout(() => void load(), 250);
  }

  onMount(() => void load());
  onDestroy(() => clearTimeout(timer));

  // The board's open list changes when an entry is filed, answered or withdrawn: read the history again.
  let seen = '';
  $effect(() => {
    const key = (live.value ?? []).map((e) => e.id).join(',');
    if (key !== seen) {
      if (seen !== '' || key !== '') soon();
      seen = key;
    }
  });

  const toggle = (id: string) => { opened = opened === id ? null : id; };
</script>

<div class="ev" class:scoped>
  {#if failed}<p class="empty" role="alert">{failed}</p>{/if}
  {#if open.length === 0 && !failed}
    <p class="empty">Nothing is waiting for you.</p>
  {/if}
  {#each open as e (e.id)}
    <Entry entry={e} {ctx} {scoped} expanded={opened === e.id} ontoggle={() => toggle(e.id)} onchanged={soon} />
  {/each}
  {#if closed.length}
    <button class="hist" aria-expanded={history} onclick={() => (history = !history)}>History ({closed.length})</button>
    {#if history}
      {#each closed as e (e.id)}
        <Entry entry={e} {ctx} {scoped} expanded={opened === e.id} ontoggle={() => toggle(e.id)} onchanged={soon} />
      {/each}
    {/if}
  {/if}
  {#if history && closed.length}<p class="mut sm foot">Newest first. Last closed {when(closed[0].closed_at)}.</p>{/if}
</div>

<style>
  .ev { overflow-y: auto; flex: 1; min-height: 0; container-type: inline-size; display: flex; flex-direction: column; }
  .hist { margin: 10px 14px; background: none; color: var(--tx2); text-align: left; }
  .foot { padding: 0 14px 14px; margin: 0; }
</style>
