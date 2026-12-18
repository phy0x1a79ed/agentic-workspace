<script lang="ts">
  // Alcor's page does the passkey tap inside an iframe and hands back a signed grant.
  import { onMount } from 'svelte';
  import { ApiError, type Api } from '../lib/api';
  import type { Space } from '../lib/space';

  let { space, api }: { space: Space; api: Api } = $props();
  let url = $state<string | null>(null);
  let error = $state('');
  let frame: HTMLIFrameElement | undefined = $state();
  let finish: (() => void) | undefined;
  let waiting: Promise<void> | undefined;
  let frameOrigin = '';

  function close() {
    url = null;
    finish?.();
    finish = waiting = undefined;
  }

  async function show(): Promise<void> {
    if (waiting) return waiting;
    waiting = new Promise<void>((resolve) => { finish = resolve; });
    error = '';
    try {
      const me = await api.me();
      if (me.lock.open) return close();
      frameOrigin = new URL(me.unlock_url, location.href).origin;
      url = me.unlock_url;
    } catch (e) {
      error = e instanceof ApiError ? e.detail : 'Could not reach the server';
      url = '';
    }
    return waiting;
  }

  async function onMessage(e: MessageEvent) {
    if (!url || e.origin !== frameOrigin || e.source !== frame?.contentWindow) return;
    const d = e.data as { type?: string; grant?: string } | null;
    if (d?.type !== 'awm-grant' || typeof d.grant !== 'string') return;
    try {
      await api.unlock(d.grant);
      close();
    } catch (err) {
      error = err instanceof ApiError ? err.detail || err.code : 'Unlock failed';
    }
  }

  onMount(() => {
    window.addEventListener('message', onMessage);
    const off = space.listen('unlock', show);
    return () => { window.removeEventListener('message', onMessage); off(); };
  });
</script>

{#if url !== null}
  <div class="back" role="presentation">
    <div class="box" role="dialog" aria-modal="true" aria-label="Unlock Houston">
      <b>Unlock Houston</b>
      <span class="mut sm">Sending, stopping and starting sessions need a passkey. Confirm once and this browser stays unlocked for 24 hours, or until you lock it.</span>
      {#if url}
        <iframe bind:this={frame} src={url} title="Passkey" allow="publickey-credentials-get"></iframe>
      {/if}
      {#if error}<p class="err" role="alert">{error}</p>{/if}
      <button class="ghost" onclick={close}>Cancel</button>
    </div>
  </div>
{/if}

<style>
  .back { position: fixed; inset: 0; z-index: 100; background: #000a; display: flex; align-items: flex-end; justify-content: center; }
  .box { width: 100%; max-width: 440px; background: var(--s1); border: 1px solid var(--bd2); border-radius: 16px 16px 0 0; padding: 18px 18px calc(18px + env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 12px; }
  iframe { width: 100%; height: 260px; border: 1px solid var(--bd); border-radius: 10px; background: var(--s2); }
  .err { color: var(--dng); margin: 0; font-size: 14px; }
  @media (min-width: 1100px) { .back { align-items: center; } .box { border-radius: 14px; } }
</style>
