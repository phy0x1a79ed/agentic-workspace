<script lang="ts">
  import { onMount } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Pick } from '../lib/types';
  import Icon from '../ui/Icon.svelte';

  /** The words for the agent about one spot of an exhibit. */
  let { pick, title, path, exhibit, words = $bindable(''), onclose }: { pick: Pick; title: string; path: string; exhibit?: string; words?: string; onclose: () => void } = $props();
  let busy = $state(false);
  let field: HTMLTextAreaElement;
  onMount(() => field.focus());

  async function send() {
    const s = app.selected;
    if (!s || busy || !words.trim()) return;
    busy = true;
    try {
      const { waits } = await app.api.comment(s.node, s.id, { ...$state.snapshot(pick), text: words, exhibit, title, path });
      app.toast(waits ? 'Kept. It goes to the agent once you answer the plan.' : 'Sent to the chat');
      words = '';
      onclose();
    } catch (e) { app.toast(`Not sent: ${problem(e)}`); }
    busy = false;
  }
  function key(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') { e.preventDefault(); onclose(); }
    if (e.key === 'Enter' && !e.shiftKey && app.desk) { e.preventDefault(); void send(); }
  }
</script>

<div class="cm" role="dialog" aria-label="Comment">
  <div class="qt"><q>{pick.quote}</q><button aria-label="Close the comment" onclick={onclose}><Icon name="x" /></button></div>
  <div class="own"><textarea rows="1" bind:this={field} bind:value={words} placeholder="Comment" aria-label="Comment" onkeydown={key}></textarea>{#if words.trim()}<button class="go" disabled={busy} onclick={send}>Send</button>{/if}</div>
</div>

<style>
  .cm { flex: none; background: var(--s2); padding: 6px 12px calc(12px + env(safe-area-inset-bottom, 0px)); }
  .qt { display: flex; align-items: center; gap: 8px; color: var(--tx2); font-size: 14px; }
  .qt q { flex: 1; quotes: none; border-left: 3px solid var(--ac); padding-left: 10px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .qt button { width: 44px; height: 44px; display: grid; place-items: center; flex: none; }
</style>
