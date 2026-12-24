<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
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
  /** Beside an exhibit the message box is away until the round button calls it. */
  let saying = $state(false);
  $effect(() => { if (!app.stage) saying = false; });
  function say() { saying = !saying; if (saying) setTimeout(() => document.getElementById('text')?.focus()); }
  /** A link to an exhibit, wherever a text holds one. */
  const linkOf = (e: Event) => (e.target instanceof Element ? e.target.closest<HTMLElement>('[data-x]') : null);
  async function named(a: HTMLElement | null) {
    if (!a || a.title) return;
    const ref = a.dataset.x!, x = app.exhibit(ref) ?? (await app.readExhibit(ref));
    if (x !== undefined) a.title = x ? x.place : 'This exhibit is gone';
  }
  const chatShown = $derived(app.desk || (!app.home && !app.view && !app.subs.length));
</script>

<svelte:window onpointermove={nearing} onclick={(e) => { const a = linkOf(e); if (a) void app.openExhibit(a.dataset.x!); }} onpointerover={(e) => { if (e.pointerType === 'mouse') void named(linkOf(e)); }} onkeydown={(e) => {
  if (e.key !== 'Escape' || e.defaultPrevented) return;
  if (app.subs.length) app.pop();
  else if (!app.desk && app.view) app.show('');
}} />

<div id="frame" class:desk={app.desk} class:slim={app.desk && app.slim} class:fresh={app.fresh} class:shell={app.tty && !app.isMachine} class:shell2={app.tty} class:under={!chatShown} class:stage={app.stage} class:saying
  style:--wl="{app.slim ? 0 : left}px" style:--wr="{right}px" style:--foot="{app.sizes.foot}px" style:--h="{app.sizes.top}px">
  <TopBar />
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
  <PullDown />
  <SubPanel />
  <Home />
  {#if app.desk}
    <div id="fold" class:near style:top="{FOLD - 23}px"><button aria-label={app.slim ? 'Show the left panel' : 'Hide the left panel'} aria-expanded={!app.slim} onclick={() => { app.fold(!app.slim); near = false; }}><Icon name="chev" /></button></div>
    {#if !app.slim}<div class="hd" style:left="{left - 6}px" use:edge={'left'}></div>{/if}
    <div class="hd" style:right="{right - 6}px" use:edge={'right'}></div>
  {/if}
  {#if app.stage && (app.selected || app.seatName) && !app.ended}<button id="say" aria-expanded={saying} aria-label={saying ? 'Close the message box' : 'Write a message'} onclick={say}><Icon name={saying ? 'x' : 'events'} /></button>{/if}
  <div id="toast" class:on={!!app.note} role="status">{app.note?.text ?? ''}{#if app.note?.undo}<button onclick={() => { app.note?.undo?.(); app.note = null; }}>Undo</button>{/if}</div>
</div>
