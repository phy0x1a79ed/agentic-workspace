<script lang="ts">
  import { onDestroy } from 'svelte';
  import Icon from '../../shell/Icon.svelte';
  import { Recording } from '../../lib/voice';

  /** `value` is the message box. The words land after what was there, and the final text replaces them. */
  let { value, onchange }: { value: string; onchange: (text: string) => void } = $props();

  let rec: Recording | null = null;
  let phase = $state<'idle' | 'starting' | 'listening' | 'finishing'>('idle');
  let level = $state(0);
  let error = $state('');
  let base = '';

  const join = (words: string) => (base && words ? `${base}${/\s$/.test(base) ? '' : ' '}${words}` : base || words);

  async function press() {
    if (phase === 'finishing') return;
    if (rec) {
      phase = 'finishing';
      level = 0;
      rec.stop();
      return;
    }
    error = '';
    base = value.trimEnd();
    phase = 'starting';
    try {
      rec = await Recording.start({
        ready: () => { phase = 'listening'; },
        partial: (t) => onchange(join(t)),
        final: (t) => { onchange(join(t)); reset(); },
        fail: (m) => { onchange(base); error = m; reset(); },
        level: (l) => { level = l; },
      });
    } catch (e) {
      error = e instanceof Error ? e.message : 'The microphone is not available.';
      reset();
    }
  }

  function reset() {
    rec = null;
    phase = 'idle';
    level = 0;
  }

  onDestroy(() => rec?.cancel());
</script>

<div class="voice">
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  <button
    class="mic"
    class:rec={phase === 'listening'}
    class:wait={phase === 'starting' || phase === 'finishing'}
    onclick={press}
    disabled={phase === 'finishing'}
    aria-pressed={phase === 'listening'}
    aria-label={phase === 'listening' ? 'Stop recording' : 'Dictate'}
    title={phase === 'listening' ? 'Stop recording' : 'Dictate'}
  >
    <Icon name={phase === 'listening' ? 'stop' : 'mic'} />
    {#if phase === 'listening'}<i class="lvl" style:transform="scale({0.3 + level * 0.9})"></i>{/if}
  </button>
</div>

<style>
  .voice { position: relative; flex: none; }
  .mic { width: 44px; padding: 0; border-radius: 50%; display: grid; place-items: center; position: relative; }
  .mic.rec { background: var(--dng); border-color: var(--dng); color: #fff; }
  .mic.wait { opacity: .6; }
  .lvl { position: absolute; inset: -4px; border-radius: 50%; border: 2px solid var(--dng); opacity: .7; pointer-events: none; transition: transform 90ms linear; }
  .err { position: absolute; right: 0; bottom: calc(100% + 14px); width: max-content; max-width: min(320px, calc(100vw - 24px)); margin: 0; padding: 6px 10px; border-radius: 8px; background: var(--s3); border: 1px solid var(--dng); color: var(--tx); font-size: 13px; line-height: 1.3; }
</style>
