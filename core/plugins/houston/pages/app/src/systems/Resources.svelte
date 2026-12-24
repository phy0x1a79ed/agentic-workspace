<script lang="ts">
  import { ago as since } from '../lib/format';
  import { app } from '../lib/state.svelte';
  import type { Coarse, FleetNode, Hog } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import { area, bytes, flow, hour, isOff, lately, line, lost, pct, silentSince, SLOTS } from './data';
  import { facts, sessionName } from './facts.svelte';

  const CPU = '#5c9dff', HOT = '#ff7a7a', MEM = '#3f3e3a', FLAT = '#5b5a55';
  let open = $state('');
  /** The moment under the line, and the machine whose chart was touched. */
  let cut = $state<{ at: number; node: string } | null>(null);

  const at = $derived(facts.history?.at ?? facts.now);
  const STEP = 3600e3 / SLOTS;
  const place = $derived(cut ? Math.max(0, SLOTS - 1 - Math.round((at - cut.at) / STEP)) : SLOTS - 1);
  const minutes = $derived(Math.round(((SLOTS - 1 - place) * STEP) / 60e3));

  const machines = $derived((app.fleet?.nodes ?? []).map((n) => {
    const held = facts.history?.nodes[n.node];
    return { n, name: n.node, old: !held, slots: hour(held?.samples ?? [], at), off: isOff(n, facts.now), quiet: silentSince(n) };
  }));

  type Pick = (s: Coarse) => number | null | undefined;
  const list = (slots: (Coarse | null)[], f: Pick) => slots.map((s) => (s ? f(s) ?? null : null));
  /** A chart shows the shape of its hour, so the busiest moment is the full height, from a floor that keeps noise small. */
  const share = (v: (number | null)[], floor: number) => { const top = Math.max(floor, ...v.map((x) => x ?? 0)); return v.map((x) => (x === null ? null : (100 * x) / top)); };
  const NET = 1e6, DISK = 20e6;
  /** The full width of a bar, the same on every machine: a gigabit down, a tenth of it up, and a fast SATA drive. */
  const FULL = { down: 125e6, up: 12.5e6, disk: 500e6 };
  const wide = (v: number | null, full: number) => (v === null ? null : Math.min(100, (100 * v) / full));
  const down: Pick = (s) => s.net?.down, up: Pick = (s) => s.net?.up;
  const drive = (name: string): Pick => (s) => { const d = s.drives?.find((v) => v.name === name); return d ? flow(d) : null; };
  const disks: Pick = (s) => { const v = (s.drives ?? []).map(flow).filter((x) => x !== null); return v.length ? v.reduce((a, b) => a + b, 0) : null; };
  const rate = (v: number | null) => (v === null ? '' : `${bytes(v)}/s`);
  const last = (slots: (Coarse | null)[]) => slots.filter((s) => s).at(-1) ?? null;

  function hogs(s: Coarse): Hog[] {
    const all = s.mem?.total ?? 1;
    return [...(s.top ?? [])].sort((a, b) => Math.max(b.cpu / 100, b.mem / all) - Math.max(a.cpu / 100, a.mem / all)).slice(0, 4);
  }
  function touch(e: PointerEvent, node: string) {
    if (e.type === 'pointermove' && !e.buttons) return;
    const b = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const i = Math.max(0, Math.min(SLOTS - 1, Math.floor(((e.clientX - b.left) / b.width) * SLOTS)));
    cut = { at: at - (SLOTS - 1 - i) * STEP, node };
  }
  function key(e: KeyboardEvent, node: string) {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (by) { e.preventDefault(); cut = { at: at - (SLOTS - 1 - Math.max(0, Math.min(SLOTS - 1, place + by))) * STEP, node }; }
  }
  const role = (n: FleetNode) => n.role ?? '';
  const quiet = (since: number) => Math.max(1, Math.round((facts.now - since) / 60e3));
</script>

