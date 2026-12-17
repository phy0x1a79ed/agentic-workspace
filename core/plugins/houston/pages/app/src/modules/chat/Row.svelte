<script lang="ts">
  import { when } from '../../lib/format';
  import { basename } from '../../lib/paths';
  import type { ModuleContext } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';
  import Fold from './Fold.svelte';
  import type { Row } from './fold';
  import Markdown from './Markdown.svelte';

  let { row, running = false, ctx, node }: { row: Row; running?: boolean; ctx: ModuleContext; node: string } = $props();

  const picture = (path: string) => /\.(png|jpe?g|gif|webp|avif)$/i.test(path);
  let gone = $state(false);
  function probe(_: HTMLElement, path: string) { if (!picture(path)) void check(path); }
  const open = (path: string) => void ctx.space.post('open_file', { node, path });
  // A file that is not there says so, whether it shows as a picture or a card.
  async function check(path: string) {
    gone = (await ctx.api.rawStatus(node, path)) === 404;
  }
</script>

{#if row.kind === 'fold'}
  <Fold steps={row.steps} {running} />
{:else if row.kind === 'notice'}
  <div class="notice">{row.item.text}</div>
{:else if row.kind === 'file'}
  <div class="m file">
    {#if picture(row.item.path) && !gone}
      <button class="pic" onclick={() => open(row.item.path)} aria-label="Open {basename(row.item.path)}">
        <img src={ctx.api.rawUrl(node, row.item.path)} alt={row.item.caption ?? basename(row.item.path)} loading="lazy" onerror={() => check(row.item.path)} />
      </button>
    {:else}
      <button class="fcard" disabled={gone} onclick={() => open(row.item.path)} use:probe={row.item.path}>
        <Icon name="file" />
        <div>
          <b>{basename(row.item.path)}</b>
          <small>{row.item.path}</small>
          {#if gone}<span class="cap">This file is gone</span>{:else if row.item.caption}<span class="cap">{row.item.caption}</span>{/if}
        </div>
      </button>
    {/if}
    {#if row.item.caption && picture(row.item.path) && !gone}<span class="cap">{row.item.caption}</span>{/if}
  </div>
{:else if row.item.kind === 'text'}
  <div class="m a">
    <div class="b"><Markdown text={row.item.text} /></div>
    {#if row.live}<span class="meta writing">writing</span>{:else}<span class="meta">{when(row.item.at)}</span>{/if}
  </div>
{:else if row.item.from === 'agent'}
  <div class="m peer">
    <span class="meta from">From {row.item.sender ?? 'another agent'}</span>
    <div class="b">{row.item.text}</div>
    <span class="meta">{when(row.item.at)}</span>
  </div>
{:else}
  <div class="m u">
    <div class="b">
      {row.item.text}
      {#each row.item.images ?? [] as img (img.ref)}
        <span class="imgchip"><Icon name="image" /> Image ({img.mime})</span>
      {/each}
    </div>
    <span class="meta">{when(row.item.at)}</span>
  </div>
{/if}

<style>
  .m { max-width: 92%; display: flex; flex-direction: column; gap: 4px; }
  .m.u { align-self: flex-end; align-items: flex-end; }
  .m.a, .m.peer, .m.file { align-self: flex-start; }
  .b { padding: 9px 13px; border-radius: 14px; overflow-wrap: anywhere; white-space: pre-wrap; min-width: 0; max-width: 100%; }
  .m.u .b { background: var(--ac); color: var(--acx); border-bottom-right-radius: 4px; }
  .m.a .b { background: var(--s1); border: 1px solid var(--bd); border-bottom-left-radius: 4px; white-space: normal; }
  .m.peer .b { background: var(--s1); border: 1px solid var(--agent); border-bottom-left-radius: 4px; }
  .meta { font-size: 12px; color: var(--tx3); }
  .meta.from { color: var(--agent); font-weight: 600; }
  .writing { animation: pulse 1s ease-in-out infinite alternate; }
  .notice { align-self: center; text-align: center; font-size: 12px; color: var(--tx3); padding: 2px 10px; background: var(--s2); border-radius: 10px; max-width: 92%; overflow-wrap: anywhere; }
  .pic { background: none; border: 0; padding: 0; min-height: 0; max-width: 100%; }
  .pic img { display: block; max-width: min(100%, 420px); max-height: 320px; border-radius: 12px; border: 1px solid var(--bd2); }
  .fcard { text-align: left; color: inherit; display: flex; align-items: center; gap: 12px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 12px; padding: 8px 12px; min-height: 56px; max-width: 100%; }
  .fcard div { min-width: 0; display: flex; flex-direction: column; }
  .fcard b { overflow-wrap: anywhere; font-family: var(--mono); font-size: 13px; }
  .fcard small { font-family: var(--mono); color: var(--tx3); overflow-wrap: anywhere; }
  .cap { font-size: 13px; color: var(--tx2); margin-top: 2px; }
  .imgchip { display: flex; align-items: center; gap: 6px; font-size: 13px; margin-top: 6px; opacity: .85; }
</style>
