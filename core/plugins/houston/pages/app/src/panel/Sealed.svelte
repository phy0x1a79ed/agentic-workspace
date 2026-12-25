<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { XLink, Pick, Places, StatePush, Watch, Wheel } from '../lib/types';

  /** An HTML or SVG file that runs in an origin of its own. While `picking`, a tap in it marks a spot, and a click with Alt held always does. */
  let { src, title, picking = false, exhibit, watch, onpick, onlink, onplaces, onwheel, ontouched }: { src: string; title: string; picking?: boolean; exhibit?: string; watch: Watch; onlink: (l: XLink) => void; onplaces: (p: Places) => void; onwheel?: (w: Wheel) => void; ontouched?: () => void; onpick: (p: Pick, at: [number, number]) => void } = $props();
  let frame: HTMLIFrameElement;
  let ready = $state(false);
  $effect(() => { if (ready) frame.contentWindow?.postMessage({ houston: true, pick: picking }, '*'); });
  $effect(() => { if (ready) frame.contentWindow?.postMessage({ houston: true, watch: { ...watch } }, '*'); });

  /** What the page keeps. A slider changes a value many times a second, so changes wait for each other a moment. */
  const me = crypto.randomUUID(), TOGETHER_MS = 300;
  const at = app.selected;
  let project = '', due: ReturnType<typeof setTimeout> | undefined, set: Record<string, unknown> = {}, waiting: MessagePort[] = [];
  function keep() {
    clearTimeout(due);
    const [now, ports] = [set, waiting];
    [due, set, waiting] = [undefined, {}, []];
    app.api.setPageState(at!.node, at!.id, exhibit!, me, now).then(() => ports.forEach((p) => p.postMessage({}))).catch((e) => { ports.forEach((p) => p.postMessage({ error: problem(e) })); app.toast(`The page could not keep that: ${problem(e)}`); });
  }
  function values(what: unknown, port: MessagePort) {
    if (!at || !exhibit) return port.postMessage({ error: 'Only an exhibit keeps values' });
    if (what === 'read') return void app.api.pageState(at.node, at.id, exhibit).then((got) => { project = got.project; port.postMessage(got); }).catch((e) => port.postMessage({ error: problem(e) }));
    Object.assign(set, what);
    waiting.push(port);
    due ??= setTimeout(keep, TOGETHER_MS);
  }
  $effect(() => {
    const hear = (p: StatePush) => {
      if (p.id !== exhibit || p.node !== at?.node || p.project !== project || p.from === me) return;
      // A change of the person's own that is not kept yet goes over this one.
      const news = Object.fromEntries(Object.entries(p.set).filter(([key]) => !(key in set)));
      frame.contentWindow?.postMessage({ houston: true, state: news }, '*');
    };
    app.pages.add(hear);
    return () => { app.pages.delete(hear); if (due) keep(); };
  });

  /** A file of a live site, from this page's cache or the server. A sealed frame has no cache that lasts. */
  const leaving = new AbortController();
  $effect(() => () => leaving.abort());
  async function give(url: string, port: MessagePort) {
    try {
      // Only a site's own folder: any other address here would be read with Houston's rights.
      if (!src.startsWith('/live/') || !new URL(url).href.startsWith(new URL(src.split('?')[0], location.href).href)) throw new Error('not of this site');
      const res = await fetch(url, { credentials: 'omit', redirect: 'error', signal: leaving.signal });
      const head = { status: res.status, statusText: res.statusText, headers: [...res.headers] };
      // Safari cannot hand over a stream.
      try { port.postMessage({ ...head, body: res.body }, [res.body!]); } catch { port.postMessage({ ...head, body: await res.blob() }); }
    } catch { port.postMessage(null); }
  }

  function heard(e: MessageEvent) {
    if (e.source !== frame.contentWindow || e.data?.houston !== true) return;
    if (e.data.escape) app.escape();
    if (e.data.state && e.ports[0]) values(e.data.state, e.ports[0]);
    if (typeof e.data.open?.ref === 'string') onlink({ ref: e.data.open.ref, n: Number(e.data.open.n), spot: e.data.open.spot });
    if (e.data.places) onplaces(e.data.places);
    if (e.data.wheel) onwheel?.(e.data.wheel);
    if (e.data.touched) ontouched?.();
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
