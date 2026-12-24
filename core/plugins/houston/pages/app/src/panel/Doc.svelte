<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { answerOf } from '../lib/exhibit';
  import { basename } from '../lib/paths';
  import type { EventEntry } from '../lib/types';
  import Markdown from '../chat/Markdown.svelte';
  import Icon from '../ui/Icon.svelte';
  import Answer from './Answer.svelte';

  /** One exhibit in full, with the ways to answer it. */
  let { entry, box = $bindable() }: { entry: EventEntry; box?: HTMLElement } = $props();
  let whole = $state.raw<EventEntry | null>(null);
  let failed = $state(false);
  // The list cuts long text, so it is read whole, and again when it changes. An approval counts only for the text on the screen.
  const want = $derived(entry.cut ? `${entry.id}/${entry.version}` : '');
  const shown = $derived(entry.cut && whole ? whole : entry);
  const complete = $derived(!entry.cut || (!!whole && whole.version === entry.version));
  /** A plan's text can open with its own title. */
  const titled = $derived((shown.text ?? '').trimStart().replace(/^#+\s*/, '').startsWith(entry.title));
  $effect(() => {
    if (!want) return;
    let live = true;
    const [id] = want.split('/');
    app.api.event(id).then((e) => { if (live) whole = e; }).catch(() => { if (live) failed = true; });
    return () => { live = false; };
  });
</script>

<div id="smsgs" bind:this={box}>
  {#if !titled}<h2>{entry.title}</h2>{/if}
  {#if shown.text}<div class="it"><Markdown text={shown.text} /></div>{/if}
  {#if failed}<p class="note">The whole text did not load.</p>{/if}
  {#if entry.path}<button class="ex" onclick={() => app.push({ kind: 'file', node: entry.node, path: entry.path! })}><i><Icon name="file" /></i><span><b>{basename(entry.path)}</b><small>{entry.path}</small></span></button>{/if}
  {#if entry.state === 'open'}<div class="ev"><Answer entry={shown} {complete} /></div>
  {:else if answerOf(entry)}<div class="q done"><Icon name="tick" /><span><b>{answerOf(entry)}</b></span></div>{/if}
</div>
