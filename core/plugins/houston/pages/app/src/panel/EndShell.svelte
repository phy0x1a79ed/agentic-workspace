<script lang="ts">
  import { problem } from '../lib/api';
  import { app, type Shell } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';

  /** Ends a terminal's shell. The first tap asks, because what runs in it goes too. */
  let { at, onend }: { at: Shell; onend: () => void } = $props();
  let sure = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(timer));

  async function tap() {
    clearTimeout(timer);
    sure = !sure;
    if (sure) { timer = setTimeout(() => { sure = false; }, 4000); return; }
    try { await app.api.shell(at, true); onend(); } catch (e) { app.toast(`Not ended: ${problem(e)}`); }
  }
</script>

<button class="kill" class:sure onclick={tap} aria-label={sure ? 'End the terminal now' : 'End the terminal'}><Icon name="power" />{#if sure}End it{/if}</button>
