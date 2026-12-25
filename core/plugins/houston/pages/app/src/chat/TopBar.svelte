<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { tokens } from '../lib/format';
  import Icon from '../ui/Icon.svelte';
  import Logo from '../ui/Logo.svelte';
  import { PLACES, placeOf } from '../home/seats';

  let labels = $state(false);
  const conv = $derived(app.conv);
  const full = $derived(!!app.view && !app.desk);
  const platform = $derived(app.session?.platform);
  const effort = $derived(conv?.effort ?? app.session?.effort ?? null);
  const { model, context, percent, week: quota } = $derived(app);
  const agents = $derived(conv?.agents ?? 0);
  const title = $derived(app.fresh ? 'New session' : app.seatName ? app.seatLabel : app.session?.name ?? conv?.id ?? '');
  const place = $derived(app.seatRow ? PLACES[placeOf(app.seatRow)].one : '');

  const proposed = $derived(app.waiting.find((e) => e.kind === 'plan'));
  const planning = $derived(!app.fresh && !full && (!!proposed || !!app.session?.plan_mode));

  /** The title renames the agent where a tap on it does nothing else: on a phone's Status page, and on a wide screen. */
  const names = $derived(!app.fresh && (full || app.desk) && !app.ended && !!(app.seatName || app.session));
  async function rename() {
    const s = app.selected, seat = app.seatName, name = prompt(seat ? 'Name this seat' : 'Name this agent', title)?.trim();
    if (!name || name === title) return;
    try {
      if (seat) { await app.api.renameSeat(seat, name); void app.loadSeats(); } else if (s) await app.api.rename(s.node, s.id, name);
      app.toast(`Renamed to ${name}`);
    } catch (e) { app.toast(`Not renamed: ${problem(e)}`); }
  }

  const flip = () => { if (!app.desk && !app.fresh) app.show(app.view ? '' : app.last); };
  // The bars are measured where they leave, so that they can travel to Status.
  let gauge: HTMLElement | undefined = $state();
  $effect(() => { app.bars = () => (gauge && !app.away ? [...gauge.querySelectorAll('.g')].map((b) => b.getBoundingClientRect()) : []); });
  $effect(() => { if (app.view || !labels) return; const off = () => { labels = false; }; const t = setTimeout(() => addEventListener('pointerdown', off, { once: true })); return () => { clearTimeout(t); removeEventListener('pointerdown', off); }; });
</script>

{#snippet plan()}
  {#if planning}<button class="pm" class:ready={!!proposed} disabled={!proposed} onclick={() => proposed && app.push({ kind: 'entry', id: proposed.id })}><Icon name="plan" />{proposed ? 'Plan ready' : 'Planning'}</button>{/if}
{/snippet}

<header id="top" class:full class:away={app.away && !full && !app.desk} class:lab={labels} bind:clientHeight={app.sizes.top}>
  {#if app.desk && !app.fresh}<div class="mist" aria-hidden="true"><u></u><u></u><u></u></div>{/if}
  <div class="r1">
    <button class="rd" id="back" aria-label={app.view ? 'Back to the chat' : 'Back to sessions'} onclick={() => (app.view ? app.show('') : app.goHome())}><Icon name="back" /></button>
    <button class="who" id="who" aria-label={names ? `Rename ${title}` : 'Session overview'} onclick={() => (names ? void rename() : flip())}>
      <b><span>{title}</span>{#if names}<Icon name="pen" />{/if}</b>
      {#if app.seatName}
        <small id="model">seat{place ? ` · ${place}` : ''}</small>
      {:else if !app.fresh && (model || platform)}
        <small id="model">{#if platform}<Logo of={platform} />{/if}{model ?? ''}{effort ? `, ${effort}` : ''}<em class="plus" aria-label={agents ? `${agents} agents running` : undefined}>{agents ? `+${agents}` : ''}</em></small>
      {/if}
    </button>
    {#if app.desk}{@render plan()}{/if}
    <button class="rd" id="more" aria-expanded={!!app.view} aria-label="Status and Exhibits" onclick={flip}><Icon name="down" />{#if app.waiting.length}<span class="bdg">{app.waiting.length}</span>{/if}</button>
  </div>
  {#if !app.fresh}
    <button id="gauge" bind:this={gauge} inert={app.desk} aria-expanded={labels} aria-label="Context and quota" onclick={() => (labels = !labels)}>
      <span class="g"><i class="c" style:width="{percent ?? 0}%"></i></span>
      <small>{#if context}<b>Context {percent}% full</b> · {tokens(context.used)} of {tokens(context.limit)} tokens{:else}<b>Context unknown</b>{/if}</small>
      {#if quota}
        <span class="g"><i class="q" style:width="{quota.used}%"></i><i class="t" class:hot={quota.hot} style:width="{quota.ahead}%"></i></span>
        <small><b>{quota.say}</b>{quota.why ? ` · ${quota.why}` : ''}<br />{quota.outlook}</small>
      {/if}
    </button>
  {/if}
  <!-- A phone has no room for it beside the title. -->
  {#if !app.desk}{@render plan()}{/if}
</header>
