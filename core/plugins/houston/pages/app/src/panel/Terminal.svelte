<script lang="ts">
  import { onMount } from 'svelte';
  import { FitAddon } from '@xterm/addon-fit';
  import { Terminal } from '@xterm/xterm';
  import '@xterm/xterm/css/xterm.css';
  import { app, type Shell } from '../lib/state.svelte';

  /** One tmux session, of a scope or of a machine. */
  let { at, folded }: { at: Shell; folded: boolean } = $props();

  type Status = 'connecting' | 'live' | 'ended' | 'down';
  let status = $state<Status>('connecting');
  let why = $state('');
  let ctrl = $state(false);
  let host: HTMLElement | undefined = $state();
  const act = { paste: async () => {}, press: (_: string) => {}, again: () => {} };

  const BACKOFF_MS = [500, 1000, 2000, 4000, 8000];
  const bytes = new TextEncoder();
  const keys: [string, string][] = [['Esc', '\x1b'], ['Tab', '\t'], ['\u2190', '\x1b[D'], ['\u2193', '\x1b[B'], ['\u2191', '\x1b[A'], ['\u2192', '\x1b[C'], ['|', '|'], ['/', '/']];

  onMount(() => {
    const term = new Terminal({
      cursorBlink: true, fontSize: 13, fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace', scrollback: 5000, allowProposedApi: false,
      theme: { background: '#131312', foreground: '#d5d2ca', cursor: '#3b82f6' },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host!);
    let ws: WebSocket | null = null;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let attempt = 0;
    let gone = false;

    const send = (data: string) => { if (ws?.readyState === WebSocket.OPEN) ws.send(bytes.encode(data)); };

    term.onData((d) => {
      if (ctrl && d.length === 1) {
        const c = d.toUpperCase().charCodeAt(0);
        ctrl = false;
        if (c >= 64 && c <= 95) return send(String.fromCharCode(c - 64));
      }
      send(d);
    });
    term.onResize(({ cols, rows }) => { if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ op: 'resize', cols, rows })); });

    function connect() {
      clearTimeout(retry);
      if (gone) return;
      status = 'connecting';
      fit.fit();
      const sock = new WebSocket(app.api.termUrl(at, term.cols, term.rows));
      ws = sock;
      sock.binaryType = 'arraybuffer';
      sock.onopen = () => { attempt = 0; status = 'live'; term.focus(); };
      sock.onmessage = (e) => {
        if (typeof e.data === 'string') {
          try { const end = JSON.parse(e.data) as { t?: string; reason?: string }; if (end.t === 'end') why = end.reason ?? ''; } catch { /* not a frame */ }
        } else term.write(new Uint8Array(e.data as ArrayBuffer));
      };
      sock.onclose = () => {
        if (gone || ws !== sock) return;
        ws = null;
        if (why === 'exit') { status = 'ended'; return; }
        status = 'down';
        retry = setTimeout(() => connect(), BACKOFF_MS[Math.min(attempt++, BACKOFF_MS.length - 1)]);
      };
    }

    const resized = new ResizeObserver(() => { if (host?.clientWidth) fit.fit(); });
    resized.observe(host!);
    requestAnimationFrame(() => { fit.fit(); connect(); });

    act.paste = async () => {
      try {
        term.paste(await navigator.clipboard.readText());
      } catch {
        app.toast('Paste with the keyboard: press and hold in the terminal');
      }
    };
    act.press = (seq: string) => { send(seq); term.focus(); };
    act.again = () => { why = ''; connect(); };

    return () => { gone = true; clearTimeout(retry); resized.disconnect(); ws?.close(); term.dispose(); };
  });

  const keep = (e: PointerEvent) => e.preventDefault();
</script>

<div class="tb" class:gone={folded}>
  <div class="screen" bind:this={host}></div>
  {#if status !== 'live'}
    <div class="over">
      {#if status === 'connecting'}Connecting{:else if status === 'down'}No connection. Trying again
      {:else}The shell ended. <button onclick={() => act.again()}>Start again</button>{/if}
    </div>
  {/if}
</div>
<div class="keys" role="toolbar" aria-label="Terminal keys">
  {#each keys.slice(0, 2) as [label, seq] (label)}<button tabindex="-1" onpointerdown={keep} onclick={() => act.press(seq)}>{label}</button>{/each}
  <button tabindex="-1" class:on={ctrl} aria-pressed={ctrl} onpointerdown={keep} onclick={() => (ctrl = !ctrl)}>Ctrl</button>
  {#each keys.slice(2) as [label, seq] (label)}<button tabindex="-1" onpointerdown={keep} onclick={() => act.press(seq)}>{label}</button>{/each}
  <button tabindex="-1" onpointerdown={keep} onclick={() => act.paste()}>Paste</button>
</div>

<style>
  .tb { position: relative; padding: 0 10px 8px 16px; }
  .gone { display: none; }
  .screen { height: 100%; overflow: hidden; }
  .over { position: absolute; z-index: 2; inset: 0 0 auto; padding: 4px 16px 8px; background: #131312; color: var(--tx2); display: flex; gap: 12px; }
  .over button { color: #9cc2ff; }
</style>
