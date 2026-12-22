<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError } from '../../lib/api';
  import type { ModuleContext } from '../../lib/types';

  let { ctx, node, id, work }: { ctx: ModuleContext; node: string; id: string; work: string } = $props();
  const KEEP = 200_000;

  let text = $state('');
  let skipped = $state(false);
  let done = $state(false);
  let error = $state('');
  let box: HTMLElement | undefined = $state();
  let closed = false;
  onDestroy(() => { closed = true; });

  // The last piece first, then each change while the task runs.
  async function follow() {
    let after: string | undefined;
    while (!closed && !done) {
      try {
        const out = await ctx.api.workOutput(node, id, work, after, after ? 20 : 0);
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

<p class="mut sm note">Output, read only.{done ? ' The task has ended.' : ' It follows while this is open.'}</p>
{#if skipped}<p class="mut sm note">Earlier output is not shown.</p>{/if}
<pre bind:this={box}>{text || (error ? '' : 'No output yet')}</pre>
{#if error}<p class="err" role="alert">{error}</p>{/if}

<style>
  .note { margin: 0; }
  pre { margin: 0; background: var(--s2); border: 1px solid var(--bd); border-radius: 8px; padding: 10px 12px; font-size: 12.5px; line-height: 1.5; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; flex: 1; min-height: 240px; }
  .err { color: var(--dng); font-size: 13px; margin: 0; }
</style>
