<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError } from '../lib/api';
  import { app } from '../lib/state.svelte';

  let { node, id, work, box = $bindable() }: { node: string; id: string; work: string; box?: HTMLElement } = $props();
  const KEEP = 200_000;

  let text = $state('');
  let skipped = $state(false);
  let done = $state(false);
  let error = $state('');
  let closed = false;
  onDestroy(() => { closed = true; });

  // The last piece first, then each change while the task runs.
  async function follow() {
    let after: string | undefined;
    while (!closed && !done) {
      try {
        const out = await app.api.workOutput(node, id, work, after, after ? 20 : 0);
        const near = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 80;
        if (after === undefined) skipped = out.skipped;
        text = (text + out.text).slice(-KEEP);
        after = out.end;
        done = out.done;
        error = '';
        if (near) queueMicrotask(() => box && (box.scrollTop = box.scrollHeight));
      } catch (e) {
        if (e instanceof ApiError && e.status === 501) { error = 'Not available for this harness'; return; }
        error = e instanceof ApiError ? e.detail || e.code : 'Could not read';
        await new Promise((r) => setTimeout(r, 4000));
      }
    }
  }
  void follow();
</script>

<div id="smsgs" bind:this={box}>
  {#if skipped}<p class="note">Earlier output is not shown.</p>{/if}
  <pre>{text || (error ? '' : done ? 'It printed nothing' : 'No output yet')}</pre>
  {#if error}<p class="note">{error}</p>{/if}
</div>
