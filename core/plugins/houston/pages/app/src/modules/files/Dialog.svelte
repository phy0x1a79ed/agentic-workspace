<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } = $props();
</script>

<div class="back" role="presentation" onclick={onclose}>
  <div class="box" role="dialog" aria-modal="true" aria-label={title} tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={(e) => e.key === 'Escape' && onclose()}>
    <b>{title}</b>
    {@render children()}
  </div>
</div>

<style>
  .back { position: absolute; inset: 0; z-index: 30; background: #000a; display: flex; align-items: flex-end; justify-content: center; }
  .box { width: 100%; max-width: 480px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 16px 16px 0 0; padding: 16px 16px calc(16px + env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 10px; }
  @media (min-width: 700px) { .back { align-items: center; } .box { border-radius: 14px; } }
</style>
