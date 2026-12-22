<script lang="ts">
  import { ago } from '../../lib/format';
  import { problems, silent } from './data';
  import NodeCard from './NodeCard.svelte';
  import type { Store } from './store.svelte';

  let { store }: { store: Store } = $props();
  const nodes = $derived(store.fleet?.nodes ?? []);
  const list = $derived(problems(store.fleet, store.figures, ago));
  const hosts = $derived([...new Set(nodes.flatMap((n) => Object.keys(store.figures.get(n.node)?.ssh ?? {})))].sort());
  const connected = $derived(hosts.reduce((k, h) => k + nodes.filter((n) => store.figures.get(n.node)?.ssh?.[h]?.status === 'connected').length, 0));
  const providers = $derived(nodes.filter((n) => n.providers.length));
  const reporting = $derived(nodes.filter((n) => !silent(n)).length);
  const mark: Record<string, string> = { connected: '●', connecting: '◌', disconnecting: '◌' };
</script>

<div class="panel">
  {#if store.failed && !store.fleet}<p class="empty" role="alert">{store.failed}</p>{/if}
  {#if store.fleet}
    <div class="verdict" class:bad={list.length}>
      <b>{reporting} of {nodes.length} nodes reporting · {list.length ? `${list.length} problem${list.length > 1 ? 's' : ''}` : 'no problems'}</b>
      <span class="mut sm">{connected} live SSH connections</span>
    </div>
    {#if list.length}
      <ul class="probs">
        {#each list as p, i (i)}<li class={p.level}><span class="tag">{p.node}</span> {p.text}</li>{/each}
      </ul>
    {/if}
    <div class="cards">
      {#each nodes as n (n.node)}<NodeCard node={n} figures={store.figures.get(n.node)} waiting={!silent(n)} />{/each}
    </div>

    <h3>SSH connections</h3>
    {#if hosts.length}
      <div class="wrap"><table>
        <thead><tr><th class="p">host</th>{#each nodes as n (n.node)}<th>{n.node}</th>{/each}</tr></thead>
        <tbody>{#each hosts as h (h)}
          <tr><th class="p">{h}</th>{#each nodes as n (n.node)}
            {@const st = store.figures.get(n.node)?.ssh?.[h]?.status}
            <td>{#if st}<span class:ok={st === 'connected'} title={st}>{mark[st] ?? '·'}</span>{/if}</td>
          {/each}</tr>
        {/each}</tbody>
      </table></div>
    {:else}<p class="mut sm">No SSH connections reported.</p>{/if}

    <h3>Outsourcing</h3>
    {#each providers as n (n.node)}
      <div class="prov">
        <b>{n.node}</b>
        {#each n.providers as p (p.id)}
          <div class="row sm"><span class="mono">{p.id}</span>{#if p.ssh}<span class="tag">{p.ssh}</span>{/if}
            <span class="mut">{p.running}/{p.slots} slots{p.cpus ? ` · ${p.cpus} cpu` : ''}</span></div>
        {/each}
      </div>
    {:else}<p class="mut sm">No node reports an outsource provider.</p>{/each}
  {:else if !store.failed}
    <p class="empty">Reading the roster…</p>
  {/if}
</div>

<style>
  .panel { padding: 12px; display: flex; flex-direction: column; gap: 12px; }
  .verdict { background: var(--s1); border: 1px solid var(--bd); border-left: 4px solid var(--ok); border-radius: 10px; padding: 10px 12px; display: flex; flex-direction: column; gap: 2px; }
  .verdict.bad { border-left-color: var(--dng); }
  .probs { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; font-size: 14px; }
  .probs li { padding: 8px 10px; border-radius: 8px; background: var(--s1); border-left: 4px solid var(--warn); }
  .probs li.bad { border-left-color: var(--dng); }
  .tag { background: var(--s3); border-radius: 6px; padding: 1px 7px; font-size: 12px; margin-right: 4px; }
  .cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(270px, 1fr)); gap: 12px; }
  h3 { margin: 6px 0 0; font-size: 13px; color: var(--tx2); text-transform: uppercase; letter-spacing: .05em; }
  .wrap { overflow-x: auto; border: 1px solid var(--bd); border-radius: 10px; }
  table { border-collapse: collapse; font-size: 13px; width: 100%; }
  th, td { padding: 6px 10px; text-align: center; border-bottom: 1px solid var(--bd); }
  th.p { text-align: left; position: sticky; left: 0; background: var(--s1); font-weight: 500; }
  .ok { color: var(--ok); }
  .prov { background: var(--s1); border: 1px solid var(--bd); border-radius: 10px; padding: 10px 12px; display: flex; flex-direction: column; gap: 4px; }
  .row { display: flex; gap: 8px; align-items: baseline; flex-wrap: wrap; }
  .mono { font-family: var(--mono); }
</style>
