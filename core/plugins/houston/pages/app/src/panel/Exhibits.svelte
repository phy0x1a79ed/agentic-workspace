<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { answerOf, kindName } from '../lib/exhibit';
  import { span, store } from '../lib/format';
  import { mod } from '../lib/geometry';
  import { icon } from '../lib/icons';
  import Icon from '../ui/Icon.svelte';
  import Answer from './Answer.svelte';
  import Cell from './Cell.svelte';

  /** The project's gallery. Zoomed out, its groups stand in a bar on the left, and the one in the middle is open. Zoomed in, the bar goes and the cells grow. */
  let { shown, box = $bindable() }: { shown: boolean; box?: HTMLElement } = $props();
  $effect(() => { void app.selected; if (shown) void app.loadGallery(); });

  const ROW = 68, COPIES = 5, SETTLE_MS = 120, NAMES_MS = 700;
  const ZOOM = store('houston.gallery.zoom');
  let near = $state(!!ZOOM.get());
  const zoom = (on: boolean) => { near = on; ZOOM.set(on ? '1' : null); };

  const asks = $derived([...app.waiting, ...[...app.mine.filter((e) => !e.waiting), ...app.settled].sort((a, b) => (b.closed_at ?? b.at) - (a.closed_at ?? a.at))]);
  const groups = $derived([{ id: '', title: 'Questions and approvals', icon: icon('ask') }, ...(app.gallery?.groups ?? [])]);
  const at = $derived(Math.max(0, groups.findIndex((g) => g.id === app.group)));
  const group = $derived(groups[at]);
  /** The gallery is on its way, and the group to show with it. */
  const coming = $derived(!app.gallery && !app.galleryError && !!app.group);
  const cells = $derived(app.gallery?.exhibits.filter((x) => x.group === group.id) ?? []);
  const fresh = $derived(new Set(app.gallery?.exhibits.filter((x) => x.fresh).map((x) => x.group)));
  const age = (ms: number) => { const s = span(Date.now() - ms); return s.endsWith('s') ? 'now' : s; };
  $effect(() => { void app.group; if (box) box.scrollTop = 0; });

  // The bar loops when the groups more than fill it.
  let bar: HTMLElement | undefined = $state();
  let high = $state(0);
  let middle = $state(0);
  let names = $state(false);
  let settle: ReturnType<typeof setTimeout> | undefined, hide: ReturnType<typeof setTimeout> | undefined;
  const loop = $derived(high > 0 && groups.length * ROW > high + ROW);
  const pad = $derived(loop ? 0 : (high - ROW) / 2);
  const topOf = (row: number) => pad + row * ROW + ROW / 2 - high / 2;
  const rowNow = () => Math.round((bar!.scrollTop + high / 2 - pad - ROW / 2) / ROW);
  /** The group a tap sends the bar to, until the bar rests or a finger takes it. A refresh on the way must not lose it. */
  let aimed: string | null = null;
  function turnTo(row: number) {
    if (row !== rowNow()) aimed = groups[row % groups.length].id;
    bar!.scrollTo({ top: topOf(row), behavior: 'smooth' });
  }
  // The open group stays in the middle when a group comes or the bar changes its size.
  $effect(() => {
    if (!bar || !high) return;
    if (aimed !== null) return;
    middle = at;
    if (mod(rowNow(), groups.length) !== at || (loop && Math.floor(rowNow() / groups.length) !== 2)) bar.scrollTop = topOf(loop ? 2 * groups.length + at : at);
  });
  function turned() {
    if (!bar) return;
    const n = groups.length;
    middle = mod(rowNow(), n);
    clearTimeout(settle);
    settle = setTimeout(() => {
      const row = mod(rowNow(), groups.length);
      // A group that does not show here yet, or in this scope, stays the project's choice until the person turns to another.
      if (aimed !== null) app.group = aimed;
      else if (row !== at) app.group = groups[row].id;
      aimed = null;
      if (loop) recentre();
    }, SETTLE_MS);
    if (loop && (bar.scrollTop < ROW || bar.scrollTop > bar.scrollHeight - high - ROW)) recentre();
  }
  /** Every copy looks the same, so the bar can go to the middle one unseen. */
  function recentre() { bar!.scrollTop += (2 - Math.floor(rowNow() / groups.length)) * groups.length * ROW; }
  const show = () => { clearTimeout(hide); names = true; aimed = null; };
  const unshow = () => { clearTimeout(hide); hide = setTimeout(() => { names = false; }, NAMES_MS); };
  $effect(() => () => { clearTimeout(settle); clearTimeout(hide); });

  /** Two fingers that spread zoom in, and two that close zoom out. So does a pinch on a trackpad. The browser must not zoom the page, so these are not passive. */
  function pinch(el: HTMLElement) {
    let first = 0;
    const apart = (e: TouchEvent) => Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
    const start = (e: TouchEvent) => { first = e.touches.length === 2 ? apart(e) : 0; };
    const move = (e: TouchEvent) => {
      if (e.touches.length < 2) return;
      e.preventDefault();
      if (!first) return;
      const by = apart(e) / first;
      if (by > 1.2 || by < 0.83) { zoom(by > 1); first = 0; }
    };
    const wheel = (e: WheelEvent) => { if (e.ctrlKey) { e.preventDefault(); zoom(e.deltaY < 0); } };
    el.addEventListener('touchstart', start, { passive: true });
    el.addEventListener('touchmove', move, { passive: false });
    el.addEventListener('wheel', wheel, { passive: false });
  }
