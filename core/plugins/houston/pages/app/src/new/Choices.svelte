<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { marks } from '../lib/icons';
  import type { HarnessRow } from '../lib/types';
  import Logo from '../ui/Logo.svelte';
  import { effortName, familyName, modelOf, pickModel, settleChoice } from './choices';

  /** The machine, the model and the effort of the next session. */
  let { open }: { open: boolean } = $props();
  const c = app.choice;
  let failed = $state('');
  $effect(() => {
    const node = c.node;
    failed = '';
    app.models(node).catch((e) => { if (c.node === node) failed = problem(e); });
  });
  // The last machine can be gone.
  $effect(() => { if (app.nodes.length && !app.nodes.some((n) => n.node === c.node)) c.node = app.nodes.find((n) => n.ok)?.node ?? c.node; });
  $effect(() => { void app.catalogue(c.node); settleChoice(); });
  const rows = $derived(app.catalogue(c.node)?.harnesses ?? []);
  const model = $derived(modelOf(c));

  function left(h: HarnessRow): string {
    const account = app.accounts.find((a) => a.node === c.node && a.platform === h.platform);
    if (account?.signed_in === false) return 'signed out';
    if (account?.credit) return `$${account.credit.left.toFixed(2)} left`;
    const q = app.quota(h.platform, null);
    return q ? `${Math.round(100 - q.used_percent)}% left` : '';
  }
</script>

<div id="picks" hidden={!open}>
  <h4>Machine</h4>
  <div class="chips">
    {#each app.nodes as n (n.node)}<button class:on={n.node === c.node} aria-pressed={n.node === c.node} disabled={!n.ok} onclick={() => (c.node = n.node)}>{n.node}{n.ok ? '' : ', no answer'}</button>{/each}
  </div>
  {#if failed}<p class="note">{failed}</p>{/if}
  {#each rows as h (h.harness)}
    <h4><Logo of={h.platform} />{marks[h.platform].name}<span>{left(h)}</span></h4>
    <div class="chips">
      {#each h.models as m (m.id)}<button class:on={m === model && h.platform === c.platform} aria-pressed={m === model} disabled={!m.available} title={m.available ? m.label : m.reason} onclick={() => pickModel(h, m)}>{familyName(m)}</button>{/each}
    </div>
  {/each}
  {#if model?.efforts.length}
    <h4>Effort</h4>
    <div class="chips even">
      {#each model.efforts as e (e)}<button class:on={e === c.effort} aria-pressed={e === c.effort} onclick={() => (c.effort = e)}>{effortName(e)}</button>{/each}
    </div>
  {/if}
</div>
