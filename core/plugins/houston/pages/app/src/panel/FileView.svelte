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

  /** A file in full, from the chat or as an exhibit. A tap on a spot opens a comment on it. A page takes taps itself, so there it does so only while the page picks a spot or with Alt held. */
  let { node, path, exhibit, box = $bindable() }: { node: string; path: string; exhibit?: Exhibit; box?: HTMLElement } = $props();
  const kind = $derived(exhibit?.site ? 'page' : kindOf(path));
  const version = $derived(exhibit?.version ?? null);
  const title = $derived(exhibit?.title ?? basename(path));
  let text = $state<string | null>(null);
  /** Over a wide exhibit the banner names the session, so the exhibit carries its own name. A page has its own. */
  const named = $derived(app.stage && !(text ?? '').trimStart().replace(/^#+\s*/, '').startsWith(title));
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
  /** Where on the screen the spot is, for the comment to open beside it. */
  let at = $state.raw<[number, number]>([0, 0]);
  let page: HTMLElement | undefined = $state();
  function open(p: Pick, spot: [number, number] | null, x: number, y: number) { pick = p; mark = spot; at = [x, y]; }
  /** A bare Alt would move the focus to the browser's menu, away from the words. */
  const alt = (e: KeyboardEvent) => { if (e.key === 'Alt' && app.desk) e.preventDefault(); };
  async function send(text: string, dictated: boolean) {
    const s = app.selected;
    if (!s) throw new Error('no session is open');
    const { waits } = await app.api.addComment({ ...pick!, text, dictated, file: { chat: s, exhibit: exhibit?.id, title, path } });
    return waits ? 'Kept. It goes to the agent once you answer the plan.' : 'Sent to the chat';
  }
  function close() { pick = mark = null; app.picking = false; CSS.highlights?.delete('spot'); }
  $effect(() => close);
  $effect(() => { if (!app.picking && kind === 'page') close(); });

  function tapped(e: MouseEvent) {
    const meant = e.altKey || app.picking;
    if (!(e.target instanceof Element) || (!meant && (e.target.closest('a,button') || !getSelection()?.isCollapsed))) return;
    if (meant) { e.preventDefault(); e.stopPropagation(); }
    const found = textAt(e.clientX, e.clientY, box!);
    if (!found) return;
    open(found.pick, null, e.clientX, e.clientY);
    CSS.highlights?.set('spot', new Highlight(found.range));
    if (app.desk) return;
    // The comment box takes room from below, so the words may need to come up.
    void tick().then(() => { const low = found.range.getBoundingClientRect().bottom - box!.getBoundingClientRect().bottom + 16; if (low > 0) box!.scrollTop += low; });
  }
</script>

<svelte:window onkeydown={alt} onkeyup={alt} />
{#if kind === 'picture'}
  <Picture src={app.api.rawUrl(node, path, false, version)} alt={title} {mark} onspot={(spot, img) => { const r = img.getBoundingClientRect(); open(pictureAt(spot, img), spot, r.left + spot[0] * r.width, r.top + spot[1] * r.height); }} />
  {#if app.stage}<p class="name">{title}</p>{/if}
{:else if kind === 'page'}
  <div class="page" class:over={!!pick && !app.desk} bind:this={page}>
    <Sealed src={exhibit?.site ?? app.api.sealedUrl(node, path, version)} {title} picking={app.picking} exhibit={exhibit?.id} onpick={(p, spot) => { const r = page!.getBoundingClientRect(); open(p, spot, r.left + spot[0], r.top + spot[1]); }} />
    {#if mark}<i class="spot" style:left="{mark[0]}px" style:top="{mark[1]}px"></i>{/if}
  </div>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div id="smsgs" bind:this={box} onclick={tapped}>
    {#if named && text !== null}<h2>{title}</h2>{/if}
    {#if why}<p class="note">{why}</p>{:else if text === null}<p class="note">Loading</p>
    {:else if kind === 'markdown'}<div class="it"><Markdown {text} /></div>
    {:else}<pre>{text}</pre>{/if}
  </div>
{/if}
{#if pick}<Comment quote={pick.quote} {at} {send} bind:words onclose={close} />{/if}

<style>
  .name { flex: none; margin: 0; padding: 10px 24px 14px; font-weight: 600; }
  .page { flex: 1; min-height: 0; position: relative; overflow: hidden; }
  /* A page may scale to its frame, so the comment lies over it and the spot stays where it is. */
  .over + :global(.cm) { position: absolute; inset: auto 0 0; }
</style>
