<script lang="ts">
  import type { AgentEvent } from '../../lib/types';
  import Icon from '../../shell/Icon.svelte';
  import Markdown from './Markdown.svelte';

  /** A subagent that started or ended, with its task or its report a tap away. */
  let { title, event, text }: { title: string; event: AgentEvent; text: string } = $props();
  let open = $state(false);
</script>

<div class="agent" class:bad={event === 'failed'}>
  <button aria-expanded={text ? open : undefined} disabled={!text} onclick={() => (open = !open)}>
    {#if text}<Icon name="chevron" />{/if}
    <span><b>Agent {event}:</b> {title}</span>
  </button>
  {#if open}
    <div class="said">{#if event === 'started'}<pre>{text}</pre>{:else}<Markdown {text} />{/if}</div>
  {/if}
</div>

<style>
  .agent { align-self: stretch; border-left: 2px solid var(--agent); font-size: 13px; color: var(--tx2); }
  .agent.bad { border-color: var(--dng); }
  button { display: flex; align-items: center; gap: 6px; width: 100%; min-height: 40px; padding: 4px 10px; text-align: left; background: none; border: 0; border-radius: 0 8px 8px 0; color: inherit; font-size: inherit; opacity: 1; }
  button:hover:enabled { background: var(--s2); color: var(--tx); }
  button :global(svg) { flex: none; width: 16px; height: 16px; transition: transform .15s; }
  button[aria-expanded='true'] :global(svg) { transform: rotate(90deg); }
  span { min-width: 0; overflow-wrap: anywhere; }
  b { color: var(--agent); font-weight: 600; }
  .bad b { color: var(--dng); }
  .said { padding: 2px 12px 8px; color: var(--tx); line-height: 1.6; max-height: 420px; overflow-y: auto; overflow-wrap: anywhere; }
  pre { margin: 0; font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
