<script lang="ts">
  import { onDestroy, onMount, untrack, type Component } from 'svelte';
  import { app } from './lib/state.svelte';
  import { store } from './lib/format';
  import Icon from './ui/Icon.svelte';
  import Box from './chat/Box.svelte';
  import Thread from './chat/Thread.svelte';
  import TopBar from './chat/TopBar.svelte';
  import Home from './home/Home.svelte';
  import Choices from './new/Choices.svelte';
  import NewChat from './new/NewChat.svelte';
  import PullDown from './panel/PullDown.svelte';
  import SubPanel from './panel/SubPanel.svelte';
  import TerminalDock from './panel/TerminalDock.svelte';

  const wide = matchMedia('(min-width: 1100px)');
  app.desk = wide.matches;
  const cols = store('houston.cols');
  const LEAST = { left: 380, right: 320, chat: 420 };
  let left = $state(420);
  let right = $state(380);
  let choosing = $state(false);
  try {
    const [l, r] = (JSON.parse(cols.get() ?? '[]') as (string | number)[]).map((v) => parseInt(String(v)));
    if (l >= LEAST.left) left = l;
    if (r >= LEAST.right) right = r;
  } catch { /* a damaged value */ }

  // Comments on Houston load apart and fail alone: the chat must work without them.
  let Point = $state.raw<Component | null>(null);
  onMount(() => { void import('./point/Point.svelte').then((m) => { Point = m.default; }).catch((e) => console.error(e)); });

  onDestroy(app.route());
  onMount(() => {
    const turn = () => { app.desk = wide.matches; if (app.desk) void app.loadWork(); };
    wide.addEventListener('change', turn);
    const off = app.start();
    return () => { wide.removeEventListener('change', turn); off(); };
  });

  /** Drags the edge of a side column. The chat keeps its least width. */
  function edge(bar: HTMLElement, side: 'left' | 'right') {
    bar.onpointerdown = (e) => { bar.setPointerCapture(e.pointerId); bar.classList.add('drag'); };
    bar.onpointermove = (e) => {
      if (!bar.classList.contains('drag')) return;
      const fit = (want: number, other: number) => Math.round(Math.max(LEAST[side], Math.min(innerWidth - other - LEAST.chat, want)));
      if (side === 'left') left = fit(e.clientX, right);
      else right = fit(innerWidth - e.clientX, app.slim ? 0 : left);
    };
    bar.onpointerup = bar.onpointercancel = () => {
      bar.classList.remove('drag');
      cols.set(JSON.stringify([left, right]));
    };
  }
  /** The tab that folds the left column slides out of its edge while the mouse is near. A folded column's whole edge calls it. */
  const FOLD = 239;
  let near = $state(false);
  function nearing(e: PointerEvent) {
    if (!app.desk || e.pointerType !== 'mouse') return;
    near = (Math.abs(e.clientX - (app.slim ? 0 : left)) < 70 && Math.abs(e.clientY - FOLD) < 60) || (app.slim && e.clientX < 16);
  }
  /** Over an exhibit the chat floats in a panel of its own, which the round button opens. It docks in the bottom right corner. */
  const DOCK = 16, SNAP = 48, BAR = 46;
  const spotOf = store('houston.chat');
  let saying = $state(false);
  let panel: HTMLElement;
  let gap = $state({ right: DOCK, bottom: DOCK });
  try { const [right, bottom] = JSON.parse(spotOf.get() ?? '') as number[]; if (right >= 0 && bottom >= 0) gap = { right, bottom }; } catch { /* none kept, or a damaged one */ }
  function say(open: boolean) { saying = open; if (open) setTimeout(() => document.getElementById('text')?.focus()); }
  /** Whether the agent said something since the panel closed. */
  let read = $state.raw<unknown>(null);
  const newest = $derived(app.conv?.items.at(-1)?.id);
  $effect(() => { if (!app.stage || saying) read = newest; });
  $effect(() => { void app.conv; read = untrack(() => newest); });
  $effect(() => { void [gap, app.slim, left, app.sizes.foot]; app.glass = app.stage && saying ? panel.getBoundingClientRect() : null; });
  let held: { x: number; y: number; right: number; bottom: number } | null = null;
  function grab(e: PointerEvent) {
    if (!app.stage || e.button || !(e.target instanceof Element) || !e.target.closest('#grip')) return;
    const r = panel.getBoundingClientRect();
    held = { x: e.clientX, y: e.clientY, right: innerWidth - r.right, bottom: innerHeight - r.bottom };
    panel.setPointerCapture(e.pointerId);
  }
  function drag(e: PointerEvent) {
    if (!held) return;
    const fit = (v: number, most: number) => Math.round(Math.max(0, Math.min(most, v)));
    gap = { right: fit(held.right + held.x - e.clientX, innerWidth - panel.offsetWidth), bottom: fit(held.bottom + held.y - e.clientY, innerHeight - BAR - panel.offsetHeight) };
  }
  function drop() {
    if (!held) return;
    held = null;
    if (gap.right < SNAP && gap.bottom < SNAP) gap = { right: DOCK, bottom: DOCK };
    spotOf.set(JSON.stringify([gap.right, gap.bottom]));
  }
  /** A link to an exhibit, wherever a text holds one. */
  const linkOf = (e: Event) => (e.target instanceof Element ? e.target.closest<HTMLElement>('[data-x]') : null);
  async function named(a: HTMLElement | null) {
    if (!a || a.title) return;
    const ref = a.dataset.x!, x = app.exhibit(ref) ?? (await app.readExhibit(ref));
    if (x !== undefined) a.title = x ? x.place : 'This exhibit is gone';
  }
  const chatShown = $derived(app.desk || (!app.home && !app.view && !app.subs.length));
