<script lang="ts">
  import { ApiError } from '../../lib/api';
  import Icon from '../../shell/Icon.svelte';
  import type { FileEntry, FolderList } from '../../lib/types';
  import type { ModuleContext } from '../../lib/types';
  import Dialog from './Dialog.svelte';
  import { join } from '../../lib/paths';
  import { crumbs, size } from './paths';

  let { ctx, node, folder = $bindable(), onopen }: { ctx: ModuleContext; node: string; folder: string; onopen: (path: string) => void } = $props();

  let list = $state.raw<FolderList | null>(null);
  let error = $state('');
  let busy = $state('');
  let ask = $state<null | { kind: 'mkdir' } | { kind: 'rename' | 'delete' | 'menu'; entry: FileEntry }>(null);
  let name = $state('');
  let picker: HTMLInputElement | undefined = $state();

  const here = $derived(list?.path ?? folder);
  const fail = (e: unknown) => (e instanceof ApiError ? e.detail || e.code : 'The request failed');

  async function load() {
    try {
      list = await ctx.api.fileList(node, folder);
      error = '';
    } catch (e) {
      error = fail(e);
    }
  }

  // A new place, or a new machine, reads again.
  $effect(() => { void node; void folder; void load(); });

  const go = (path: string) => { folder = path; };

  function pick(e: FileEntry) {
    const path = join(here, e.name);
    if (e.dir) go(path);
    else onopen(path);
  }

  async function run(label: string, work: () => Promise<unknown>) {
    busy = label;
    try {
      await work();
      error = '';
      ask = null;
      await load();
    } catch (e) {
      error = fail(e);
    } finally {
      busy = '';
    }
  }

  const mkdir = () => run('Making the folder', () => ctx.api.fileMkdir(node, join(here, name.trim())));
  const rename = (e: FileEntry) => run('Renaming', () => ctx.api.fileRename(node, join(here, e.name), join(here, name.trim())));
  const remove = (e: FileEntry) => run('Deleting', () => ctx.api.fileDelete(node, join(here, e.name)));

  async function upload(files: FileList | File[] | null) {
    const all = [...(files ?? [])];
    if (!all.length) return;
    await run(`Uploading ${all.length} file${all.length > 1 ? 's' : ''}`, async () => {
      for (const f of all) await ctx.api.fileUpload(node, here, f, f.name);
    });
    if (picker) picker.value = '';
  }

  function prompt(kind: 'mkdir' | 'rename', entry?: FileEntry) {
    name = entry?.name ?? '';
    ask = kind === 'mkdir' ? { kind } : { kind, entry: entry! };
  }
</script>

