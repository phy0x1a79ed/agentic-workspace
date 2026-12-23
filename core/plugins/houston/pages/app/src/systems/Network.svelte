<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { timeOf } from '../lib/format';
  import { xy } from '../lib/geometry';
  import { marks } from '../lib/icons';
  import type { Coarse } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import { GROUPS, hour, isKey, jobRow, lately, openJobs, pairs, places, problems, serviceName, silentSince, tiers, ways, type Place, type Tiers, type Way } from './data';
  import { facts, sessionName } from './facts.svelte';
  import { arcs, bend, middle, pol, ring, wire } from './ring';

  let machine = $state('');
  let chosen = $state.raw<string[]>([]);

  const at = $derived(places(app.fleet, facts.settings.groups, facts.now));
  const all = $derived(ways(app.fleet));
  const names = $derived(new Set(at.map((p) => p.name)));
  const lines = $derived(pairs(all).filter((p) => names.has(p.a) && names.has(p.b)));
  const map = $derived(ring(at, lines));
  const jobs = $derived(openJobs(facts.jobs).map((j) => jobRow(j, facts.now, names)));
  const here = $derived(at.find((p) => p.name === machine));
  const troubles = $derived(problems(app.fleet, at, facts.now));
  /** What waits for the person and has no session on the list to show it. */
  const lost = $derived(app.open.filter((e) => e.waiting && !app.sessions.some((s) => s.id === e.session)));

  const mine = (n: string) => jobs.filter((j) => chosen.includes(j.job.id) && (j.from === n || j.to === n)).length > 0;
  const out = (a: string, b: string) => { const l = lines.find((p) => (p.a === a && p.b === b) || (p.a === b && p.b === a)); return l && (l.a === a ? l.ab : l.ba); };
  const linked = (n: string) => (chosen.length ? mine(n) : !machine || n === machine || !!out(machine, n));

  function load(p: Place): Tiers | null {
    const l = p.provider?.load;
    const of = (n: number) => (100 * n) / l!.total, sent = l?.jobs ?? 0;
    if (l && l.total) return tiers(of(l.mine + l.others), of(sent), of(l.mine - sent), l.at);
    const held = p.node && !p.state ? facts.history?.nodes[p.name]?.samples : undefined;
    const past = held?.length ? hour(held, facts.history!.at) : [];
    const now = (f: (s: Coarse) => number | null | undefined) => lately(past.map((s) => (s && f(s)) ?? null), 119);
    const cpu = past.length ? now((s) => s.cpu) : null;
    return cpu === null ? null : tiers(cpu, now((s) => s.work?.jobs) ?? 0, now((s) => s.work?.agents) ?? 0, null);
  }
  const TIERS = [['jobs', 'Outsourced', 'var(--ac)'], ['agents', 'Agents and awm', 'var(--ok)'], ['rest', 'Everything else', '#77756e']] as const;
  const share = (n: number) => `${n.toFixed(n < 1 && n >= .05 ? 1 : 0)}%`;
  function parts(l: Tiers) {
    let from = 0;
    return TIERS.map(([k, name, color]) => ({ name, color, from, to: (from += l[k]) }));
  }
  const tint = (k: string) => (k === 'service' ? '#8a8880' : '#fff');

  const NOT: Record<Way['state'], string> = { up: '', down: ' (no answer)', signed_out: ' (logged out)', off: ' (not connected)' };
  const ends = (f: (w: Way) => boolean, end: 'from' | 'to') => all.filter(f).map((w) => w[end] + NOT[w.state]).join(', ');
  function canRun(p: Place): string {
    if (!p.node) return p.provider ? `Batch jobs, ${p.provider.slots} at once` : '';
    const h = [...new Set(app.accounts.filter((a) => a.node === p.name && a.ok).map((a) => marks[a.platform].name))];
    const own = p.node.providers.find((x) => !x.ssh);
    return [...h, ...(own?.cpus ? [`${own.cpus} cores`] : []), ...(own?.mem_mb ? [`${Math.round(own.mem_mb / 1024)} GB memory`] : [])].join(', ');
  }
  const keys = (p: Place) => (p.node?.services ?? []).filter((s) => isKey(s.service) && s.enabled).map((s) => serviceName(s.service)).join(', ');
  const trouble = $derived(troubles.filter((t) => t.name === machine));
  /** A machine that holds the login of a cluster, to open a terminal there. */
  const holder = $derived(here?.state === 'login' ? all.find((w) => w.to === machine && w.state === 'signed_out')?.from : undefined);

  function pick(n: string) { chosen = []; machine = n === machine ? '' : n; }
  function choose(ids: string[]) { chosen = ids.join() === chosen.join() ? [] : ids; machine = ''; }
  const senders = (rows: typeof jobs) => [...new Set(rows.map((j) => j.job.caller?.session ?? j.from))];
  const who = (j: (typeof jobs)[number]) => j.job.caller?.session ?? j.from;
  const busy = (ps: { running: number; slots: number }[]) => `${ps.reduce((a, p) => a + p.running, 0)} of ${ps.reduce((a, p) => a + p.slots, 0)} slots busy`;
  const providers = $derived([...new Map((app.fleet?.nodes ?? []).filter((n) => silentSince(n) === null).flatMap((n) => n.providers ?? []).map((p) => [p.id, p])).values()]);
  const own = $derived(providers.find((p) => p.id === machine));
  const id = $props.id();
