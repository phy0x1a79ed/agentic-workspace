<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { store } from '../lib/format';
  import { holdOf } from '../home/seats';
  import Icon from '../ui/Icon.svelte';
  import { scrollbar } from '../ui/scrollbar';
  import type { Conversation } from './conversation.svelte';
  import { buildRows, compactsItself, isCompact, type Row as RowData } from './fold';
  import Peer from './Peer.svelte';
  import { unshown } from './pending';
  import Row from './Row.svelte';
  import Said from './Said.svelte';
  import WorkLine from './WorkLine.svelte';

  // The thread is rebuilt for each conversation, so `conv` never changes here.
  let { conv }: { conv: Conversation } = $props();
  // svelte-ignore state_referenced_locally
  const { node, id } = conv;
  const place = store(`houston.place.${node}/${id}`);

  const START_ROWS = 120;
  const MAX_ROWS = 400;
  const NEAR_END = 90;

  let box: HTMLElement | undefined = $state();
  let from = $state(0);
  let atEnd = $state(true);
  let ready = $state(false);
  let lifted = $state(false);
  let loadingOlder = false;
  let saveTimer: ReturnType<typeof setTimeout> | undefined;

  const folded = $derived(buildRows(conv.items));
  const rows = $derived(conv.live.length
    ? [...folded, ...conv.live.map((l): RowData => ({ kind: 'message', key: l.id, item: { id: l.id, at: Date.now(), kind: 'text', text: l.text }, live: true }))]
    : folded);
  const shown = $derived(rows.slice(from));
  /** Claude Code queues a pasted message without its words, and the page's own copy has them. */
  const bare = (q: { text: string; from: string }) => q.from !== 'agent' && !q.text.trim() && conv.pending.length > 0;
  const waiting = $derived(conv.queued.filter((q) => !bare(q) && !(compactsItself(conv.items) && isCompact(q.text))));
  /** Claude Code runs a command only between turns. */
  const command = /^\/[a-z-]+(\s|$)/;
  const hold = $derived(holdOf(app.seatRow));
  /** The seat's undelivered lines that show nowhere else, as after a reload. */
  const owed = $derived(unshown(app.seatRow?.waiting ?? [], conv.pending, conv.items, conv.queued));
  $effect(() => {
    if (!app.seatRow?.waiting?.length) return;
    const again = setTimeout(() => void app.loadSeats(), 3000);
    return () => clearTimeout(again);
  });
  const busy = $derived(conv.state === 'busy');
  const lastFold = $derived(rows.at(-1)?.kind === 'fold' ? rows.at(-1)!.key : '');
  const tail = $derived(`${rows.length}:${conv.live.map((l) => l.text.length)}:${waiting.length}:${conv.pending.length}:${owed.length}:${hold}:${busy}:${rows.at(-1)?.key}:${(rows.at(-1) as { steps?: unknown[] } | undefined)?.steps?.length}`);

  const isEnd = () => !!box && box.scrollHeight - box.scrollTop - box.clientHeight < NEAR_END;
  // What the page moves by itself neither hides the top bar nor brings up the way down.
  let last = 0;
  function toEnd() {
    if (!box) return;
    const was = box.scrollTop;
    box.scrollTop = box.scrollHeight;
    last = box.scrollTop;
    // In the floating chat what is there slides up to make room for what is new.
    const by = last - was;
    if (app.stage && by > 0 && by < box.clientHeight) box.animate([{ transform: `translateY(${by}px)` }, { transform: 'none' }], { duration: 220, easing: 'ease-out' });
  }

  function toRow({ key, off = 0 }: { key?: string; off?: number }): boolean {
    const row = key && box?.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    if (!row || !box) return false;
    box.scrollTop += row.getBoundingClientRect().top - box.getBoundingClientRect().top - off;
    last = box.scrollTop;
    return true;
  }

  // First load: put the reader where they left, else at the end.
  $effect(() => {
    if (conv.loaded && !ready) void restore();
  });

  async function restore() {
    const saved = place.get() ? (JSON.parse(place.get()!) as { key?: string; off?: number }) : null;
    let at = saved?.key ? rows.findIndex((r) => r.key === saved.key) : -1;
    for (let tries = 0; saved?.key && at < 0 && conv.start && tries < 15; tries++) {
      if (!(await conv.loadOlder())) break;
      at = rows.findIndex((r) => r.key === saved.key);
    }
    from = at >= 0 ? Math.max(0, at - 20) : Math.max(0, rows.length - START_ROWS);
    ready = true;
    await tick();
    if (at < 0 || !toRow(saved!)) toEnd();
    atEnd = isEnd();
    void earlier();
  }

  // Follow the end while the reader is there, also when the message box or the keyboard takes room.
  $effect(() => {
    void tail;
    void app.sizes.foot;
    if (ready && atEnd) void tick().then(toEnd);
  });
  $effect(() => {
    if (!box) return;
    // Another width breaks the lines anew, so the row that the reader was at goes back to where it was.
    let wide = box.clientWidth;
    const resized = new ResizeObserver(() => {
      if (!ready || !box) return;
      const turned = box.clientWidth !== wide;
      wide = box.clientWidth;
      if (atEnd) toEnd();
      else if (turned && place.get()) toRow(JSON.parse(place.get()!));
      void earlier();
    });
    resized.observe(box);
    return () => resized.disconnect();
  });

  function savePlace() {
    if (!box) return;
    if (isEnd()) return place.set(null);
    const top = box.getBoundingClientRect().top;
    for (const child of box.children) {
      const r = child.getBoundingClientRect();
      const key = (child as HTMLElement).dataset.key;
      if (key && r.bottom > top + 4) return place.set(JSON.stringify({ key, off: r.top - top }));
    }
  }

  async function keepPosition(change: () => Promise<unknown> | void) {
    if (!box) return;
    const before = box.scrollHeight - box.scrollTop;
    await change();
    await tick();
    box.scrollTop = atEnd ? box.scrollHeight : box.scrollHeight - before;
    last = box.scrollTop;
  }

  /** Brings in older rows until some wait above the view. A page of tool steps can fold into too few rows to scroll. */
  async function earlier() {
    if (loadingOlder || !ready) return;
    loadingOlder = true;
    try {
      while (box?.clientHeight && box.scrollTop < 500 && (from > 0 || conv.start)) {
        if (from > 0) await keepPosition(() => { from = Math.max(0, from - 40); });
        else {
          let got = 0;
          await keepPosition(async () => { got = await conv.loadOlder(); });
          if (!got) break;
        }
      }
    } finally {
      loadingOlder = false;
    }
  }

  function onScroll() {
    if (!box || !ready) return;
    const y = box.scrollTop, moved = y - last;
    atEnd = isEnd();
    if (Math.abs(moved) >= 8) {
      app.away = moved > 0 && y > 40;
      lifted = moved > 0 && !atEnd;
      last = y;
    } else if (atEnd) lifted = false;
    if (atEnd && rows.length - from > MAX_ROWS) {
      from = rows.length - START_ROWS;
      void tick().then(toEnd);
    }
    void earlier();
    clearTimeout(saveTimer);
    saveTimer = setTimeout(savePlace, 250);
  }

  $effect(() => { app.follow = () => { atEnd = true; app.away = false; }; });
  onDestroy(() => { app.away = false; clearTimeout(saveTimer); });

  let taking = $state(false);
  async function takeBack() {
    taking = true;
    try {
      const text = await conv.takeBack();
      if (text) app.putBack?.(text);
      else app.toast('None of your messages are waiting any more');
    } catch (e) { app.toast(problem(e)); }
    taking = false;
  }
  const force = () => app.api.interrupt(node, id).catch((e) => app.toast(problem(e)));
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div id="msgs" bind:this={box} onscroll={onScroll} onpointerdown={() => { if (!app.desk) (document.activeElement as HTMLElement | null)?.blur(); app.sharing = false; }}>
  {#if conv.error && !conv.loaded}
    <p class="none">{conv.error}</p>
  {:else if conv.loaded}
    {#each shown as r (r.key)}
      <div class="rw" data-key={r.key}><Row row={r} running={busy && r.key === lastFold} {node} /></div>
    {/each}
  {:else if !conv.pending.length}
    <p class="none">Loading</p>
  {/if}
  {#each waiting as q (q.at + q.text)}
    {#if q.from === 'agent'}
      <Peer sender={q.sender} text={q.text} waiting />
    {:else}
      <div class="mine wait"><Said message={q.text} dictated={q.dictated} {node} /><small>{command.test(q.text) ? 'Runs when this turn ends' : 'Waiting its turn'}</small></div>
    {/if}
  {/each}
  {#if waiting.length}
    <div class="turn">
      {#if waiting.some((q) => q.from !== 'agent')}<button disabled={taking} onclick={takeBack}>Take back</button>{/if}
      <button onclick={force}>Send now</button>
    </div>
  {/if}
  {#each owed as w, i (i)}
    <div class="mine wait"><Said message={w.text} dictated={w.dictated} {node} /><small>{hold}</small></div>
  {/each}
  {#each conv.pending as p (p.key)}
    <div class="mine wait">
      <Said message={p.text} dictated={p.dictated} {node} />
      {#if p.status === 'failed'}
        <small class="bad">Not sent: {p.error}</small>
        <div class="turn"><button onclick={() => conv.dismiss(p.key)}>Remove</button><button onclick={() => conv.retry(p.key)}>Try again</button></div>
      {:else if p.status === 'feedback'}<small>Sent as feedback on the plan</small>
      {:else if p.status === 'sent' && hold}<small>{hold}</small>{/if}
    </div>
  {/each}
  {#if busy}<WorkLine {conv} {rows} />{/if}
</div>
{#if app.desk}<div class="sb" id="sbm" use:scrollbar={() => box}></div>{/if}
<button id="end" class:up={lifted} inert={!lifted} aria-label="Go to the newest message" onclick={() => box?.scrollTo({ top: box.scrollHeight, behavior: 'smooth' })}><Icon name="down" /></button>
