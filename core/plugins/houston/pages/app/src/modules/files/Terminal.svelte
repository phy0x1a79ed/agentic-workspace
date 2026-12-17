<script lang="ts">
  // The tmux session `houston` of one machine. It needs the lock, and a lost connection comes back while the lock is open.
  import { onMount } from 'svelte';
  import { FitAddon } from '@xterm/addon-fit';
  import { Terminal } from '@xterm/xterm';
  import '@xterm/xterm/css/xterm.css';
  import type { ModuleContext } from '../../lib/types';

  let { ctx, node, cwd }: { ctx: ModuleContext; node: string; cwd: string } = $props();

  type Status = 'connecting' | 'live' | 'locked' | 'ended' | 'down';
  let status = $state<Status>('connecting');
  let why = $state('');
  let ctrl = $state(false);
  let hint = $state('');
  let host: HTMLElement | undefined = $state();
  const act = { paste: async () => {}, press: (_: string) => {}, again: () => {} };

  const BACKOFF_MS = [500, 1000, 2000, 4000, 8000];
  const bytes = new TextEncoder();
  const keys: [string, string][] = [['Esc', '\x1b'], ['Tab', '\t'], ['\u2190', '\x1b[D'], ['\u2193', '\x1b[B'], ['\u2191', '\x1b[A'], ['\u2192', '\x1b[C'], ['|', '|'], ['/', '/']];

  onMount(() => {
    const css = getComputedStyle(document.documentElement);
    const term = new Terminal({
      cursorBlink: true, fontSize: 13, fontFamily: css.getPropertyValue('--mono') || 'monospace', scrollback: 5000, allowProposedApi: false,
      theme: { background: css.getPropertyValue('--bg').trim() || '#0e0e10', foreground: css.getPropertyValue('--tx').trim() || '#e8e8ec', cursor: css.getPropertyValue('--ac').trim() || '#3b82f6' },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host!);
    let ws: WebSocket | null = null;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let attempt = 0;
    let gone = false;

    const send = (data: string) => { if (ws?.readyState === WebSocket.OPEN) ws.send(bytes.encode(data)); };
    const lockOpen = () => ctx.space.get('lock')?.open ?? false;

    term.onData((d) => {
      if (ctrl && d.length === 1) {
        const c = d.toUpperCase().charCodeAt(0);
        ctrl = false;
        if (c >= 64 && c <= 95) return send(String.fromCharCode(c - 64));
      }
      send(d);
    });
    term.onResize(({ cols, rows }) => { if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ op: 'resize', cols, rows })); });

    async function connect() {
      clearTimeout(retry);
      if (gone) return;
      status = 'connecting';
      if (!lockOpen()) {
        await ctx.api.me().catch(() => {});
        if (!lockOpen()) await ctx.space.post('unlock');
        if (!lockOpen()) { status = 'locked'; return; }
      }
      fit.fit();
      const sock = new WebSocket(ctx.api.termUrl(node, cwd, term.cols, term.rows));
      ws = sock;
      sock.binaryType = 'arraybuffer';
      let opened = false;
      sock.onopen = () => { opened = true; attempt = 0; status = 'live'; term.focus(); };
      sock.onmessage = (e) => {
        if (typeof e.data === 'string') {
          try { const end = JSON.parse(e.data) as { t?: string; reason?: string }; if (end.t === 'end') why = end.reason ?? ''; } catch { /* not a frame */ }
        } else term.write(new Uint8Array(e.data as ArrayBuffer));
      };
      sock.onclose = () => {
        if (gone || ws !== sock) return;
        ws = null;
        if (why === 'exit') { status = 'ended'; return; }
        if (why === 'locked' || (!opened && !lockOpen())) { status = 'locked'; return; }
        status = 'down';
        retry = setTimeout(() => void connect(), BACKOFF_MS[Math.min(attempt++, BACKOFF_MS.length - 1)]);
      };
    }

    const resized = new ResizeObserver(() => { if (host?.clientWidth) fit.fit(); });
    resized.observe(host!);
    const unwatch = ctx.space.watch('lock', (l) => { if (l.open && (status === 'locked' || status === 'down')) void connect(); });
    requestAnimationFrame(() => { fit.fit(); void connect(); });

    act.paste = async () => {
      try {
        term.paste(await navigator.clipboard.readText());
        hint = '';
      } catch {
        hint = 'Paste with the keyboard: press and hold in the terminal.';
      }
    };
    act.press = (seq: string) => { send(seq); term.focus(); };
    act.again = () => { why = ''; void connect(); };

    return () => { gone = true; clearTimeout(retry); resized.disconnect(); unwatch(); ws?.close(); term.dispose(); };
  });

  const keep = (e: PointerEvent) => e.preventDefault();
</script>

<div class="term">
  <div class="screen" bind:this={host}></div>
  {#if status !== 'live'}
    <div class="over">
      {#if status === 'connecting'}Connecting{:else if status === 'down'}Connection lost. Trying again{:else if status === 'locked'}
        Typing needs the lock. <button class="pri" onclick={() => act.again()}>Unlock</button>
      {:else}The shell ended. <button class="pri" onclick={() => act.again()}>Start again</button>{/if}
    </div>
  {/if}
  <div class="keys" role="toolbar" aria-label="Terminal keys">
    {#each keys.slice(0, 2) as [label, seq] (label)}
      <button tabindex="-1" onpointerdown={keep} onclick={() => act.press(seq)}>{label}</button>
    {/each}
    <button tabindex="-1" class:on={ctrl} aria-pressed={ctrl} onpointerdown={keep} onclick={() => (ctrl = !ctrl)}>Ctrl</button>
    {#each keys.slice(2) as [label, seq] (label)}
      <button tabindex="-1" onpointerdown={keep} onclick={() => act.press(seq)}>{label}</button>
    {/each}
    <button tabindex="-1" onpointerdown={keep} onclick={() => act.paste()}>Paste</button>
  </div>
  {#if hint}<p class="hint">{hint}</p>{/if}
</div>

<style>
  .term { flex: 1; min-height: 0; display: flex; flex-direction: column; background: var(--bg); position: relative; }
  .screen { flex: 1; min-height: 0; padding: 4px 6px; overflow: hidden; }
  .over { position: absolute; left: 0; right: 0; top: 0; padding: 8px 12px; background: var(--s2); border-bottom: 1px solid var(--bd2); font-size: 13px; display: flex; align-items: center; gap: 10px; z-index: 2; }
  .over button { min-height: 36px; }
  .keys { display: flex; gap: 6px; padding: 6px; border-top: 1px solid var(--bd); overflow-x: auto; flex: none; scrollbar-width: none; }
  .keys button { flex: 1 0 auto; min-width: 44px; background: var(--s2); font-family: var(--mono); font-size: 13px; padding: 0 10px; }
  .keys button.on { background: var(--ac); border-color: var(--ac); color: var(--acx); }
  .hint { margin: 0; padding: 4px 12px; font-size: 12px; color: var(--tx3); }
</style>
