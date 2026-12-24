<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';
  import TwofaDialog from '../ui/TwofaDialog.svelte';

  let twofa = $state(false);
</script>

<button class="term" onclick={() => (twofa = true)}><Icon name="key" />Approve 2FA pushes</button>
<button class="term" onclick={() => void app.api.signOut().catch((e) => app.toast(problem(e)))}><Icon name="power" />Sign out</button>
{#if twofa}<TwofaDialog onclose={() => (twofa = false)} />{/if}
