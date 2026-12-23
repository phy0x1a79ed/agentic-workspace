<script lang="ts">
  import { effortName, familyName } from '../new/choices';
  import { harnessLabel, span } from '../lib/format';
  import { forecast } from '../lib/quota';
  import { app, problem } from '../lib/state.svelte';
  import type { Account, Engine, Platform } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import Logo from '../ui/Logo.svelte';
  import TwofaDialog from '../ui/TwofaDialog.svelte';
  import { silentSince } from './data';
  import { facts } from './facts.svelte';

  const SERVICE: Record<Platform, string> = { cc: 'claude', cx: 'chatgpt', ds: 'deepseek' };
  const ENGINE: Record<Engine['state'], [string, string, string]> = {
    active: ['active', 'It is answering now', ''], ready: ['ready', 'Loaded, nothing running', ''], stopped: ['stopped', 'It starts on the first message', 'idle'],
    starting: ['starting', 'Loading', 'warn'], busy: ['GPU occupied', 'Another job holds the graphics card', 'warn'], unknown: ['unknown', 'Its machine does not answer', 'idle'],
  };
  const SOON_MS = 7 * 86400e3;

  let open = $state<Platform | null>(null);
  let saving = $state(false);
  let twofa = $state(false);

  const up = $derived(new Set((app.fleet?.nodes ?? []).filter((n) => silentSince(n) === null).map((n) => n.node)));
  const of = (p: Platform): Account[] => app.accounts.filter((a) => a.platform === p);
  const limits = (p: Platform) => (app.fleet?.quotas ?? []).filter((q) => q.service === SERVICE[p]).map((q) => ({ label: q.label, f: forecast(q)! }));

  function hands(p: Platform): { node: string; text: string; bad: boolean }[] {
    return of(p).flatMap((a): { node: string; text: string; bad: boolean }[] => {
      if (!a.ok) return up.has(a.node) ? [{ node: a.node, text: 'did not answer', bad: false }] : [];
      if (a.signed_in === false) return [{ node: a.node, text: 'not logged in', bad: true }];
      const left = a.expires_at ? a.expires_at - facts.now : Infinity;
      return left < 0 ? [{ node: a.node, text: 'login ended', bad: true }] : left < SOON_MS ? [{ node: a.node, text: `login ends in ${left < 86400e3 ? span(left) : `${Math.floor(left / 86400e3)} days`}`, bad: false }] : [];
    });
  }

  const settable = (p: Platform) => of(p).filter((a) => a.ok && a.can_set_default);
  const rows = (p: Platform) => { const node = settable(p)[0]?.node; return node ? app.catalogue(node)?.harnesses.find((h) => h.platform === p)?.models ?? [] : []; };
  const modelIs = (p: Platform, id: string | null | undefined) => rows(p).find((m) => m.id === id);
  function nowUses(p: Platform): string {
    const l = settable(p), first = l[0];
    if (!first) return '';
    if (l.some((a) => a.default_model !== first.default_model || a.default_effort !== first.default_effort)) return 'differs by machine';
    const m = modelIs(p, first.default_model), name = m ? familyName(m) : first.default_model ?? 'its own choice';
    return first.default_effort ? `${name}, ${first.default_effort}` : name;
  }
  function expand(p: Platform) {
    open = open === p ? null : p;
    const node = settable(p)[0]?.node;
    if (open && node) void app.models(node).catch(() => {});
  }
  // The names of the defaults come from the catalogue.
  let named = '';
  $effect(() => {
    const want = [...new Set((['cc', 'cx', 'ds'] as Platform[]).map((p) => settable(p)[0]?.node).filter(Boolean))].join(' ');
    if (want && want !== named) { named = want; for (const n of want.split(' ')) if (!app.catalogue(n)) void app.models(n).catch(() => {}); }
  });

  async function use(p: Platform, model: string, effort?: string) {
    saving = true;
    const done = await Promise.allSettled(settable(p).filter((a) => up.has(a.node)).map((a) => app.api.setDefault(a.node, p, model, effort)));
    const failed = done.filter((d) => d.status === 'rejected');
    if (failed.length) app.toast(`${failed.length} of ${done.length} machines did not take it: ${problem((failed[0] as PromiseRejectedResult).reason)}`);
    await app.loadFacts();
    saving = false;
  }
</script>

{#each ['cc', 'cx', 'ds'] as Platform[] as p (p)}
  {@const ls = limits(p)}
  {@const credit = of(p).find((a) => a.credit)?.credit}
  {@const engine = of(p).find((a) => a.engine)?.engine}
  {@const uses = nowUses(p)}
  <div class="co">
    <header><Logo of={p} />{harnessLabel[p]}{#if ls.length}<span>{ls[0].f.used}% used</span>{/if}</header>
    {#each ls as l, i (l.label)}
      {#if i}<div class="src">{l.label}<span>{l.f.used}% used</span></div>{/if}
      <div class="g g2"><i class={l.f.hot ? 'hi' : 'q'} style:width="{l.f.used}%"></i><i class="t" style:width="{l.f.ahead}%"></i></div>
      {#if !i}<p class="note">{l.f.pace}</p>{/if}
    {/each}
    {#if credit}
      <div class="src">OpenRouter credit<span>${credit.left.toFixed(2)} left of ${credit.total.toFixed(0)}</span></div>
      <div class="g g2"><i class={credit.left < credit.total * .15 ? 'hi' : 'q'} style:width="{credit.total ? 100 - (100 * credit.left) / credit.total : 0}%"></i></div>
    {/if}
    {#each hands(p) as h (h.node)}<div class="sv" class:bad={h.bad} class:warn={!h.bad}><i></i>{h.node}<span>{h.text}</span></div>{/each}
    {#if engine}
      {@const [word, why, tone] = ENGINE[engine.state]}
      <div class="src local">Local model<span>{engine.node}</span></div>
      <div class="sv {tone}"><Logo of="qwen" />{engine.model}<span class="st"><i></i>{word}</span></div>
      <p class="note">{engine.reason || why}</p>
    {/if}
    {#if uses}
      <button class="fold" aria-expanded={open === p} onclick={() => expand(p)}>New sessions use<em>{uses}</em></button>
      {#if open === p}
        {@const now = settable(p)[0]}
        {@const model = modelIs(p, now.default_model)}
        <div class="chips">{#each rows(p) as m (m.id)}<button class:on={m.id === now.default_model} aria-pressed={m.id === now.default_model} disabled={saving || !m.available} onclick={() => use(p, m.id, m.efforts.includes(now.default_effort ?? '') ? now.default_effort! : m.default_effort ?? undefined)}>{familyName(m)}</button>{/each}</div>
        {#if model?.efforts.length && now.default_effort}<div class="chips">{#each model.efforts as e (e)}<button class:on={e === now.default_effort} aria-pressed={e === now.default_effort} disabled={saving} onclick={() => use(p, model.id, e)}>{effortName(e)}</button>{/each}</div>{/if}
      {/if}
    {/if}
  </div>
{/each}
<button class="term" onclick={() => (twofa = true)}><Icon name="key" />Approve 2FA pushes</button>
<button class="term" onclick={() => void app.api.signOut().catch((e) => app.toast(problem(e)))}><Icon name="power" />Sign out</button>
{#if twofa}<TwofaDialog onclose={() => (twofa = false)} />{/if}
