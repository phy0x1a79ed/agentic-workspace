<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { store } from '../../lib/format';
  import Icon from '../../shell/Icon.svelte';
  import VoiceButton from './VoiceButton.svelte';

  let { draftKey, onsend }: { draftKey: string; onsend: (text: string) => void } = $props();
  // svelte-ignore state_referenced_locally
  const draft = store(`houston.draft.${draftKey}`);
  const keyboard = matchMedia('(hover: hover) and (pointer: fine)').matches;
  let text = $state(draft.get() ?? '');
  let box: HTMLTextAreaElement | undefined = $state();

  function grow() {
    if (!box) return;
    box.style.height = 'auto';
    box.style.height = `${Math.min(box.scrollHeight, 132)}px`;
  }

  function submit() {
    const t = text.trim();
    if (!t) return;
    onsend(t);
    text = '';
    draft.set(null);
    void tick().then(grow);
  }

  function key(e: KeyboardEvent) {
    if (keyboard && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      submit();
    }
  }

  onMount(grow);
</script>

<div class="composer">
  <textarea
    bind:this={box}
    bind:value={text}
    rows="1"
    placeholder="Message this session"
    aria-label="Message"
    enterkeyhint={keyboard ? 'send' : 'enter'}
    oninput={() => { draft.set(text); grow(); }}
    onkeydown={key}
  ></textarea>
  <VoiceButton value={text} onchange={(t) => { text = t; draft.set(t); void tick().then(grow); }} />
  <button class="pri send" onclick={submit} disabled={!text.trim()} aria-label="Send"><Icon name="send" /></button>
</div>

<style>
  .composer { flex: none; border-top: 1px solid var(--bd); padding: 8px 10px calc(8px + env(safe-area-inset-bottom)); background: var(--s1); display: flex; gap: 8px; align-items: flex-end; }
  textarea { flex: 1; border-radius: 20px; padding: 10px 14px; overflow-y: auto; line-height: 1.35; min-height: 44px; }
  .send { width: 44px; padding: 0; border-radius: 50%; flex: none; display: grid; place-items: center; }
</style>
