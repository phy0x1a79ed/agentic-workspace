<script lang="ts">
  // One service switch: alcor's own page names the switch and takes the passkey tap. A core service asks first.
  import { app } from '../lib/state.svelte';
  import Icon from './Icon.svelte';
  import ApprovalFrame from './ApprovalFrame.svelte';

  let { node, service, on, risky, onclose }: {
    node: string; service: string; on: boolean; risky: boolean; onclose: (ok: boolean) => void;
  } = $props();
  let src = $state('');
  let error = $state('');
  let sure = $state(!risky || on);
  const word = $derived(on ? 'on' : 'off');

  $effect(() => {
    if (!sure) return;
    app.api.approverOrigin()
      .then((o) => { src = `${o}/modal/service?${new URLSearchParams({ node, service, on: on ? '1' : '0' })}`; })
      .catch(() => { error = 'Could not reach the server'; });
  });
</script>

{#if src}
  <ApprovalFrame title="Switch {service} on {node} {word}" {src} {onclose} />
{:else}
  <div class="veil" role="presentation">
    <div class="sheet" role="dialog" aria-modal="true" aria-label="Switch {service} {word}">
      <header><b>Switch {service} on {node} {word}</b><button class="rd" onclick={() => onclose(false)} aria-label="Close"><Icon name="x" /></button></header>
      {#if !sure}
        <span class="note">This is a core service. Without it Houston, or the machine's links, can stop working.</span>
        <button class="yes" onclick={() => (sure = true)}>Switch it off</button>
      {/if}
      {#if error}<p class="note" role="alert">{error}</p>{/if}
    </div>
  </div>
{/if}
