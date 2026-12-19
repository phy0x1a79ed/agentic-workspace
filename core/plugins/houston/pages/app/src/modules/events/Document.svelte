<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { when } from '../../lib/format';
  import { markdown } from '../../lib/markdown';
  import { basename } from '../../lib/paths';
  import type { EventAnswer, EventEntry, ModuleContext } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';

  let { entry, ctx, scoped, others, onback, onanswered }: {
    entry: EventEntry; ctx: ModuleContext; scoped: boolean; others: number; onback: () => void; onanswered: (now: EventEntry | null) => void;
  } = $props();

  let whole = $state.raw<EventEntry | null>(null);
  let reply = $state('');
  let busy = $state(false);
  let problem = $state('');
  let wide = $state(false);

  const open = $derived(entry.state === 'open');
  // The list cuts long text, so the document is read whole, and again when it changes.
  const want = $derived(entry.cut ? `${entry.id}/${entry.version}` : '');
  const shown = $derived(entry.cut && whole?.id === entry.id ? whole : entry);
  // Approve counts for the text on the screen, and a cut text is not the document.
  const complete = $derived(!entry.cut || (whole?.id === entry.id && whole.version === entry.version));

  $effect(() => {
    if (!want) return;
    let live = true;
    ctx.api.event(untrack(() => entry.id)).then((e) => { if (live) whole = e; }).catch(() => { if (live) problem = 'Could not load the whole text.'; });
    return () => { live = false; };
  });

  async function act(call: () => Promise<EventEntry>) {
    busy = true;
    problem = '';
    try {
      const now = await call();
      reply = '';
      onanswered(now);
    } catch (e) {
      const code = e instanceof ApiError ? e.code : '';
      if (code === 'changed' || code === 'closed') onanswered(await ctx.api.event(entry.id).catch(() => null));
      problem = code === 'changed' ? 'The text changed since you opened it. This is the new one.' : e instanceof ApiError ? e.detail || e.code : 'Not sent.';
    } finally {
      busy = false;
    }
  }

  const answer = (a: EventAnswer) => act(() => ctx.api.answerEvent(entry.id, a));
  const column = () => (scoped ? 'wide-r' : 'wide-l');
  const widen = (on: boolean) => { wide = on; document.getElementById('app')?.classList.toggle(column(), on); };
  onDestroy(() => widen(false));
</script>

<div class="doc">
  <div class="top">
    <button class="ghost bk" onclick={onback} aria-label="Back to all events"><Icon name="back" />{#if others}<span>{others} waiting</span>{/if}</button>
    <b>{shown.title}</b>
    <button class="ghost wd" aria-pressed={wide} onclick={() => widen(!wide)} aria-label={wide ? 'Narrow the panel' : 'Widen the panel'}><Icon name="wide" /></button>
  </div>
  <div class="scroll">
    <p class="mut sm">
      {scoped ? '' : `${entry.name || entry.session} · `}{when(open ? entry.at : entry.closed_at)}
      {#if !scoped}<button class="link" onclick={() => ctx.space.set('selected', { node: entry.node, id: entry.session })}>Open the session</button>{/if}
      {#if entry.path}<button class="link" title={entry.path} disabled={!scoped} onclick={() => ctx.space.post('open_file', { node: entry.node, path: entry.path! })}>{basename(entry.path)}</button>{/if}
    </p>
    <div class="md" use:markdown={shown.text}></div>
  </div>
  {#if problem}<p class="err" role="alert">{problem}</p>{/if}
  {#if open && entry.kind === 'plan' && entry.waiting}
    <div class="foot"><span class="mut sm">To change it, message the session.</span>
      <button class="pri" disabled={busy || !complete} onclick={() => answer({ approve: true, version: shown.version })}>Approve</button></div>
  {:else if open && entry.kind === 'review'}
    <textarea rows="2" bind:value={reply} placeholder="What should change" aria-label="Feedback"></textarea>
    <div class="foot">
      <button disabled={busy || !reply.trim()} onclick={() => answer({ approve: false, text: reply })}>Send feedback</button>
      <button class="pri" disabled={busy || !complete || !!reply.trim()} onclick={() => answer({ approve: true, version: shown.version })}>Approve</button>
    </div>
  {:else if open && entry.kind === 'report'}
    <textarea rows="2" bind:value={reply} placeholder="Reply to the agent, if you want" aria-label="Reply"></textarea>
    <div class="foot">
      <button class="pri" disabled={busy} onclick={() => (reply.trim() ? answer({ text: reply }) : act(() => ctx.api.dismissEvent(entry.id)))}>{reply.trim() ? 'Send and done' : 'Done'}</button>
    </div>
  {/if}
</div>

<style>
  .doc { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .top { display: flex; align-items: center; gap: 8px; padding: 4px 8px; border-bottom: 1px solid var(--bd); flex: none; }
  .top b { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 14.5px; }
  .bk { display: inline-flex; align-items: center; gap: 6px; padding: 0 8px; flex: none; font-size: 13px; }
  .wd { display: none; width: 40px; padding: 0; place-items: center; flex: none; }
  @media (min-width: 1100px) { .wd { display: grid; } }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 6px 16px 20px; }
  .scroll .md { line-height: 1.6; }
  .scroll p.mut { margin: 0 0 6px; }
  .link { background: none; border: 0; min-height: 32px; padding: 0 6px; color: var(--ac); }
  textarea { margin: 8px 12px 0; width: auto; flex: none; }
  .foot { display: flex; align-items: center; justify-content: flex-end; gap: 10px; padding: 8px 12px calc(8px + env(safe-area-inset-bottom)); flex: none; }
  .foot span { flex: 1; }
  .err { color: var(--dng); margin: 0; padding: 6px 14px; font-size: 13px; }
</style>
