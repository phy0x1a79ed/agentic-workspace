<script lang="ts">
  let { sender, text, note, waiting = false }: { sender?: string; text: string; note: string; waiting?: boolean } = $props();
</script>

<div class="peer" class:waiting>
  <span class="from">From {sender ?? 'another agent'}</span>
  <div class="said">{text}</div>
  <span class="note">{note}</span>
</div>

<style>
  .peer { max-width: 92%; align-self: flex-start; display: flex; flex-direction: column; gap: 4px; }
  .from { font-size: 12px; color: var(--agent); font-weight: 600; }
  .said { border-left: 2px solid var(--agent); padding: 2px 12px; overflow-wrap: anywhere; white-space: pre-wrap; min-width: 0; }
  .waiting .said { border-left-style: dashed; color: var(--tx2); }
  .note { font-size: 12px; color: var(--tx3); }
</style>
