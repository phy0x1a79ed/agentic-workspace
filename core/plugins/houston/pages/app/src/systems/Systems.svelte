<script lang="ts">
  import type { SystemsView } from './views';
  let { view, shown }: { view: SystemsView; shown: boolean } = $props();
</script>
<p>{view} {shown}</p>
