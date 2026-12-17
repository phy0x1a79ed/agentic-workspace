<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError } from '../../lib/api';
  import { fact } from '../../lib/facts.svelte';
  import { ago, harnessLabel, stateLabel, tokens } from '../../lib/format';
  import type { ConvPage, LivePush, ModuleContext, RunState, Work, WorkList } from '../../lib/types';
  import Output from './Output.svelte';
  import Transcript from './Transcript.svelte';

  let { ctx, node, id }: { ctx: ModuleContext; node: string; id: string } = $props();
  const sessions = fact(ctx.space, 'sessions');

  type Facts = Pick<ConvPage, 'state' | 'model' | 'effort' | 'context'>;
  let list = $state<WorkList | null>(null);
  let facts = $state<Facts | null>(null);
  let unsupported = $state(false);
  let error = $state('');
  let detail = $state<Work | null>(null);
  let confirming = $state<string | null>(null);
  let stopError = $state('');
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lastRow = '';

  const session = $derived(sessions.value?.sessions.find((s) => s.node === node && s.id === id));
  const now = $derived<RunState>(facts?.state && facts.state !== 'unknown' ? facts.state : (session?.state ?? 'unknown'));
  const model = $derived(facts?.model ?? session?.model ?? null);
  const effort = $derived(facts?.effort ?? session?.effort ?? null);
  const context = $derived(facts?.context ?? null);
  const percent = $derived(context && context.limit > 0 ? Math.round((context.used / context.limit) * 100) : null);
  const running = $derived((list?.work ?? []).filter((w) => w.state === 'running'));
  const ended = $derived((list?.work ?? []).filter((w) => w.state !== 'running'));
  const counts = $derived({ agent: running.filter((w) => w.kind === 'agent').length, task: running.filter((w) => w.kind === 'task').length });
  const todos = $derived(list?.todos ?? []);
  const live = $derived(detail ? (list?.work.find((w) => w.id === detail!.id) ?? detail) : null);

  function fail(e: unknown): string {
    if (e instanceof ApiError && e.status === 501) { unsupported = true; return ''; }
    return e instanceof ApiError ? e.detail || e.code : 'Could not load';
  }

  async function load() {
    try {
      list = await ctx.api.work(node, id);
      error = '';
    } catch (e) {
      error = fail(e);
    }
    if (!facts) {
      try {
        const p = await ctx.api.read(node, id, { limit: 1 });
        facts = { state: p.state, model: p.model, effort: p.effort, context: p.context };
      } catch { /* the sessions fact still gives the state */ }
    }
  }

  // The chat watches the open session, and its pushes say when this panel is stale. No fast timer.
  function soon() {
    clearTimeout(timer);
    timer = setTimeout(() => void load(), 800);
  }

  const off = ctx.api.onPush((p: LivePush) => {
    if (p.t === 'conv' && p.node === node && p.id === id) {
      facts = { state: p.state, model: p.model, effort: p.effort, context: p.context };
      soon();
    } else if (p.t === 'sessions') {
      const row = JSON.stringify(p.sessions.find((s) => s.node === node && s.id === id) ?? null);
      if (row !== lastRow) { lastRow = row; soon(); }
    }
  });
  onDestroy(() => { off(); clearTimeout(timer); });
  void load();

  async function stop(w: Work) {
    stopError = '';
    try {
      await ctx.api.stopWork(node, id, w.id);
      confirming = null;
      await load();
    } catch (e) {
      stopError = e instanceof ApiError && e.status === 423 ? 'Not unlocked.' : fail(e) || 'Not stopped.';
    }
  }

  const label = (w: Work) => (w.kind === 'agent' ? 'Subagent' : 'Task');
</script>

