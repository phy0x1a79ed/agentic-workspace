<script lang="ts">
  import { app } from '../lib/state.svelte';
  import type { Pick } from '../lib/types';

  /** An HTML or SVG file that runs in an origin of its own. While `picking`, a tap in it marks a spot, and a click with Alt held always does. */
  let { src, title, picking = false, onpick }: { src: string; title: string; picking?: boolean; onpick: (p: Pick, at: [number, number]) => void } = $props();
  let frame: HTMLIFrameElement;
  let ready = $state(false);
  $effect(() => { if (ready) frame.contentWindow?.postMessage({ houston: true, pick: picking }, '*'); });

  /** The page says how light it is behind the chat, and again as it scrolls. */
  $effect(() => {
    const g = app.glass;
    if (!ready || !g) return;
    const r = frame.getBoundingClientRect();
    frame.contentWindow?.postMessage({ houston: true, tone: [g.left - r.left, g.top - r.top, g.width, g.height] }, '*');
  });
  $effect(() => () => { app.pale = false; });

  /** A file of a live site, from this page's cache or the server. A sealed frame has no cache that lasts. */
  const leaving = new AbortController();
  $effect(() => () => leaving.abort());
  async function give(url: string, port: MessagePort) {
    try {
      // Only a site's own folder: any other address here would be read with Houston's rights.
      if (!src.startsWith('/live/') || !new URL(url).href.startsWith(new URL(src, location.href).href)) throw new Error('not of this site');
      const res = await fetch(url, { credentials: 'omit', redirect: 'error', signal: leaving.signal });
      const head = { status: res.status, statusText: res.statusText, headers: [...res.headers] };
      // Safari cannot hand over a stream.
      try { port.postMessage({ ...head, body: res.body }, [res.body!]); } catch { port.postMessage({ ...head, body: await res.blob() }); }
    } catch { port.postMessage(null); }
  }

  function heard(e: MessageEvent) {
    if (e.source !== frame.contentWindow || e.data?.houston !== true) return;
    if (e.data.escape) app.pop();
    if (typeof e.data.pale === 'boolean') app.pale = e.data.pale;
    if (e.data.get) void give(String(e.data.get), e.ports[0]);
    if (e.data.pick && typeof e.data.pick.spot === 'object') {
      const { spot, quote, x, y } = e.data.pick;
      onpick({ spot, quote: String(quote), picture: typeof e.data.picture === 'string' ? e.data.picture : null }, [Number(x), Number(y)]);
    }
  }
</script>

<svelte:window onmessage={heard} />
<iframe {src} {title} name="houston" sandbox="allow-scripts" allow="clipboard-write" bind:this={frame} onload={() => { ready = false; queueMicrotask(() => (ready = true)); }}></iframe>

<style>
  iframe { display: block; width: 100%; height: 100%; border: 0; background: #fff; color-scheme: light; }
</style>
