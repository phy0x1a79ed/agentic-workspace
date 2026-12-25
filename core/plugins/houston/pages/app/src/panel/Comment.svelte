<script lang="ts">
  import { onMount } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Pick } from '../lib/types';
  import Icon from '../ui/Icon.svelte';

  /** The words for the agent about one spot of an exhibit: a pop-up beside the spot on a wide screen, a bar at the bottom on a phone. */
  let { pick, at, title, path, exhibit, words = $bindable(''), onclose }: { pick: Pick; at: [number, number]; title: string; path: string; exhibit?: string; words?: string; onclose: () => void } = $props();
  let busy = $state(false);
  let field: HTMLTextAreaElement, box: HTMLElement;
  let [wide, high] = $state([0, 0]);
  const EDGE = 12, OFF = 22;
  const left = $derived(Math.max(EDGE, Math.min(innerWidth - wide - EDGE, at[0] - 24)));
  const top = $derived(at[1] + OFF + high + EDGE <= innerHeight ? at[1] + OFF : Math.max(EDGE, at[1] - OFF - high));
  // The top layer keeps the pop-up over the floating chat.
  onMount(() => { if (app.desk) box.showPopover(); });
  $effect(() => { void pick; field.focus(); });

  async function send() {
    const s = app.selected;
    if (busy || !words.trim()) return;
    if (!s) return app.toast('Not sent: no session is open');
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

<div class="cm" class:pop={app.desk} popover={app.desk ? 'manual' : undefined} role="dialog" aria-label="Comment" bind:this={box} bind:offsetWidth={wide} bind:offsetHeight={high} style:left={app.desk ? `${left}px` : undefined} style:top={app.desk ? `${top}px` : undefined}>
  <div class="qt"><q>{pick.quote}</q><button aria-label="Close the comment" onclick={onclose}><Icon name="x" /></button></div>
  <div class="own"><textarea rows="1" bind:this={field} bind:value={words} placeholder="Comment" aria-label="Comment" onkeydown={key}></textarea>{#if words.trim()}<button class="go" disabled={busy} onclick={send}>Send</button>{/if}</div>
</div>

<style>
  .cm { flex: none; background: var(--s2); padding: 6px 12px calc(12px + env(safe-area-inset-bottom, 0px)); }
  .pop { position: fixed; inset: auto; margin: 0; width: 340px; padding: 4px 10px 10px; border: 0; border-radius: 18px; color: var(--tx); box-shadow: 0 8px 34px #000b, inset 0 0 0 1px #fff2; overflow: visible; }
  .qt { display: flex; align-items: center; gap: 8px; color: var(--tx2); font-size: 14px; }
  .qt q { flex: 1; quotes: none; border-left: 3px solid var(--ac); padding-left: 10px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .qt button { width: 44px; height: 44px; display: grid; place-items: center; flex: none; }
</style>
