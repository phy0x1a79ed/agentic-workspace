<script lang="ts">
  import { mod } from '../lib/geometry';
  import { tick } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { when } from '../lib/format';
  import type { EdgeKind, Join as Held, TreeEdge } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import type { Join, Model } from './model';

  /** The card of a selected session: one page per connection, in the order of the wheel. A swipe goes round. */
  let { model, chosen, joins, lit, onmark, onopen, onheight }: {
    model: Model; chosen: string; joins: Join[]; lit: string | null;
    onmark: (other: string) => void; onopen: (id: string) => void; onheight: (px: number) => void;
  } = $props();

  const HEAD: Record<EdgeKind, string> = {
    follows: 'Continues from', continued: 'Handed over', seeded: 'Handed over', cleared: 'Chat cleared', started: 'First message', scope: 'Same scope, not recorded',
    cites: 'Journal it read', opened: 'Journal it read', alike: 'What they share',
  };
  const FROM: Record<EdgeKind, string> = {
    follows: 'Named as the session before it', continued: 'basic continue', seeded: 'Seed new session', cleared: '', started: 'Started by the other', scope: '',
    cites: 'Cited in its own journal', opened: 'Opened, not cited', alike: 'Found by likeness, not recorded by either',
  };
  const name = (id: string) => model.leaves.get(id)?.name ?? '';
  const place = $derived(Math.max(0, joins.findIndex((j) => j.other === lit)));
  // The last page also stands before the first, and the first after the last, so that the swipe goes round.
  const pages = $derived(joins.length > 1 ? [joins[joins.length - 1], ...joins, joins[0]] : joins);

  function heading(j: Join): string {
    const [a, b] = j.out ? [chosen, j.other] : [j.other, chosen];
    return j.how === 'alike' ? `${name(a)} and ${name(b)} are similar` : `${name(a)} ${j.how === 'read' ? 'read' : 'came from'} ${name(b)}`;
  }

  let texts = $state.raw<Record<string, Held | null>>({});
  const keyOf = (e: TreeEdge) => `${e.from} ${e.to} ${e.kind}`;
  $effect(() => {
    for (const e of joins[place]?.edges ?? []) {
      const key = keyOf(e);
      if (key in texts) continue;
      texts = { ...texts, [key]: null };
      app.api.join(e.from, e.to, e.kind).then((held) => { texts = { ...texts, [key]: held }; }).catch(() => {});
    }
  });

  let box: HTMLElement | undefined = $state();
  let height = $state(0);
  $effect(() => { onheight(height); return () => onheight(0); });
  const at = () => (box ? Math.round(box.scrollLeft / box.clientWidth) : 0);
  const pageOf = (i: number) => (joins.length > 1 ? i + 1 : i);

  // The wheel and the arrows move the card, and a swipe moves the wheel.
  let shownFor = '';
  $effect(() => {
    const target = pageOf(place), fresh = shownFor !== chosen;
    shownFor = chosen;
    void tick().then(() => { if (box && at() !== target) box.scrollTo({ left: target * box.clientWidth, behavior: fresh ? 'instant' : 'smooth' }); });
  });
  let rest: ReturnType<typeof setTimeout> | undefined;
  function swiped() {
    clearTimeout(rest);
    rest = setTimeout(() => {
      if (!box) return;
      const n = joins.length, k = at();
      if (n > 1 && (k === 0 || k === n + 1)) box.scrollTo({ left: (k ? 1 : n) * box.clientWidth, behavior: 'instant' });
      const j = n > 1 ? joins[mod(k - 1, n)] : joins[0];
      if (j && j.other !== lit) onmark(j.other);
    }, 110);
  }
  const step = (by: number) => box?.scrollBy({ left: by * box.clientWidth, behavior: 'smooth' });
</script>

<div id="conn" bind:clientHeight={height}>
  {#if joins.length}
    <div id="pages" bind:this={box} onscroll={swiped}>
      {#each pages as j, i (i)}
        <div class="pg">
          <h4>{heading(j)}</h4>
          {#each j.edges as e (keyOf(e))}
            {@const held = texts[keyOf(e)]}
            <div class="ct"><small>{HEAD[e.kind]}</small>{#if held?.title ?? e.title}<b>{held?.title ?? e.title}</b>{/if}{#if held?.text}<p>{held.text}</p>{/if}<small>{[FROM[e.kind], when(e.at)].filter(Boolean).join(' · ')}</small></div>
          {/each}
        </div>
      {/each}
    </div>
    <div class="ft">
      {#if joins.length > 1}
        <button aria-label="Previous connection" onclick={() => step(-1)}><Icon name="back" /></button><span>{place + 1} of {joins.length}</span>
        <button aria-label="Next connection" onclick={() => step(1)}><Icon name="chev" /></button>
      {/if}
      <button class="go" aria-label="Open {name(joins[place].other)}" onclick={() => onopen(joins[place].other)}>Open</button>
    </div>
  {:else}<div class="pg">No other session is linked to this one.</div>{/if}
</div>
