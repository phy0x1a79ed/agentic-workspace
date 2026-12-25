<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { dated, span, tokens } from '../lib/format';
  import type { Todo, Work } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import EndShell from './EndShell.svelte';

  const session = $derived(app.session);
  const { context, percent, week: quota } = $derived(app);
  const credit = $derived(app.accounts.find((a) => a.node === session?.node && a.platform === session?.platform)?.credit);
  const todos = $derived(app.work?.todos ?? []);
  const earlier = $derived(app.work?.earlier ?? []);
  const done = $derived(todos.filter((t) => t.state === 'completed').length);
  const place = $derived(session?.project ? `${session.project}${session.scope ? `/${session.scope}` : ''}` : 'lobby');
  const groups = $derived([['Agents', 'agent'], ['Commands', 'task']].map(([title, kind]) => {
    const all = (app.work?.work ?? []).filter((w) => w.kind === kind);
    return { title, live: all.filter((w) => w.state === 'running'), over: all.filter((w) => w.state !== 'running') };
  }));
  const at = $derived(app.selected && { node: app.selected.node, name: `${place} on ${app.selected.node}`, project: session?.project ?? 'lobby', scope: session?.scope ?? undefined, cwd: session?.cwd ?? undefined });
  /** Whether the workspace's terminal has a shell that runs, asked again when the terminal opens or closes. */
  let shelled = $state(false);
  const which = $derived(at && JSON.stringify([at.node, at.project, at.scope]));
  $effect(() => {
    const open = app.tty;
    if (!which || !session) { shelled = false; return; }
    let stale = false;
    const [node, project, scope] = JSON.parse(which);
    void app.api.shell({ node, project, scope }).then((s) => { if (!stale) shelled = s.running || open; }).catch(() => { if (!stale) shelled = false; });
    return () => { stale = true; };
  });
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

{#snippet todo(t: Todo)}
  <div class="td" class:ok={t.state === 'completed'} class:now={t.state === 'in_progress'}><i>{#if t.state === 'completed'}<Icon name="tick" />{/if}</i>{t.text}</div>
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
  {#each todos as t (t.id)}{@render todo(t)}{/each}
  {#if earlier.length}
    {#if past.includes('todos')}
      {#each earlier as list, i (earlier.length - i)}
        <h3 class="sp2">Earlier<span>{list.length} done</span></h3>
        {#each list as t (t.id)}{@render todo(t)}{/each}
      {/each}
    {:else}<button class="ln dim" onclick={() => (past = [...past, 'todos'])}>Earlier: {earlier.flat().length} done</button>{/if}
  {/if}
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
<div class="terms">
  <button class="term" onclick={() => { app.openShell(at!); if (!app.desk) app.show(''); }}><Icon name="term" />{shelled ? 'Back to the terminal' : 'Open terminal in workspace'}</button>
  {#if shelled}<EndShell at={at!} onend={() => { shelled = false; app.tty = false; }} />{/if}
</div>
