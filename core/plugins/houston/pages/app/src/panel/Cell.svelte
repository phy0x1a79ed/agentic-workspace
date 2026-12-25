<script module lang="ts">
  /** The first lines of the documents seen so far, by version. */
  const texts = new Map<string, string>();
</script>

<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { kindOf } from '../lib/attached';
  import type { Exhibit } from '../lib/types';
  import Markdown from '../chat/Markdown.svelte';
  import Icon from '../ui/Icon.svelte';

  /** An exhibit in small: the image, a live site's still picture, the top of the document, or the page itself. It loads when it comes near the screen, and a page stops when it leaves. */
  let { x }: { x: Exhibit } = $props();
  /** The still picture that a live site keeps beside its document. */
  const still = $derived(x.site && `${x.site}preview.png`);
  const TOP = 1500, WIDTH = 390, TEXT_MAX = 1 << 20;
  let near = $state(false);
  let wide = $state(0);
  let text = $state('');
  let failed = $state('');
  const path = $derived(x.path ?? '');
  const key = $derived(`${x.node}:${path}@${x.version}`);
  const kind = $derived(x.site ? 'picture' : path ? kindOf(path) : 'gone');
  const isText = $derived((kind === 'text' || kind === 'markdown') && (x.size ?? 0) <= TEXT_MAX);

  function watch(el: HTMLElement) {
    const seen = new IntersectionObserver(([e]) => { near = e.isIntersecting; }, { rootMargin: '200px' });
    seen.observe(el);
    return { destroy: () => seen.disconnect() };
  }
  $effect(() => {
    if (!near || !isText) return;
    const k = key, held = texts.get(k);
    if (held !== undefined) { text = held; return; }
    app.api.fileText(x.node!, path).then((f) => { texts.set(k, f.text.slice(0, TOP)); if (k === key) text = texts.get(k)!; }).catch(() => { failed = k; });
  });
</script>

<span class="cell" use:watch bind:clientWidth={wide} style:--k={wide / WIDTH}>
  {#if kind === 'picture' && failed !== key}
    <img src={still || app.api.rawUrl(x.node!, path, false, x.version)} alt="" loading="lazy" onerror={() => (failed = key)} />
  {:else if kind === 'page'}
    {#if near}<iframe src={app.api.sealedUrl(x.node!, path, x.version)} title="" sandbox="allow-scripts" tabindex="-1" inert></iframe>{/if}
  {:else if text && isText && failed !== key}
    <span class="top" inert>{#if kind === 'markdown'}<Markdown {text} />{:else}<pre>{text}</pre>{/if}</span>
  {:else}<Icon name={x.site ? 'globe' : kind === 'picture' ? 'image' : 'file'} />{/if}
  {#if x.fresh}<i class="dot" aria-label="New"></i>{/if}
</span>

<style>
  .cell { position: relative; display: grid; place-items: center; aspect-ratio: 1; width: 100%; border-radius: 12px; overflow: hidden; background: var(--s2); color: var(--tx3); }
  img { width: 100%; height: 100%; object-fit: cover; min-height: 0; }
  iframe, .top { position: absolute; left: 0; top: 0; width: 390px; height: 390px; transform: scale(var(--k)); transform-origin: 0 0; }
  iframe { border: 0; background: #fff; color-scheme: light; }
  .top { overflow: hidden; padding: 20px 22px; font-size: 22px; line-height: 1.4; color: var(--tx2); text-align: left; }
  .top pre { margin: 0; font: 18px/1.5 ui-monospace, Menlo, monospace; white-space: pre; }
  .cell > :global(svg) { width: 34%; height: 34%; }
  /* A tap is for the cell. Safari gives it to a page that listens for touches, though the page is inert. */
  .cell::after { content: ''; position: absolute; inset: 0; }
  .dot { position: absolute; top: 8px; right: 8px; width: 11px; height: 11px; border-radius: 50%; background: var(--ac); box-shadow: 0 0 0 2px var(--bg); }
</style>
