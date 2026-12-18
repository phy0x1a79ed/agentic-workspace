<script lang="ts">
  import Icon from '../../shell/Icon.svelte';
  import type { Step } from './fold';

  let { steps, running }: { steps: Step[]; running: boolean } = $props();
  let open = $state(false);
  let opened = $state<Record<string, boolean>>({});

  const failed = $derived(steps.filter((s) => s.result?.error).length);
  const newest = $derived(steps[steps.length - 1]);
  const summary = $derived(
    `${running ? 'Working' : 'Ran'} ${steps.length} ${steps.length === 1 ? 'step' : 'steps'}${failed ? `, ${failed} failed` : ''}`,
  );
</script>

<div class="fold">
  <button class="wk" class:o={open} aria-expanded={open} onclick={() => (open = !open)}>
    <Icon name="chevron" />
    <span class="sum">{summary}</span>
    {#if running}<span class="now">{newest.title}</span>{/if}
  </button>
  {#if open}
    <ul class="steps">
      {#each steps as s (s.id)}
        <li>
          <button class="st" class:err={s.result?.error} aria-expanded={!!opened[s.id]} onclick={() => (opened[s.id] = !opened[s.id])}>
            <Icon name="chevron" />
            <span class="t">{s.title}</span>
            {#if !s.result && s.tool}<span class="meta">running</span>{/if}
          </button>
          {#if opened[s.id]}
            <div class="detail">
              {#if s.note}<pre>{s.note}</pre>{/if}
              {#if s.tool}<small>Input</small><pre>{s.tool.input}{s.tool.cut ? '\n[cut]' : ''}</pre>{/if}
              {#if s.result}
                <small>{s.result.error ? 'Error' : 'Result'}</small>
                <pre class:bad={s.result.error}>{s.result.text}{s.result.cut ? '\n[cut]' : ''}</pre>
              {/if}
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .fold { align-self: stretch; max-width: 100%; }
  .wk { display: flex; align-items: center; gap: 6px; background: none; border: 1px solid var(--bd); border-radius: 10px; color: var(--tx2); font-size: 13px; padding: 0 12px 0 8px; min-height: 40px; text-align: left; max-width: 100%; }
  .wk :global(svg) { width: 16px; height: 16px; transition: transform .15s; }
  .wk.o :global(svg) { transform: rotate(90deg); }
  .wk:hover, .st:hover { background: var(--s2); color: var(--tx); }
  .st :global(svg) { width: 14px; height: 14px; color: var(--tx3); transition: transform .15s; }
  .st[aria-expanded='true'] :global(svg) { transform: rotate(90deg); }
  .sum { white-space: nowrap; }
  .now { color: var(--tx3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .steps { margin: 0 0 4px 10px; padding: 2px 0 2px 10px; border-left: 2px solid var(--bd2); list-style: none; }
  .st { display: flex; gap: 8px; width: 100%; text-align: left; background: none; border: 0; border-radius: 6px; min-height: 40px; padding: 4px 8px; font-size: 12.5px; color: var(--tx2); font-family: var(--mono); align-items: center; }
  .st.err { color: var(--dng); }
  .t { overflow-wrap: anywhere; flex: 1; min-width: 0; }
  .meta { font-size: 11px; color: var(--tx3); }
  .detail { padding: 0 8px 8px; }
  .detail small { display: block; color: var(--tx3); font-size: 11px; text-transform: uppercase; letter-spacing: .05em; margin-top: 6px; }
  pre { margin: 2px 0; background: var(--s2); border: 1px solid var(--bd); border-radius: 8px; padding: 8px 10px; font-size: 12px; overflow-x: auto; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 280px; overflow-y: auto; }
  pre.bad { border-color: var(--dng); }
</style>
