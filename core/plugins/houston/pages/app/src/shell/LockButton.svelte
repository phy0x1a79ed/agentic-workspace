<script lang="ts">
  import type { Api } from '../lib/api';
  import { fact } from '../lib/facts.svelte';
  import type { Space } from '../lib/space';
  import Icon from './Icon.svelte';

  let { space, api, label = false, class: cls = '' }: { space: Space; api: Api; label?: boolean; class?: string } = $props();
  const lock = fact(space, 'lock');
  const open = $derived(lock.value?.open ?? false);

  function toggle() {
    if (open) void api.lock().catch(() => {});
    else void space.post('unlock');
  }
</script>

<button class="{cls} lockb" class:open onclick={toggle} aria-label={open ? 'Unlocked. Tap to lock' : 'Locked. Tap to unlock'}>
  <Icon name={open ? 'unlock' : 'lock'} />
  {#if label}<span class="lb">{open ? 'Unlocked' : 'Locked'}</span>{/if}
</button>

<style>
  .open { color: var(--ok); }
</style>
