<script lang="ts">
  import { onMount } from 'svelte';
  import { app } from '../lib/state.svelte';
  import type { Tree } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import Joins from './Joins.svelte';
  import { build, nameOf, type Join, type Leaf } from './model';
  import { Wheel } from './wheel';

  let { shown }: { shown: boolean } = $props();
  const DAYS = 30;
  const GAP_MS = 10e3;
  const OLD_MS = 180e3;
  const RETRY_MS = 60e3;

  let holder: HTMLElement;
  let wheel: Wheel | undefined = $state.raw();
  let tree = $state.raw<Tree | null>(null);
  let failed = $state(false);
  let looking = $state(false);
  let info = $state(false);
  let chosen = $state<string | null>(null);
  let lit = $state<string | null>(null);
  let joins = $state.raw<Join[]>([]);

  const model = $derived(tree && app.listed ? build(tree, app.sessions, app.asking) : null);
  $effect(() => { if (shown && wheel && model) wheel.setModel(model); });
  $effect(() => { wheel?.setCurrent(app.selected?.id ?? null); });
  $effect(() => { wheel?.setBottom(app.desk ? 0 : 62); });

  /** An ended session can lack its machine, so the server then looks for the one that holds the chat. */
  async function open(leaf: Leaf) {
    try {
      const node = leaf.node || (await app.api.where(leaf.id)).node;
      app.select({ node, id: leaf.id });
    } catch { app.toast('No machine that is on holds this chat any more'); }
  }

  onMount(() => {
    wheel = new Wheel(holder, {
      open,
      select: (id) => { chosen = id; looking = false; },
      marked: (other) => { lit = other; joins = wheel?.joined() ?? []; },
    });
    return () => wheel?.destroy();
  });

  // The tree is read again when a session starts, ends or finishes a turn, because that can bring a new link.
  let loading = false;
  let loadedAt = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  async function load() {
    if (loading) return;
    loading = true;
    try { tree = await app.api.tree(DAYS); app.titles = new Map(tree.nodes.map((n) => [n.id, nameOf(n)])); failed = false; } catch { failed = true; }
    loadedAt = Date.now();
    loading = false;
    if (failed) soon(RETRY_MS);
  }
  function soon(gap = GAP_MS) {
    clearTimeout(timer);
    timer = setTimeout(() => { if (shown && !document.hidden) void load(); }, Math.max(0, loadedAt + gap - Date.now()));
  }
  const states = $derived(app.sessions.map((s) => `${s.id} ${s.state} ${s.project} ${s.scope}`).sort().join());
  let seen = '';
  $effect(() => {
    if (!shown || !app.listed) return;
    if (states !== seen || Date.now() - loadedAt > OLD_MS) { seen = states; soon(); }
  });
  $effect(() => () => clearTimeout(timer));

  function look(on: boolean) { looking = on; wheel?.search(on ? '' : null); }
  function relate() {
    info = !info;
    wheel?.setInfo(info);
    if (info) app.toast('Tap a session to see what it relates to');
  }
  // `select` closes the search field, and a search of its own opens it again.
  function typed(e: Event) { wheel?.search((e.currentTarget as HTMLInputElement).value); looking = true; }

  // A cut name shows in full under the pointer.
  let tip: HTMLElement | null = null;
  const untip = () => { tip?.remove(); tip = null; };
  function over(e: PointerEvent) {
    untip();
    const row = (e.target as Element).closest<HTMLElement>('.ss'), name = row?.querySelector('span');
    if (!app.desk || !row || !name || e.pointerType === 'touch' || name.scrollWidth <= name.clientWidth) return;
    const box = row.parentElement!.getBoundingClientRect();
    tip = document.createElement('div');
    tip.className = `ss${row.classList.contains('end') ? ' end' : ''} tip`;
    tip.innerHTML = row.innerHTML;
    tip.style.cssText = `position:fixed;left:${box.left}px;top:${box.top}px;transform:${row.style.transform}`;
    document.getElementById('frame')!.append(tip);
  }
</script>

<svelte:document onvisibilitychange={() => { if (!document.hidden && shown) soon(); }} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="rim" bind:this={holder} onpointerover={over} onpointerleave={untip} onpointerdown={untip} onwheel={untip}></div>
{#if !model}<p class="none wait">{failed ? 'The sessions did not load. Trying again.' : 'Loading'}</p>{/if}
<header id="hh" class:look={looking}>
  {#if looking}
    <!-- svelte-ignore a11y_autofocus -->
    <input id="q" type="search" placeholder="Search sessions" aria-label="Search sessions" autofocus oninput={typed} />
    <button class="rd" aria-label="Close the search" onclick={() => look(false)}><Icon name="x" /></button>
  {:else}
    <button class="rd" id="qo" aria-label="Search sessions" onclick={() => { look(true); looking = true; }}><Icon name="find" /></button>
    <button class="rd" id="inf" aria-label="Show relationships" aria-pressed={info} onclick={relate}><Icon name="info" /></button>
    <button class="rd" id="here" aria-label="Find the open chat" disabled={!app.selected} onclick={() => wheel?.reveal(app.selected!.id)}><Icon name="here" /></button>
  {/if}
</header>
{#if chosen && model && wheel}
  <Joins {model} {chosen} {joins} {lit} onmark={(other) => wheel?.mark(other, true)} onopen={(id) => open(model!.leaves.get(id)!)} onheight={(px) => wheel?.setCard(px)} />
{/if}
