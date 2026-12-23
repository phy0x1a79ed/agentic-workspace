<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { fact } from '../../lib/facts.svelte';
  import { harnessLabel, store, tokens, when } from '../../lib/format';
  import type { EventEntry, ModuleContext } from '../../lib/types';
  import Composer from './Composer.svelte';
  import type { Delivery } from './draft';
  import { Conversation } from './conversation.svelte';
  import { buildRows, compactsItself, isCompact, type Row as RowData } from './fold';
  import Peer from './Peer.svelte';
  import Said from './Said.svelte';
  import Row from './Row.svelte';

  let { ctx, node, id }: { ctx: ModuleContext; node: string; id: string } = $props();
  // The thread is rebuilt per session ({#key} in Chat), so node and id never change here.
  // svelte-ignore state_referenced_locally
  const conv = new Conversation(ctx.api, node, id);
  const sessions = fact(ctx.space, 'sessions');
  // svelte-ignore state_referenced_locally
  const place = store(`houston.place.${node}/${id}`);
  onDestroy(() => conv.close());

  const START_ROWS = 120;
  const MAX_ROWS = 400;
  const NEAR_END = 80;

  let box: HTMLElement | undefined = $state();
  let from = $state(0);
  let atEnd = $state(true);
  let ready = $state(false);
  let loadingOlder = false;
  let actionError = $state('');
  let saveTimer: ReturnType<typeof setTimeout> | undefined;

  const session = $derived(sessions.value?.sessions.find((s) => s.node === node && s.id === id));
  const folded = $derived(buildRows(conv.items));
  const rows = $derived(conv.live.length
    ? [...folded, ...conv.live.map((l): RowData => ({ kind: 'message', key: l.id, item: { id: l.id, at: Date.now(), kind: 'text', text: l.text }, live: true }))]
    : folded);
  const shown = $derived(rows.slice(from));
  const waiting = $derived(compactsItself(conv.items) ? conv.queued.filter((q) => !isCompact(q.text)) : conv.queued);
  const lastFold = $derived(rows.at(-1)?.kind === 'fold' ? rows.at(-1)!.key : '');
  const percent = $derived(conv.context ? Math.round((conv.context.used / conv.context.limit) * 100) : null);
  const tail = $derived(`${rows.length}:${conv.live.map((l) => l.text.length)}:${waiting.length}:${conv.pending.length}:${rows.at(-1)?.key}:${(rows.at(-1) as { steps?: unknown[] } | undefined)?.steps?.length}`);

  // The turn runs from the last message that came in.
  const turnStart = $derived(conv.items.findLast((it) => it.kind === 'user')?.at ?? null);
  const step = $derived.by(() => { if (conv.task) return conv.task; const r = rows.at(-1); return r?.kind === 'fold' ? r.steps.at(-1)?.title ?? '' : ''; });
  let now = $state(Date.now());
  $effect(() => {
    if (conv.state !== 'busy') return;
    now = Date.now();
    const timer = setInterval(() => { now = Date.now(); }, 1000);
    return () => clearInterval(timer);
  });
  const elapsed = $derived.by(() => {
    if (turnStart === null) return '';
    const s = Math.max(0, Math.floor((now - turnStart) / 1000));
    return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  });

  const isEnd = () => !!box && box.scrollHeight - box.scrollTop - box.clientHeight < NEAR_END;
  const toEnd = () => { if (box) box.scrollTop = box.scrollHeight; };

  function flag(r: RowData, running: boolean): boolean {
    return r.kind === 'fold' && running && r.key === lastFold && conv.state === 'busy';
  }

  // First load: put the reader where they left, else at the end.
  $effect(() => {
    if (!conv.loaded || ready) return;
    void restore();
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
    const target = at >= 0 ? box?.querySelector<HTMLElement>(`[data-key="${CSS.escape(saved!.key!)}"]`) : null;
    if (target && box) box.scrollTop += target.getBoundingClientRect().top - box.getBoundingClientRect().top - (saved?.off ?? 0);
    else toEnd();
    atEnd = isEnd();
  }

  // Follow the end while the reader is there.
  $effect(() => {
    void tail;
    if (ready && atEnd) void tick().then(toEnd);
  });
  $effect(() => {
    if (!box) return;
    const resized = new ResizeObserver(() => { if (ready && atEnd) toEnd(); });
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

  async function keepPosition(change: () => Promise<void> | void) {
    if (!box) return;
    const before = box.scrollHeight - box.scrollTop;
    await change();
    await tick();
    box.scrollTop = box.scrollHeight - before;
  }

  async function earlier() {
    if (loadingOlder || !ready) return;
    loadingOlder = true;
    try {
      if (from > 0) await keepPosition(() => { from = Math.max(0, from - 40); });
      else if (conv.start) await keepPosition(() => conv.loadOlder().then(() => undefined));
    } finally {
      loadingOlder = false;
    }
  }

  function onScroll() {
    if (!box) return;
    atEnd = isEnd();
    if (atEnd && rows.length - from > MAX_ROWS) {
      from = rows.length - START_ROWS;
      void tick().then(toEnd);
    }
    if (box.scrollTop < 500) void earlier();
    clearTimeout(saveTimer);
    saveTimer = setTimeout(savePlace, 250);
  }

  async function act(call: () => Promise<unknown>) {
    actionError = '';
    try { await call(); } catch (e) { actionError = e instanceof ApiError ? e.detail || e.code : 'That did not work'; }
  }

  // The session's plan: the open entry as it is pushed, and the harness's own answer for a closed one.
  const events = fact(ctx.space, 'events');
  const planFact = fact(ctx.space, 'plan');
  const mine = (e: EventEntry | null | undefined) => !!e && e.node === node && e.session === id;
  const openPlan = $derived((events.value ?? []).find((e) => e.kind === 'plan' && mine(e)));
  const plan = $derived(openPlan ?? (mine(planFact.value) ? planFact.value : null));
  const planOpen = $derived(!!openPlan);
  $effect(() => {
    void planOpen;
    ctx.api.plan(node, id).then((p) => ctx.space.set('plan', p.entry)).catch(() => {});
  });

  let switching = $state(false);
  const planning = $derived(session?.plan_mode ?? false);
  async function switchPlan() {
    switching = true;
    await act(() => ctx.api.planMode(node, id, !planning));
    switching = false;
  }

  const model = $derived(conv.model ? `${conv.model}${conv.effort ? `, ${conv.effort}` : ''}` : null);
  $effect(() => ctx.space.set('about', { model, percent }));

  let composer: Composer | undefined = $state();
  let taking = $state(false);
  async function takeBack() {
    taking = true;
    await act(async () => {
      const text = await conv.takeBack();
      if (text) composer?.putBack(text);
      else actionError = 'None of your messages are waiting any more';
    });
    taking = false;
  }

  const stop = () => act(() => ctx.api.interrupt(node, id));
  function sendText(text: string, deliver: Delivery) {
    atEnd = true;
    void conv.send(text, deliver);
  }
</script>

<div class="thread">
  <div class="head">
    <span class="mut">{node} · {session ? harnessLabel[session.platform] : '…'}</span>
    {#if model}<span class="mut">{model}</span>{/if}
    <span class="ctx" title={conv.context ? `${tokens(conv.context.used)} of ${tokens(conv.context.limit)} tokens` : ''}>
      {#if percent !== null}
        <span class="bar" class:warn={percent >= 75} class:bad={percent >= 90}><i style:width="{Math.min(100, percent)}%"></i></span>
        Context {percent}% full
      {:else}
        Context unknown
      {/if}
    </span>
  </div>

  <div class="msgs" bind:this={box} onscroll={onScroll}>
    {#if conv.error && !conv.loaded}
      <p class="empty">{conv.error}</p>
    {:else if !conv.loaded}
      <p class="empty">Loading</p>
    {:else}
      {#if from > 0 || conv.start}<p class="older">Earlier messages load as you scroll up</p>{/if}
      {#each shown as r (r.key)}
        <div class="rw" data-key={r.key}><Row row={r} running={flag(r, true)} {ctx} {node} /></div>
      {:else}
        <p class="empty">No messages yet</p>
      {/each}
      {#each waiting as q (q.at + q.text)}
        {#if q.from === 'agent'}
          <Peer sender={q.sender} text={q.text} note="Waiting, {when(q.at)}" waiting />
        {:else}
          <div class="m waiting"><Said message={q.text} {ctx} {node} /><span class="meta">Waiting, {when(q.at)}</span></div>
        {/if}
      {/each}
      {#if waiting.length}
        <div class="force">
          {#if waiting.some((q) => q.from !== 'agent')}<button disabled={taking} onclick={takeBack}>{taking ? 'Taking back' : 'Take back'}</button>{/if}
          <button onclick={() => act(() => ctx.api.interrupt(node, id))}>Force now</button>
        </div>
      {/if}
      {#each conv.pending as p (p.key)}
        <div class="m sending">
          <Said message={p.text} {ctx} {node} />
          <span class="meta" class:fail={p.status === 'failed'}>
            {p.status === 'failed' ? `Not sent: ${p.error}` : p.status === 'feedback' ? 'Sent as feedback on the plan' : p.status === 'sent' ? 'Sent, waiting for the session' : 'Sending'}
          </span>
          {#if p.status === 'failed'}
            <span class="acts"><button onclick={() => conv.retry(p.key)}>Retry</button><button class="ghost" onclick={() => conv.dismiss(p.key)}>Remove</button></span>
          {/if}
        </div>
      {/each}
    {/if}
  </div>

  {#if actionError}<p class="err" role="alert">{actionError}</p>{/if}
  {#if conv.state === 'busy'}
    <div class="wbar"><i class="beat"></i><span>Working {elapsed}{step ? ` · ${step}` : ''}</span><button class="dng" onclick={stop}>Stop</button></div>
  {/if}
  <div class="pbar" class:quiet={!planning && !plan?.waiting}>
    <button class="sw" class:on={planning} role="switch" aria-checked={planning} disabled={switching || !session || session.state === 'stopped'} onclick={switchPlan}
      title={planning ? 'Leave plan mode with nothing approved' : 'Plan before the next message'}><i></i>Plan</button>
    {#if plan}
      <button class="plink" class:wait={plan.waiting} onclick={() => ctx.space.post('open_event', { entry: plan })}>{plan.title}{plan.waiting ? ' · waiting for you' : ''}</button>
    {/if}
  </div>
  <Composer bind:this={composer} {id} onsend={sendText} {ctx} {node} platform={session?.platform} {planning} onplan={switching || !session || session.state === 'stopped' ? undefined : switchPlan} />
</div>

<style>
  .thread { flex: 1; min-height: 0; display: flex; flex-direction: column; position: relative; }
  .head { display: flex; flex-wrap: wrap; gap: 4px 14px; align-items: center; padding: 6px 12px; border-bottom: 1px solid var(--bd); font-size: 12.5px; flex: none; }
  .ctx { margin-left: auto; display: inline-flex; align-items: center; gap: 8px; color: var(--tx2); }
  .bar { width: 64px; height: 6px; border-radius: 3px; background: var(--s3); overflow: hidden; display: inline-block; }
  .bar i { display: block; height: 100%; background: var(--ac); }
  .bar.warn i { background: var(--warn); }
  .bar.bad i { background: var(--dng); }
  .msgs { flex: 1; min-height: 0; overflow-y: auto; overflow-anchor: none; padding: 16px max(14px, calc((100% - 760px) / 2)) 8px; display: flex; flex-direction: column; gap: 16px; overscroll-behavior: contain; }
  .rw { display: flex; flex-direction: column; }
  .older { text-align: center; color: var(--tx3); font-size: 12px; margin: 0; }
  .m { max-width: 92%; align-self: flex-end; display: flex; flex-direction: column; align-items: flex-end; gap: 4px; }
  .m :global(.b) { padding: 9px 13px; border-radius: 14px; overflow-wrap: anywhere; white-space: pre-wrap; }
  .waiting :global(.b), .sending :global(.b) { background: none; border: 1px dashed var(--bd2); color: var(--tx2); }
  .meta { font-size: 12px; color: var(--tx3); }
  .meta.fail { color: var(--dng); }
  .acts { display: flex; gap: 8px; }
  .force { align-self: flex-end; display: flex; gap: 8px; }
  .err { margin: 0; padding: 6px 12px; color: var(--dng); font-size: 13px; background: var(--s1); }
  .wbar { display: flex; align-items: center; gap: 10px; padding: 6px 12px; border-top: 1px solid var(--bd); background: var(--s1); font-size: 13px; color: var(--tx2); flex: none; }
  .wbar span { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-variant-numeric: tabular-nums; }
  .pbar { display: flex; align-items: center; gap: 10px; padding: 4px 10px 0; border-top: 1px solid var(--bd); background: var(--s1); flex: none; }
  .pbar + :global(.composer) { border-top: 0; }
  /* On a phone the session's header carries the first line, and the composer's menu carries Plan. */
  @media (max-width: 1099px) {
    .head, .pbar.quiet { display: none; }
    .pbar.quiet + :global(.composer) { border-top: 1px solid var(--bd); }
    .wbar { padding: 2px 12px; }
    .wbar button { min-height: 36px; }
  }
  .sw { display: inline-flex; align-items: center; gap: 7px; min-height: 36px; padding: 0 12px 0 10px; border-radius: 18px; color: var(--tx2); font-size: 13px; flex: none; }
  .sw i { width: 8px; height: 8px; border-radius: 50%; background: var(--bd2); }
  .sw.on { color: var(--tx); border-color: var(--agent); }
  .sw.on i { background: var(--agent); }
  .plink { flex: 1; min-width: 0; min-height: 36px; padding: 0 4px; text-align: left; background: none; border: 0; color: var(--tx2); font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; text-decoration: underline; text-decoration-color: var(--bd2); text-underline-offset: 3px; }
  .plink.wait { color: var(--tx); font-weight: 600; }
  .beat { width: 8px; height: 8px; border-radius: 50%; background: var(--ac); flex: none; animation: pulse 1s ease-in-out infinite alternate; }
</style>
