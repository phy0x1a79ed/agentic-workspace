<script lang="ts">
  import { ApiError } from '../../lib/api';
  import { fact } from '../../lib/facts.svelte';
  import { store, when } from '../../lib/format';
  import type { HarnessRow, ModelRow, ModuleContext } from '../../lib/types';

  let { ctx }: { ctx: ModuleContext } = $props();
  const HOME = 'mizar';
  const memory = store('houston.new');
  const last: { node?: string; harness?: string; model?: string; effort?: string } = JSON.parse(memory.get() ?? '{}');
  const sessions = fact(ctx.space, 'sessions');

  let node = $state(last.node ?? '');
  let harnessId = $state(last.harness ?? '');
  let modelId = $state(last.model ?? '');
  let effort = $state(last.effort ?? '');
  let harnesses = $state<HarnessRow[]>([]);
  let loading = $state(false);
  let error = $state('');
  let starting = $state(false);

  const nodes = $derived(sessions.value?.nodes ?? []);
  const harness = $derived(harnesses.find((h) => h.harness === harnessId));
  const model = $derived(harness?.models.find((m) => m.id === modelId));
  const ready = $derived(!!(node && harness && model?.available && (model.efforts.length ? model.efforts.includes(effort) : true)));

  // Every step starts filled in, so a start takes one press and a change takes one more.
  $effect(() => {
    if (!node) node = (nodes.find((n) => n.node === HOME && n.ok) ?? nodes.find((n) => n.ok))?.node ?? '';
  });

  $effect(() => {
    const n = node;
    if (!n) return;
    loading = true;
    error = '';
    ctx.api.models(n)
      .then((a) => { if (n === node) { harnesses = a.harnesses; fill(); } })
      .catch((e) => { error = e instanceof ApiError ? e.detail || e.code : 'Could not list the models'; harnesses = []; })
      .finally(() => { loading = false; });
  });

  function pickNode(n: string) {
    if (n === node) return;
    node = n; harnessId = ''; modelId = ''; effort = ''; harnesses = [];
  }
  function pickHarness(h: HarnessRow) {
    harnessId = h.harness; modelId = ''; effort = '';
    const first = h.models?.find((m) => m.available && !m.named_only) ?? h.models?.find((m) => m.available);
    if (first) pickModel(first);
  }
  function fill() {
    if (model?.available) return;
    const h = harness ?? harnesses.find((x) => x.models?.some((m) => m.available));
    if (h) pickHarness(h);
  }
  function pickModel(m: ModelRow) {
    if (!m.available) return;
    modelId = m.id;
    effort = m.efforts.includes(effort) ? effort : (m.default_effort ?? m.efforts[0] ?? '');
  }

  function allowance(h: HarnessRow): string[] {
    return (h.allowance ?? []).flatMap((a) =>
      a.error ? [`${a.label}: unknown`] : (a.windows ?? []).map((w) => `${a.label} ${w.label}: ${Math.max(0, 100 - Math.round(w.used_percent))}% left, resets ${when(w.resets_at_ms)}`));
  }

  async function start() {
    if (!ready || !harness) return;
    starting = true;
    error = '';
    try {
      const r = await ctx.api.start({ node, platform: harness.platform, model: modelId, effort });
      memory.set(JSON.stringify({ node, harness: harnessId, model: modelId, effort }));
      ctx.space.set('selected', { node: r.node, id: r.session_id });
    } catch (e) {
      error = e instanceof ApiError ? e.detail || e.code : 'Could not start the session';
    } finally {
      starting = false;
    }
  }
</script>

<div class="form">
  <div class="body">
    <section>
      <h4><i>1</i> Machine</h4>
      <div class="opts two">
        {#each nodes as n (n.node)}
          <button class="opt" class:sel={node === n.node} disabled={!n.ok} onclick={() => pickNode(n.node)}>
            {n.node}{#if !n.ok}<small>{n.error ?? 'Not reachable'}</small>{/if}
          </button>
        {:else}
          <p class="mut sm">No machines listed yet</p>
        {/each}
      </div>
    </section>

    <section class:locked={!node}>
      <h4><i>2</i> Harness</h4>
      {#if loading}<p class="mut sm">Loading</p>{/if}
      <div class="opts">
        {#each node ? harnesses : [] as h (h.harness)}
          <button class="opt" class:sel={harnessId === h.harness} onclick={() => pickHarness(h)}>
            {h.label}
            {#each allowance(h) as line (line)}<small>{line}</small>{/each}
          </button>
        {:else}
          {#if node && !loading}<p class="mut sm">No harness is installed on this machine</p>{/if}
        {/each}
      </div>
    </section>

    <section class:locked={!harness}>
      <h4><i>3</i> Model</h4>
      <div class="opts">
        {#each harness?.models ?? [] as m (m.id)}
          <button class="opt" class:sel={modelId === m.id} class:off={!m.available} aria-disabled={!m.available} onclick={() => pickModel(m)}>
            {m.label}
            {#if !m.available}<small class="why">{m.reason ?? 'Not available now'}</small>{/if}
            {#if m.named_only}<small>Named only: it runs when you ask for it by name</small>{/if}
          </button>
        {/each}
      </div>
    </section>

    <section class:locked={!model}>
      <h4><i>4</i> Effort</h4>
      <div class="opts two">
        {#each model?.efforts ?? [] as e (e)}
          <button class="opt" class:sel={effort === e} onclick={() => (effort = e)}>{e}</button>
        {/each}
      </div>
    </section>
  </div>

  <div class="foot">
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <button class="pri go" disabled={!ready || starting} onclick={start}>{starting ? 'Starting' : 'Start session'}</button>
  </div>
</div>

<style>
  .form { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .body { flex: 1; min-height: 0; overflow: auto; padding: 14px; display: flex; flex-direction: column; gap: 18px; }
  h4 { margin: 0 0 8px; font-size: 14px; display: flex; gap: 8px; align-items: center; }
  h4 i { font-style: normal; width: 22px; height: 22px; border-radius: 50%; background: var(--ac); color: #fff; display: grid; place-items: center; font-size: 12px; }
  .locked { opacity: .5; pointer-events: none; }
  .locked h4 i { background: var(--bd2); }
  .opts { display: flex; flex-direction: column; gap: 8px; }
  .opts.two { display: grid; grid-template-columns: 1fr 1fr; }
  .opt { display: flex; flex-direction: column; align-items: flex-start; text-align: left; width: 100%; padding: 8px 14px; gap: 1px; border-radius: 10px; min-height: 52px; justify-content: center; }
  .opt small { color: var(--tx2); font-size: 12.5px; }
  .opt.sel { border-color: var(--ac); box-shadow: inset 0 0 0 1px var(--ac); background: var(--s1); }
  .opt.off { opacity: .55; cursor: not-allowed; }
  .opt .why { color: var(--warn); }
  .foot { flex: none; border-top: 1px solid var(--bd); padding: 10px 12px calc(10px + env(safe-area-inset-bottom)); background: var(--s1); display: flex; flex-direction: column; gap: 8px; }
  .err { margin: 0; color: var(--dng); font-size: 14px; }
  .go { width: 100%; }
</style>
