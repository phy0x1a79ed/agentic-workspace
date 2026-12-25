<script lang="ts">
  import { onMount } from 'svelte';

  import { app } from '../lib/state.svelte';
  import type { CommentEntry } from '../lib/types';
  import Comment from '../panel/Comment.svelte';
  import Icon from '../ui/Icon.svelte';
  import List from './List.svelte';
  import Shared from './Shared.svelte';
  import { OWN, pointAt, type Point } from './point';
  import { forget, record } from './screens';
  import { dropShared, takeShared, type Shot } from './shared';

  /** Comments on Houston itself, and the list of all comments. On a wide screen, Alt and a click opens one, and so does the button in the corner: click it, then the spot. On a phone, a screenshot shared to Houston opens one. */
  let point = $state.raw<Point | null>(null);
  let words = $state('');
  let comments = $state.raw<CommentEntry[]>([]);
  let seat = $state('');

  async function load() {
    try { ({ comments, seat } = await app.api.comments()); app.due = comments.filter((c) => c.stage === 'live' || c.stage === 'waiting').length; } catch { /* the next push or opening reads it again */ }
  }
  onMount(() => {
    void load();
    return app.api.onPush((p) => { if (p.t === 'comments') void load(); });
  });

  let shot = $state.raw<Shot | null>(null);
  onMount(() => {
    app.api.forget = () => Promise.all([forget(), dropShared()]);
    navigator.serviceWorker?.register('./sw.js').catch((e) => console.error(e));
    void takeShared().then((s) => {
      shot = s;
      if (!new URLSearchParams(location.search).has('shared')) return;
      history.replaceState(history.state, '', location.pathname + location.hash);
      if (!s) app.toast('The picture did not arrive. Share it again.');
    });
    return record();
  });

  function open(x: number, y: number) {
    app.picking = false;
    point = pointAt(x, y);
    if (!point) app.toast('Nothing to comment on there');
  }
  async function send(text: string, dictated: boolean) {
    const { quote, spot } = point!;
    await app.api.addComment({ text, dictated, quote, spot });
    return 'Sent to Houston support';
  }

  /** A file or an exhibit takes comments of its own, which go to the chat. */
  const others = (e: Element) => !!e.closest(`${OWN},.cm`) || ((app.sub?.kind === 'exhibit' || app.sub?.kind === 'file') && !!e.closest('#sub') && !e.closest('#sub > .r1'));
  let used = false;
  /** With Alt held or while picking, nothing under the pointer hears the press. */
  function alt(e: MouseEvent) {
    if (!app.desk || !(e.altKey || app.picking) || e.button || !(e.target instanceof Element) || others(e.target)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    used = e.altKey;
    if (e.type === 'click') open(e.clientX, e.clientY);
  }
  function key(e: KeyboardEvent) {
    // A bare Alt would move the focus to the browser's menu, away from the words.
    if (e.type === 'keyup' && e.key === 'Alt' && used) { used = false; e.preventDefault(); }
    if (e.type !== 'keydown' || e.key !== 'Escape' || !(app.picking || app.listing)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    app.picking = app.listing = false;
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

  /** On a wide screen a button slides out under the top left corner while the mouse is near. An open menu there keeps it away. */
  let near = $state(false);
  function nearing(e: PointerEvent) {
    near = app.desk && e.pointerType === 'mouse' && e.clientX < 150 && e.clientY < 130 && !document.getElementById('swm');
  }
  function pick() {
    app.picking = !app.picking;
    point = null;
    if (app.picking) app.toast('Click the spot');
  }
</script>

<svelte:window onpointermove={nearing} />
<svelte:body class:aim={app.desk && app.picking} />

{#if point}
  <div class="ptl ring" style:left="{point.rect.left}px" style:top="{point.rect.top}px" style:width="{point.rect.width}px" style:height="{point.rect.height}px"></div>
  <div class="ptl low"><Comment quote={point.quote} at={point.at} {send} bind:words onclose={() => (point = null)} /></div>
{/if}
{#if shot}<Shared {shot} onclose={() => (shot = null)} onundo={(s) => (shot = s)} />{/if}
{#if app.note && !app.desk && (shot || app.listing)}<div class="ptl said" role="status">{app.note.text}</div>{/if}
{#if app.listing}<List {comments} {seat} changed={load} onclose={() => (app.listing = false)} />{/if}
{#if app.desk}<div class="ptl corner" class:near={near || app.picking}><button class:on={app.picking} aria-pressed={app.picking} aria-label="Comment on a spot" title="Comment on a spot. Alt and a click does it too" onclick={pick}><Icon name="spot" /></button></div>{/if}

<style>
  .ptl { position: fixed; }
  .ring { z-index: 109; pointer-events: none; border-radius: 6px; box-shadow: 0 0 0 2px var(--ac); }
  .low { z-index: 111; inset: auto 0 0; }
  /* The page's own notes are under what this feature draws. */
  .said { z-index: 114; top: calc(12px + env(safe-area-inset-top, 0px)); left: 50%; transform: translateX(-50%); width: max-content; max-width: 86%; background: var(--s4); border-radius: 18px; padding: 8px 16px; font-size: 14px; }
  .corner { z-index: 7; left: 0; top: 56px; width: 40px; height: 46px; overflow: hidden; pointer-events: none; }
  button { width: 100%; height: 100%; display: grid; place-items: center; border-radius: 0 14px 14px 0; background: var(--s4); transform: translateX(-100%); transition: transform .16s; }
  .on { background: var(--ac); color: #fff; }
  .corner:is(.near, :focus-within) button { transform: none; pointer-events: auto; }
  .corner :global(svg) { width: 20px; height: 20px; }
  @media (hover: none) { .corner button { transform: none; pointer-events: auto; } }
  :global(body.aim, body.aim *) { cursor: crosshair !important; }
</style>
