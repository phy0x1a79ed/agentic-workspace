<script lang="ts">
  import { app } from '../lib/state.svelte';
  import Icon from '../ui/Icon.svelte';
  import Logo from '../ui/Logo.svelte';
  import { effortName, familyOf } from './choices';

  /** What the new session will run on, from the last choices, and the session it carries on. */
  let { open, ontoggle }: { open: boolean; ontoggle: () => void } = $props();
  const says = $derived(`${familyOf(app.choice)}${app.choice.effort ? `, ${effortName(app.choice.effort).toLowerCase()}` : ''} on ${app.choice.node}`);
</script>

<div id="line">
  {#if !app.desk}<button aria-expanded={open} aria-label="Runs {says}. Change" onmousedown={(e) => e.preventDefault()} onclick={ontoggle}><Logo of={app.choice.platform} />{says}<Icon name="down" /></button>{/if}
  {#if app.parent}<button aria-label="Do not continue from {app.parent.name}" onmousedown={(e) => e.preventDefault()} onclick={() => (app.parent = null)}>From {app.parent.name}<Icon name="x" /></button>{/if}
</div>
