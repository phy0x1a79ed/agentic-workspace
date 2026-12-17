<script lang="ts">
  // A dialog around one of alcor's passkey pages. The page tells its parent {type: "awm-approval", ok}.
  import type { Snippet } from 'svelte';
  import Icon from '../shell/Icon.svelte';

  let { title, src, onclose, children }: { title: string; src: string; onclose: (ok: boolean) => void; children?: Snippet } = $props();
  let frame: HTMLIFrameElement | undefined = $state();
  let ok = false;

  function heard(e: MessageEvent) {
    const d = e.data as { type?: string; ok?: boolean } | null;
    if (e.origin !== new URL(src, location.href).origin || e.source !== frame?.contentWindow || d?.type !== 'awm-approval') return;
    ok = !!d.ok;
    if (ok) onclose(true);
  }
</script>

<svelte:window onmessage={heard} />
<div class="back" role="presentation">
  <div class="box" role="dialog" aria-modal="true" aria-label={title}>
    <div class="top"><b>{title}</b><button class="ghost x" onclick={() => onclose(ok)} aria-label="Close"><Icon name="x" /></button></div>
    {@render children?.()}
    <iframe bind:this={frame} {src} {title} allow="publickey-credentials-get"></iframe>
  </div>
</div>

<style>
  .back { position: fixed; inset: 0; z-index: 100; background: #000a; display: flex; align-items: flex-end; justify-content: center; }
  .box { width: 100%; max-width: 440px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 16px 16px 0 0; padding: 14px 18px calc(18px + env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 12px; }
  .top { display: flex; align-items: center; justify-content: space-between; }
  .x { min-width: 44px; padding: 0; display: grid; place-items: center; }
  iframe { width: 100%; height: 300px; border: 1px solid var(--bd); border-radius: 10px; background: var(--s2); }
  @media (min-width: 1100px) { .back { align-items: center; } .box { border-radius: 14px; } }
</style>
