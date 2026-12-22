<script lang="ts">
  import { markdown } from '../../lib/markdown';
  let { text }: { text: string } = $props();
</script>

<div class="md" use:markdown={text}></div>
