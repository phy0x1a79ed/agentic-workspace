<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { app } from './lib/state.svelte';
  import { store } from './lib/format';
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
      else right = fit(innerWidth - e.clientX, left);
    };
    bar.onpointerup = bar.onpointercancel = () => {
      bar.classList.remove('drag');
      cols.set(JSON.stringify([left, right]));
    };
  }
  const chatShown = $derived(app.desk || (!app.home && !app.view && !app.subs.length));
</script>

<svelte:window onkeydown={(e) => {
  if (e.key !== 'Escape' || e.defaultPrevented) return;
  if (app.subs.length) app.pop();
  else if (!app.desk && app.view) app.show('');
}} />

<div id="frame" class:desk={app.desk} class:fresh={app.fresh} class:shell={app.tty === 2 && !app.isMachine} class:shell2={app.tty === 2} class:under={!chatShown}
  style:--wl="{left}px" style:--wr="{right}px" style:--foot="{app.sizes.foot}px" style:--h="{app.sizes.top}px">
  <TopBar />
  {#if app.fresh}
    <NewChat />
  {:else if app.selected && app.conv}
    {#key app.conv}<Thread conv={app.conv} />{/key}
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
    {:else if app.selected}
      {#key app.conv}<Box />{/key}
    {/if}
    {#if app.desk}<TerminalDock />{/if}
  </div>
  <PullDown />
  <SubPanel />
  <Home />
  {#if app.desk}
    <div class="hd" style:left="{left - 6}px" use:edge={'left'}></div>
    <div class="hd" style:right="{right - 6}px" use:edge={'right'}></div>
  {/if}
  <div id="toast" class:on={!!app.note} role="status">{app.note?.text ?? ''}{#if app.note?.undo}<button onclick={() => { app.note?.undo?.(); app.note = null; }}>Undo</button>{/if}</div>
</div>
