<script lang="ts">
  import { onMount } from 'svelte';

  import { app } from '../lib/state.svelte';
  import Comment from '../panel/Comment.svelte';
  import { commentOn, dropShared, lineOf, penOf, type Shot, type Stroke } from './shared';

  /** A shared screenshot to draw on and to write about. Nothing leaves the phone before Send, and a tap outside the picture drops it. */
  let { shot, onclose, onundo }: { shot: Shot; onclose: () => void; onundo: (s: Shot) => void } = $props();
  // svelte-ignore state_referenced_locally
  let strokes = $state.raw<Stroke[]>(shot.strokes), words = $state(shot.words);
  // svelte-ignore state_referenced_locally
  const url = URL.createObjectURL(shot.picture);
  let img: HTMLImageElement;
  let [wide, high] = $state([0, 0]);
  let size = $state.raw<[number, number]>([0, 0]);
  const scale = $derived(size[0] ? Math.min(1, wide / size[0], high / size[1]) : 0);

  onMount(() => {
    // Behind the picture, Houston goes back to where it was taken.
    if (app.home && !app.selected && shot.screen?.open.session) location.hash = shot.screen.open.address;
    // Android's back button closes this first.
    const back = 'CloseWatcher' in window ? new (window as unknown as { CloseWatcher: new () => { onclose: () => void; destroy(): void } }).CloseWatcher() : null;
    if (back) back.onclose = drop;
    return () => { back?.destroy(); URL.revokeObjectURL(url); };
  });

  let finger = -1;
  const place = (e: PointerEvent): [number, number] => { const r = img.getBoundingClientRect(); return [Math.round((e.clientX - r.left) / scale), Math.round((e.clientY - r.top) / scale)]; };
  function down(e: PointerEvent) {
    if (finger !== -1 || e.button) return;
    finger = e.pointerId;
    (e.currentTarget as Element).setPointerCapture(finger);
    strokes = [...strokes, [place(e)]];
  }
  function move(e: PointerEvent) { if (e.pointerId === finger) strokes = [...strokes.slice(0, -1), [...strokes.at(-1)!, place(e)]]; }
  function up(e: PointerEvent) { if (e.pointerId === finger) finger = -1; }

  async function send(text: string, dictated: boolean) {
    await app.api.addComment({ text, dictated, ...commentOn({ ...shot, strokes }, img) });
    strokes = [];
    return 'Sent to Houston support';
  }
  function drop() {
    const held = { ...shot, strokes, words };
    void dropShared();
    onclose();
    if (strokes.length || words.trim()) app.toast('Screenshot dropped', () => onundo(held));
  }
</script>

<div class="ptl shared" role="dialog" aria-label="Comment on a screenshot">
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="room" onclick={(e) => { if (e.target === e.currentTarget) drop(); }}>
    <div class="fit" bind:clientWidth={wide} bind:clientHeight={high}>
      <div class="shot" style:width="{size[0] * scale}px" style:height="{size[1] * scale}px" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}>
        <img src={url} alt="The screenshot" draggable="false" bind:this={img} onload={() => (size = [img.naturalWidth, img.naturalHeight])} onerror={() => { app.toast('Houston cannot read this picture'); drop(); }} />
        <svg viewBox="0 0 {size[0]} {size[1]}" aria-hidden="true">{#each strokes as s}<path d={lineOf(s)} stroke-width={penOf(size[0])} />{/each}</svg>
      </div>
    </div>
    {#if strokes.length}<button onclick={() => (strokes = strokes.slice(0, -1))}>Undo</button>{/if}
  </div>
  <Comment quote={strokes.length ? 'The spot you marked' : 'Draw on the picture to show where'} {send} bind:words onclose={drop} />
</div>

<style>
  .shared { position: fixed; inset: 0; z-index: 113; display: flex; flex-direction: column; background: #000b; }
  .room { flex: 1; min-height: 0; position: relative; }
  .fit { position: absolute; inset: calc(24px + env(safe-area-inset-top, 0px)) 28px 64px; display: grid; place-items: center; pointer-events: none; }
  .shot { position: relative; pointer-events: auto; touch-action: none; user-select: none; border-radius: 10px; overflow: hidden; box-shadow: 0 0 0 1px #fff3; }
  img, svg { position: absolute; inset: 0; width: 100%; height: 100%; }
  img { pointer-events: none; }
  path { fill: none; stroke: #ff3b30; stroke-linecap: round; stroke-linejoin: round; }
  button { position: absolute; right: 12px; bottom: 10px; min-height: 44px; padding: 0 18px; border-radius: 22px; background: var(--s4); }
</style>
