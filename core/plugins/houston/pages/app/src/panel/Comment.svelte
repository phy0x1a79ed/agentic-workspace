<script lang="ts">
  import { onMount } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { Recording } from '../lib/voice';
  import Icon from '../ui/Icon.svelte';

  /** The words for the agent about one spot, typed or dictated: a pop-up beside the spot on a wide screen, a bar at the bottom on a phone. It takes the focus when it has a spot. `send` gives what to tell the person. */
  let { quote, at, send, words = $bindable(''), onclose }: { quote: string; at?: [number, number]; send: (words: string, dictated: boolean) => Promise<string>; words?: string; onclose: () => void } = $props();
  let busy = $state(false);
  let field: HTMLTextAreaElement, box: HTMLElement;
  let [wide, high] = $state([0, 0]);
  const EDGE = 12, OFF = 22;
  const left = $derived(Math.max(EDGE, Math.min(innerWidth - wide - EDGE, (at?.[0] ?? 0) - 24)));
  const y = $derived(at?.[1] ?? innerHeight);
  const top = $derived(y + OFF + high + EDGE <= innerHeight ? y + OFF : Math.max(EDGE, y - OFF - high));
  // The top layer keeps the pop-up over the floating chat.
  onMount(() => { if (app.desk) box.showPopover(); return () => { gone = true; rec?.cancel(); }; });
  $effect(() => { if (at) field.focus(); });

  let rec: Recording | null = null;
  let gone = false;
  let hearing = $state(false);
  let dictated = false;
  async function mic() {
    if (hearing) { rec?.stop(); return; }
    const base = words.trimEnd();
    const put = (t: string) => { words = base && t ? `${base} ${t}` : base || t; };
    const over = () => { rec = null; hearing = false; };
    hearing = true;
    try {
      const started = await Recording.start({ partial: put, final: (t) => { put(t); dictated ||= !!t; over(); }, fail: (m) => { app.toast(m); dictated ||= words.trimEnd() !== base; over(); }, level: () => {} });
      if (gone) started.cancel();
      else if (hearing) rec = started;
    } catch (e) { over(); app.toast(problem(e, 'The microphone is not available.')); }
  }

  async function go() {
    if (busy || hearing || !words.trim()) return;
    busy = true;
    try {
      app.toast(await send(words, dictated));
      words = '';
      onclose();
    } catch (e) { app.toast(`Not sent: ${problem(e)}`); }
    busy = false;
  }
  function key(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') { e.preventDefault(); onclose(); }
    if (e.key === 'Enter' && !e.shiftKey && app.desk) { e.preventDefault(); void go(); }
  }
</script>

<div class="cm" class:pop={app.desk} popover={app.desk ? 'manual' : undefined} role="dialog" aria-label="Comment" bind:this={box} bind:offsetWidth={wide} bind:offsetHeight={high} style:left={app.desk ? `${left}px` : undefined} style:top={app.desk ? `${top}px` : undefined}>
  <div class="qt"><q>{quote}</q><button aria-label="Close the comment" onclick={onclose}><Icon name="x" /></button></div>
  <div class="own"><textarea rows="1" bind:this={field} bind:value={words} readonly={hearing} placeholder={hearing ? 'Listening' : 'Comment'} aria-label="Comment" onkeydown={key}></textarea><button class="ic" class:rec={hearing} aria-pressed={hearing} aria-label={hearing ? 'Stop recording' : 'Dictate'} onclick={mic}><Icon name={hearing ? 'stop' : 'mic'} /></button>{#if words.trim() && !hearing}<button class="go" disabled={busy} onclick={go}>Send</button>{/if}</div>
</div>

<style>
  .cm { flex: none; background: var(--s2); padding: 6px 12px calc(12px + env(safe-area-inset-bottom, 0px)); }
  .pop { position: fixed; inset: auto; margin: 0; width: 340px; padding: 4px 10px 10px; border: 0; border-radius: 18px; color: var(--tx); box-shadow: 0 8px 34px #000b, inset 0 0 0 1px #fff2; overflow: visible; }
  .qt { display: flex; align-items: center; gap: 8px; color: var(--tx2); font-size: 14px; }
  .qt q { flex: 1; quotes: none; border-left: 3px solid var(--ac); padding-left: 10px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .qt button { width: 44px; height: 44px; display: grid; place-items: center; flex: none; }
  .rec { color: var(--dng); }
</style>
