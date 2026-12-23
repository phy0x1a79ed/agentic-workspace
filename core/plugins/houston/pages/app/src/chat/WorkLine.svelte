<script lang="ts">
  import { app, problem } from '../lib/state.svelte';
  import { span } from '../lib/format';
  import type { Conversation } from './conversation.svelte';
  import type { Row } from './fold';

  let { conv, rows }: { conv: Conversation; rows: Row[] } = $props();
  const ARMED_MS = 3000;
  const DOUBLE_MS = 350;

  let now = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => { now = Date.now(); }, 1000);
    return () => clearInterval(timer);
  });
  // The turn runs from the last message that came in.
  const since = $derived(conv.items.filter((it) => it.kind === 'user').at(-1)?.at ?? null);
  const step = $derived.by(() => {
    if (conv.task) return conv.task;
    const r = rows.at(-1);
    return (r?.kind === 'fold' ? r.steps.at(-1)?.title : undefined) ?? 'Thinking';
  });

  // Stop takes two taps. The first arms it, and a quick double tap counts as one.
  let armed = $state(0);
  $effect(() => {
    if (!armed) return;
    const off = () => { armed = 0; };
    const timer = setTimeout(off, ARMED_MS);
    const away = (e: PointerEvent) => { if (e.target !== halt) off(); };
    addEventListener('pointerdown', away);
    return () => { clearTimeout(timer); removeEventListener('pointerdown', away); };
  });
  let halt: HTMLButtonElement | undefined = $state();
  function stop() {
    if (!armed) { armed = Date.now(); return; }
    if (Date.now() - armed < DOUBLE_MS) return;
    armed = 0;
    app.api.interrupt(conv.node, conv.id).catch((e) => app.toast(problem(e)));
  }
</script>

<div class="work"><i class="beat"></i><span>{step}{since ? ` · ${span(now - since)}` : ''}</span><button id="halt" bind:this={halt} class:sure={!!armed} onclick={stop}>{armed ? 'Confirm' : 'Stop'}</button></div>
