<script lang="ts">
  import { app } from '../lib/state.svelte';
  import type { Pick } from '../lib/types';

  /** An HTML or SVG file that runs in an origin of its own. While `picking`, a tap in it marks a spot, and a click with Alt held always does. */
  let { src, title, picking = false, onpick }: { src: string; title: string; picking?: boolean; onpick: (p: Pick, at: [number, number]) => void } = $props();
  let frame: HTMLIFrameElement;
  let ready = $state(false);
  $effect(() => { if (ready) frame.contentWindow?.postMessage({ houston: true, pick: picking }, '*'); });

  function heard(e: MessageEvent) {
    if (e.source !== frame.contentWindow || e.data?.houston !== true) return;
    if (e.data.escape) app.pop();
    if (e.data.pick && typeof e.data.pick.spot === 'object') {
      const { spot, quote, x, y } = e.data.pick;
      onpick({ spot, quote: String(quote), picture: typeof e.data.picture === 'string' ? e.data.picture : null }, [Number(x), Number(y)]);
    }
  }
</script>

<svelte:window onmessage={heard} />
<iframe {src} {title} sandbox="allow-scripts" bind:this={frame} onload={() => { ready = false; queueMicrotask(() => (ready = true)); }}></iframe>

<style>
  iframe { display: block; width: 100%; height: 100%; border: 0; background: #fff; color-scheme: light; }
</style>