</script>

<div class="gal" class:near>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="gb" class:wide={names} bind:this={bar} bind:clientHeight={high} inert={near} onscroll={turned}
    onpointerdown={show} onpointerup={unshow} onpointercancel={unshow} onpointerleave={unshow} onwheel={() => { show(); unshow(); }} ontouchend={unshow}>
    <div style:height="{pad}px"></div>
    {#each { length: loop ? COPIES : 1 } as _, copy (copy)}
      {#each groups as g, i (g.id)}
        <button class="gi" class:on={i === middle} aria-label={g.title} aria-pressed={i === at} aria-hidden={loop && copy !== 2 ? true : undefined} tabindex={loop && copy !== 2 ? -1 : 0}
          onclick={() => turnTo(copy * groups.length + i)}>
          <i><svg viewBox="0 0 24 24" aria-hidden="true">{@html g.icon}</svg>{#if !g.id && app.waiting.length}<b class="bdg">{app.waiting.length}</b>{:else if fresh.has(g.id)}<b class="new"></b>{/if}</i><span>{g.title}</span>
        </button>
      {/each}
    {/each}
    <div style:height="{pad}px"></div>
  </div>
  <i class="gmark"></i>
  <div class="gg" bind:this={box} use:pinch>
    {#if !coming}
    <h3>{group.title}<button class="gz" aria-label={near ? 'Show the groups' : 'Hide the groups'} onclick={() => zoom(!near)}><Icon name={near ? 'minus' : 'plus'} /></button></h3>
    {#if !group.id}
      {#each asks as e (e.id)}
        <div class="ga" class:done={!e.waiting}>
          <small>{kindName[e.kind]} · {age(e.closed_at ?? e.at)}</small>
          <button class="tt" onclick={() => app.push({ kind: 'entry', id: e.id })}>{e.title}</button>
          {#if e.waiting}<Answer entry={e} brief />{:else if answerOf(e)}<small>{answerOf(e)}</small>{/if}
        </div>
      {:else}<p class="note">Questions, plans and approvals from this session show here.</p>{/each}
    {:else}
      {#each cells as x (x.id)}
        <button class="gc" disabled={!x.path} onclick={() => app.push({ kind: 'exhibit', ref: x.id })}><Cell {x} /><b>{x.title}</b><small>{x.path ? age(x.version ?? x.at) : 'Gone'}</small></button>
      {:else}<p class="note">This group is empty.</p>{/each}
    {/if}
    {/if}
    {#if app.galleryError}<p class="note">{app.galleryError}</p>{/if}
  </div>
</div>

<style>
  .gal { --bw: 68px; position: absolute; inset: 0; overflow: hidden; }
  .near { --bw: 0px; }
  .gb { position: absolute; z-index: 2; left: 0; top: var(--gt); bottom: var(--gb); width: 68px; overflow: hidden auto; scroll-snap-type: y mandatory; scrollbar-width: none; overscroll-behavior: contain; touch-action: pan-y; transition: width .25s, background .2s, opacity .25s; }
  .gb.wide { width: 262px; background: color-mix(in srgb, var(--s2) 82%, transparent); backdrop-filter: blur(8px); box-shadow: 8px 0 30px #0008; }
  .near .gb { opacity: 0; pointer-events: none; }
  .gi { display: flex; align-items: center; gap: 14px; width: 100%; height: 68px; padding-left: 16px; scroll-snap-align: center; white-space: nowrap; color: var(--tx3); text-align: left; }
  .gi i { position: relative; width: 36px; height: 36px; border-radius: 12px; display: grid; place-items: center; flex: none; font-style: normal; transition: transform .2s, background .2s, color .2s; }
  .gi svg { width: 26px; height: 26px; }
  .gi span { opacity: 0; transition: opacity .15s; font-size: 15px; overflow: hidden; text-overflow: ellipsis; padding-right: 12px; }
  .wide .gi span { opacity: 1; }
  .gi.on { color: var(--tx); }
  .gi.on i { transform: scale(1.22); background: var(--s3); color: #fff; }
  .new { position: absolute; top: 0; right: 0; width: 8px; height: 8px; border-radius: 50%; background: var(--ac); }
  .gmark { position: absolute; z-index: 3; left: 0; top: calc(var(--gt) + (100% - var(--gt) - var(--gb)) / 2 - 14px); width: 3px; height: 28px; border-radius: 0 3px 3px 0; background: var(--ac); transition: opacity .2s; pointer-events: none; }
  .near .gmark { opacity: 0; }
  .gg { position: absolute; inset: 0 0 0 var(--bw); overflow-y: auto; overscroll-behavior: contain; padding: calc(var(--gt) + 10px) 12px calc(var(--gb) + 24px) 8px; display: flex; flex-wrap: wrap; gap: 14px 10px; align-content: flex-start; transition: left .25s; touch-action: pan-y; scrollbar-width: none; }
  .near .gg { padding-left: 12px; }
  h3 { width: 100%; display: flex; align-items: center; gap: 8px; margin: 4px 0 0; font-size: 16px; color: var(--tx); }
  .gz { margin-left: auto; width: 40px; height: 40px; border-radius: 50%; background: var(--s2); display: grid; place-items: center; color: var(--tx2); }
  .gz :global(svg) { width: 18px; height: 18px; }
  .gc { width: calc((100% - 20px) / 3); transition: width .25s; text-align: left; display: flex; flex-direction: column; gap: 4px; }
  .near .gc { width: calc((100% - 10px) / 2); }
  .gc b { font-weight: 400; font-size: 13px; line-height: 1.3; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; overflow-wrap: anywhere; }
  .near .gc b { font-size: 14px; }
  .gc small { font-size: 12px; color: var(--tx3); }
  .ga { width: 100%; background: var(--s2); border-radius: 14px; padding: 12px 14px; }
  .ga small { color: var(--tx3); font-size: 13px; }
  .tt { display: block; width: 100%; text-align: left; font-weight: 600; margin: 2px 0 10px; }
  .done .tt { font-weight: 400; color: var(--tx2); margin: 2px 0 0; }
</style>
