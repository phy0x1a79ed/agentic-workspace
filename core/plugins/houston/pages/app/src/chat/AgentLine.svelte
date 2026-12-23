<script lang="ts">
  import type { AgentEvent } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import Markdown from './Markdown.svelte';

  /** A subagent that started or ended, with its task or its report a tap away. */
  let { title, event, text }: { title: string; event: AgentEvent; text: string } = $props();
  let open = $state(false);
</script>

<button class="steps" class:bad={event === 'failed'} aria-expanded={text ? open : undefined} disabled={!text} onclick={() => (open = !open)}>
  <Icon name="chev" /><span>Agent {event}: {title}</span>
</button>
{#if open}
  <div class="opened">{#if event === 'started'}<pre>{text}</pre>{:else}<Markdown {text} />{/if}</div>
{/if}
