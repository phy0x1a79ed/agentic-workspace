<script lang="ts">
  import { onMount } from 'svelte';

  import { store } from '../lib/format';
  import { app } from '../lib/state.svelte';
  import type { Fix } from '../lib/types';
  import Comment from '../panel/Comment.svelte';
  import Icon from '../ui/Icon.svelte';
  import Fixes from './Fixes.svelte';
  import { OWN, pointAt, type Point } from './point';

  /** Comments on Houston itself. Alt and a click opens one on a wide screen. The tab at the right edge does on every screen: tap it, then the spot. */
  let picking = $state(false);
  let listing = $state(false);
  let point = $state.raw<Point | null>(null);
  let words = $state('');
  let fixes = $state.raw<Fix[]>([]);
  let seat = $state('');
  const due = $derived(fixes.filter((f) => f.stage === 'live' || f.stage === 'waiting').length);

  async function load() {
    try { ({ comments: fixes, seat } = await app.api.fixes()); } catch { /* the next push or opening reads it again */ }
  }
  onMount(() => {
    void load();
    return app.api.onPush((p) => { if (p.t === 'fixes') void load(); });
  });

  function open(x: number, y: number) {
    picking = listing = false;
    point = pointAt(x, y);
    if (!point) app.toast('Nothing to comment on there');
  }
  async function send(text: string, dictated: boolean) {
    const { quote, spot } = point!;
    await app.api.addFix({ text, dictated, quote, spot });
    void load();
    return 'Sent to Houston support';
  }

  /** A file or an exhibit takes comments of its own, which go to the chat. */
  const others = (e: Element) => !!e.closest(`${OWN},.cm`) || ((app.sub?.kind === 'exhibit' || app.sub?.kind === 'file') && !!e.closest('#sub') && !e.closest('#sub > .r1'));
  let used = false;
  /** With Alt held, nothing under the pointer hears the press. */
  function alt(e: MouseEvent) {
    if (!app.desk || !e.altKey || e.button || !(e.target instanceof Element) || others(e.target)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    used = true;
    if (e.type === 'click') open(e.clientX, e.clientY);
  }
  function key(e: KeyboardEvent) {
    // A bare Alt would move the focus to the browser's menu, away from the words.
    if (e.type === 'keyup' && e.key === 'Alt' && used) { used = false; e.preventDefault(); }
    if (e.type !== 'keydown' || e.key !== 'Escape' || !(picking || listing)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    picking = listing = false;
  }
  onMount(() => {
    const presses = ['pointerdown', 'mousedown', 'click'] as const, keys = ['keydown', 'keyup'] as const;
    for (const t of presses) addEventListener(t, alt, true);
    for (const t of keys) addEventListener(t, key, true);
    return () => {
      for (const t of presses) removeEventListener(t, alt, true);
      for (const t of keys) removeEventListener(t, key, true);
    };
  });

  // The tab moves up and down its edge, out of the way of what it covers.
  const TALL = 52, STILL = 6;
  const keptAt = store('houston.point');
  let high = $state(innerHeight);
  let share = $state(Number(keptAt.get()) || 0.36);
  const top = $derived(Math.max(8, Math.min(high - TALL - 8, share * high)));
  let hold: { y: number; top: number; moved: boolean } | null = null;
  function down(e: PointerEvent) { hold = { y: e.clientY, top, moved: false }; (e.currentTarget as Element).setPointerCapture(e.pointerId); }
  function move(e: PointerEvent) {
    if (!hold) return;
    hold.moved ||= Math.abs(e.clientY - hold.y) > STILL;
    if (hold.moved) share = (hold.top + e.clientY - hold.y) / high;
  }
  function tap() {
    const moved = hold?.moved;
    hold = null;
    if (moved) keptAt.set(String(share));
    else { point = null; listing = false; picking = !picking; }
  }
</script>

<svelte:window bind:innerHeight={high} />

{#if picking}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="ptl over" onclick={(e) => open(e.clientX, e.clientY)}></div>
  <div class="ptl bar" style:top="{top}px" role="dialog" aria-label="Comment on Houston">
    <span>Tap what you want changed</span>
    <button onclick={() => { picking = false; listing = true; void load(); }}>Comments{#if due}<i class="n">{due}</i>{/if}</button>
    <button class="x" aria-label="Stop commenting" onclick={() => (picking = false)}><Icon name="x" /></button>
  </div>
{/if}
{#if point}
  <div class="ptl ring" style:left="{point.rect.left}px" style:top="{point.rect.top}px" style:width="{point.rect.width}px" style:height="{point.rect.height}px"></div>
  <div class="ptl low"><Comment quote={point.quote} at={point.at} {send} bind:words onclose={() => (point = null)} /></div>
{/if}
{#if listing}<Fixes {fixes} {seat} changed={load} onclose={() => (listing = false)} />{/if}
<button class="ptl tab" class:on={picking} style:top="{top}px" aria-label={due ? `Comment on Houston. ${due} to look at` : 'Comment on Houston'} title={app.desk ? 'Comment on Houston. Alt and a click does it too' : undefined}
  onpointerdown={down} onpointermove={move} onpointercancel={() => (hold = null)} onclick={tap}><Icon name="spot" />{#if due}<i class="n">{due}</i>{/if}</button>

<style>
  .ptl { position: fixed; }
  .over { inset: 0; z-index: 110; cursor: crosshair; background: #3b82f61a; box-shadow: inset 0 0 0 2px var(--ac); }
  /* It stands by the tab, which moves, so that no part of the page stays covered. */
  .bar { z-index: 112; right: 30px; width: max-content; max-width: calc(100% - 40px); display: flex; align-items: center; gap: 6px; padding: 4px 4px 4px 16px; border-radius: 26px; background: var(--s4); box-shadow: 0 6px 24px #0009; font-size: 15px; pointer-events: none; }
  .bar button { pointer-events: auto; min-height: 44px; padding: 0 12px; display: flex; align-items: center; gap: 6px; color: #9cc2ff; font-weight: 600; }
  .bar .x { color: var(--tx2); width: 44px; padding: 0; justify-content: center; }
  .ring { z-index: 109; pointer-events: none; border-radius: 6px; box-shadow: 0 0 0 2px var(--ac); }
  .low { z-index: 111; inset: auto 0 0; }
  .tab { z-index: 111; right: 0; width: 24px; height: 52px; display: grid; place-items: center; border-radius: 12px 0 0 12px; background: color-mix(in srgb, var(--s4) 75%, transparent); color: var(--tx2); touch-action: none; }
  .tab.on { background: var(--ac); color: #fff; }
  .tab :global(svg) { width: 16px; height: 16px; }
  .n { font-style: normal; font-size: 12px; font-weight: 700; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 9px; background: var(--ac); color: #fff; display: grid; place-items: center; }
  .tab .n { position: absolute; top: -7px; left: -7px; }
</style>
