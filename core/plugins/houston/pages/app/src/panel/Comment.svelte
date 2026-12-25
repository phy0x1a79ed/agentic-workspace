<script lang="ts">
  import { onMount } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { NewComment } from '../lib/types';
  import { Recording } from '../lib/voice';
  import Icon from '../ui/Icon.svelte';

  /** The words for the agent about one spot, typed or dictated: a pop-up beside the spot on a wide screen, a bar at the bottom on a phone. It takes the focus when it has a spot. `about` gives what the comment is on, and `onpicture` takes a picture that the person picks for it. */
  let { quote, at, about, words = $bindable(''), onpicture, onclose }: { quote: string; at?: [number, number]; about: () => Omit<NewComment, 'text' | 'dictated'>; words?: string; onpicture?: (f: File) => void; onclose: (sent: boolean) => void } = $props();
  let busy = $state(false);
  let field: HTMLTextAreaElement, box: HTMLElement;
  let [wide, high] = $state([0, 0]);
  const EDGE = 12, OFF = 22;
  const [x, y] = $derived(at ?? [0, innerHeight]);
  const left = $derived(Math.max(EDGE, Math.min(innerWidth - wide - EDGE, x - 24)));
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
      const { to, waits } = await app.api.addComment({ ...about(), text: words, dictated });
      app.toast(waits ? 'Kept. It goes to the agent once you answer the plan.' : 'chat' in to ? 'Sent to the chat' : 'Sent to Houston support');
      words = '';
      onclose(true);
    } catch (e) { app.toast(`Not sent: ${problem(e)}`); }
    busy = false;
  }
  function key(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') { e.preventDefault(); onclose(false); }
    if (e.key === 'Enter' && !e.shiftKey && app.desk) { e.preventDefault(); void go(); }
  }
</script>

<div class="cm" class:pop={app.desk} popover={app.desk ? 'manual' : undefined} role="dialog" aria-label="Comment" bind:this={box} bind:offsetWidth={wide} bind:offsetHeight={high} style:left={app.desk ? `${left}px` : undefined} style:top={app.desk ? `${top}px` : undefined}>
  <div class="qt"><q>{quote}</q><button aria-label="Close the comment" onclick={() => onclose(false)}><Icon name="x" /></button></div>
  <div class="own">{#if onpicture}<label class="ic" aria-label="Add a screenshot"><Icon name="image" /><input type="file" accept="image/*" hidden onchange={(e) => { const f = e.currentTarget.files?.[0]; if (f) onpicture(f); }} /></label>{/if}<textarea rows="1" bind:this={field} bind:value={words} readonly={hearing} placeholder={hearing ? 'Listening' : 'Comment'} aria-label="Comment" onkeydown={key}></textarea><button class="ic" class:rec={hearing} aria-pressed={hearing} aria-label={hearing ? 'Stop recording' : 'Dictate'} onclick={mic}><Icon name={hearing ? 'stop' : 'mic'} /></button>{#if words.trim() && !hearing}<button class="go" disabled={busy} onclick={go}>Send</button>{/if}</div>
</div>

<style>
  .cm { flex: none; background: var(--s2); padding: 6px 12px calc(12px + env(safe-area-inset-bottom, 0px)); }
  .pop { position: fixed; inset: auto; margin: 0; width: 340px; padding: 4px 10px 10px; border: 0; border-radius: 18px; color: var(--tx); box-shadow: 0 8px 34px #000b, inset 0 0 0 1px #fff2; overflow: visible; }
  .qt { display: flex; align-items: center; gap: 8px; color: var(--tx2); font-size: 14px; }
  .qt q { flex: 1; quotes: none; border-left: 3px solid var(--ac); padding-left: 10px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .qt button { width: 44px; height: 44px; display: grid; place-items: center; flex: none; }
  .rec { color: var(--dng); }
</style>
