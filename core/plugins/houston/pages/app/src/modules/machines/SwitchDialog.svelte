<script lang="ts">
  // One service switch: alcor's own page names the switch and takes the passkey tap. A core service asks first.
  import type { Api } from '../../lib/api';
  import ApprovalFrame from '../../lib/ApprovalFrame.svelte';

  let { api, node, service, on, risky, onclose }: {
    api: Api; node: string; service: string; on: boolean; risky: boolean; onclose: (ok: boolean) => void;
  } = $props();
  let src = $state('');
  let error = $state('');
  let sure = $state(!risky || on);
  const word = $derived(on ? 'on' : 'off');

  $effect(() => {
    if (!sure) return;
    api.approverOrigin()
      .then((o) => { src = `${o}/modal/service?${new URLSearchParams({ node, service, on: on ? '1' : '0' })}`; })
      .catch(() => { error = 'Could not reach the server'; });
  });
</script>

{#if src}
  <ApprovalFrame title="Switch {service} on {node} {word}" {src} {onclose}>
    <span class="mut sm">Confirm with your passkey in the frame below.</span>
  </ApprovalFrame>
{:else}
  <div class="back" role="presentation">
    <div class="box" role="dialog" aria-modal="true" aria-label="Switch {service} {word}">
      <b>Switch {service} on {node} {word}</b>
      {#if !sure}
        <span class="warn">{service} on {node} is a core service. Switching it off can break the Control panel or the node's links.</span>
        <button class="dng" onclick={() => (sure = true)}>Continue</button>
      {/if}
      {#if error}<p class="err" role="alert">{error}</p>{/if}
      <button class="ghost" onclick={() => onclose(false)}>Cancel</button>
    </div>
  </div>
{/if}

<style>
  .back { position: fixed; inset: 0; z-index: 100; background: #000a; display: flex; align-items: flex-end; justify-content: center; }
  .box { width: 100%; max-width: 440px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 16px 16px 0 0; padding: 18px 18px calc(18px + env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 12px; }
  .warn { color: var(--warn); font-size: 14px; }
  .err { color: var(--dng); margin: 0; font-size: 14px; }
  @media (min-width: 1100px) { .back { align-items: center; } .box { border-radius: 14px; } }
</style>
