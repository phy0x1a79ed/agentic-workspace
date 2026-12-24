<script lang="ts">
  import Account from './Account.svelte';
  import Models from './Models.svelte';
  import Network from './Network.svelte';
  import Resources from './Resources.svelte';
  import Services from './Services.svelte';
  import { facts } from './facts.svelte';
  import type { SystemsView } from './views';

  let { view, shown }: { view: SystemsView; shown: boolean } = $props();
  $effect(() => { if (shown) return facts.run(); });
</script>

{#if view === 'resources'}<Resources />{:else if view === 'network'}<Network />{:else if view === 'services'}<Services />{:else if view === 'models'}<Models />{:else}<Account />{/if}
