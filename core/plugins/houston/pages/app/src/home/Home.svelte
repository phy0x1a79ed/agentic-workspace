<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { store } from '../lib/format';
  import { eyes } from '../ui/eyes';
  import Icon from '../ui/Icon.svelte';
  import { scrollbar } from '../ui/scrollbar';
  import TerminalDock from '../panel/TerminalDock.svelte';
  import Seats from './Seats.svelte';
  import { labelOf } from './seats';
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
  const seats = $derived(app.tab === 'seats');
  const secretary = $derived(app.seats.find((r) => r.name === app.secretary));
  let seatPage: HTMLElement | undefined = $state();

  /** The list above the Sessions tab: its arrow opens it, and so does a press that slides up from the tab. Letting go on an entry opens it. */
  let switching = $state(false);
  let hot = $state('');
  let slide: { y: number; open: boolean } | null = null;
  let swallow = false;
  /** The press began on the arrow. The click that follows a captured press names the whole tab. */
  let arrow = false;
  const SLIDE_PX = 12;
  let menuOf: HTMLElement | undefined = $state();
  /** The entry at the finger's height, however far it strays to the side. The gap above the tab counts for the entry next to it. */
  function under(e: PointerEvent) {
    if (!menuOf) return '';
    const tab = (e.currentTarget as HTMLElement).getBoundingClientRect(), entries = [...menuOf.querySelectorAll<HTMLElement>('[data-sw]')];
    const last = Math.max(...entries.map((b) => b.getBoundingClientRect().bottom)) - 1;
    const y = e.clientY < tab.top ? Math.min(e.clientY, last) : e.clientY;
    return entries.find((b) => { const r = b.getBoundingClientRect(); return y >= r.top && y < r.bottom; })?.dataset.sw ?? '';
  }
  $effect(() => { if (hot) navigator.vibrate?.(10); });
  function pickSw(k: string) {
    switching = false;
    hot = '';
    if (k === 'secretary') app.openSeat(app.secretary);
    else if (k === 'seats') app.tab = 'seats';
    else if (k === 'comments') app.listing = true;
  }
  function down(e: PointerEvent) {
    arrow = !!(e.target as Element).closest('.dd');
    slide = { y: e.clientY, open: false };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function moved(e: PointerEvent) {
    if (!slide) return;
    if (!slide.open && slide.y - e.clientY > SLIDE_PX) slide.open = switching = true;
    if (slide.open) hot = under(e);
  }
  function up(e: PointerEvent) {
    const was = slide;
    slide = null;
    if (!was?.open) return;
    swallow = true;
    const k = under(e);
    if (k) pickSw(k);
    else { switching = false; hot = ''; }
  }
  function tapped(e: MouseEvent) {
    if (swallow) { swallow = false; return; }
    if (arrow) switching = !switching;
    else app.tab = 'sessions';
  }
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

<svelte:window onpointerdown={(e) => {
  const t = e.target as Element;
  if (menu && !t.closest('#srail,#smore,[data-v=machines]')) menu = false;
  if (switching && !t.closest('#swm,.dd')) switching = false;
}} onkeydown={(e) => { if (e.key === 'Escape') menu = switching = false; }} />

<section id="home" class:off aria-label="Home" inert={off}>
  <div class="in v" id="sessions" hidden={app.tab !== 'sessions' || slim}><Sessions shown={app.tab === 'sessions' && !off && !slim} /></div>
  <div class="in v" id="seats" hidden={!seats || slim} bind:this={seatPage}><Seats shown={seats && !off && !slim} /></div>
  {#if once}
    <div class="in v" id="machines" hidden={!systems || slim} bind:this={page}>
      {#await import('../systems/Systems.svelte') then s}<s.default {view} shown={systems && !off && !slim} />{/await}
    </div>
  {/if}
  <div class="sb" id="sb2" use:scrollbar={() => (systems ? page : seats ? seatPage : null)} bind:this={list}></div>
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
  {#if switching}
    <div class="swm" id="swm" bind:this={menuOf} role="menu" aria-label="Secretary, Seats or Comments">
      <button role="menuitem" data-sw="secretary" class:hot={hot === 'secretary'} onclick={() => pickSw('secretary')}><Icon name="sec" />{secretary ? labelOf(secretary, app.secretary) : 'Secretary'}</button>
      <button role="menuitem" data-sw="seats" class:on={seats} class:hot={hot === 'seats'} onclick={() => pickSw('seats')}><Icon name="events" />Seats</button>
      {#if app.due !== null}<button role="menuitem" data-sw="comments" class:hot={hot === 'comments'} onclick={() => pickSw('comments')}><Icon name="fix" />Comments{#if app.due}<b class="n">{app.due}</b>{/if}</button>{/if}
    </div>
  {/if}
  <nav class="rail" id="hrail" aria-label="Overviews">
    <button data-v="sessions" class:on={!systems} aria-pressed={!systems} onclick={tapped} onpointerdown={down} onpointermove={moved} onpointerup={up} onpointercancel={() => { if (slide?.open) switching = false; slide = null; }}>
      <i><Icon name={seats ? 'events' : 'tree'} />{#if app.due}<b class="bdg">{app.due}</b>{/if}</i><span class="lb">{seats ? 'Seats' : 'Sessions'}<span class="dd" role="button" tabindex="-1" aria-haspopup="menu" aria-expanded={switching} aria-label="Secretary, Seats and Comments"><Icon name="down" /></span></span>
    </button>
    <button id="new" aria-label="New session" onclick={() => app.openFresh()} {@attach (b: HTMLElement) => eyes(b, app.desk && closed)}><i><svg viewBox="0 0 50 16" aria-hidden="true"></svg></i></button>
    <button data-v="machines" class:on={systems} aria-pressed={systems} aria-expanded={app.desk ? menu : undefined} onclick={(e) => { if (app.desk && (e.target as Element).closest('.arr')) menu = !menu; else { menu = false; app.tab = 'systems'; } }} onkeydown={(e) => { if (app.desk && e.key === 'ArrowDown') { e.preventDefault(); menu = true; } }}>
      <i><Icon name="net" /></i>{app.desk ? viewName(view) : 'Systems'}{#if app.desk}<span class="arr"><Icon name="down" /></span>{/if}
    </button>
  </nav>
</section>
