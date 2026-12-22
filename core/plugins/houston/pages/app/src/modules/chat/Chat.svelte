<script lang="ts">
  import { fact } from '../../lib/facts.svelte';
  import type { ModuleContext } from '../../lib/types';
  import Thread from './Thread.svelte';

  let { ctx }: { ctx: ModuleContext } = $props();
  const selected = fact(ctx.space, 'selected');
</script>

{#if selected.value}
  {#key `${selected.value.node}/${selected.value.id}`}
    <Thread {ctx} node={selected.value.node} id={selected.value.id} />
  {/key}
{:else}
  <p class="empty">Choose a session</p>
{/if}
