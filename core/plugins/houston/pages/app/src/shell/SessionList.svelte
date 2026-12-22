<script lang="ts">
  // The plain, searchable list of every session. It is also the tree slot's stand-in.
  import { fact } from '../lib/facts.svelte';
  import { ago, harnessLabel, stateLabel } from '../lib/format';
  import type { Space } from '../lib/space';

  let { space, onpick }: { space: Space; onpick?: () => void } = $props();
  const sessions = fact(space, 'sessions');
  let query = $state('');

  const rows = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    const all = [...(sessions.value?.sessions ?? [])].sort((a, b) => (b.active_at ?? b.started_at ?? 0) - (a.active_at ?? a.started_at ?? 0));
    return all.filter((s) => {
      const hay = `${s.name} ${s.project ?? ''} ${s.scope ?? ''} ${s.node} ${harnessLabel[s.platform]} ${stateLabel[s.state]}`.toLowerCase();
      return words.every((w) => hay.includes(w));
    });
  });
  const down = $derived((sessions.value?.nodes ?? []).filter((n) => !n.ok));

  function pick(node: string, id: string) {
    space.set('selected', { node, id });
    onpick?.();
  }
</script>

<div class="list">
  <div class="find"><input type="search" placeholder="Search sessions" aria-label="Search sessions" bind:value={query} /></div>
  {#each down as n (n.node)}
    <p class="warn">Machine {n.node} did not answer{n.error ? `: ${n.error}` : ''}</p>
  {/each}
  <div class="rows">
    {#each rows as s (s.node + '/' + s.id)}
      <button class="row" onclick={() => pick(s.node, s.id)}>
        <span class="name">{s.name}</span>
        <span class="pill {s.state}"><i></i>{stateLabel[s.state]}</span>
        <span class="meta">{s.node} · {harnessLabel[s.platform]}{s.project ? ` · ${s.project}` : ''} · {ago(s.active_at ?? s.started_at)}</span>
      </button>
    {:else}
      <p class="empty">{sessions.value ? 'No sessions match' : 'Loading sessions'}</p>
    {/each}
  </div>
</div>

<style>
  .list { display: flex; flex-direction: column; min-height: 0; height: 100%; }
  .find { padding: 10px 12px; flex: none; }
  .warn { margin: 0 12px 8px; color: var(--warn); font-size: 13px; }
  .rows { flex: 1; min-height: 0; overflow: auto; }
  .row { display: grid; grid-template-columns: 1fr auto; gap: 2px 10px; width: 100%; text-align: left; background: none; border: 0; border-bottom: 1px solid var(--bd); border-radius: 0; padding: 8px 14px; min-height: 60px; align-items: center; }
  .row:hover { background: var(--s1); }
  .name { overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .meta { grid-column: 1 / 3; font-size: 12.5px; color: var(--tx2); }
</style>
