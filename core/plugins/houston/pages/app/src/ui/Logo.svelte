<script lang="ts">
  import { logo, type marks } from '../lib/icons';
  let { of }: { of: keyof typeof marks } = $props();
</script>

{@html logo(of)}