{#snippet chart(node: string, layers: { v: (number | null)[]; color: string; fill?: boolean }[], gone: number, low = false)}
  <div class="ch" class:lo={low} role="slider" tabindex="0" aria-label="The last hour of {node}" aria-valuemin="-60" aria-valuemax="0" aria-valuenow={-minutes} aria-valuetext={minutes ? `${minutes} min ago` : 'now'}
    onpointerdown={(e) => touch(e, node)} onpointermove={(e) => touch(e, node)} onkeydown={(e) => key(e, node)}>
    <svg viewBox="0 0 {SLOTS} 100" preserveAspectRatio="none" aria-hidden="true">
      {#each layers as l, i (i)}{#if l.fill}<path fill={l.color} d={area(l.v)} />{:else}<path fill="none" stroke={l.color} stroke-width="1.8" d={line(l.v)} />{/if}{/each}
    </svg>
    {#if gone}<div class="nil" style:width="{gone * 100}%"></div>{/if}<u></u>
  </div>
{/snippet}
{#snippet bar(name: string, share: number | null, say: string, limit = false)}
  <div><p>{name}<b>{say}</b></p><div class="g" class:nil={share === null}>{#if share !== null}<i class={limit && share > 85 ? 'hi' : 'ok2'} style:width="{share}%"></i>{/if}</div></div>
{/snippet}

<div class="res" class:cut={!!cut} style:--x={(place + .5) / SLOTS}>
  <div class="when"><span>{cut ? (minutes ? `${minutes} min ago` : 'Now') : 'Last hour. Touch a chart to go back.'}</span>{#if cut}<button onclick={() => (cut = null)}>Back to now</button>{/if}</div>
  {#if facts.historyError}<p class="note">The history did not load: {facts.historyError}</p>{/if}
  {#each machines as m (m.name)}
    {#if m.off}
      <div class="mc"><button disabled><b>{m.name}</b><small>{role(m.n)}, off {m.quiet ? `since ${since(m.quiet)}` : ''}</small></button></div>
    {:else}
      {@const s = m.slots[place]}
      {@const gone = lost(m.slots)}
      {@const shape = last(m.slots)}
      {@const gpu = shape?.gpus?.[0]}
      {@const isOpen = open === m.name}
      <div class="mc">
        <button aria-expanded={isOpen} onclick={() => (open = isOpen ? '' : m.name)}><b>{m.name}</b>{#if m.quiet !== null}<small class="gone">silent for {quiet(m.quiet)} min</small>{:else}<small>{role(m.n)}</small>{/if}<Icon name="chev" /></button>
        {#if m.old}<p class="note">No history yet. This machine runs an older build.</p>
        {:else}
          <div class="vals">
            {#if s}<span class="m">{s.cpu == null ? '' : `CPU ${s.cpu.toFixed(0)}%`}</span><span>{s.mem ? `Memory ${(s.mem.used / 2 ** 30).toFixed(0)} of ${(s.mem.total / 2 ** 30).toFixed(0)} GB` : ''}</span><span class="t">{s.cpu_temp == null ? '' : `${s.cpu_temp.toFixed(0)}°C`}</span>
            {:else}<span>No signal</span>{/if}
          </div>
          {@render chart(m.name, [{ v: list(m.slots, (x) => pct(x.mem?.used, x.mem?.total)), color: MEM, fill: true }, { v: list(m.slots, (x) => x.cpu), color: CPU }, { v: list(m.slots, (x) => x.cpu_temp), color: HOT }], gone)}
          {#if !isOpen}
            {@const got = s ? lately(list(m.slots, down), place) : null}
            {@const sent = s ? lately(list(m.slots, up), place) : null}
            {@const disk = s ? lately(list(m.slots, disks), place) : null}
            <div class="bars">
              <div class="two"><p>Net<b>{got === null ? '' : `↓${bytes(got)} ↑${bytes(sent ?? 0)}`}</b></p>
                {#each [wide(got, FULL.down), wide(sent, FULL.up)] as share, i (i)}<div class="g" class:nil={share === null}>{#if share !== null}<i class="ok2" style:width="{share}%"></i>{/if}</div>{/each}
              </div>
              {@render bar('Disk', wide(disk, FULL.disk), rate(disk))}
              {#if gpu?.mem_total}{@const used = lately(list(m.slots, (x) => x.gpus?.[0]?.mem_used), place)}{@render bar('GPU', s ? pct(used ?? undefined, gpu.mem_total) : null, s && used !== null ? `${(used / 2 ** 30).toFixed(0)}/${(gpu.mem_total / 2 ** 30).toFixed(0)} GB` : '', true)}{/if}
            </div>
          {/if}
          {#if cut?.node === m.name && s}
            <div class="hog">
              {#each hogs(s) as h, i (i)}
                <div>{h.name}<span>{h.cpu >= 5 ? `${h.cpu.toFixed(0)}% CPU · ` : ''}{bytes(h.mem)}</span></div>
                {#if h.session}{@const live = app.sessions.find((x) => x.id === h.session)}<small>{#if live}<button onclick={() => app.select({ node: live.node, id: live.id })}>{live.name}</button>{:else}{sessionName(h.session)}{/if}</small>{/if}
              {/each}
            </div>
          {/if}
          {#if isOpen}
            <div class="lab2"><span>Download</span><span>{s ? rate(s.net?.down ?? null) : ''}</span></div>{@render chart(m.name, [{ v: share(list(m.slots, down), NET), color: FLAT, fill: true }], gone, true)}
            <div class="lab2"><span>Upload</span><span>{s ? rate(s.net?.up ?? null) : ''}</span></div>{@render chart(m.name, [{ v: share(list(m.slots, up), NET), color: FLAT, fill: true }], gone, true)}
            {#each shape?.gpus ?? [] as g, i (i)}
              {@const now = s?.gpus?.[i]}
              <div class="lab2"><span>{g.name ?? 'Graphics card'}</span><span>{now ? `${now.util == null ? '' : `Load ${now.util.toFixed(0)}% · `}${now.mem_total ? `Memory ${((now.mem_used ?? 0) / 2 ** 30).toFixed(0)} of ${(now.mem_total / 2 ** 30).toFixed(0)} GB` : ''}` : ''}</span></div>
              {@render chart(m.name, [{ v: list(m.slots, (x) => pct(x.gpus?.[i]?.mem_used, x.gpus?.[i]?.mem_total)), color: MEM, fill: true }, { v: list(m.slots, (x) => x.gpus?.[i]?.util), color: CPU }], gone, true)}
            {/each}
            {#each shape?.drives ?? [] as d (d.name)}
              {@const used = pct(d.used, d.size) ?? 0}
              <div class="lab2"><span>{d.label ?? d.name}</span><span>{bytes(d.size - d.used)} free</span></div>
              <div class="g room"><i class={used > 85 ? 'hi' : 'ok2'} style:width="{used}%"></i></div>
              {@render chart(m.name, [{ v: share(list(m.slots, drive(d.name)), DISK), color: FLAT, fill: true }], gone, true)}
            {/each}
          {/if}
        {/if}
      </div>
    {/if}
  {:else}<p class="note">Loading</p>{/each}
</div>
