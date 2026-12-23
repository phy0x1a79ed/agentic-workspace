<script lang="ts">
  /** A message from another agent. A long one shows its first lines, with the rest a tap away. */
  let { sender, text, note, waiting = false }: { sender?: string; text: string; note: string; waiting?: boolean } = $props();
  let open = $state(false);
  let long = $state(false);
  let said: HTMLElement;
  let width = $state(0);
  $effect(() => { void text; if (width && !open) long = said.scrollHeight > said.clientHeight + 1; });
</script>

<div class="peer" class:waiting>
  <span class="from">From {sender ?? 'another agent'}</span>
  <div class="said" class:short={!open} bind:this={said} bind:clientWidth={width}>{text}</div>
  {#if long}<button aria-expanded={open} onclick={() => (open = !open)}>{open ? 'Show less' : 'Show all'}</button>{/if}
  <span class="note">{note}</span>
</div>

<style>
  .peer { max-width: 92%; align-self: flex-start; display: flex; flex-direction: column; align-items: flex-start; gap: 4px; }
  .from { font-size: 12px; color: var(--agent); font-weight: 600; }
  .said { border-left: 2px solid var(--agent); padding: 0 12px; overflow-wrap: anywhere; white-space: pre-wrap; min-width: 0; max-width: 100%; }
  .short { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 4; line-clamp: 4; overflow: hidden; }
  .waiting .said { border-left-style: dashed; color: var(--tx2); }
  button { min-height: 40px; padding: 4px 14px; background: none; border: 0; color: var(--agent); font-size: 13px; }
  .note { font-size: 12px; color: var(--tx3); }
</style>
