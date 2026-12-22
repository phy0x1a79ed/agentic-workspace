<script lang="ts">
  import { untrack } from 'svelte';
  import { ApiError } from '../../lib/api';
  import Icon from '../../shell/Icon.svelte';
  import type { Changes, ChangeStatus, ModuleContext } from '../../lib/types';
  import type { Editor } from './editor';
  import { join } from '../../lib/paths';

  let { ctx, node, folder }: { ctx: ModuleContext; node: string; folder: string } = $props();

  let changes = $state.raw<Changes | null>(null);
  let error = $state('');
  let shown = $state<string | null>(null);
  let host: HTMLElement | undefined = $state();
  let note = $state('');

  const letter: Record<ChangeStatus, string> = { modified: 'M', added: 'A', deleted: 'D', renamed: 'R', untracked: '?', conflict: '!' };

  async function load() {
    try {
      changes = await ctx.api.fileChanges(node, folder);
      error = '';
    } catch (e) {
      error = e instanceof ApiError ? e.detail || e.code : 'The request failed';
    }
  }

  $effect(() => { void node; void folder; void untrack(load); });

  // The diff is drawn when its file is picked.
  $effect(() => {
    const target = host;
    const file = shown;
    const root = untrack(() => changes?.root);
    if (!target || !file || !root) return;
    let gone = false;
    let made: Editor | undefined;
    note = '';
    void (async () => {
      try {
        const d = await ctx.api.fileDiff(node, join(root, file));
        const m = await import('./editor');
        const ed = await m.openDiff(target, d.before, d.after, file);
        if (gone) ed.destroy(); else made = ed;
      } catch (e) {
        note = e instanceof ApiError ? (e.code === 'not_text' ? 'Not text, so there is nothing to compare.' : e.detail || e.code) : 'The request failed';
      }
    })();
    return () => { gone = true; made?.destroy(); };
  });
</script>

{#if shown}
  <div class="vbar">
    <button class="ghost bk" onclick={() => (shown = null)} aria-label="Back to the changes"><Icon name="back" /></button>
    <b>{shown}</b>
  </div>
  {#if note}<p class="empty">{note}</p>{/if}
  <div class="cm" bind:this={host}></div>
{:else}
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  {#if changes && !changes.root}
    <p class="empty">This folder is not in a git repository</p>
  {:else if changes}
    <div class="head"><span class="mut sm">{changes.branch ?? 'detached'}</span><button class="ghost" onclick={load}>Refresh</button></div>
    <div class="rows">
      {#each changes.files ?? [] as f (f.path)}
        <button class="fi" onclick={() => (shown = f.path)}>
          <span class="st {f.status}">{letter[f.status]}</span>
          <span class="nm">{f.path}</span>
        </button>
      {:else}
        <p class="empty">No changes</p>
      {/each}
      {#if changes.cut}<p class="note">Only the first changes are shown</p>{/if}
    </div>
  {/if}
{/if}

<style>
  .head { display: flex; align-items: center; justify-content: space-between; padding: 2px 12px; border-bottom: 1px solid var(--bd); flex: none; font-family: var(--mono); }
  .rows { flex: 1; min-height: 0; overflow-y: auto; }
  .fi { display: flex; align-items: center; gap: 12px; width: 100%; text-align: left; background: none; border: 0; border-bottom: 1px solid var(--bd); border-radius: 0; min-height: 48px; padding: 0 12px; }
  .nm { overflow-wrap: anywhere; min-width: 0; font: 13px var(--mono); }
  .st { width: 22px; height: 22px; border-radius: 6px; display: grid; place-items: center; font: 700 12px var(--mono); flex: none; background: var(--s3); }
  .st.added, .st.untracked { background: var(--add); }
  .st.deleted { background: var(--del); }
  .st.conflict { background: var(--dng); color: #fff; }
  .vbar { display: flex; align-items: center; gap: 8px; padding: 6px 8px 6px 4px; border-bottom: 1px solid var(--bd); flex: none; }
  .vbar b { flex: 1; min-width: 0; font: 13px var(--mono); overflow-wrap: anywhere; }
  .bk { min-width: 44px; padding: 0; display: grid; place-items: center; }
  .cm { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
  .cm :global(.cm-editor) { flex: 1; min-height: 0; }
  .err { margin: 0; padding: 8px 12px; font-size: 13px; color: var(--dng); }
  .note { margin: 0; padding: 6px 12px; font-size: 13px; color: var(--tx2); }
</style>
