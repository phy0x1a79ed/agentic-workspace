<script lang="ts">
  import type { Api } from '../lib/api';
  import { fact } from '../lib/facts.svelte';
  import type { Home } from '../lib/route';
  import type { Space } from '../lib/space';
  import Icon from './Icon.svelte';

  let { home, space, api, onhome, onnew }: {
    home: Home; space: Space; api: Api; onhome: (h: Home) => void; onnew: () => void;
  } = $props();
  const events = fact(space, 'events');
  const waiting = $derived((events.value ?? []).filter((e) => e.waiting).length);
  let settings: HTMLDialogElement;
  let error = $state('');
  let busy = $state(false);

  async function signOut() {
    busy = true;
    try {
      await api.signOut();
    } catch {
      error = 'Could not sign out. Try again.';
      busy = false;
    }
  }
</script>

<nav id="nav" aria-label="Home views">
  <button class="nb" class:on={home === 'tree'} onclick={() => onhome('tree')}><Icon name="tree" /><span class="lb">Tree</span></button>
  <button class="nb" class:on={home === 'events'} onclick={() => onhome('events')}><Icon name="events" /><span class="lb">Events</span>{#if waiting}<span class="bdg" aria-label="{waiting} waiting">{waiting}</span>{/if}</button>
  <button class="nb add" onclick={onnew} aria-label="New session"><span class="circ"><Icon name="plus" /></span><span class="lb">New</span></button>
  <button class="nb" class:on={home === 'machines'} onclick={() => onhome('machines')}><Icon name="machines" /><span class="lb">Machines</span></button>
  <button class="nb settings" aria-label="Settings" onclick={() => settings.showModal()}><Icon name="settings" /><span class="lb">Settings</span></button>
</nav>

<dialog bind:this={settings} aria-labelledby="settings-title">
  <h2 id="settings-title">Settings</h2>
  <p>Sign out of Houston on this browser.</p>
  {#if error}<p role="alert">{error}</p>{/if}
  <button onclick={() => settings.close()}>Close</button>
  <button class="pri" disabled={busy} onclick={signOut}>Sign out</button>
</dialog>

<style>
  dialog { background: var(--s1); color: var(--tx); border: 1px solid var(--bd); border-radius: 12px; padding: 20px; }
  dialog::backdrop { background: #0008; }
  h2 { margin: 0; font-size: 18px; }
</style>
