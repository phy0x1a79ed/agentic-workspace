<script lang="ts">
  // One service switch: alcor's own page names the switch and takes the passkey tap. A core service asks first.
  import { app } from '../lib/state.svelte';
  import ApprovalFrame from './ApprovalFrame.svelte';

  let { node, service, on, risky, onclose }: {
    node: string; service: string; on: boolean; risky: boolean; onclose: (ok: boolean) => void;
  } = $props();
  let src = $state('');
  let error = $state('');
  let sure = $state(!risky || on);

  $effect(() => {
    if (!sure) return;
    app.api.approverOrigin()
      .then((o) => { src = `${o}/modal/service?${new URLSearchParams({ node, service, on: on ? '1' : '0' })}`; })
      .catch(() => { error = 'Could not reach the server'; });
  });
</script>

<ApprovalFrame title="Switch {service} on {node} {on ? 'on' : 'off'}" {src} {onclose}>
  {#if !sure}
    <span class="note">This is a core service. Without it Houston, or the machine's links, can stop working.</span>
    <button class="yes" onclick={() => (sure = true)}>Switch it off</button>
  {/if}
  {#if error}<p class="note" role="alert">{error}</p>{/if}
</ApprovalFrame>
