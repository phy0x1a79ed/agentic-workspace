<script lang="ts">
  // The 2FA burst: pick how many pushes to approve, then alcor's own page takes the passkey tap.
  import { app } from '../lib/state.svelte';
  import Icon from './Icon.svelte';
  import ApprovalFrame from './ApprovalFrame.svelte';

  let { onclose }: { onclose: () => void } = $props();
  let count = $state(2);
  let src = $state('');
  let error = $state('');

  async function arm() {
    try { src = `${await app.api.approverOrigin()}/modal/twofa?count=${count}`; } catch { error = 'Could not reach the server'; }
  }
</script>

{#if src}
  <ApprovalFrame title="Approve 2FA pushes" {src} onclose={() => onclose()} />
{:else}
  <div class="veil" role="presentation">
    <div class="sheet" role="dialog" aria-modal="true" aria-label="Approve 2FA pushes">
      <header><b>Approve 2FA pushes</b><button class="rd" onclick={onclose} aria-label="Close"><Icon name="x" /></button></header>
      <span class="note">One passkey tap approves the next few pushes.</span>
      <div class="chips even">{#each [1, 2, 4] as n (n)}<button class:on={count === n} aria-pressed={count === n} onclick={() => (count = n)}>{n}</button>{/each}</div>
      {#if error}<p class="note" role="alert">{error}</p>{/if}
      <button class="yes" onclick={arm}>Continue</button>
    </div>
  </div>
{/if}
