<script lang="ts">
  // The 2FA burst: pick how many pushes to approve, then alcor's own page takes the passkey tap.
  import type { Api } from '../lib/api';
  import ApprovalFrame from '../lib/ApprovalFrame.svelte';

  let { api, onclose }: { api: Api; onclose: () => void } = $props();
  let count = $state(2);
  let src = $state('');
  let error = $state('');

  async function arm() {
    try { src = `${await api.approverOrigin()}/modal/twofa?count=${count}`; } catch { error = 'Could not reach the server'; }
  }
</script>

{#if src}
  <ApprovalFrame title="Arm 2FA approvals" {src} onclose={() => onclose()} />
{:else}
  <div class="back" role="presentation">
    <div class="box" role="dialog" aria-modal="true" aria-label="Arm 2FA approvals">
      <b>Arm 2FA approvals</b>
      <span class="mut sm">Approve the next few 2FA pushes with one passkey tap.</span>
      <div class="counts" role="radiogroup" aria-label="Pushes to approve">
        {#each [1, 2, 4] as n (n)}
          <button role="radio" aria-checked={count === n} class:pri={count === n} onclick={() => (count = n)}>{n}</button>
        {/each}
      </div>
      {#if error}<p class="err" role="alert">{error}</p>{/if}
      <button class="pri" onclick={arm}>Continue</button>
      <button class="ghost" onclick={onclose}>Cancel</button>
    </div>
  </div>
{/if}

<style>
  .back { position: fixed; inset: 0; z-index: 100; background: #000a; display: flex; align-items: flex-end; justify-content: center; }
  .box { width: 100%; max-width: 440px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 16px 16px 0 0; padding: 18px 18px calc(18px + env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 12px; }
  .counts { display: grid; grid-template-columns: repeat(3, 1fr); gap: 8px; }
  .err { color: var(--dng); margin: 0; font-size: 14px; }
  @media (min-width: 1100px) { .back { align-items: center; } .box { border-radius: 14px; } }
</style>
