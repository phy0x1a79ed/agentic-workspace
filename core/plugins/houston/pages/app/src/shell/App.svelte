<script lang="ts">
  import { onMount } from 'svelte';
  import { Api, ApiError } from '../lib/api';
  import { fact } from '../lib/facts.svelte';
  import { homeHash, parseHash, sessionHash, tabs, type Home, type Tab } from '../lib/route';
  import { Space } from '../lib/space';
  import { stateLabel, store } from '../lib/format';
  import Icon from './Icon.svelte';
  import Nav from './Nav.svelte';
  import NotBuilt from './NotBuilt.svelte';
  import SessionList from './SessionList.svelte';
  import Slot from './Slot.svelte';
  import TwofaDialog from './TwofaDialog.svelte';

  const space = new Space();
  const api = new Api();
  const ctx = { space, api };
  const sessions = fact(space, 'sessions');
  const selected = fact(space, 'selected');
  const events = fact(space, 'events');
  const about = fact(space, 'about');

  const wide = matchMedia('(min-width: 1100px)');
  let desk = $state(wide.matches);
  let home = $state<Home>('tree');
  let tab = $state<Tab>('chat');
  let newOpen = $state(false);
  let listOpen = $state(false);
  let twofaOpen = $state(false);
  let chatLoaded = $state(false);
  let treeMissing = $state(false);
  let pager: HTMLElement | undefined = $state();
  let pushedSession = false;

  const session = $derived(
    selected.value ? sessions.value?.sessions.find((s) => s.node === selected.value!.node && s.id === selected.value!.id) : undefined,
  );
  const waiting = $derived((events.value ?? []).filter((e) => e.waiting && e.node === selected.value?.node && e.session === selected.value?.id).length);
  const shownTab = $derived(desk && tab === 'chat' ? 'events' : tab);
  const leftView = $derived(desk && home === 'machines' ? 'tree' : home);

  space.set('selected', null);
  space.set('events', []);
  space.set('plan', null);
  space.set('view', 'home');

  function readHash() {
    const r = parseHash(location.hash);
    pushedSession = false;
    tab = r.tab;
    if (r.selected) {
      const cur = selected.value;
      if (cur?.node !== r.selected.node || cur?.id !== r.selected.id) space.set('selected', r.selected);
    } else {
      home = r.home;
      if (selected.value) space.set('selected', null);
    }
  }

  readHash();

  $effect(() => {
    const s = selected.value;
    if (s) chatLoaded = true;
    const want = s ? sessionHash(s, tab) : homeHash(home);
    if (location.hash === want) return;
    const inSession = location.hash.startsWith('#/s/');
    const sameSession = inSession && s && location.hash.startsWith(sessionHash(s, tab).replace(/[^/]+$/, ''));
    if (sameSession || (!inSession && !s)) {
      history.replaceState(null, '', want);
    } else {
      pushedSession = !!s && !inSession;
      location.hash = want;
    }
  });

  $effect(() => { space.set('view', selected.value ? 'session' : home === 'tree' ? 'home' : home); });

  $effect(() => {
    const app = document.getElementById('app')!;
    app.classList.toggle('nocur', !selected.value);
    app.classList.toggle('mach', home === 'machines');
    if (selected.value) newOpen = false;
  });

  let retiring = $state<{ id: string; state: 'ask' | 'sent' | 'failed'; why?: string } | null>(null);

  async function retire(node: string, id: string) {
    retiring = { id, state: 'sent' };
    try {
      await api.retire(node, id);
      retiring = null;
      void refreshSessions();
    } catch (e) {
      retiring = { id, state: 'failed', why: e instanceof ApiError ? e.detail : String(e) };
    }
  }

  function back() {
    if (pushedSession) history.back();
    else space.set('selected', null);
  }

  function setTab(t: Tab) {
    tab = t;
    if (!desk && pager) pager.scrollTo({ left: tabs.findIndex((x) => x.id === t) * pager.clientWidth, behavior: 'smooth' });
  }

  function onPagerScroll() {
    if (!pager || desk) return;
    const t = tabs[Math.round(pager.scrollLeft / pager.clientWidth)]?.id;
    if (t && t !== tab) tab = t;
  }

  $effect(() => {
    if (selected.value && !desk && pager) pager.scrollTo({ left: tabs.findIndex((x) => x.id === tab) * pager.clientWidth });
  });

  function drag(e: PointerEvent, side: 'l' | 'r') {
    const bar = e.currentTarget as HTMLElement;
    bar.setPointerCapture(e.pointerId);
    bar.classList.add('drag');
    const app = document.getElementById('app')!;
    const move = (m: PointerEvent) => {
      if (side === 'l') app.style.setProperty('--wl', `${Math.min(640, Math.max(240, m.clientX))}px`);
      else app.style.setProperty('--wr', `${Math.min(720, Math.max(280, innerWidth - m.clientX))}px`);
    };
    const up = () => {
      bar.classList.remove('drag');
      bar.removeEventListener('pointermove', move);
      bar.removeEventListener('pointerup', up);
      store('houston.cols').set(JSON.stringify([app.style.getPropertyValue('--wl'), app.style.getPropertyValue('--wr')]));
    };
    bar.addEventListener('pointermove', move);
    bar.addEventListener('pointerup', up);
  }

  async function refreshSessions() {
    try { space.set('sessions', await api.sessions()); } catch { /* the live push follows */ }
  }

  onMount(() => {
    const onWide = () => { desk = wide.matches; };
    wide.addEventListener('change', onWide);
    window.addEventListener('hashchange', readHash);
    try {
      const cols = JSON.parse(store('houston.cols').get() ?? 'null') as string[] | null;
      const app = document.getElementById('app')!;
      if (cols?.[0]) app.style.setProperty('--wl', cols[0]);
      if (cols?.[1]) app.style.setProperty('--wr', cols[1]);
    } catch { /* ignore a damaged value */ }
    const off = api.onPush((p) => { if (p.t === 'sessions') space.set('sessions', { sessions: p.sessions, nodes: p.nodes });
      else if (p.t === 'events') space.set('events', p.open);
    });
    const offFile = space.listen('open_file', () => setTab('files'));
    const offEvent = space.listen('open_event', () => setTab('events'));
    void api.me().catch(() => {});
    void refreshSessions();
    api.startLive();
    void api.models(JSON.parse(store('houston.new').get() ?? '{}').node ?? 'mizar').catch(() => {});
    return () => { wide.removeEventListener('change', onWide); window.removeEventListener('hashchange', readHash); off(); offFile(); offEvent(); };
  });
