<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { fact } from '../../lib/facts.svelte';
  import { when } from '../../lib/format';
  import type { EventEntry, ModuleContext } from '../../lib/types';
  import Document from './Document.svelte';
  import Entry from './Entry.svelte';

  let { ctx, scoped }: { ctx: ModuleContext; scoped: boolean } = $props();
  const live = fact(ctx.space, 'events');
  const selected = fact(ctx.space, 'selected');
  const plan = fact(ctx.space, 'plan');

  let fetched = $state.raw<EventEntry[]>([]);
  let failed = $state('');
  let opened = $state<string | null>(null);
  let history = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  const mine = (e: EventEntry) => !scoped || (e.node === selected.value?.node && e.session === selected.value?.id);
  const open = $derived((live.value ?? fetched.filter((e) => e.state === 'open')).filter(mine));
  // The plan of the session on screen stays in its list after it closes.
  const lastPlan = $derived(scoped && plan.value && plan.value.state !== 'open' && mine(plan.value) && !open.some((e) => e.id === plan.value!.id) ? plan.value : null);
  const closed = $derived(fetched.filter((e) => e.state !== 'open' && mine(e) && e.id !== lastPlan?.id));

  // The open document, as last seen. Only Back, or another session, closes it.
  let held = $state.raw<EventEntry | null>(null);
  const doc = $derived(held && mine(held) ? [...open, ...(lastPlan ? [lastPlan] : []), ...closed].find((e) => e.id === held!.id) ?? held : null);
  const others = $derived((live.value ?? open).filter((e) => e.waiting && e.id !== doc?.id).length);
  const isDoc = (e: EventEntry) => e.kind === 'plan' || e.kind === 'report' || e.kind === 'review';

  function answered(now: EventEntry | null) {
    if (now) {
      held = now;
      // The push that says the same comes later, and until then the list would show the old text.
      ctx.space.set('events', (live.value ?? []).flatMap((e) => (e.id !== now.id ? [e] : now.state === 'open' ? [now] : [])));
    }
    if (now?.kind === 'plan' && scoped) ctx.space.set('plan', now);
    soon();
  }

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

  const toggle = (e: EventEntry) => { if (isDoc(e)) held = e; else opened = opened === e.id ? null : e.id; };
  onMount(() => (scoped ? ctx.space.listen('open_event', ({ entry }) => { held = entry; }) : undefined));
</script>

{#if doc}
  {#key doc.id}<Document entry={doc} {ctx} {scoped} {others} onback={() => (held = null)} onanswered={answered} />{/key}
{:else}
<div class="ev" class:scoped>
  {#if failed}<p class="empty" role="alert">{failed}</p>{/if}
  {#if open.length === 0 && !failed}
    <p class="empty">Nothing is waiting for you.</p>
  {/if}
  {#each open as e (e.id)}
    <Entry entry={e} {ctx} {scoped} expanded={opened === e.id} ontoggle={() => toggle(e)} onchanged={soon} />
  {/each}
  {#if lastPlan}<Entry entry={lastPlan} {ctx} {scoped} expanded={false} ontoggle={() => toggle(lastPlan)} onchanged={soon} />{/if}
  {#if closed.length}
    <button class="hist" aria-expanded={history} onclick={() => (history = !history)}>History ({closed.length})</button>
    {#if history}
      {#each closed as e (e.id)}
        <Entry entry={e} {ctx} {scoped} expanded={opened === e.id} ontoggle={() => toggle(e)} onchanged={soon} />
      {/each}
    {/if}
  {/if}
  {#if history && closed.length}<p class="mut sm foot">Newest first. Last closed {when(closed[0].closed_at)}.</p>{/if}
</div>
{/if}

<style>
  .ev { overflow-y: auto; flex: 1; min-height: 0; container-type: inline-size; display: flex; flex-direction: column; }
  .hist { margin: 10px 14px; background: none; color: var(--tx2); text-align: left; }
  .foot { padding: 0 14px 14px; margin: 0; }
</style>
