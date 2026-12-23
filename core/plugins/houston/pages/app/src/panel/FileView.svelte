<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { ApiError } from '../lib/api';
  import { isPicture } from '../lib/attached';
  import { basename } from '../lib/paths';
  import Markdown from '../chat/Markdown.svelte';
  import Picture from './Picture.svelte';

  /** A file that an agent shows, read only. */
  let { node, path, box = $bindable() }: { node: string; path: string; box?: HTMLElement } = $props();
  let text = $state<string | null>(null);
  let why = $state('');
  $effect(() => {
    text = null;
    why = '';
    if (isPicture(path)) return;
    app.api.fileText(node, path).then((f) => { text = f.text; }).catch((e) => {
      const code = e instanceof ApiError ? e.code : '';
      why = code === 'too_big' || code === 'not_text' ? 'This file does not show here. Download it to look at it.' : e instanceof ApiError && e.status === 404 ? 'This file is gone' : problem(e);
    });
  });
</script>

{#if isPicture(path)}
  <Picture src={app.api.rawUrl(node, path)} alt={basename(path)} />
{:else}
  <div id="smsgs" bind:this={box}>
    {#if why}<p class="note">{why}</p>{:else if text === null}<p class="note">Loading</p>
    {:else if /\.(md|markdown)$/i.test(path)}<div class="it"><Markdown {text} /></div>
    {:else}<pre>{text}</pre>{/if}
  </div>
{/if}
