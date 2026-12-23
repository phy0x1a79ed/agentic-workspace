<script lang="ts">
  import { app } from '../lib/state.svelte';
  import Said from '../chat/Said.svelte';
</script>

<div id="msgs">
  {#if app.starting}
    <div class="mine"><Said message={app.starting.text} dictated={app.starting.dictated} node={app.starting.choice.node} /></div>
    <div class="work on"><i class="beat"></i><span>Starting on {app.starting.choice.node}</span></div>
  {/if}
</div>