</script>

  <div id="home">
    <div id="hbody">
      <section class="hv fill" class:on={leftView === 'tree'}>
        <div class="treebar">
          <span class="mut sm">{sessions.value?.sessions.length ?? 0} sessions</span>
          <span class="acts">
            <button onclick={() => (twofaOpen = true)} aria-label="Arm 2FA approvals">2FA</button>
            {#if !treeMissing}<button onclick={() => (listOpen = true)}><Icon name="list" /> List</button>{/if}
          </span>
        </div>
        <Slot name="tree" {ctx} bind:missing={treeMissing}>
          {#snippet fallback()}<SessionList {space} />{/snippet}
        </Slot>
      </section>
      <section class="hv fill" class:on={leftView === 'events'}>
        <Slot name="events" {ctx}>{#snippet fallback()}<NotBuilt />{/snippet}</Slot>
      </section>
      {#if !desk}
        <section class="hv fill" class:on={home === 'machines'}>
          <Slot name="machines" {ctx}>{#snippet fallback()}<NotBuilt />{/snippet}</Slot>
        </section>
      {/if}
    </div>
    <Nav {home} {space} {api} onhome={(h) => (home = h)} onnew={() => (newOpen = true)} />
  </div>

  <div class="hdl" id="h1" role="separator" aria-label="Resize left column" onpointerdown={(e) => drag(e, 'l')}></div>
  {#if desk && home === 'machines'}
    <div id="machMid"><Slot name="machines" {ctx}>{#snippet fallback()}<NotBuilt />{/snippet}</Slot></div>
  {/if}

  <div id="sess" class:open={!!selected.value}>
    <header id="shead">
      <button class="back" onclick={back} aria-label="Back to sessions"><Icon name="back" /></button>
      <div class="nm">
        <div class="sname">{session?.name ?? selected.value?.id ?? ''}</div>
        {#if session}
          <div class="sub">
            <span class="pill {session.state}"><i></i>{stateLabel[session.state]}</span>
            <span class="about">
              {#if about.value?.percent != null}<span class:warn={about.value.percent >= 75}>{about.value.percent}% full</span>{' · '}{/if}{about.value?.model ? `${about.value.model} · ` : ''}{session.node}
            </span>
          </div>
        {/if}
      </div>
      {#if session && session.state !== 'stopped'}
        {#if retiring?.id !== session.id}
          <button class="ghost" onclick={() => (retiring = { id: session.id, state: 'ask' })}>Retire</button>
        {:else if retiring.state === 'sent'}
          <span class="mut sm">Retiring…</span>
        {:else}
          <div class="ask">
            <span class="sm" class:mut={retiring.state === 'ask'} role="status">{retiring.why ?? 'Stop this session?'}</span>
            <button class="pri" onclick={() => retire(session.node, session.id)}>Retire</button>
            <button class="ghost" onclick={() => (retiring = null)}>Keep</button>
          </div>
        {/if}
      {/if}
    </header>
    <div id="stabs" role="tablist">
      {#each tabs as t (t.id)}
        <button class="tb {t.id}" class:on={shownTab === t.id} role="tab" aria-selected={shownTab === t.id} onclick={() => setTab(t.id)}>{t.label}{#if t.id === 'events' && waiting}<span class="bdg" aria-label="{waiting} waiting">{waiting}</span>{/if}</button>
      {/each}
    </div>
    <div id="pager" bind:this={pager} onscroll={onPagerScroll}>
      <section class="pane" id="pChat">
        {#if chatLoaded}<Slot name="chat" {ctx} />{/if}
      </section>
      {#each ['events', 'status', 'files'] as const as t (t)}
        <section class="pane side" id={t === 'events' ? 'pEvents' : undefined} class:on={shownTab === t}>
          <Slot name={t} {ctx}>{#snippet fallback()}<NotBuilt />{/snippet}</Slot>
        </section>
      {/each}
    </div>
  </div>

  <div class="hdl" id="h2" role="separator" aria-label="Resize right column" onpointerdown={(e) => drag(e, 'r')}></div>

  {#if newOpen}
    <div class="sheet" role="dialog" aria-modal="true" aria-label="New session">
      <div class="sh">
        <div class="sh-h"><b>New session</b><button class="x" onclick={() => (newOpen = false)} aria-label="Close"><Icon name="x" /></button></div>
        <div class="sh-b"><Slot name="new" {ctx}>{#snippet fallback()}<NotBuilt />{/snippet}</Slot></div>
      </div>
    </div>
  {/if}
  {#if listOpen}
    <div class="sheet" role="dialog" aria-modal="true" aria-label="All sessions">
      <div class="sh">
        <div class="sh-h"><b>All sessions</b><button class="x" onclick={() => (listOpen = false)} aria-label="Close"><Icon name="x" /></button></div>
        <div class="sh-b"><SessionList {space} onpick={() => (listOpen = false)} /></div>
      </div>
    </div>
  {/if}
  {#if twofaOpen}<TwofaDialog {api} onclose={() => (twofaOpen = false)} />{/if}
