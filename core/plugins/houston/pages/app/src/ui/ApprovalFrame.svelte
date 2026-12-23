<script lang="ts">
  // A dialog around one of alcor's passkey pages. The page tells its parent {type: "awm-approval", ok}.
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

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
<div class="veil" role="presentation">
  <div class="sheet" role="dialog" aria-modal="true" aria-label={title}>
    <header><b>{title}</b><button class="rd" onclick={() => onclose(ok)} aria-label="Close"><Icon name="x" /></button></header>
    {@render children?.()}
    <iframe bind:this={frame} {src} {title} allow="publickey-credentials-get"></iframe>
  </div>
</div>
