<script lang="ts">
  import { arrows, type Arrow } from './data';
  import type { Store } from './store.svelte';

  let { store }: { store: Store } = $props();
  const KEY = { user: ['U', 'user key: a shell login'], service: ['S', 'service key'] } as const;
  const edges = $derived(store.fleet?.edges ?? []);
  const names = $derived([...new Set(edges.flatMap((e) => [e.from, e.to]))].sort());
  const at = $derived(new Map(edges.map((e) => [`${e.from}>${e.to}`, e])));
  const calls = $derived.by(() => {
    const by = new Map<string, Arrow[]>();
    for (const a of arrows(store.fleet?.mesh)) (by.get(a.from) ?? by.set(a.from, []).get(a.from)!).push(a);
    return by;
  });
  const callers = $derived([...calls.keys()].sort());
</script>

<div class="panel">
  {#if store.fleet}
    <h3>How the machines link</h3>
    {#if names.length}
      <div class="wrap"><table>
        <thead><tr><th class="p">from \ to</th>{#each names as n (n)}<th>{n}</th>{/each}</tr></thead>
        <tbody>{#each names as f (f)}
          <tr><th class="p">{f}</th>{#each names as t (t)}
            {@const e = at.get(`${f}>${t}`)}
            <td>{#if e}<span class="k {e.key}" title="{f} → {t} over {e.network}: {KEY[e.key][1]}">{KEY[e.key][0]}</span>{/if}</td>
          {/each}</tr>
        {/each}</tbody>
      </table></div>
      <p class="mut sm">U: a shell login. S: a service key. Hover for the network.</p>
    {:else}<p class="mut sm">The roster carries no edge list.</p>{/if}

    <h3>Which service calls which</h3>
    {#each callers as c (c)}
      {@const out = calls.get(c)!}
      <details>
        <summary><span class="mono">{c}</span> <span class="mut sm">calls {out.length}</span></summary>
        <ul>{#each out as a, i (i)}
          <li class:missing={a.missing}>
            <span class="mono">{a.to}</span>{a.contract ? ` (${a.contract})` : ''}
            <span class="mut sm">{a.verbs.join(', ')}</span>
            {#if a.soft}<span class="tag">soft</span>{/if}
            {#if a.missing}<span class="tag bad">no plugin answers</span>{/if}
            {#if a.n}<span class="mut sm">{a.n} calls</span>{/if}
          </li>
        {/each}</ul>
      </details>
    {:else}<p class="mut sm">The roster carries no catalogue yet.</p>{/each}
  {:else}
    <p class="empty">{store.failed || 'Reading the roster…'}</p>
  {/if}
</div>

<style>
  .panel { padding: 12px; display: flex; flex-direction: column; gap: 10px; }
  h3 { margin: 6px 0 0; font-size: 13px; color: var(--tx2); text-transform: uppercase; letter-spacing: .05em; }
  .wrap { overflow-x: auto; border: 1px solid var(--bd); border-radius: 10px; }
  table { border-collapse: collapse; font-size: 13px; width: 100%; }
  th, td { padding: 6px 10px; text-align: center; border-bottom: 1px solid var(--bd); }
  th.p { text-align: left; position: sticky; left: 0; background: var(--s1); font-weight: 500; }
  .k { display: inline-grid; place-items: center; width: 22px; height: 22px; border-radius: 6px; font-weight: 700; font-size: 12px; background: var(--s3); }
  .k.user { color: var(--ac); } .k.service { color: var(--agent); }
  details { background: var(--s1); border: 1px solid var(--bd); border-radius: 10px; }
  summary { padding: 10px 12px; min-height: 44px; display: flex; align-items: center; gap: 8px; cursor: pointer; }
  ul { margin: 0; padding: 0 12px 10px 12px; list-style: none; display: flex; flex-direction: column; gap: 6px; }
  li { display: flex; flex-wrap: wrap; gap: 4px 8px; align-items: baseline; font-size: 14px; }
  .mono { font-family: var(--mono); }
  .tag { background: var(--s3); border-radius: 6px; padding: 1px 7px; font-size: 12px; }
  .tag.bad { color: var(--dng); }
  li.missing .mono { color: var(--dng); }
</style>
