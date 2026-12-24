<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { isPicture } from '../lib/attached';
  import { basename } from '../lib/paths';
  import Icon from '../ui/Icon.svelte';
  import AgentLine from './AgentLine.svelte';
  import AskLine from './AskLine.svelte';
  import Fold from './Fold.svelte';
  import type { Row } from './fold';
  import Markdown from './Markdown.svelte';
  import Peer from './Peer.svelte';
  import Said from './Said.svelte';

  let { row, running = false, node }: { row: Row; running?: boolean; node: string } = $props();

  let gone = $state(false);
  // A file that is not there says so, whether it shows as a picture or a card.
  async function check(path: string) { gone = (await app.api.rawStatus(node, path)) === 404; }
  function probe(_: HTMLElement, path: string) { if (!isPicture(path)) void check(path); }
  const open = (path: string) => app.push({ kind: 'file', node, path });
</script>

{#if row.kind === 'fold'}
  <Fold steps={row.steps} {running} />
{:else if row.kind === 'ask'}
  <AskLine {row} />
{:else if row.kind === 'agent'}
  <AgentLine title={row.title} event={row.event} text={row.text} />
{:else if row.kind === 'notice'}
  <div class="says">{row.item.text}</div>
{:else if row.kind === 'file'}
  {@const path = row.item.path}
  {#if isPicture(path) && !gone}
    <button class="pic" onclick={() => open(path)} aria-label="Open {basename(path)}"><img src={app.api.rawUrl(node, path)} alt={row.item.caption ?? basename(path)} loading="lazy" onerror={() => check(path)} /></button>
    {#if row.item.caption}<small class="cap">{row.item.caption}</small>{/if}
  {:else}
    <button class="ex" disabled={gone} onclick={() => open(path)} use:probe={path}><i><Icon name="file" /></i><span><b>{basename(path)}</b><small>{gone ? 'This file is gone' : row.item.caption ?? path}</small></span></button>
  {/if}
{:else if row.item.kind === 'text'}
  <div class="it" class:live={row.live}><Markdown text={row.item.text} /></div>
{:else if row.item.from === 'agent'}
  <Peer sender={row.item.sender} text={row.item.text} />
{:else}
  <div class="mine"><Said message={row.item.text} dictated={row.item.dictated} {node} images={row.item.images} />{#if row.item.seeded}<small>With the handover of an earlier session</small>{/if}</div>
{/if}
