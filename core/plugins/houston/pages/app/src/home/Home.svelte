<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { store } from '../lib/format';
  import { eyes } from '../ui/eyes';
  import Icon from '../ui/Icon.svelte';
  import { scrollbar } from '../ui/scrollbar';
  import TerminalDock from '../panel/TerminalDock.svelte';
  import Sessions from './Sessions.svelte';
  import { facts } from '../systems/facts.svelte';
  import { views, viewName, viewOf, type SystemsView } from '../systems/views';

  const off = $derived(!app.desk && !app.home);
  const slim = $derived(app.desk && app.slim);
  const kept = store('houston.systems');
  /** The view of Systems that was open last. On a wide screen the tab carries its name. */
  let view = $state(viewOf(kept.get() ?? ''));
  /** The menu is open: all the views on a wide screen, and on a phone those under the last tab. */
  let menu = $state(false);
  const tabs = $derived(app.desk ? [] : views.filter((v) => !v.more));
  const rest = $derived(app.desk ? views : views.filter((v) => v.more));
  const tucked = $derived(rest.some((v) => v.id === view));
  let page: HTMLElement | undefined = $state();
  let list: HTMLElement | undefined = $state();
  const systems = $derived(app.tab === 'systems');
  const closed = matchMedia('(hover: hover)').matches;

  function choose(v: SystemsView) {
    view = v;
    kept.set(v);
    app.tab = 'systems';
    menu = false;
    if (page) page.scrollTop = 0;
  }
  // The sessions stay drawn, so that the wheel keeps its place.
  let once = $state(false);
  $effect(() => { if (systems) once = true; });
  // Systems comes behind the first view, so that a tap opens it with its figures.
  $effect(() => {
    const soon = setTimeout(() => { void import('../systems/Systems.svelte'); facts.early(); }, 1000);
    return () => clearTimeout(soon);
  });
</script>

<svelte:window onpointerdown={(e) => { if (menu && !(e.target as Element).closest('#srail,#smore,[data-v=machines]')) menu = false; }} onkeydown={(e) => { if (e.key === 'Escape') menu = false; }} />

<section id="home" class:off aria-label="Home" inert={off}>
  <div class="in v" id="sessions" hidden={systems || slim}><Sessions shown={!systems && !off && !slim} /></div>
  {#if once}
    <div class="in v" id="machines" hidden={!systems || slim} bind:this={page}>
      {#await import('../systems/Systems.svelte') then s}<s.default {view} shown={systems && !off && !slim} />{/await}
    </div>
  {/if}
  <div class="sb" id="sb2" use:scrollbar={() => (systems ? page : null)} bind:this={list}></div>
  {#if !app.desk && app.isMachine}<TerminalDock />{/if}
  {#if !app.desk}
    <nav class="tabs" id="stabs" aria-label="Systems views" hidden={!systems}>
      {#each tabs as v (v.id)}<button class:on={v.id === view} aria-pressed={v.id === view} onclick={() => choose(v.id as SystemsView)}>{v.name}</button>{/each}
      <button id="smore" class:on={tucked} aria-expanded={menu} onclick={() => (menu = !menu)}>{tucked ? viewName(view) : 'More'}<Icon name="down" /></button>
    </nav>
  {/if}
  <nav class="pick" id="srail" aria-label={app.desk ? 'Systems views' : 'More views'} hidden={!menu || (!app.desk && !systems)}>
    {#each rest as v (v.id)}
      {#if 'href' in v}<a href={v.href} target="_blank" rel="noopener" onclick={() => (menu = false)}>{v.name}<Icon name="out" /></a>
      {:else}<button class:on={systems && v.id === view} aria-pressed={systems && v.id === view} onclick={() => choose(v.id as SystemsView)}>{v.name}</button>{/if}
    {/each}
  </nav>
  <nav class="rail" id="hrail" aria-label="Overviews">
    <button data-v="sessions" class:on={!systems} aria-pressed={!systems} onclick={() => (app.tab = 'sessions')}><i><Icon name="tree" /></i>Sessions</button>
    <button id="new" aria-label="New session" onclick={() => app.openFresh()} {@attach (b: HTMLElement) => eyes(b, app.desk && closed)}><i><svg viewBox="0 0 50 16" aria-hidden="true"></svg></i></button>
    <button data-v="machines" class:on={systems} aria-pressed={systems} aria-expanded={app.desk ? menu : undefined} onclick={(e) => { if (app.desk && (e.target as Element).closest('.arr')) menu = !menu; else { menu = false; app.tab = 'systems'; } }} onkeydown={(e) => { if (app.desk && e.key === 'ArrowDown') { e.preventDefault(); menu = true; } }}>
      <i><Icon name="net" /></i>{app.desk ? viewName(view) : 'Systems'}{#if app.desk}<span class="arr"><Icon name="down" /></span>{/if}
    </button>
  </nav>
</section>
