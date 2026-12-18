<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { ago, when } from '../../lib/format';
  import { basename } from '../../lib/paths';
  import { markdown } from '../../lib/markdown';
  import type { EventAnswer, EventEntry, ModuleContext } from '../../lib/types';

  let { entry, ctx, scoped, expanded, ontoggle, onchanged }: {
    entry: EventEntry; ctx: ModuleContext; scoped: boolean; expanded: boolean; ontoggle: () => void; onchanged: () => void;
  } = $props();

  const labels = { question: 'Question', product: 'Product', plan: 'Plan', approval: 'Approval' } as const;
  const isOpen = $derived(entry.state === 'open');

  let whole = $state<EventEntry | null>(null);
  let reply = $state('');
  let rejecting = $state(false);
  let busy = $state(false);
  let error = $state('');

  const shown = $derived(whole?.id === entry.id ? whole : entry);

  // The list cuts long text: read the whole entry once it opens.
  $effect(() => {
    if (expanded && entry.cut && whole?.id !== entry.id) {
      ctx.api.event(entry.id).then((e) => { whole = e; }).catch(() => {});
    }
  });

  async function act(call: () => Promise<unknown>) {
    busy = true;
    error = '';
    try {
      await call();
      reply = '';
      rejecting = false;
      onchanged();
    } catch (e) {
      if (e instanceof ApiError && e.code === 'closed') onchanged();
      error = e instanceof ApiError ? (e.status === 423 ? 'Not unlocked.' : e.detail || e.code) : 'Not sent.';
    } finally {
      busy = false;
    }
  }

  const answer = (a: EventAnswer) => act(() => ctx.api.answerEvent(entry.id, a));
  const dismiss = () => act(() => ctx.api.dismissEvent(entry.id));
  const goTo = (e: Event) => { e.stopPropagation(); ctx.space.set('selected', { node: entry.node, id: entry.session }); };

  // alcor's page tells its parent when the tap is done.
  onMount(() => {
    const heard = (e: MessageEvent) => {
      if (!entry.frame || !isOpen || e.origin !== new URL(entry.frame, location.href).origin) return;
      const d = e.data as { type?: string; request_id?: string } | null;
      if (d?.type === 'awm-approval' && d.request_id === entry.id) {
        void ctx.api.refreshEvents().catch(() => {});
        onchanged();
      }
    };
    window.addEventListener('message', heard);
    return () => window.removeEventListener('message', heard);
  });
</script>

