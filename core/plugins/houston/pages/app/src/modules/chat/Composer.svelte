<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { isPicture, withFiles } from '../../lib/attached';
  import { store } from '../../lib/format';
  import { basename } from '../../lib/paths';
  import type { ModuleContext, Platform } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';
  import { ChatDraft, type Delivery, type DraftIssue } from './draft';
  import { blocked, skills, suggestions, type Command } from './slash';
  import VoiceButton from './VoiceButton.svelte';

  let { id, onsend, ctx, node, platform, planning, onplan }: { id: string; onsend: (text: string, deliver: Delivery) => void; ctx: ModuleContext; node: string; platform?: Platform; planning: boolean; onplan?: () => void } = $props();
  const keyboard = matchMedia('(hover: hover) and (pointer: fine)').matches;
  // svelte-ignore state_referenced_locally
  const kept = store(`houston.files.${node}/${id}`);
  let text = $state('');
  let issue = $state<DraftIssue>('');
  // svelte-ignore state_referenced_locally
  const draft = new ChatDraft(ctx.api, node, id, (t) => { text = t; void tick().then(grow); }, (i) => issue = i);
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
  let completing = $state(false);
  let extra = $state<Command[]>();
  let list: HTMLElement | undefined = $state();
  const listId = $props.id();
  const matches = $derived(completing ? suggestions(platform, text, extra ?? []) : []);
  const reason = $derived(blocked(platform, text));
  const choices = $derived(reason ? [] : matches.filter(c => !c.disabled));
  let active = $derived(choices[0]);

  $effect(() => {
    if (!completing || platform !== 'cc' || extra) return;
    extra = [];
    void ctx.api.fileList(node, '~/.claude/skills').then(r => { extra = skills(r.entries); }).catch(() => {});
  });

  function choose(command: Command) {
    text = `/${command.name} `;
    draft.change(text);
    box?.focus();
    void tick().then(() => {
      box?.setSelectionRange(text.length, text.length);
      grow();
    });
  }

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
    if (!box || !root) return;
    // Measuring collapses the textarea. Holding the bar's height keeps the thread above from being scrolled by it.
    root.style.minHeight = `${root.offsetHeight}px`;
    box.style.height = 'auto';
    box.style.height = `${Math.min(box.scrollHeight, 132)}px`;
    root.style.minHeight = '';
  }

  function submit() {
    const t = text.trim();
    if (sending || issue === 'conflict' || reason || (!t && !files.length)) return;
    voice?.cancel();
    const message = withFiles(t, files);
    onsend(message, draft.delivery(message));
    keep([]);
    if (keyboard) box?.focus();
  }

  /** Empty the box and drop a running dictation, whose next words would fill it again. */
  /** Put messages taken back from the queue above what is typed already. */
  export function putBack(taken: string) {
    text = [taken, text].filter((t) => t.trim()).join('\n\n');
    draft.change(text);
    void draft.flush();
    if (keyboard) box?.focus();
    void tick().then(grow);
  }

  function clear() {
    voice?.cancel();
    text = '';
    draft.change('');
    void draft.flush();
    if (keyboard) box?.focus();
    void tick().then(grow);
  }

  function key(e: KeyboardEvent) {
    if (e.isComposing || e.shiftKey) return;
    if (matches.length && e.key === 'Escape') {
      e.preventDefault();
      completing = false;
    } else if (active && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      const step = e.key === 'ArrowDown' ? 1 : -1;
      active = choices[(choices.indexOf(active) + step + choices.length) % choices.length];
      void tick().then(() => list?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' }));
    } else if (active && (e.key === 'Tab' || e.key === 'Enter')) {
      e.preventDefault();
      choose(active);
    } else if (keyboard && e.key === 'Enter') {
      e.preventDefault();
      if (!matches.length) submit();
    }
  }

  onMount(() => {
    grow();
    void draft.flush();
    return () => { void draft.flush(); };
  });
</script>

<svelte:document onvisibilitychange={() => void draft.flush(!document.hidden)} />
{#if issue === 'conflict'}
  <div class="note" role="alert">This draft changed elsewhere.
    <button onclick={() => draft.resolve(false)}>Keep mine</button>
    <button onclick={() => draft.resolve(true)}>Load saved</button>
  </div>
{:else if issue === 'offline'}
  <div class="note" role="status">Draft not synced. <button onclick={() => void draft.flush(true)}>Retry</button></div>
{/if}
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
<svelte:window onpagehide={() => void draft.flush()} ononline={() => void draft.flush(true)} onpointerdown={(e) => {
    const target = e.target as Node;
    if (!menuBox?.contains(target)) menu = false;
    if (target !== box && !list?.contains(target)) completing = false;
  }}
  ondragover={dragged} ondrop={dragged} ondragleave={(e) => { if (!e.relatedTarget) dropping = false; }} />
{#if dropping}<div class="drop">Drop to attach</div>{/if}
<div class="composer" bind:this={root}>
  {#if matches.length}
    <div class="commands" bind:this={list} id={listId} role="listbox" aria-label="Slash commands">
      {#each matches as command (command.name)}
        <button id="{listId}-{command.name}" role="option" aria-selected={active === command} tabindex="-1"
          disabled={command.disabled} onmousedown={(e) => e.preventDefault()} onclick={() => choose(command)}>
          <code>/{command.name}</code><span>{command.hint}</span>
        </button>
      {/each}
    </div>
  {/if}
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
      aria-autocomplete="list"
      aria-controls={matches.length ? listId : undefined}
      aria-activedescendant={active ? `${listId}-${active.name}` : undefined}
      enterkeyhint={keyboard ? 'send' : 'enter'}
      onfocus={() => { completing = text.startsWith('/'); }}
      oninput={(e) => { completing = e.currentTarget.value.startsWith('/'); draft.change(e.currentTarget.value); grow(); }}
      onkeydown={key}
      onpaste={pasted}
    ></textarea>
    {#if text}<button class="ghost clear" onclick={clear} aria-label="Clear the message" title="Clear the message"><Icon name="x" /></button>{/if}
  </div>
  <VoiceButton bind:this={voice} value={text} onchange={(t) => { text = t; draft.change(t); void tick().then(grow); }} />
  <button class="pri send" onclick={submit} disabled={!!sending || issue === 'conflict' || !!reason || (!text.trim() && !files.length)} title={reason} aria-label="Send"><Icon name="send" /></button>
</div>

<style>
  .composer { position: relative; flex: none; border-top: 1px solid var(--bd); padding: 8px 10px calc(8px + env(safe-area-inset-bottom)); background: var(--s1); display: flex; gap: 8px; align-items: flex-end; }
  .commands { position: absolute; z-index: 4; left: 10px; bottom: 100%; width: min(460px, 100% - 20px); max-height: min(300px, 42dvh); overflow-y: auto; overscroll-behavior: contain; background: var(--s2); border: 1px solid var(--bd2); border-radius: 12px; padding: 4px; box-shadow: 0 4px 18px #0008; }
  .commands button { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; padding: 6px 10px; border: none; }
  .commands button[aria-selected=true] { background: var(--s3); box-shadow: inset 3px 0 var(--ac); }
  .commands code { text-align: left; overflow-wrap: anywhere; font-size: 14px; }
  .commands span { text-align: right; color: var(--tx2); font-size: 12.5px; }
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
