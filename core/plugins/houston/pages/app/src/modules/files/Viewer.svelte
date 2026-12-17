<script lang="ts">
  import { untrack } from 'svelte';
  import { ApiError } from '../../lib/api';
  import Icon from '../../shell/Icon.svelte';
  import type { FileText, ModuleContext } from '../../lib/types';
  import Dialog from './Dialog.svelte';
  import type { Editor } from './editor';
  import { IMAGE, size } from './paths';

  let { ctx, node, path, onback }: { ctx: ModuleContext; node: string; path: string; onback: () => void } = $props();

  type Kind = 'loading' | 'text' | 'image' | 'other' | 'gone';
  let kind = $state<Kind>('loading');
  let why = $state('');
  let doc = $state.raw<FileText | null>(null);
  let rev = $state(0);
  let editing = $state(false);
  let dirty = $state(false);
  let saving = $state(false);
  let error = $state('');
  let conflict = $state(false);
  let theirs = $state.raw<FileText | null>(null);
  let leaving = $state<null | 'back' | 'cancel'>(null);
  let host: HTMLElement | undefined = $state();
  let diffHost: HTMLElement | undefined = $state();
  let ed: Editor | undefined;
  let diff: Editor | undefined;

  const fail = (e: unknown) => (e instanceof ApiError ? e.detail || e.code : 'The request failed');
  const name = $derived(path.split('/').pop() || path);

  async function load() {
    kind = 'loading';
    editing = dirty = conflict = false;
    error = '';
    theirs = null;
    if (IMAGE.test(path)) { kind = 'image'; return; }
    try {
      doc = await ctx.api.fileText(node, path);
      kind = 'text';
      rev++;
    } catch (e) {
      if (!(e instanceof ApiError)) { kind = 'other'; why = fail(e); return; }
      if (e.status === 404) kind = 'gone';
      else if (e.code === 'not_text' || e.code === 'too_big') { kind = 'other'; why = e.code === 'too_big' ? 'Too big to open here (over 2 MB).' : 'Not text.'; }
      else { kind = 'other'; why = e.detail || e.code; }
    }
  }

  $effect(() => { void node; void path; void untrack(load); });

  // The editor is made when the text arrives and again after each reload.
  $effect(() => {
    void rev;
    const target = host;
    const d = untrack(() => doc);
    if (!target || !d) return;
    let gone = false;
    void import('./editor').then(async (m) => {
      const made = await m.openEditor(target, { text: d.text, path: d.path, onchange: () => { dirty = !!ed && ed.text() !== untrack(() => doc)?.text; } });
      if (gone) made.destroy(); else ed = made;
    });
    return () => { gone = true; ed?.destroy(); ed = undefined; };
  });

  function edit() { editing = true; ed?.setEditable(true); ed?.focus(); }

  function stop() {
    editing = false;
    ed?.setEditable(false);
  }

  async function save(over?: FileText) {
    if (!ed || !doc) return;
    saving = true;
    error = '';
    const text = ed.text();
    try {
      const r = await ctx.api.fileWrite(node, path, text, (over ?? doc).hash);
      doc = { ...doc, text, hash: r.hash, mtime: r.mtime, size: new TextEncoder().encode(text).length };
      dirty = false;
      conflict = false;
      closeDiff();
      stop();
    } catch (e) {
      if (e instanceof ApiError && e.code === 'changed') conflict = true;
      else error = fail(e);
    } finally {
      saving = false;
    }
  }

  async function seeDifference() {
    try {
      theirs = await ctx.api.fileText(node, path);
    } catch (e) {
      error = fail(e);
      return;
    }
    await Promise.resolve();
    const target = diffHost;
    const mine = ed?.text() ?? '';
    if (!target || !theirs) return;
    diff?.destroy();
    diff = await (await import('./editor')).openDiff(target, theirs.text, mine, path);
  }

  function closeDiff() {
    diff?.destroy();
    diff = undefined;
    theirs = null;
  }

  const reload = () => { closeDiff(); void load(); };

  function back() {
    if (dirty) leaving = 'back';
    else onback();
  }

  function discard() {
    const why = leaving;
    leaving = null;
    dirty = false;
    if (why === 'back') onback();
    else reload();
  }