<div class="e {entry.kind}" class:cl={!isOpen}>
  <button class="row" aria-expanded={expanded} onclick={ontoggle}>
    <span class="kd">{labels[entry.kind]}</span>
    {#if !scoped}
      <span class="ss" role="link" tabindex="0" onclick={goTo} onkeydown={(e) => e.key === 'Enter' && goTo(e)}>{entry.name || entry.session || entry.node}</span>
    {:else}
      <span class="ss mut">{entry.node}</span>
    {/if}
    <span class="ag">{ago(isOpen ? entry.at : entry.closed_at)}</span>
    <span class="tt">{entry.title}{#if !isOpen && entry.answer} <span class="mut">· {entry.answer}</span>{/if}</span>
  </button>

  {#if expanded}
    <div class="body">
      <div class="ctxt">
        {entry.state === 'open' ? 'Asked' : entry.state[0].toUpperCase() + entry.state.slice(1)} {when(isOpen ? entry.at : entry.closed_at)} on {entry.node}.
        {#if !scoped && entry.session}<button class="link" onclick={goTo}>Open the session</button>{/if}
      </div>

      {#if shown.text && entry.kind !== 'approval'}
        <div class="md text" class:plan={entry.kind === 'plan'} use:markdown={shown.text}></div>
      {:else if shown.text}
        <p class="reason">{shown.text}</p>
      {/if}
      {#if entry.path}<p class="mut sm path">File: <code title={entry.path}>{basename(entry.path)}</code></p>{/if}

      {#if isOpen}
        {#if entry.kind === 'question'}
          {#if entry.options.length}
            <div class="opts">
              {#each entry.options as o (o)}
                <button disabled={busy} onclick={() => answer({ option: o })}>{o}</button>
              {/each}
            </div>
          {/if}
          <textarea rows="2" bind:value={reply} placeholder="Or write your own answer" aria-label="Your answer"></textarea>
          <div class="acts">
            <button class="ghost" disabled={busy} onclick={dismiss}>Dismiss</button>
            <button class="pri" disabled={busy || !reply.trim()} onclick={() => answer({ text: reply })}>Send answer</button>
          </div>
        {:else if entry.kind === 'product'}
          <textarea rows="2" bind:value={reply} placeholder="Reply to the agent" aria-label="Your reply"></textarea>
          <div class="acts">
            <button class="ghost" disabled={busy} onclick={dismiss}>Dismiss</button>
            <button disabled={busy || !reply.trim()} onclick={() => answer({ text: reply })}>Send reply</button>
            <button class="pri" disabled={busy} onclick={() => answer({ text: 'Looks good' })}>Looks good</button>
          </div>
        {:else if entry.kind === 'plan'}
          {#if rejecting}
            <textarea rows="3" bind:value={reply} placeholder="Why reject? The agent reads this." aria-label="Reason"></textarea>
            <div class="acts">
              <button class="ghost" disabled={busy} onclick={() => (rejecting = false)}>Back</button>
              <button class="dng" disabled={busy || !reply.trim()} onclick={() => answer({ approve: false, text: reply })}>Send rejection</button>
            </div>
          {:else}
            <p class="mut sm">The agent is stopped until you answer.</p>
            <div class="acts">
              <button class="dng" disabled={busy} onclick={() => (rejecting = true)}>Reject</button>
              <button class="pri" disabled={busy} onclick={() => answer({ approve: true })}>Approve</button>
            </div>
          {/if}
        {:else if entry.frame}
          <iframe title="Approval: {entry.title}" src={entry.frame} allow="publickey-credentials-get"></iframe>
        {/if}
        {#if error}<p class="err" role="alert">{error}</p>{/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .e { --c: #3b82f6; border-bottom: 1px solid var(--bd); }
  .e.plan { --c: #a855f7; }
  .e.product { --c: #10b981; }
  .e.approval { --c: #f59e0b; }
  .row { display: grid; grid-template-columns: auto 1fr auto; grid-template-areas: 'k s a' 't t t'; gap: 2px 10px; align-items: center; width: 100%; text-align: left; background: none; border: 0; border-radius: 0; padding: 8px 14px; min-height: 56px; }
  .row:hover { background: var(--s1); }
  .kd { grid-area: k; font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: .04em; border-radius: 6px; padding: 2px 7px; color: #fff; background: var(--c); }
  .ss { grid-area: s; color: var(--tx2); font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .ss[role=link] { cursor: pointer; text-decoration: underline; text-decoration-color: var(--bd2); text-underline-offset: 3px; }
  .ag { grid-area: a; color: var(--tx3); font-size: 12px; white-space: nowrap; }
  .tt { grid-area: t; overflow-wrap: anywhere; font-size: 14.5px; }
  .cl .tt { color: var(--tx2); }
  @container (min-width: 560px) {
    .row { grid-template-columns: 84px 150px 1fr auto; grid-template-areas: 'k s t a'; }
    .tt { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  }
  .body { padding: 2px 14px 14px; display: flex; flex-direction: column; gap: 10px; }
  .ctxt { font-size: 12.5px; color: var(--tx3); }
  .link { background: none; border: 0; min-height: 32px; padding: 0 6px; color: var(--ac); }
  .text { background: var(--s1); border: 1px solid var(--bd); border-radius: 10px; padding: 10px 12px; }
  .text.plan { max-height: 45vh; overflow-y: auto; }
  .reason, .path { margin: 0; overflow-wrap: anywhere; }
  .opts { display: flex; flex-direction: column; gap: 6px; }
  .opts button { text-align: left; padding: 8px 14px; height: auto; }
  .acts { display: flex; gap: 8px; justify-content: flex-end; flex-wrap: wrap; }
  .err { color: var(--dng); margin: 0; font-size: 13px; }
  iframe { width: 100%; height: 420px; border: 1px solid var(--bd2); border-radius: 10px; background: var(--s1); }
</style>
