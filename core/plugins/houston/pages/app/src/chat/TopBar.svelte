<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { forecast } from '../lib/quota';
  import { tokens } from '../lib/format';
  import Icon from '../ui/Icon.svelte';
  import Logo from '../ui/Logo.svelte';

  let labels = $state(false);
  const conv = $derived(app.conv);
  const full = $derived(!!app.view && !app.desk);
  const platform = $derived(app.session?.platform);
  const model = $derived(conv?.model ?? app.session?.model ?? null);
  const effort = $derived(conv?.effort ?? app.session?.effort ?? null);
  const context = $derived(conv?.context ?? null);
  const percent = $derived(context ? Math.min(100, Math.round((context.used / context.limit) * 100)) : null);
  const quota = $derived(forecast(app.quota(platform, model)));
  const agents = $derived(app.work ? app.running.filter((w) => w.kind === 'agent').length : conv?.agents ?? 0);
  const title = $derived(app.fresh ? 'New session' : app.session?.name ?? conv?.id ?? '');

  const flip = () => { if (!app.desk && !app.fresh) app.show(app.view ? '' : app.last); };
  // The bars are measured where they leave, so that they can travel to Status.
  let gauge: HTMLElement | undefined = $state();
  $effect(() => { app.bars = () => (gauge && !app.away ? [...gauge.querySelectorAll('.g')].map((b) => b.getBoundingClientRect()) : []); });
  $effect(() => { if (app.view || !labels) return; const off = () => { labels = false; }; const t = setTimeout(() => addEventListener('pointerdown', off, { once: true })); return () => { clearTimeout(t); removeEventListener('pointerdown', off); }; });
</script>

<header id="top" class:full class:away={app.away && !full && !app.desk} class:lab={labels} bind:clientHeight={app.sizes.top}>
  {#if app.desk && !app.fresh}<div class="mist" aria-hidden="true"><u></u><u></u><u></u></div>{/if}
  <div class="r1">
    <button class="rd" id="back" aria-label={app.view ? 'Back to the chat' : 'Back to sessions'} onclick={() => (app.view ? app.show('') : app.goHome())}><Icon name="back" /></button>
    <button class="who" id="who" aria-label="Session overview" onclick={flip}>
      <b>{title}</b>
      {#if !app.fresh && (model || platform)}
        <small id="model">{#if platform}<Logo of={platform} />{/if}{model ?? ''}{effort ? `, ${effort}` : ''}<em class="plus" aria-label={agents ? `${agents} agents running` : undefined}>{agents ? `+${agents}` : ''}</em></small>
      {/if}
    </button>
    <button class="rd" id="more" aria-expanded={!!app.view} aria-label="Status and Exhibits" onclick={flip}><Icon name="down" />{#if app.waiting.length}<span class="bdg">{app.waiting.length}</span>{/if}</button>
  </div>
  {#if !app.fresh}
    <button id="gauge" bind:this={gauge} aria-expanded={labels} aria-label="Context and quota" onclick={() => (labels = !labels)}>
      <span class="g"><i class="c" style:width="{percent ?? 0}%"></i></span>
      <small>{#if context}<b>Context {percent}% full</b> · {tokens(context.used)} of {tokens(context.limit)} tokens{:else}<b>Context unknown</b>{/if}</small>
      {#if quota}
        <span class="g"><i class="q" style:width="{quota.used}%"></i><i class="t" class:hot={quota.hot} style:width="{quota.ahead}%"></i></span>
        <small><b>{quota.say}</b>{quota.why ? ` · ${quota.why}` : ''}<br />{quota.outlook}</small>
      {/if}
    </button>
  {/if}
</header>
