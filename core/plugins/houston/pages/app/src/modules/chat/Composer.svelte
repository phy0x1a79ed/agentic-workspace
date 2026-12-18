<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { store } from '../../lib/format';
  import type { ModuleContext } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';
  import VoiceButton from './VoiceButton.svelte';

  let { draftKey, onsend, ctx, node }: { draftKey: string; onsend: (text: string) => void; ctx: ModuleContext; node: string } = $props();
  // svelte-ignore state_referenced_locally
  const draft = store(`houston.draft.${draftKey}`);
  const keyboard = matchMedia('(hover: hover) and (pointer: fine)').matches;
  let text = $state(draft.get() ?? '');
  let box: HTMLTextAreaElement | undefined = $state();
  let voice: VoiceButton | undefined = $state();
  let picker: HTMLInputElement | undefined = $state();
  let sending = $state('');
  let problem = $state('');

  /** Files go to the session's machine, and their paths join the message so the agent can read them. */
  async function attach(files: File[]) {
    problem = '';
    for (const f of files) {
      sending = f.name || 'image';
      try {
        const got = await ctx.api.fileUpload(node, '~/Downloads/houston', f, f.name || `pasted-${Date.now()}.${f.type.split('/')[1] ?? 'png'}`);
        text = text ? `${text.replace(/\s+$/, '')} ${got.path} ` : `${got.path} `;
        draft.set(text);
      } catch (e) {
        problem = e instanceof ApiError ? e.detail || e.code : 'The upload failed';
        break;
      }
    }
    sending = '';
    if (picker) picker.value = '';
    box?.focus();
    void tick().then(grow);
  }

  function pasted(e: ClipboardEvent) {
    const images = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (!images.length) return;
    e.preventDefault();
    void attach(images);
  }

  function grow() {
    if (!box) return;
    box.style.height = 'auto';
    box.style.height = `${Math.min(box.scrollHeight, 132)}px`;
  }

  function submit() {
    const t = text.trim();
    if (!t) return;
    onsend(t);
    clear();
  }

  /** Empty the box and drop a running dictation, whose next words would fill it again. */
  function clear() {
    voice?.cancel();
    text = '';
    draft.set(null);
    if (keyboard) box?.focus();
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

{#if sending || problem}<p class="note" class:err={!!problem} role="status">{problem || `Uploading ${sending}`}</p>{/if}
<div class="composer">
  <button class="ghost clip" onclick={() => picker?.click()} disabled={!!sending} aria-label="Attach a file"><Icon name="clip" /></button>
  <input bind:this={picker} type="file" multiple hidden onchange={(e) => attach([...(e.currentTarget.files ?? [])])} />
  <div class="box">
    <textarea
      bind:this={box}
      bind:value={text}
      rows="1"
      placeholder="Message this session"
      aria-label="Message"
      enterkeyhint={keyboard ? 'send' : 'enter'}
      oninput={() => { draft.set(text); grow(); }}
      onkeydown={key}
      onpaste={pasted}
    ></textarea>
    {#if text}<button class="ghost clear" onclick={clear} aria-label="Clear the message" title="Clear the message"><Icon name="x" /></button>{/if}
  </div>
  <VoiceButton bind:this={voice} value={text} onchange={(t) => { text = t; draft.set(t); void tick().then(grow); }} />
  <button class="pri send" onclick={submit} disabled={!text.trim()} aria-label="Send"><Icon name="send" /></button>
</div>

<style>
  .composer { flex: none; border-top: 1px solid var(--bd); padding: 8px 10px calc(8px + env(safe-area-inset-bottom)); background: var(--s1); display: flex; gap: 8px; align-items: flex-end; }
  .box { flex: 1; min-width: 0; position: relative; display: flex; }
  .clear { position: absolute; right: 2px; bottom: 0; width: 40px; min-height: 44px; padding: 0; display: grid; place-items: center; color: var(--tx2); }
  textarea { flex: 1; min-width: 0; border-radius: 20px; padding: 10px 42px 10px 14px; overflow-y: auto; line-height: 1.35; min-height: 44px; }
  .note { margin: 0; padding: 4px 12px; font-size: 12.5px; color: var(--tx2); background: var(--s1); border-top: 1px solid var(--bd); }
  .note.err { color: var(--dng); }
  .clip { width: 44px; padding: 0; flex: none; display: grid; place-items: center; }
  .send { width: 44px; padding: 0; border-radius: 50%; flex: none; display: grid; place-items: center; }
</style>