{#snippet stopper(w: Work)}
  {#if w.can_stop && w.state === 'running'}
    {#if confirming === w.id}
      <span class="ask">Stop this {w.kind === 'agent' ? 'subagent' : 'task'}?</span>
      <button class="dng" onclick={() => stop(w)}>Stop</button>
      <button class="ghost" onclick={() => (confirming = null)}>Keep</button>
    {:else}
      <button class="dng" onclick={() => { confirming = w.id; stopError = ''; }}>Stop</button>
    {/if}
  {/if}
{/snippet}

<div class="status">
  {#if unsupported}
    <p class="empty">Not available for this harness</p>
  {:else if live}
    <div class="dh">
      <button class="ghost back" onclick={() => (detail = null)} aria-label="Back to status">‹ Status</button>
      <b>{label(live)}: {live.title}</b>
      {@render stopper(live)}
    </div>
    {#if stopError}<p class="err" role="alert">{stopError}</p>{/if}
    <div class="dbody">
      {#if live.kind === 'agent'}
        <Transcript {ctx} {node} {id} work={live.id} />
      {:else}
        <Output {ctx} {node} {id} work={live.id} />
      {/if}
    </div>
  {:else}
    <section>
      <h3>State</h3>
      <div class="card">
        <span class="pill {now}"><i></i>{stateLabel[now]}</span>
        <span class="mut sm">{counts.agent + counts.task ? `${counts.agent} ${counts.agent === 1 ? 'subagent' : 'subagents'}, ${counts.task} ${counts.task === 1 ? 'task' : 'tasks'} running` : 'No background work'}</span>
      </div>
    </section>
    <section>
      <h3>Context</h3>
      <div class="card">
        {#if percent !== null && context}
          <div class="bar" class:w={percent >= 70} class:d={percent >= 85}><i style:width="{Math.min(100, percent)}%"></i></div>
          <div class="lb"><span>{percent}% full</span><span>{tokens(context.used)} of {tokens(context.limit)} tokens</span></div>
        {:else}
          <span class="mut">Not reported</span>
        {/if}
      </div>
    </section>
    <section>
      <h3>Running ({running.length})</h3>
      <div class="card">
        {#each running as w (w.id)}
          <div class="sub">
            <button class="go" onclick={() => (detail = w)}>
              <b>{label(w)}: {w.title}</b>
              <small>{w.detail ?? ''}{w.started_at ? `${w.detail ? ' · ' : ''}started ${ago(w.started_at)}` : ''}</small>
            </button>
            {@render stopper(w)}
          </div>
        {:else}
          <span class="mut">{error || 'No subagents or tasks.'}</span>
        {/each}
        {#if stopError}<p class="err" role="alert">{stopError}</p>{/if}
      </div>
      {#if ended.length}
        <details class="ended">
          <summary>Ended ({ended.length})</summary>
          <div class="card">
            {#each ended as w (w.id)}
              <div class="sub">
                <button class="go" onclick={() => (detail = w)}>
                  <b>{label(w)}: {w.title}</b>
                  <small>{w.state === 'done' ? 'Done' : w.state === 'failed' ? 'Failed' : 'Stopped'}{w.ended_at ? ` ${ago(w.ended_at)}` : ''}</small>
                </button>
              </div>
            {/each}
          </div>
        </details>
      {/if}
    </section>
    <section>
      <h3>To do</h3>
      <div class="card">
        {#each todos as t (t.id)}
          <div class="td {t.state}"><i>{t.state === 'completed' ? '✓' : ''}</i><span>{t.text}</span></div>
        {:else}
          <span class="mut">Nothing listed.</span>
        {/each}
      </div>
    </section>
    <section>
      <h3>Model</h3>
      <div class="card">
        <div class="kv"><span>Harness</span><b>{session ? harnessLabel[session.platform] : '…'}</b></div>
        <div class="kv"><span>Model</span><b>{model ?? 'Unknown'}</b></div>
        <div class="kv"><span>Effort</span><b>{effort ?? 'Unknown'}</b></div>
        <div class="kv"><span>Machine</span><b>{node}</b></div>
      </div>
    </section>
    <button class="ghost refresh" onclick={() => void load()}>Refresh</button>
  {/if}
</div>

<style>
  .status { padding: 12px; overflow-y: auto; flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 14px; }
  section h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--tx2); margin: 0 0 8px; }
  .card { background: var(--s1); border: 1px solid var(--bd); border-radius: 12px; padding: 12px; }
  .card > .pill { margin-right: 8px; }
  .bar { height: 8px; background: var(--s3); border-radius: 4px; overflow: hidden; }
  .bar i { display: block; height: 100%; background: var(--ac); }
  .bar.w i { background: var(--warn); }
  .bar.d i { background: var(--dng); }
  .lb { display: flex; justify-content: space-between; gap: 8px; font-size: 12px; color: var(--tx2); margin-top: 6px; flex-wrap: wrap; }
  .kv { display: flex; justify-content: space-between; gap: 12px; padding: 6px 0; border-bottom: 1px solid var(--bd); font-size: 14px; }
  .kv:last-child { border: 0; }
  .kv b { overflow-wrap: anywhere; text-align: right; }
  .sub { display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--bd); min-height: 56px; padding: 4px 0; flex-wrap: wrap; }
  .sub:last-child { border: 0; }
  .go { flex: 1; min-width: 140px; text-align: left; background: none; border: 0; padding: 4px 0; min-height: 44px; border-radius: 0; }
  .go b { display: block; font-size: 14px; overflow-wrap: anywhere; }
  .go small { color: var(--tx2); overflow-wrap: anywhere; }
  .ask { font-size: 13px; color: var(--tx2); }
  .ended { margin-top: 8px; }
  .ended summary { cursor: pointer; padding: 10px 2px; color: var(--tx2); font-size: 14px; }
  .td { display: flex; gap: 10px; padding: 7px 0; align-items: flex-start; }
  .td i { width: 20px; height: 20px; border-radius: 50%; border: 2px solid var(--bd2); flex: none; margin-top: 1px; display: grid; place-items: center; font-style: normal; font-size: 12px; }
  .td span { overflow-wrap: anywhere; min-width: 0; }
  .td.completed i { background: var(--ok); border-color: var(--ok); color: #fff; }
  .td.completed span { color: var(--tx3); text-decoration: line-through; }
  .td.in_progress i { border-color: var(--ac); background: radial-gradient(var(--ac) 40%, transparent 45%); }
  .refresh { align-self: center; }
  .dh { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .dh b { flex: 1; min-width: 120px; overflow-wrap: anywhere; font-size: 14px; }
  .dbody { display: flex; flex-direction: column; gap: 8px; min-height: 0; flex: 1; }
  .err { color: var(--dng); font-size: 13px; margin: 6px 0 0; }
</style>
