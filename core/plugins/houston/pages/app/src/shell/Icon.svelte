<script lang="ts">
  import { icon, type IconName } from '../lib/icons';
  let { name }: { name: IconName } = $props();
</script>

<svg class="i" viewBox="0 0 24 24" aria-hidden="true">{@html icon(name)}</svg>
