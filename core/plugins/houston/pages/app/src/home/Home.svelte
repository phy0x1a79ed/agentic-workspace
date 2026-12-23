<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { eyes } from '../ui/eyes';
  import Icon from '../ui/Icon.svelte';
  import { scrollbar } from '../ui/scrollbar';
  import TerminalDock from '../panel/TerminalDock.svelte';
  import Sessions from './Sessions.svelte';
  import { views, type SystemsView } from '../systems/views';

  const off = $derived(!app.desk && !app.home);
  const slim = $derived(app.desk && app.slim);
  let view = $state<SystemsView>('resources');
  let menu = $state(false);
  let page: HTMLElement | undefined = $state();
  let list: HTMLElement | undefined = $state();
  const systems = $derived(app.tab === 'systems');
  const closed = matchMedia('(hover: hover)').matches;

  function choose(v: SystemsView) {
    view = v;
    app.tab = 'systems';
    menu = false;
    if (page) page.scrollTop = 0;
  }
  // The sessions stay drawn, so that the wheel keeps its place.
  let once = $state(false);
  $effect(() => { if (systems) once = true; });
</script>

<svelte:window onpointerdown={(e) => { if (menu && !(e.target as Element).closest('#srail,[data-v=machines]')) menu = false; }} onkeydown={(e) => { if (e.key === 'Escape') menu = false; }} />

<section id="home" class:off aria-label="Home" inert={off}>
  <div class="in v" id="sessions" hidden={systems || slim}><Sessions shown={!systems && !off && !slim} /></div>
  {#if once}
    <div class="in v" id="machines" hidden={!systems || slim} bind:this={page}>
      {#await import('../systems/Systems.svelte') then s}<s.default {view} shown={systems && !off && !slim} />{/await}
    </div>
  {/if}
  <div class="sb" id="sb2" use:scrollbar={() => (systems ? page : null)} bind:this={list}></div>
  {#if !app.desk && app.isMachine}<TerminalDock />{/if}
  <nav class="tabs" id="srail" aria-label="Systems views" hidden={app.desk ? !menu : !systems}>
    {#each views as v (v.id)}<button class:on={systems && v.id === view} aria-pressed={systems && v.id === view} onclick={() => choose(v.id)}>{v.name}</button>{/each}
  </nav>
  <nav class="rail" id="hrail" aria-label="Overviews">
    <button data-v="sessions" class:on={!systems} aria-pressed={!systems} onclick={() => (app.tab = 'sessions')}><i><Icon name="tree" /></i>Sessions</button>
    <button id="new" aria-label="New session" onclick={() => app.openFresh()} {@attach (b: HTMLElement) => eyes(b, app.desk && closed)}><i><svg viewBox="0 0 50 16" aria-hidden="true"></svg></i></button>
    <button data-v="machines" class:on={systems} aria-pressed={systems} aria-expanded={app.desk ? menu : undefined} onclick={() => { if (app.desk) menu = !menu; else app.tab = 'systems'; }}>
      <i><Icon name="net" /></i>{app.desk && systems ? views.find((v) => v.id === view)!.name : 'Systems'}{#if app.desk}<Icon name="down" />{/if}
    </button>
  </nav>
</section>
