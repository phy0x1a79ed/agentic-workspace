<script lang="ts">
  import { app } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';

  /** Empties the message box. A finger must hold it and drag it up, because it lies next to the microphone. A mouse clicks. */
  let { onclear }: { onclear: () => void } = $props();
  const HOLD_MS = 200, LIFT = 64, SWIPE = 10;
  let from = 0;
  let finger = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let held = $state(false);
  let up = $state(0);
  const armed = $derived(held && up >= LIFT);
  $effect(() => { if (armed) navigator.vibrate?.(15); });
  $effect(() => () => clearTimeout(timer));

  function down(e: PointerEvent & { currentTarget: HTMLElement }) {
    finger = e.pointerType !== 'mouse';
    if (!finger) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    from = e.clientY;
    timer = setTimeout(() => { held = true; }, HOLD_MS);
  }
  function move(e: PointerEvent) {
    if (held) up = Math.max(0, Math.min(LIFT, from - e.clientY));
    // A finger that moves before the hold is a swipe.
    else if (Math.abs(from - e.clientY) > SWIPE) clearTimeout(timer);
  }
  function end(clears: boolean) {
    clearTimeout(timer);
    held = false;
    up = 0;
    if (clears) onclear();
  }
  function click(e: MouseEvent) {
    if (finger && e.detail) app.toast('Hold the X and drag it up to clear');
    else onclear();
  }
</script>

<div id="clear">
  {#if held}<div class="goal" class:armed><span>{armed ? 'Release to clear' : 'Drag up to clear'}</span><i></i></div>{/if}
  <button class="ic" class:armed style:transform={held ? `translateY(${-up}px)` : undefined} aria-label="Clear the message" onmousedown={(e) => e.preventDefault()} oncontextmenu={(e) => { if (finger) e.preventDefault(); }}
    onpointerdown={down} onpointermove={move} onpointerup={() => end(armed)} onpointercancel={() => end(false)} onclick={click}><Icon name="x" /></button>
</div>

<style>
  #clear { position: relative; }
  button { position: relative; z-index: 6; width: 36px; border-radius: 18px; touch-action: none; user-select: none; -webkit-touch-callout: none; }
  button.armed { color: #fff; }
  .goal { position: absolute; z-index: 5; right: -8px; bottom: 60px; display: flex; align-items: center; gap: 10px; height: 52px; padding-left: 18px; border-radius: 26px; background: var(--s4); box-shadow: 0 6px 24px #0009; white-space: nowrap; font-size: 14px; pointer-events: none; }
  .goal i { width: 52px; height: 52px; border-radius: 50%; box-shadow: inset 0 0 0 2px var(--tx3); }
  .goal.armed i { background: var(--dng); box-shadow: none; }
</style>
