<script lang="ts">
  import { tick } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { View } from '../lib/route';
  import type { IconName } from '../lib/icons';
  import Icon from '../ui/Icon.svelte';
  import { scrollbar } from '../ui/scrollbar';
  import Exhibits from './Exhibits.svelte';
  import Status from './Status.svelte';

  const VIEWS: { id: Exclude<View, ''>; icon: IconName; name: string }[] = [{ id: 'status', icon: 'pulse', name: 'Status' }, { id: 'exhibits', icon: 'easel', name: 'Exhibits' }];
  const shown = $derived(app.desk ? app.view || app.last : app.view);
  /** The view that stays on the page while it goes up. */
  const page = $derived(shown || app.last);
  const alive = $derived(!!app.session && app.session.state !== 'stopped' && !(app.ended && !app.retiring));
  let asking = $state(false);
  /** A seat's agent sleeps, and the next line wakes it. */
  const end = $derived(app.seatName ? 'Sleep' : 'Retire');
  const ask = $derived(app.seatName ? `Put ${app.seatLabel} to sleep` : `Retire ${app.session?.name}`);
  let drop: HTMLElement | undefined = $state();
  let box: HTMLElement | undefined = $state();
  $effect(() => { void shown; void app.selected; asking = false; });

  async function retire() {
    asking = false;
    if (!app.desk) app.goHome();
    try { await app.retire(); } catch (e) { app.toast(`${app.seatName ? 'Still awake' : 'Not retired'}: ${problem(e)}`); }
  }

  // The top bar's two bars travel to their places on the Status page. Copies make the trip, because the page clips its own.
  let was: View = '';
  $effect.pre(() => {
    const now = shown, from = now === 'status' && !was && !app.desk ? app.bars?.() ?? [] : [];
    was = now;
    if (from.length) void tick().then(() => travel(from));
  });
  function travel(from: DOMRect[]) {
    if (!drop || !box || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const lifted = drop.getBoundingClientRect().top;
    box.scrollTop = 0;
    drop.querySelectorAll<HTMLElement>('#status .g2').forEach((bar, i) => {
      const a = from[i], b = bar.getBoundingClientRect();
      if (!a || !b.width) return;
      const copy = bar.cloneNode(true) as HTMLElement;
      copy.className = 'g fly';
      const top = b.top - lifted;
      copy.style.cssText = `left:${b.left}px;top:${top}px;width:${b.width}px;height:${b.height}px`;
      drop!.parentElement!.append(copy);
      bar.style.visibility = 'hidden';
      copy.animate([{ transform: `translate(${a.left - b.left}px,${a.top - top}px) scale(${a.width / b.width},${a.height / b.height})` }, { transform: 'none' }], { duration: 300, easing: 'ease' })
        .onfinish = () => { copy.remove(); bar.style.visibility = ''; };
    });
  }
</script>

<div id="drop" class:on={!!shown} bind:this={drop} role="dialog" aria-label="Session overview" inert={!shown}>
  {#if app.selected && !app.fresh}
    {#if page === 'status'}<div class="in v" id="status" bind:this={box}><Status /></div>
    {:else}<Exhibits shown={!!shown} bind:box />{/if}
    <div class="sb" use:scrollbar={() => (shown ? box : null)}></div>
  {/if}
  {#if asking}
    <div id="sure" role="alertdialog" aria-label="{ask}?">
      <p>{ask}?</p>
      <button onclick={() => (asking = false)}>Keep it</button>
      <button class="yes" onclick={retire}>{end}</button>
    </div>
  {/if}
  <nav class="rail" id="rail" aria-label="Views">
    {#each VIEWS as v (v.id)}
      <button data-v={v.id} class:on={shown === v.id} aria-pressed={shown === v.id} onclick={() => app.show(v.id)}>
        <i><Icon name={v.icon} />{#if v.id === 'exhibits' && app.waiting.length}<span class="bdg">{app.waiting.length}</span>{/if}</i>{v.name}
      </button>
    {/each}
    {#if alive}<button class="cut" class:on={asking} disabled={app.retiring} aria-expanded={asking} onclick={() => (asking = !asking)}><i><Icon name="power" /></i>{end}</button>{/if}
  </nav>
</div>
