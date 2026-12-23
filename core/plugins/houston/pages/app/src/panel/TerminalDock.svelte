<script lang="ts">
  import { app } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';
  import EndShell from './EndShell.svelte';

  /** The open terminal in its place. tmux keeps its shell while it is out of sight, until the power button ends it. */
  const at = $derived(app.shell);
  const key = $derived(at && `${at.node}/${at.project ?? ''}/${at.scope ?? ''}`);
  const leave = () => { app.tty = false; };
</script>

{#if app.tty && at && !app.fresh}
  <section id="tty" aria-label="Terminal">
    <div class="th">
      <span class="nm"><Icon name="term" /><span>{at.name}</span></span>
      <button onclick={leave} aria-label="Leave the terminal running"><Icon name="down" /></button>
      <EndShell {at} onend={leave} />
    </div>
    {#key key}
      {#await import('./Terminal.svelte') then t}<t.default {at} />{/await}
    {/key}
  </section>
{/if}