</script>

{#snippet swatch(k: string)}<svg viewBox="0 0 24 10"><path fill={tint(k)} stroke="none" d={here ? 'M1 4.4L14 4L23 1.8V8.2L14 6L1 5.6Z' : 'M1 4.2H23V5.8H1Z'} /></svg>{/snippet}
{#snippet along(key: string, text: string, r: number, a: number, w: number, css: string)}
  {@const low = Math.sin(a) > .05}
  <path id="{id}-{key}" d={low ? bend(r + 9, a + w, a - w) : bend(r, a - w, a + w)} stroke="none" fill="none" />
  <text class={css}><textPath href="#{id}-{key}" startOffset="50%" text-anchor="middle">{text}</textPath></text>
{/snippet}
{#snippet work(rows: typeof jobs)}
  {#each senders(rows) as s (s)}
    {@const its = rows.filter((j) => who(j) === s)}
    {@const ids = its.map((j) => j.job.id)}
    <button class="job sender" aria-pressed={ids.every((i) => chosen.includes(i))} onclick={() => choose(ids)}>{its[0].job.caller?.session ? sessionName(s) : s}</button>
    {#each its as j (j.job.id)}
      <button class="job" aria-pressed={chosen.includes(j.job.id)} onclick={() => choose([j.job.id])}><span>{j.job.title}<em>on {j.to || 'any machine'} for {j.from}</em></span><small><span>{j.say}</span></small>{#if !j.waiting && j.share}<span class="g"><i class="c" style:width="{j.share}%"></i></span>{/if}</button>
    {/each}
  {/each}
{/snippet}
{#snippet fact(t: string, v: string)}{#if v}<h4>{t}</h4><p>{v}</p>{/if}{/snippet}

{#if app.fleet}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="net" onclick={(e) => { if (!(e.target as Element).closest('button')) { machine = ''; chosen = []; } }}>
    <svg viewBox="10 10 340 340">
      {#each arcs(at) as g (g.group)}
        <path d={bend(146, g.a + .03, g.b - .03)} fill="none" stroke="#77756e" stroke-width="2" />
        {@render along(`g-${g.group}`, GROUPS.find(([k]) => k === g.group)![1], 152, (g.a + g.b) / 2, .7, 'gr')}
      {/each}
      <clipPath id="{id}-in"><circle cx="180" cy="180" r="118.7" /></clipPath>
      <g clip-path="url(#{id}-in)">
        {#each [...map.wires].sort((a, b) => Number(a.key === 'user') - Number(b.key === 'user')) as w (w.a + w.b)}
          {@const back = w.b === machine}
          {@const way = here && (w.a === machine || back) ? (back ? w.ba : w.ab) : undefined}
          <path fill={tint(way ?? w.key)} stroke="none" opacity={chosen.length || (here && !way) ? .07 : 1} d={back ? wire(w.v, w.u, !!way) : wire(w.u, w.v, !!way)} />
        {/each}
      </g>
      {#each at as p (p.name)}
        {@const a = map.at.get(p.name)!}
        {@const w = map.slice * .43}
        {@const d = Math.sin(a) > .05 ? -1 : 1}
        {@const l = load(p)}
        <g fill="none" stroke-width="7" opacity={linked(p.name) ? 1 : .25}>
          <path d={bend(122, a - d * w, a + d * w)} stroke="var(--s3)" />
          {#each l ? parts(l) : [] as t (t.name)}{#if t.to - t.from > .5}<path d={bend(122, a + d * w * (t.from / 50 - 1), a + d * w * (t.to / 50 - 1))} stroke={t.color} />{/if}{/each}
        </g>
      {/each}
      {#each jobs.filter((j) => chosen.includes(j.job.id) && map.at.has(j.to) && map.at.has(j.from) && j.to !== j.from) as j, k (j.job.id)}
        {@const p = pol(117, map.at.get(j.to)!)}
        {@const q = pol(117, map.at.get(j.from)!)}
        <path d="M{xy(p)}Q{xy(middle(p, q, k))} {xy(q)}" fill="none" stroke="var(--ac)" stroke-width="4" class="go" class:hold={j.waiting} stroke-dasharray="1 9" />
      {/each}
      {#each at as p (p.name)}{@render along(p.name, p.name, 130, map.at.get(p.name)!, map.slice * .75, `${{ '': '', down: 'down', login: 'login', off: 'zz' }[p.state]} ${p.name === machine ? 'on' : ''} ${linked(p.name) ? '' : 'far'}`)}{/each}
    </svg>
    {#each at as p (p.name)}{@const [x, y] = pol(130, map.at.get(p.name)!)}<button aria-pressed={p.name === machine} aria-label="{p.name}{{ '': '', down: ', no answer', login: ', logged out', off: ', off' }[p.state]}" style="left:{(x - 10) / 3.4}%;top:{(y - 10) / 3.4}%" onclick={() => pick(p.name)}></button>{/each}
  </div>
  <div class="key"><span>{@render swatch('user')}SSH login</span><span>{@render swatch('service')}service only</span></div>
  <div class="key">{#each TIERS as [k, name, color] (k)}<span><b style:background={color}></b>{name}</span>{/each}</div>

  {#if here}
    {@const l = load(here)}
    <div class="what">
      <h3>{here.name}</h3>
      {#each trouble as t (t.text)}<p class:bad={t.bad} class:warn={!t.bad}>{t.text}</p>{/each}
      {#if l}
        <div class="lab2"><span>{here.provider && !here.node ? 'Cluster' : 'Load'}</span><span>{share(l.jobs + l.agents + l.rest)}</span></div>
        <div class="g g2">{#each parts(l) as t (t.name)}<i style:width="{t.to - t.from}%" style:background={t.color}></i>{/each}</div>
        <p class="note">{parts(l).map((t) => `${t.name} ${share(t.to - t.from)}`).join(', ')}{l.at === null ? '' : `. Checked at ${timeOf(l.at)}`}</p>
      {/if}
      {@render fact('Logs in to', ends((w) => w.from === machine && w.key === 'user', 'to'))}
      {@render fact('Uses services on', ends((w) => w.from === machine && w.key === 'service', 'to'))}
      {@render fact('Reached from', [...new Set(ends((w) => w.to === machine, 'from').split(', '))].join(', '))}
      {#if own}<h4>Outsourced work</h4><p>{busy([own])}</p>{@render work(jobs.filter((j) => j.to === machine))}{/if}
      {@render fact('Can run', canRun(here))}
      {@render fact('Key systems on it', keys(here))}
      <h4>Group</h4>
      <div class="chips">{#each GROUPS as [g, name] (g)}<button class:on={here.group === g} aria-pressed={here.group === g} onclick={() => facts.move(here.name, g)}>{name}</button>{/each}</div>
      {#if holder}<button class="term" onclick={() => app.openShell({ node: holder, name: holder })}><Icon name="term" />Log in from {holder}</button>
      {:else if here.node && !here.state}
        <button class="term" onclick={() => app.openFresh({ on: here.name })}><Icon name="plus" />New session here</button>
        <button class="term" onclick={() => app.openShell({ node: here.name, name: here.name })}><Icon name="term" />Open terminal</button>
      {/if}
    </div>
  {:else}
    <div class="what">
      {#each lost as e (e.id)}<button class="sv warn" onclick={() => app.push({ kind: 'entry', id: e.id })}><i></i>{e.title}<span>waits for you</span></button>{/each}
      {#each troubles as t (t.name + t.text)}<div class="sv" class:bad={t.bad} class:warn={!t.bad}><i></i>{t.name}<span>{t.text}</span></div>{/each}
      <div class="lab2"><span>Outsourced work</span><span>{busy(providers)}</span></div>
      {@render work(jobs)}
      {#if !jobs.length}<p class="note">Nothing is running</p>{/if}
    </div>
  {/if}
{:else}<p class="note">Loading</p>{/if}
