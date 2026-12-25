<script lang="ts">
  import { markdown } from '../lib/markdown';
  let { text, ondrawn }: { text: string; ondrawn?: () => void } = $props();
</script>

<div class="md" use:markdown={{ text, ondrawn }}></div>
