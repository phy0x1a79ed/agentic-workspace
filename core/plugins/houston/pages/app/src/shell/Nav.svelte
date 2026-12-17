<script lang="ts">
  import type { Api } from '../lib/api';
  import { fact } from '../lib/facts.svelte';
  import type { Home } from '../lib/route';
  import type { Space } from '../lib/space';
  import Icon from './Icon.svelte';
  import LockButton from './LockButton.svelte';

  let { home, space, api, onhome, onnew }: {
    home: Home; space: Space; api: Api; onhome: (h: Home) => void; onnew: () => void;
  } = $props();
  const events = fact(space, 'events');
</script>

<nav id="nav" aria-label="Home views">
  <button class="nb" class:on={home === 'tree'} onclick={() => onhome('tree')}><Icon name="tree" /><span class="lb">Tree</span></button>
  <button class="nb" class:on={home === 'events'} onclick={() => onhome('events')}><Icon name="events" /><span class="lb">Events</span>{#if events.value?.length}<span class="bdg" aria-label="{events.value.length} waiting">{events.value.length}</span>{/if}</button>
  <button class="nb add" onclick={onnew} aria-label="New session"><span class="circ"><Icon name="plus" /></span><span class="lb">New</span></button>
  <button class="nb" class:on={home === 'machines'} onclick={() => onhome('machines')}><Icon name="machines" /><span class="lb">Machines</span></button>
  <LockButton {space} {api} label class="nb lockn" />
</nav>