<div class="bar">
  <div class="crumb" aria-label="Folder">
    {#each crumbs(here) as c, i (c.path)}{#if i > 1}<span class="sl">/</span>{/if}<button class="cr" onclick={() => go(c.path)}>{c.name}</button>{/each}
  </div>
  <div class="tools">
    <button class="ghost" onclick={() => list?.parent && go(list.parent)} disabled={!list?.parent} aria-label="Up one folder"><Icon name="up" /></button>
    <button class="ghost" onclick={() => prompt('mkdir')} aria-label="New folder"><Icon name="folder" /></button>
    <button class="ghost" onclick={() => picker?.click()} aria-label="Upload"><Icon name="clip" /></button>
    <input bind:this={picker} type="file" multiple hidden onchange={(e) => upload(e.currentTarget.files)} />
  </div>
</div>
{#if busy}<p class="note">{busy}</p>{/if}
{#if error}<p class="err" role="alert">{error}</p>{/if}
<div class="rows">
  {#each list?.entries ?? [] as e (e.name)}
    <div class="fi">
      <button class="open" onclick={() => pick(e)}>
        <Icon name={e.dir ? 'folder' : 'file'} />
        <span class="nm">{e.name}{e.link ? ' \u2192' : ''}</span>
        {#if !e.dir}<small>{size(e.size)}</small>{/if}
      </button>
      <button class="ghost more" onclick={() => (ask = { kind: 'menu', entry: e })} aria-label="Actions for {e.name}"><Icon name="more" /></button>
    </div>
  {:else}
    {#if list && !error}<p class="empty">This folder is empty</p>{/if}
  {/each}
  {#if list?.cut}<p class="note">Only the first entries are shown</p>{/if}
</div>

{#if ask?.kind === 'mkdir'}
  <Dialog title="New folder" onclose={() => (ask = null)}>
    <input type="text" bind:value={name} placeholder="Folder name" aria-label="Folder name" onkeydown={(e) => e.key === 'Enter' && name.trim() && mkdir()} />
    <div class="acts"><button onclick={() => (ask = null)}>Cancel</button><button class="pri" disabled={!name.trim()} onclick={mkdir}>Make folder</button></div>
  </Dialog>
{:else if ask?.kind === 'rename'}
  {@const entry = ask.entry}
  <Dialog title="Rename {entry.name}" onclose={() => (ask = null)}>
    <input type="text" bind:value={name} aria-label="New name" onkeydown={(e) => e.key === 'Enter' && name.trim() && rename(entry)} />
    <div class="acts"><button onclick={() => (ask = null)}>Cancel</button><button class="pri" disabled={!name.trim() || name === entry.name} onclick={() => rename(entry)}>Rename</button></div>
  </Dialog>
{:else if ask?.kind === 'delete'}
  {@const entry = ask.entry}
  <Dialog title="Delete {entry.name}?" onclose={() => (ask = null)}>
    <span class="mut sm">{entry.dir ? 'The folder and everything in it go' : 'The file goes'}. This cannot be undone.</span>
    <div class="acts"><button onclick={() => (ask = null)}>Cancel</button><button class="dng" onclick={() => remove(entry)}>Delete</button></div>
  </Dialog>
{:else if ask?.kind === 'menu'}
  {@const entry = ask.entry}
  <Dialog title={entry.name} onclose={() => (ask = null)}>
    <button onclick={() => prompt('rename', entry)}>Rename</button>
    {#if !entry.dir}<a class="btn" href={ctx.api.rawUrl(node, join(here, entry.name), true)} download={entry.name} onclick={() => (ask = null)}><Icon name="download" /> Download</a>{/if}
    <button class="dng" onclick={() => (ask = { kind: 'delete', entry })}>Delete</button>
  </Dialog>
{/if}

<style>
  .bar { display: flex; align-items: center; gap: 4px; border-bottom: 1px solid var(--bd); flex: none; padding-right: 4px; }
  .crumb { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; align-items: center; padding: 4px 8px; font: 12.5px var(--mono); color: var(--tx2); }
  .cr { background: none; border: 0; min-height: 32px; padding: 0 3px; border-radius: 6px; color: var(--tx2); font: inherit; }
  .cr:hover { color: var(--tx); }
  .sl { color: var(--tx3); }
  .tools { display: flex; flex: none; }
  .tools button { min-width: 40px; padding: 0; display: grid; place-items: center; }
  .rows { flex: 1; min-height: 0; overflow-y: auto; }
  .fi { display: flex; align-items: center; border-bottom: 1px solid var(--bd); }
  .open { flex: 1; min-width: 0; display: flex; align-items: center; gap: 12px; text-align: left; background: none; border: 0; border-radius: 0; min-height: 48px; padding: 0 4px 0 12px; }
  .nm { overflow-wrap: anywhere; min-width: 0; flex: 1; }
  small { color: var(--tx3); white-space: nowrap; }
  .more { min-width: 44px; padding: 0; display: grid; place-items: center; }
  .note { margin: 0; padding: 6px 12px; font-size: 13px; color: var(--tx2); }
  .err { margin: 0; padding: 6px 12px; font-size: 13px; color: var(--dng); }
  .acts { display: flex; gap: 8px; justify-content: flex-end; }
  .btn { display: flex; align-items: center; justify-content: center; gap: 8px; min-height: 44px; background: var(--s2); border: 1px solid var(--bd2); border-radius: 8px; color: var(--tx); text-decoration: none; }
</style>
