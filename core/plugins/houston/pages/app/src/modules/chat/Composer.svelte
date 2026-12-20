<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { isPicture, withFiles } from '../../lib/attached';
  import { store } from '../../lib/format';
  import { basename } from '../../lib/paths';
  import type { ModuleContext } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';
  import VoiceButton from './VoiceButton.svelte';

  let { draftKey, onsend, ctx, node, planning, onplan }: { draftKey: string; onsend: (text: string) => void; ctx: ModuleContext; node: string; planning: boolean; onplan?: () => void } = $props();
  // svelte-ignore state_referenced_locally
  const draft = store(`houston.draft.${draftKey}`);
  const keyboard = matchMedia('(hover: hover) and (pointer: fine)').matches;
  // svelte-ignore state_referenced_locally
  const kept = store(`houston.files.${draftKey}`);
  let text = $state(draft.get() ?? '');
  let files = $state<string[]>(JSON.parse(kept.get() ?? '[]'));
  let box: HTMLTextAreaElement | undefined = $state();
  let voice: VoiceButton | undefined = $state();
  let picker: HTMLInputElement | undefined = $state();
  let menu = $state(false);
  let menuBox: HTMLElement | undefined = $state();
  let sending = $state('');
  let problem = $state('');
  let dropping = $state(false);
  let root: HTMLElement | undefined = $state();

  function keep(paths: string[]) {
    files = paths;
    kept.set(paths.length ? JSON.stringify(paths) : null);
  }

  /** Files go to the session's machine, where the agent reads them. */
  async function attach(added: File[]) {
    problem = '';
    for (const f of added) {
      sending = f.name || 'image';
      try {
        const got = await ctx.api.fileUpload(node, '~/Downloads/houston', f, f.name || `pasted-${Date.now()}.${f.type.split('/')[1] ?? 'png'}`);
        keep([...files, got.path]);
      } catch (e) {
        problem = e instanceof ApiError ? e.detail || e.code : 'The upload failed';
        break;
      }
    }
    sending = '';
    if (picker) picker.value = '';
    box?.focus();
  }

  function pasted(e: ClipboardEvent) {
    const images = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (!images.length) return;
    e.preventDefault();
    void attach(images);
  }

  /** A file dropped anywhere attaches here while this chat shows. Left alone, the browser would open it in place of the page. */
  function dragged(e: DragEvent) {
    if (!e.dataTransfer?.types.includes('Files')) return;
    e.preventDefault();
    const shows = !!root?.offsetParent;
    e.dataTransfer.dropEffect = shows ? 'copy' : 'none';
    dropping = shows && e.type === 'dragover';
    if (e.type !== 'drop' || !shows) return;
    const items = [...e.dataTransfer.items].filter((i) => i.kind === 'file');
    const dropped = items.filter((i) => !i.webkitGetAsEntry()?.isDirectory).map((i) => i.getAsFile()).filter((f) => f !== null);
    if (sending) problem = 'Wait for the upload to end, then drop it again';
    else if (dropped.length) void attach(dropped);
    else problem = 'A folder cannot be attached';
  }

  /** Android pastes no image into a text box, so this reads the clipboard itself. */
  async function pasteImage() {
    menu = false;
    problem = '';
    try {
      const found: File[] = [];
      for (const item of await navigator.clipboard.read()) {
        const type = item.types.find((t) => t.startsWith('image/'));
        if (type) found.push(new File([await item.getType(type)], `pasted-${Date.now()}.${type.split('/')[1]}`, { type }));
      }
      if (found.length) await attach(found);
      else problem = 'The clipboard holds no image';
    } catch (e) {
      problem = e instanceof DOMException && e.name === 'NotAllowedError' ? 'The browser did not allow reading the clipboard' : 'The clipboard could not be read';
    }
  }

  function grow() {
    if (!box) return;
    box.style.height = 'auto';
    box.style.height = `${Math.min(box.scrollHeight, 132)}px`;
  }

  function submit() {
    const t = text.trim();
    if (sending || (!t && !files.length)) return;
    onsend(withFiles(t, files));
    keep([]);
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
{#if files.length}
  <div class="files">
    {#each files as path (path)}
      <div class="one">
        {#if isPicture(path)}<img src={ctx.api.rawUrl(node, path)} alt={basename(path)} />{:else}<span>{basename(path)}</span>{/if}
        <button onclick={() => keep(files.filter((p) => p !== path))} aria-label="Remove {basename(path)}"><Icon name="x" /></button>
      </div>
    {/each}
  </div>
{/if}
<svelte:window onpointerdown={(e) => { if (menu && !menuBox?.contains(e.target as Node)) menu = false; }}
  ondragover={dragged} ondrop={dragged} ondragleave={(e) => { if (!e.relatedTarget) dropping = false; }} />
{#if dropping}<div class="drop">Drop to attach</div>{/if}
<div class="composer" bind:this={root}>
  <div class="add" bind:this={menuBox}>
    {#if menu}
      <div class="menu" role="menu">
        <button role="menuitem" onclick={pasteImage}>Paste image</button>
        <button role="menuitem" onclick={() => { menu = false; picker?.click(); }}>Attach file</button>
        <button role="menuitemcheckbox" aria-checked={planning} disabled={!onplan} onclick={() => { menu = false; onplan?.(); }}>{planning ? 'Leave plan mode' : 'Plan mode'}</button>
      </div>
    {/if}
    <button class="ghost clip" onclick={() => { if (keyboard) picker?.click(); else menu = !menu; }} disabled={!!sending} aria-label={keyboard ? 'Attach a file' : 'Add'} aria-expanded={keyboard ? undefined : menu}><Icon name={keyboard ? 'clip' : 'plus'} /></button>
  </div>
  <input bind:this={picker} type="file" multiple hidden onchange={(e) => attach([...(e.currentTarget.files ?? [])])} />
  <div class="box">
    <textarea
      bind:this={box}
      bind:value={text}
      rows="1"
      placeholder="Message"
      aria-label="Message"
      enterkeyhint={keyboard ? 'send' : 'enter'}
      oninput={() => { draft.set(text); grow(); }}
      onkeydown={key}
      onpaste={pasted}
    ></textarea>
    {#if text}<button class="ghost clear" onclick={clear} aria-label="Clear the message" title="Clear the message"><Icon name="x" /></button>{/if}
  </div>
  <VoiceButton bind:this={voice} value={text} onchange={(t) => { text = t; draft.set(t); void tick().then(grow); }} />
  <button class="pri send" onclick={submit} disabled={!!sending || (!text.trim() && !files.length)} aria-label="Send"><Icon name="send" /></button>
</div>

<style>
  .composer { flex: none; border-top: 1px solid var(--bd); padding: 8px 10px calc(8px + env(safe-area-inset-bottom)); background: var(--s1); display: flex; gap: 8px; align-items: flex-end; }
  .drop { position: fixed; inset: 10px; z-index: 50; pointer-events: none; display: grid; place-items: center; font-size: 18px; background: #000a; border: 2px dashed var(--bd2); border-radius: 14px; }
  .box { flex: 1; min-width: 0; position: relative; display: flex; }
  .clear { position: absolute; right: 2px; bottom: 0; width: 40px; min-height: 44px; padding: 0; display: grid; place-items: center; color: var(--tx2); }
  textarea { flex: 1; min-width: 0; border-radius: 20px; padding: 10px 42px 10px 14px; overflow-y: auto; line-height: 1.35; min-height: 44px; }
  .note { margin: 0; padding: 4px 12px; font-size: 12.5px; color: var(--tx2); background: var(--s1); border-top: 1px solid var(--bd); }
  .note.err { color: var(--dng); }
  .files { flex: none; display: flex; gap: 10px; overflow-x: auto; padding: 8px 12px 0; background: var(--s1); border-top: 1px solid var(--bd); }
  .files + .composer { border-top: 0; }
  .one { position: relative; flex: none; height: 64px; min-width: 64px; max-width: 180px; display: flex; align-items: center; border: 1px solid var(--bd2); border-radius: 10px; overflow: hidden; }
  .one img { height: 100%; width: auto; min-width: 64px; object-fit: cover; }
  .one span { padding: 0 34px 0 10px; font-size: 12.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .one button { position: absolute; top: 2px; right: 2px; width: 28px; min-height: 28px; padding: 0; border: 0; border-radius: 50%; background: #000a; color: #fff; display: grid; place-items: center; }
  .add { position: relative; flex: none; }
  .menu { position: absolute; left: 0; bottom: calc(100% + 10px); z-index: 4; min-width: 190px; display: flex; flex-direction: column; background: var(--s2); border: 1px solid var(--bd2); border-radius: 12px; padding: 4px; box-shadow: 0 4px 18px #0008; }
  .menu button { text-align: left; background: none; border: 0; }
  .clip { width: 44px; padding: 0; flex: none; display: grid; place-items: center; }
  .send { width: 44px; padding: 0; border-radius: 50%; flex: none; display: grid; place-items: center; }
</style>
