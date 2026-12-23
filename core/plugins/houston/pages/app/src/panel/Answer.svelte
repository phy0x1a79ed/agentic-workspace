<script lang="ts">
  import { app, problem } from '../lib/state.svelte';
  import { ApiError } from '../lib/api';
  import type { EventAnswer, EventEntry } from '../lib/types';
  import ApprovalFrame from '../ui/ApprovalFrame.svelte';

  /** The ways to answer an open exhibit. A brief one leaves the person's own words to the exhibit's page. `complete` says that the whole text is on the screen. */
  let { entry, brief = false, complete = true }: { entry: EventEntry; brief?: boolean; complete?: boolean } = $props();
  let words = $state('');
  let busy = $state(false);
  let tapping = $state(false);

  async function act(call: () => Promise<EventEntry>) {
    busy = true;
    try {
      app.settle(await call());
      words = '';
    } catch (e) {
      const code = e instanceof ApiError ? e.code : '';
      if (code === 'changed' || code === 'closed') await app.api.event(entry.id).then((now) => app.settle(now)).catch(() => {});
      app.toast(code === 'changed' ? 'The text changed since you opened it. This is the new one.' : problem(e));
    }
    busy = false;
  }
  const answer = (a: EventAnswer) => act(() => app.api.answerEvent(entry.id, a));
  const read = () => app.push({ kind: 'entry', id: entry.id });

  async function dropPlan() {
    busy = true;
    try {
      await app.api.planMode(entry.node, entry.session, false);
      await app.loadPlan();
    } catch (e) { app.toast(problem(e)); }
    busy = false;
  }
</script>

{#if entry.kind === 'question'}
  {#if entry.options.length}<div class="opts">{#each entry.options as o (o)}<button disabled={busy} onclick={() => answer({ option: o })}>{o}</button>{/each}</div>{/if}
  {#if !brief || !entry.options.length}
    <div class="own"><textarea rows="1" bind:value={words} placeholder={entry.options.length ? 'Another answer' : 'Your answer'} aria-label="Your answer"></textarea>{#if words.trim()}<button class="go" disabled={busy} onclick={() => answer({ text: words })}>Send</button>{/if}</div>
  {/if}
  {#if !brief}<button class="quiet" disabled={busy} onclick={() => act(() => app.api.dismissEvent(entry.id))}>No answer needed</button>{/if}
{:else if entry.kind === 'plan' && entry.waiting}
  <div class="opts">
    <button class:go={!brief} disabled={busy || !complete} onclick={() => answer({ approve: true, version: entry.version })}>Approve</button>
    <button disabled={busy} onclick={dropPlan}>Drop the plan</button>
  </div>
  {#if !brief}<p class="note">To change the plan, write to the session.</p>{/if}
{:else if entry.kind === 'review'}
  {#if brief}<div class="opts"><button disabled={busy} onclick={() => answer({ approve: true, version: entry.version })}>Approve</button><button onclick={read}>Ask for a change</button></div>
  {:else}
    <div class="own"><textarea rows="1" bind:value={words} placeholder="What should change" aria-label="Feedback"></textarea>{#if words.trim()}<button class="go" disabled={busy} onclick={() => answer({ approve: false, text: words })}>Send</button>{/if}</div>
    <div class="opts"><button class="go" disabled={busy || !complete || !!words.trim()} onclick={() => answer({ approve: true, version: entry.version })}>Approve</button></div>
  {/if}
{:else if entry.kind === 'report' && !brief}
  <div class="own"><textarea rows="1" bind:value={words} placeholder="Reply, if you want" aria-label="Reply"></textarea>{#if words.trim()}<button class="go" disabled={busy} onclick={() => answer({ text: words })}>Send</button>{/if}</div>
  {#if !words.trim()}<div class="opts"><button disabled={busy} onclick={() => act(() => app.api.dismissEvent(entry.id))}>Done</button></div>{/if}
{:else if entry.kind === 'approval' && entry.frame}
  <div class="opts"><button onclick={() => (tapping = true)}>Approve or deny with the passkey</button></div>
  {#if tapping}<ApprovalFrame title={entry.title} src={entry.frame} onclose={() => { tapping = false; void app.api.refreshEvents().catch(() => {}); }} />{/if}
{/if}
