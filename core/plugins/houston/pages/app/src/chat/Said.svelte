<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { isPicture, splitFiles, splitSpot } from '../lib/attached';
  import { basename } from '../lib/paths';
  import type { ImageRef } from '../lib/types';
  import Icon from '../ui/Icon.svelte';

  /** A person's message, with the files sent along shown as what they are. */
  let { message, node, dictated = false, images = [] }: { message: string; node: string; dictated?: boolean; images?: ImageRef[] } = $props();
  const said = $derived(splitFiles(message));
  const spot = $derived(splitSpot(said.text));
  let gone = $state<string[]>([]);
</script>

{#each said.paths as path (path)}
  <button class="pic" onclick={() => app.push({ kind: 'file', node, path })} aria-label="Open {basename(path)}">
    {#if isPicture(path) && !gone.includes(path)}
      <img src={app.api.rawUrl(node, path)} alt={basename(path)} loading="lazy" onerror={() => (gone = [...gone, path])} />
    {:else}
      <span class="me doc"><Icon name="file" />{basename(path)}</span>
    {/if}
  </button>
{/each}
{#if said.text || images.length}
  <div class="me" class:mic={dictated}>{#if spot}<span class="about">{#if spot.exhibit}<button class="xl" data-x={spot.exhibit}>{spot.title}</button>{:else}<b>{spot.title}</b>{/if}{spot.quote}</span>{/if}{spot?.text ?? said.text}{#each images as img (img.ref)}<span class="doc"><Icon name="image" />Image</span>{/each}</div>
{/if}
