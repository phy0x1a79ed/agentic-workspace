<script lang="ts">
  import { tick } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { isPicture } from '../lib/attached';
  import { answerOf, iconOf, kindName } from '../lib/exhibit';
  import { span } from '../lib/format';
  import { basename } from '../lib/paths';
  import type { EventEntry } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import Answer from './Answer.svelte';

  /** What the session shows or asks: what waits for the person first, then all that came before. */
  let { page }: { page?: HTMLElement } = $props();
  const waiting = $derived(app.waiting);
  const files = $derived((app.conv?.items ?? []).filter((it) => it.kind === 'file'));
  type Past = { key: string; at: number; entry?: EventEntry; path?: string; caption?: string | null };
  const past = $derived<Past[]>([
    ...app.mine.filter((e) => !e.waiting).map((entry) => ({ key: entry.id, at: entry.at, entry })),
    ...app.settled.map((entry) => ({ key: entry.id, at: entry.closed_at ?? entry.at, entry })),
    ...[...new Map(files.map((f) => [f.path, f])).values()].map((f) => ({ key: f.path, at: f.at, path: f.path, caption: f.caption })),
  ].sort((a, b) => b.at - a.at));
  const age = (at: number) => { const s = span(Date.now() - at); return s.endsWith('s') ? 'now' : s; };

  // A line of the chat leads here, to its own exhibit.
  let here = $state('');
  $effect(() => {
    const id = app.focus;
    if (!id || !page) return;
    app.focus = '';
    here = id;
    void tick().then(() => {
      const at = page.querySelector(`[data-e="${id}"]`);
      if (at) page.scrollTop += at.getBoundingClientRect().top - page.getBoundingClientRect().top - 12;
    });
    setTimeout(() => { here = ''; }, 1600);
  });
</script>

{#if waiting.length}
  <h3>Waiting for you</h3>
  {#each waiting as e (e.id)}
    <div class="ev" class:here={here === e.id} data-e={e.id}>
      <small>{kindName[e.kind]} · {age(e.at)}</small>
      <button class="tt" onclick={() => app.push({ kind: 'entry', id: e.id })}>{e.title}</button>
      <Answer entry={e} brief />
    </div>
  {/each}
{/if}
{#if past.length}
  <h3>So far</h3>
  {#each past as p (p.key)}
    <button class="ex" class:here={here === p.key} data-e={p.key} onclick={() => app.push(p.entry ? { kind: 'entry', id: p.entry.id } : { kind: 'file', node: app.selected!.node, path: p.path! })}>
      <i><Icon name={p.entry ? iconOf(p.entry.kind) : isPicture(p.path!) ? 'image' : 'file'} /></i>
      <span><b>{p.entry?.title ?? (p.caption || basename(p.path!))}</b><small>{p.entry ? kindName[p.entry.kind] : isPicture(p.path!) ? 'Image' : 'File'} · {p.entry && answerOf(p.entry) ? `${answerOf(p.entry)} · ` : ''}{age(p.at)}</small></span>
    </button>
  {/each}
{:else if !waiting.length}
  <p class="note">Nothing here yet. Questions, plans, docs and pictures from this session show here.</p>
{/if}
