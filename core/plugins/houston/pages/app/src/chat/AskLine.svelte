<script lang="ts">
  import { app } from '../lib/state.svelte';
  import type { EventEntry } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import type { Row } from './fold';
  import { answerOf, iconOf } from '../lib/exhibit';

  /** A question, plan or report in one line of the chat. It fills in when it is settled. */
  let { row }: { row: Extract<Row, { kind: 'ask' }> } = $props();
  const plan = $derived([...app.mine, ...app.settled].find((e) => e.kind === 'plan'));
  const entry = $derived<EventEntry | undefined>(row.id ? app.entry(row.id) : plan);
  $effect(() => { if (row.id) app.wantEntry(row.id); });
  const answer = $derived(entry ? answerOf(entry) : '');
  const settled = $derived(!!entry && entry.state !== 'open');

  function open() {
    if (!entry) return;
    app.focus = entry.id;
    app.show('exhibits');
  }
</script>

<button class="q" class:done={settled} disabled={!entry} onclick={open}>
  <Icon name={settled ? 'tick' : iconOf(entry?.kind ?? 'question')} />
  <span>{entry && !row.id ? 'Plan: ' : ''}{entry?.title ?? row.title}{#if answer}<b>{answer}</b>{/if}</span>
</button>
