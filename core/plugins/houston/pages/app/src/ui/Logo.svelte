<script lang="ts">
  import { marks } from '../lib/icons';
  let { of }: { of: keyof typeof marks } = $props();
  const m = $derived(marks[of]);
</script>

<svg class="logo" viewBox="0 0 24 24" role="img" aria-label={m.name} style:fill={m.color} style:stroke={m.color} style:stroke-width={m.stroke ?? 0}><path d={m.path} /></svg>
