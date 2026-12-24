<script lang="ts">
  /** A message from another agent. A long one shows its first lines, with the rest a tap away. */
  let { sender, text, waiting = false }: { sender?: string; text: string; waiting?: boolean } = $props();
  let open = $state(false);
  let long = $state(false);
  let said: HTMLElement;
  let width = $state(0);
  $effect(() => { void text; if (width && !open) long = said.scrollHeight > said.clientHeight + 1; });
</script>

<div class="peer" class:wait={waiting}>
  <small>From {sender ?? 'another agent'}{waiting ? ', waiting its turn' : ''}</small>
  <div class="said" class:short={!open} bind:this={said} bind:clientWidth={width}>{text}</div>
  {#if long}<button aria-expanded={open} onclick={() => (open = !open)}>{open ? 'Show less' : 'Show all'}</button>{/if}
</div>
