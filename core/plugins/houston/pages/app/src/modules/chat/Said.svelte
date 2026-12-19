<script lang="ts">
  import { isPicture, splitFiles } from '../../lib/attached';
  import { basename } from '../../lib/paths';
  import type { ImageRef, ModuleContext } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';

  /** A person's message, with the files sent along shown as what they are. */
  let { message, ctx, node, images = [] }: { message: string; ctx: ModuleContext; node: string; images?: ImageRef[] } = $props();
  const said = $derived(splitFiles(message));
  let gone = $state<string[]>([]);
</script>

{#each said.paths as path (path)}
  <button class="sent" onclick={() => void ctx.space.post('open_file', { node, path })} aria-label="Open {basename(path)}">
    {#if isPicture(path) && !gone.includes(path)}
      <img src={ctx.api.rawUrl(node, path)} alt={basename(path)} loading="lazy" onerror={() => (gone = [...gone, path])} />
    {:else}
      <span class="doc"><Icon name="file" /> {basename(path)}</span>
    {/if}
  </button>
{/each}
{#if said.text || images.length}
  <div class="b">{said.text}{#each images as img (img.ref)}<span class="imgchip"><Icon name="image" /> Image ({img.mime})</span>{/each}</div>
{/if}

<style>
  .sent { background: none; border: 0; padding: 0; min-height: 0; max-width: 100%; }
  img { display: block; max-width: min(100%, 320px); max-height: 260px; border-radius: 12px; border: 1px solid var(--bd2); }
  .doc { display: flex; align-items: center; gap: 8px; padding: 9px 13px; border: 1px solid var(--bd2); border-radius: 12px; font-size: 13px; overflow-wrap: anywhere; text-align: left; }
  .imgchip { display: flex; align-items: center; gap: 6px; font-size: 13px; margin-top: 6px; opacity: .85; }
</style>