</script>

<div class="vbar">
  <button class="ghost bk" onclick={back} aria-label="Back to the folder"><Icon name="back" /></button>
  <b>{name}</b>
  {#if kind === 'text'}
    {#if editing}
      <button onclick={() => (dirty ? (leaving = 'cancel') : stop())}>Cancel</button>
      <button class="pri" disabled={!dirty || saving} onclick={() => save()}>{saving ? 'Saving' : 'Save'}</button>
    {:else if doc?.writable}
      <button onclick={edit}>Edit</button>
    {/if}
  {/if}
  {#if kind !== 'gone' && kind !== 'loading'}
    <a class="btn ghost" href={ctx.api.rawUrl(node, path, true)} download={name} aria-label="Download"><Icon name="download" /></a>
  {/if}
</div>
<div class="path">{path}{#if doc && kind === 'text'} <span>{size(doc.size)}</span>{/if}</div>

{#if error}<p class="err" role="alert">{error}</p>{/if}
{#if conflict}
  <div class="conflict" role="alert">
    <span>This file changed on the machine after you opened it.</span>
    <div class="acts">
      <button onclick={reload}>Reload it</button>
      {#if !theirs}<button onclick={seeDifference}>See the difference</button>{:else}<button class="dng" onclick={() => save(theirs!)}>Save mine over it</button>{/if}
    </div>
  </div>
{/if}

{#if kind === 'loading'}
  <p class="empty">Opening</p>
{:else if kind === 'gone'}
  <p class="empty">This file is gone</p>
{:else if kind === 'image'}
  <div class="img"><img src={ctx.api.rawUrl(node, path)} alt={name} /></div>
{:else if kind === 'other'}
  <p class="empty">{why} Download it to look at it.</p>
{:else}
  <div class="cm" class:editing class:hide={!!theirs} bind:this={host}></div>
  {#if theirs}
    <p class="note">Their copy against yours, with your edits marked:</p>
    <div class="cm" bind:this={diffHost}></div>
  {/if}
{/if}

{#if leaving}
  <Dialog title="Discard your changes?" onclose={() => (leaving = null)}>
    <span class="mut sm">{name} has edits that are not saved.</span>
    <div class="acts">
      <button onclick={() => (leaving = null)}>Keep editing</button>
      <button class="dng" onclick={discard}>Discard</button>
    </div>
  </Dialog>
{/if}

<style>
  .vbar { display: flex; align-items: center; gap: 8px; padding: 6px 8px 6px 4px; border-bottom: 1px solid var(--bd); flex: none; }
  .vbar b { flex: 1; min-width: 0; font: 13px var(--mono); overflow-wrap: anywhere; }
  .bk { min-width: 44px; padding: 0; display: grid; place-items: center; }
  .btn { min-width: 44px; display: grid; place-items: center; text-decoration: none; color: var(--tx2); border-radius: 8px; min-height: 44px; }
  .path { padding: 4px 12px; font: 11.5px var(--mono); color: var(--tx3); overflow-wrap: anywhere; flex: none; }
  .path span { margin-left: 8px; }
  .cm { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
  .cm :global(.cm-editor) { flex: 1; min-height: 0; }
  .cm.hide { display: none; }
  .img { flex: 1; min-height: 0; overflow: auto; display: grid; place-items: center; padding: 12px; }
  .img img { max-width: 100%; max-height: 100%; object-fit: contain; }
  .err, .conflict { margin: 0; padding: 8px 12px; font-size: 13px; }
  .err { color: var(--dng); }
  .conflict { background: var(--s1); border-bottom: 1px solid var(--warn); display: flex; flex-direction: column; gap: 8px; }
  .note { margin: 0; padding: 6px 12px; font-size: 13px; color: var(--tx2); border-top: 1px solid var(--bd); flex: none; }
  .acts { display: flex; gap: 8px; flex-wrap: wrap; justify-content: flex-end; }
  @media (pointer: coarse) { .cm.editing :global(.cm-content) { font-size: 16px; } }
</style>
