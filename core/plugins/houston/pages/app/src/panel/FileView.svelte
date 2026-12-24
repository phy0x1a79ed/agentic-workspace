<script lang="ts">
  import { tick } from 'svelte';
  import { ApiError, problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { kindOf } from '../lib/attached';
  import { basename } from '../lib/paths';
  import { pictureAt, textAt } from '../lib/spot';
  import type { Exhibit, Pick } from '../lib/types';
  import Markdown from '../chat/Markdown.svelte';
  import Comment from './Comment.svelte';
  import Picture from './Picture.svelte';
  import Sealed from './Sealed.svelte';

  /** A file in full, from the chat or as an exhibit. A tap on a spot opens a comment on it. A page takes taps itself, so there it does so only while `picking`. */
  let { node, path, exhibit, picking = false, box = $bindable() }: { node: string; path: string; exhibit?: Exhibit; picking?: boolean; box?: HTMLElement } = $props();
  const kind = $derived(kindOf(path));
  const version = $derived(exhibit?.version ?? null);
  const title = $derived(exhibit?.title ?? basename(path));
  let text = $state<string | null>(null);
  let why = $state('');
  $effect(() => {
    void version;
    if (kind === 'picture' || kind === 'page') return;
    let live = true;
    app.api.fileText(node, path).then((f) => { if (live) { text = f.text; why = ''; } }).catch((e) => {
      const code = e instanceof ApiError ? e.code : '';
      if (live) why = code === 'too_big' || code === 'not_text' ? 'This file does not show here. Download it to look at it.' : e instanceof ApiError && e.status === 404 ? 'This file is gone' : problem(e);
    });
    return () => { live = false; };
  });

  let pick = $state.raw<Pick | null>(null);
  let mark = $state.raw<[number, number] | null>(null);
  let words = $state('');
  function open(p: Pick, at: [number, number] | null) { pick = p; mark = at; }
  function close() { pick = mark = null; CSS.highlights?.delete('spot'); }
  $effect(() => close);
  $effect(() => { if (!picking && kind === 'page') close(); });

  function tapped(e: MouseEvent) {
    if (!(e.target instanceof Element) || e.target.closest('a,button') || !getSelection()?.isCollapsed) return;
    const found = textAt(e.clientX, e.clientY, box!);
    if (!found) return;
    open(found.pick, null);
    CSS.highlights?.set('spot', new Highlight(found.range));
    // The comment box takes room from below, so the words may need to come up.
    void tick().then(() => { const low = found.range.getBoundingClientRect().bottom - box!.getBoundingClientRect().bottom + 16; if (low > 0) box!.scrollTop += low; });
  }
</script>

{#if kind === 'picture'}
  <Picture src={app.api.rawUrl(node, path, false, version)} alt={title} {mark} onspot={(at, img) => open(pictureAt(at, img), at)} />
{:else if kind === 'page'}
  <div class="page" class:over={!!pick}>
    <Sealed src={app.api.sealedUrl(node, path, version)} {title} {picking} onpick={open} />
    {#if mark}<i class="spot" style:left="{mark[0]}px" style:top="{mark[1]}px"></i>{/if}
  </div>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div id="smsgs" bind:this={box} onclick={tapped}>
    {#if why}<p class="note">{why}</p>{:else if text === null}<p class="note">Loading</p>
    {:else if kind === 'markdown'}<div class="it"><Markdown {text} /></div>
    {:else}<pre>{text}</pre>{/if}
  </div>
{/if}
{#if pick}<Comment {pick} {title} {path} exhibit={exhibit?.id} bind:words onclose={close} />{/if}

<style>
  .page { flex: 1; min-height: 0; position: relative; overflow: hidden; }
  /* A page may scale to its frame, so the comment lies over it and the spot stays where it is. */
  .over + :global(.cm) { position: absolute; inset: auto 0 0; }
</style>