</script>

<svelte:window onresize={() => { if (app.glass) app.glass = panel.getBoundingClientRect(); }} onpointermove={nearing} onclick={(e) => { const a = linkOf(e); if (a) void app.openExhibit(a.dataset.x!); }} onpointerover={(e) => { if (e.pointerType === 'mouse') void named(linkOf(e)); }} onkeydown={(e) => {
  if (e.key !== 'Escape' || e.defaultPrevented) return;
  if (app.stage && saying && panel.contains(document.activeElement)) say(false);
  else if (app.subs.length) app.pop();
  else if (!app.desk && app.view) app.show('');
}} />

<div id="frame" class:desk={app.desk} class:slim={app.desk && app.slim} class:fresh={app.fresh} class:shell={app.tty && !app.isMachine} class:shell2={app.tty} class:under={!chatShown} class:stage={app.stage} class:saying
  style:--wl="{app.slim ? 0 : left}px" style:--wr="{right}px" style:--foot="{app.sizes.foot}px" style:--h="{app.sizes.top}px">
  <TopBar />
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div id="chat" class:pale={app.stage && app.pale} bind:this={panel} inert={app.stage && !saying} style:--cx="{gap.right}px" style:--cy="{gap.bottom}px" onpointerdown={grab} onpointermove={drag} onpointerup={drop} onpointercancel={drop}>
  {#if app.fresh}
    <NewChat />
  {:else if app.selected && app.conv}
    {#key app.conv}<Thread conv={app.conv} />{/key}
  {:else if app.seatName}
    <div id="msgs"><p class="none">{app.seatLabel} has no conversation yet. A message starts it.</p></div>
  {:else}
    <div id="msgs"><p class="none">Choose a session</p></div>
  {/if}
  <div id="dock" bind:clientHeight={app.sizes.foot}>
    {#if !app.desk && !app.isMachine}<TerminalDock />{/if}
    {#if app.fresh}
      <Box fresh onchoose={() => (choosing = !choosing)} onfocus={() => (choosing = false)} {choosing} />
      <Choices open={choosing || app.desk} />
    {:else if app.ended}
      <footer id="foot" class="over"><span role="status">{app.retiring ? 'Retiring' : 'This session has ended'}</span>{#if !app.retiring}<button onclick={() => app.reopen()}>Reopen</button>{/if}</footer>
    {:else if app.selected || app.seatName}
      {#key app.conv}<Box />{/key}
    {/if}
    {#if app.desk}<TerminalDock />{/if}
  </div>
  {#if app.stage}<div id="grip"></div><button id="hush" aria-label="Close the chat" onclick={() => say(false)}><Icon name="x" /></button>{/if}
  </div>
  <PullDown />
  <SubPanel />
  <Home />
  {#if app.desk}
    <div id="fold" class:near style:top="{FOLD - 23}px"><button aria-label={app.slim ? 'Show the left panel' : 'Hide the left panel'} aria-expanded={!app.slim} onclick={() => { app.fold(!app.slim); near = false; }}><Icon name="chev" /></button></div>
    {#if !app.slim}<div class="hd" style:left="{left - 6}px" use:edge={'left'}></div>{/if}
    {#if !app.stage}<div class="hd" style:right="{right - 6}px" use:edge={'right'}></div>{/if}
  {/if}
  {#if app.stage && !saying && (app.selected || app.seatName)}<button id="say" aria-label="Open the chat" onclick={() => say(true)}><Icon name="events" />{#if newest !== read}<i></i>{/if}</button>{/if}
  <div id="toast" class:on={!!app.note} role="status">{app.note?.text ?? ''}{#if app.note?.undo}<button onclick={() => { app.note?.undo?.(); app.note = null; }}>Undo</button>{/if}</div>
</div>
<svelte:boundary onerror={(e) => console.error(e)}>{#if Point}<Point />{/if}{#snippet failed()}{/snippet}</svelte:boundary>
