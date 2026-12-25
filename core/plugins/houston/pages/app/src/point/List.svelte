<script lang="ts">
  import { problem } from '../lib/api';
  import { dated } from '../lib/format';
  import { app } from '../lib/state.svelte';
  import type { CommentEntry } from '../lib/types';
  import Icon from '../ui/Icon.svelte';

  /** Every comment on Houston and where it stands. */
  let { comments, changed, onnew, onclose }: { comments: CommentEntry[]; changed: () => Promise<void>; onnew: () => void; onclose: () => void } = $props();
  const NAMES: Record<CommentEntry['stage'], string> = { sent: 'Sent', fixing: 'Being worked on', live: 'Changed', waiting: 'Needs your answer', done: 'Closed' };
  const ORDER: CommentEntry['stage'][] = ['waiting', 'live', 'fixing', 'sent', 'done'];
  const sorted = $derived([...comments].sort((a, b) => ORDER.indexOf(a.stage) - ORDER.indexOf(b.stage) || b.changed_at - a.changed_at));
  let replying = $state('');
  let words = $state('');
  let busy = $state(false);

  async function say(f: CommentEntry, answer: { good: true } | { text: string }) {
    if (busy) return;
    busy = true;
    try { await app.api.answerComment(f.id, answer); replying = words = ''; await changed(); } catch (e) { app.toast(`Not sent: ${problem(e)}`); }
    busy = false;
  }
  function openChat(f: CommentEntry) { onclose(); app.openSeat(f.to.seat); }
  function reply(f: CommentEntry) { replying = replying === f.id ? '' : f.id; words = ''; }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="ptl veil" onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}>
  <section class="sheet" role="dialog" aria-label="Comments">
    <header><b>Comments</b><button class="rd" aria-label="Close the comments" onclick={onclose}><Icon name="x" /></button></header>
    <div class="all">
      {#each sorted as f (f.id)}
        <article class={f.stage}>
          <p>{f.text}</p>
          <small><b>{f.stage === 'sent' && !f.delivered ? 'Kept, not sent yet' : NAMES[f.stage]}</b> · {dated(f.changed_at)} {f.quote ? ` · ${f.quote}` : ''}</small>
          {#if f.note}<p class="note">{f.note}</p>{/if}
          {#if f.stage !== 'done'}
            <div class="do">
              {#if f.stage === 'waiting'}<button class="yes" aria-expanded={replying === f.id} onclick={() => reply(f)}>Answer</button>{/if}
              <button class:yes={f.stage === 'live'} disabled={busy} onclick={() => say(f, { good: true })}>{f.stage === 'live' ? 'Good' : 'Close'}</button>
              {#if f.stage === 'live'}<button aria-expanded={replying === f.id} onclick={() => reply(f)}>Not fixed</button>{/if}
              <button class="to" onclick={() => openChat(f)}>Chat</button>
            </div>
          {/if}
          {#if replying === f.id}
            <!-- svelte-ignore a11y_autofocus -->
            <div class="own"><textarea rows="2" autofocus bind:value={words} placeholder={f.stage === 'live' ? 'What is still wrong?' : 'Your answer'} aria-label="Your words"></textarea><button class="go" disabled={busy || !words.trim()} onclick={() => say(f, { text: words })}>Send</button></div>
          {/if}
        </article>
      {:else}<p class="none">No comments yet</p>{/each}
    </div>
    <button class="yes" onclick={onnew}>New comment</button>
  </section>
</div>

<style>
  .veil { z-index: 112; }
  .sheet { max-width: 480px; max-height: 80%; }
  .all { overflow-y: auto; overscroll-behavior: contain; display: flex; flex-direction: column; gap: 10px; }
  article { background: var(--s3); border-radius: 16px; padding: 12px 14px; }
  article p { margin: 0; overflow-wrap: anywhere; white-space: pre-wrap; }
  article small { display: block; margin-top: 4px; font-size: 13px; color: var(--tx2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .waiting small b { color: var(--warn); }
  .live small b { color: var(--ok); }
  .done { opacity: .6; }
  article .note { margin-top: 8px; font-size: 15px; }
  .do { display: flex; gap: 8px; margin-top: 10px; }
  .do button, .yes { min-height: 44px; padding: 0 18px; border-radius: 22px; background: var(--s4); }
  .yes { background: var(--ac) !important; color: #fff; }
  .do .to { margin-left: auto; background: none; color: #9cc2ff; }
  .own { margin-top: 10px; background: var(--bg); }
</style>
