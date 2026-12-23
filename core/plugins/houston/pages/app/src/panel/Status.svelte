<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { dated, span, tokens } from '../lib/format';
  import { forecast } from '../lib/quota';
  import type { Work } from '../lib/types';
  import Icon from '../ui/Icon.svelte';

  const conv = $derived(app.conv);
  const session = $derived(app.session);
  const context = $derived(conv?.context ?? null);
  const percent = $derived(context ? Math.min(100, Math.round((context.used / context.limit) * 100)) : null);
  const quota = $derived(forecast(app.quota(session?.platform, conv?.model ?? session?.model)));
  const credit = $derived(app.accounts.find((a) => a.node === session?.node && a.platform === session?.platform)?.credit);
  const todos = $derived(app.work?.todos ?? []);
  const done = $derived(todos.filter((t) => t.state === 'completed').length);
  const place = $derived(session?.project ? `${session.project}${session.scope ? `/${session.scope}` : ''}` : 'lobby');
  const groups = $derived([['Agents', 'agent'], ['Commands', 'task']].map(([title, kind]) => {
    const all = (app.work?.work ?? []).filter((w) => w.kind === kind);
    return { title, live: all.filter((w) => w.state === 'running'), over: all.filter((w) => w.state !== 'running') };
  }));
  let paced = $state(false);
  let past = $state<string[]>([]);

  let now = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => { now = Date.now(); }, 30_000);
    return () => clearInterval(timer);
  });
  const ending: Record<Work['state'], string> = { running: '', done: 'done', failed: 'failed', stopped: 'stopped' };
  const lower = (s: string) => s[0].toLowerCase() + s.slice(1);
</script>

{#snippet item(w: Work)}
  <button class="ln" onclick={() => app.push({ kind: 'work', work: w })}><b>{w.title}</b><span>{w.state === 'running' ? (w.started_at ? span(now - w.started_at) : '') : ending[w.state]}</span><Icon name="chev" /></button>
{/snippet}

<div class="mt"><b>Context</b><span>{context ? `${percent}%, ${tokens(context.used)} of ${tokens(context.limit)}` : 'not known yet'}</span></div>
<div class="g g2"><i class="c" style:width="{percent ?? 0}%"></i></div>
{#if quota}
  <button class="mt" id="why" aria-expanded={paced} onclick={() => (paced = !paced)}><b>Weekly quota</b><span class:hot={quota.hot}>{quota.used}%, {lower(quota.say)}</span></button>
  <div class="g g2"><i class="q" style:width="{quota.used}%"></i><i class="t" class:hot={quota.hot} style:width="{quota.ahead}%"></i></div>
  {#if paced}<p class="note">{quota.pace}</p>{/if}
{:else if credit}
  <div class="mt gap"><b>Credit</b><span>${credit.left.toFixed(2)} left of ${credit.total.toFixed(0)}</span></div>
  <div class="g g2"><i class="q" style:width="{credit.total ? 100 - (100 * credit.left) / credit.total : 0}%"></i></div>
{/if}
{#if todos.length}
  <h3 class="sp2">To do<span>{done} of {todos.length} done</span></h3>
  {#each todos as t (t.id)}
    <div class="td" class:ok={t.state === 'completed'} class:now={t.state === 'in_progress'}><i>{#if t.state === 'completed'}<Icon name="tick" />{/if}</i>{t.text}</div>
  {/each}
{/if}
{#each groups as g (g.title)}
  {#if g.live.length || g.over.length}
    <h3 class="sp2">{g.title}<span>{g.live.length} running</span></h3>
    {#each g.live as w (w.id)}{@render item(w)}{/each}
    {#if g.over.length}
      {#if past.includes(g.title)}{#each g.over as w (w.id)}{@render item(w)}{/each}
      {:else}<button class="ln dim" onclick={() => (past = [...past, g.title])}>{g.over.length} ended</button>{/if}
    {/if}
  {/if}
{/each}
{#if app.workError}<p class="note">{app.workError}</p>{/if}
<h3>Session</h3>
<div class="ln"><span>Scope</span>{place}</div>
<div class="ln"><span>Machine</span>{app.selected?.node}</div>
{#if session?.started_at}
  <div class="ln"><span>Started</span>{dated(session.started_at)}</div>
  {#if session.state !== 'stopped'}<div class="ln"><span>Run time</span>{span(now - session.started_at)}</div>{/if}
{/if}
<button class="term" onclick={() => { const s = app.selected!; app.openFresh({ on: s.node, parent: { ...s, name: session?.name ?? 'this session' } }); }}><Icon name="fork" />Seed new session</button>
<button class="term" onclick={() => { app.openShell({ node: app.selected!.node, name: `${place} on ${app.selected!.node}`, project: session?.project ?? 'lobby', scope: session?.scope ?? undefined, cwd: session?.cwd ?? undefined }); if (!app.desk) app.show(''); }}><Icon name="term" />Open terminal in workspace</button>
