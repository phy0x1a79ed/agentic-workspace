<script lang="ts">
  import Icon from '../ui/Icon.svelte';
  import { summarize, type Step } from './fold';

  let { steps, running }: { steps: Step[]; running: boolean } = $props();
  let open = $state(false);
  let opened = $state<Record<string, boolean>>({});

  const summary = $derived(summarize(steps, running));
</script>

<button class="steps" aria-expanded={open} onclick={() => (open = !open)}><Icon name="chev" /><span>{summary}</span></button>
{#if open}
  <ul class="opened">
    {#each steps as s (s.id)}
      <li>
        <button class="steps" class:bad={s.result?.error} aria-expanded={!!opened[s.id]} onclick={() => (opened[s.id] = !opened[s.id])}><Icon name="chev" /><span>{s.title}{!s.result && s.tool ? ', running' : ''}</span></button>
        {#if opened[s.id]}
          {#if s.note}<pre>{s.note}</pre>{/if}
          {#if s.tool}<pre>{s.tool.input}{s.tool.cut ? '\n[cut]' : ''}</pre>{/if}
          {#if s.result}<pre class:bad={s.result.error}>{s.result.text}{s.result.cut ? '\n[cut]' : ''}</pre>{/if}
        {/if}
      </li>
    {/each}
  </ul>
{/if}
