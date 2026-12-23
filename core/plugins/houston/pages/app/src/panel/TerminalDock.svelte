<script lang="ts">
  import { app } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';

  /** The open terminal in its place. It folds into its own title. tmux keeps it alive while it is closed. */
  const open = $derived(app.tty === 2);
  const at = $derived(app.shell);
  const flip = () => { app.tty = open ? 1 : 2; };
  const key = $derived(at && `${at.node}/${at.project ?? ''}/${at.scope ?? ''}`);
</script>

{#if app.tty && at && !app.fresh}
  <section id="tty" aria-label="Terminal" class:tdown={!open}>
    <div class="th">
      <button class="nm" onclick={flip} aria-label={open ? 'Fold the terminal' : 'Open the terminal'}><Icon name="term" /><span>{at.name}</span></button>
      <button id="tfold" onclick={flip} aria-label={open ? 'Fold the terminal' : 'Open the terminal'}><Icon name="down" /></button>
      <button onclick={() => (app.tty = 0)} aria-label="Close the terminal"><Icon name="x" /></button>
    </div>
    {#key key}
      {#await import('./Terminal.svelte') then t}<t.default {at} folded={!open} />{/await}
    {/key}
  </section>
{/if}
