<script lang="ts">
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { kindName, takesTaps } from '../lib/exhibit';
  import { span, when } from '../lib/format';
  import { basename } from '../lib/paths';
  import { scrollbar } from '../ui/scrollbar';
  import Icon from '../ui/Icon.svelte';
  import Logo from '../ui/Logo.svelte';
  import Doc from './Doc.svelte';
  import Space from './Space.svelte';
  import Output from './Output.svelte';
  import Transcript from './Transcript.svelte';

  // The page that goes away stays drawn until it is off the screen.
  let held = $state.raw(app.sub);
  $effect(() => {
    if (app.sub) { held = app.sub; return; }
    const timer = setTimeout(() => { held = null; }, 260);
    return () => clearTimeout(timer);
  });
  const sub = $derived(app.sub ?? held);
  const work = $derived(sub?.kind === 'work' ? app.work?.work.find((w) => w.id === sub.work.id) ?? sub.work : null);
  const exhibit = $derived(sub?.kind === 'exhibit' ? app.exhibit(sub.ref) : undefined);
  $effect(() => { if (app.sub?.kind === 'exhibit' && exhibit === undefined) void app.readExhibit(app.sub.ref); });
  $effect(() => { if (app.sub?.kind === 'exhibit' && exhibit) app.seen(exhibit); });
  /** The file on the page, of an exhibit or from the chat. */
  const file = $derived(sub?.kind === 'file' ? sub : exhibit?.path ? { node: exhibit.node!, path: exhibit.path } : null);
  const entry = $derived(sub?.kind === 'entry' ? app.entry(sub.id) : undefined);
  let box: HTMLElement | undefined = $state();
  let sure = $state(false);
  let reading = $state(false);
  async function refresh() { reading = true; await app.refresh(); reading = false; }
  $effect(() => { void sub; sure = app.picking = false; });

  async function stop() {
    if (!work) return;
    if (!sure) { sure = true; setTimeout(() => { sure = false; }, 3000); return; }
    sure = false;
    try { await app.api.stopWork(app.selected!.node, app.selected!.id, work.id); await app.loadWork(); } catch (e) { app.toast(problem(e)); }
  }
  const took = $derived(work?.started_at ? ` ${span((work.ended_at ?? Date.now()) - work.started_at)}` : '');
</script>

<section id="sub" class:on={!!app.sub} aria-label="Detail" inert={!app.sub}>
  {#if sub}
    <div class="r1">
      <button class="rd" id="sback" aria-label="Back" onclick={() => app.pop()}><Icon name="back" /></button>
      <div class="who">
        <b>{work?.title ?? (entry && kindName[entry.kind]) ?? exhibit?.title ?? (sub.kind === 'file' ? basename(sub.path) : '')}</b>
        <small>
          {#if work}{#if work.kind === 'agent' && app.session}<Logo of={app.session.platform} />{/if}{work.kind === 'agent' ? 'Agent' : 'Command'} · {work.state === 'running' ? `running${took}` : work.state === 'done' ? `done${took ? ` in${took}` : ''}` : work.state}
          {:else if entry}{when(entry.closed_at ?? entry.at)}
          {:else if exhibit}{[exhibit.place.split('/')[0], when(exhibit.version)].filter(Boolean).join(' · ')}
          {:else if sub.kind === 'file'}<span class="cutl"><bdi>{sub.path}</bdi></span>{/if}
        </small>
      </div>
      {#if work?.can_stop && work.state === 'running'}<button class="halt" class:sure onclick={stop}>{sure ? 'Confirm' : 'Stop'}</button>{/if}
      {#if file}<button class="rd" class:spin={reading} disabled={reading} aria-label="Refresh" title="Refresh" onclick={refresh}><Icon name="again" /></button>{/if}
      {#if file && takesTaps(file.path, exhibit)}<button class="rd" data-spots class:lit={app.picking} aria-pressed={app.picking} aria-label="Comment on a spot" title="Comment on a spot. Alt and a click does it too" onclick={() => (app.picking = !app.picking)}><Icon name="spot" /></button>{/if}
      {#if file && !exhibit?.site}<a class="rd" href={app.api.rawUrl(file.node, file.path, true)} download={basename(file.path)} aria-label="Download"><Icon name="download" /></a>{/if}
    </div>
    {#key sub}
      {#if file}{#key file.path}<Space node={file.node} path={file.path} exhibit={exhibit ?? undefined} part={sub.kind === 'exhibit' ? sub.part : null} bind:box />{/key}
      {:else if sub.kind === 'exhibit'}<p class="none">{exhibit === undefined ? 'Loading' : 'This exhibit is gone'}</p>
      {:else if sub.kind === 'entry'}{#if entry}<Doc {entry} bind:box />{/if}
      {:else if work!.kind === 'agent'}<Transcript node={app.selected!.node} id={app.selected!.id} work={work!.id} bind:box />
      {:else}<Output node={app.selected!.node} id={app.selected!.id} work={work!.id} bind:box />{/if}
    {/key}
    {#if app.desk}<div class="sb" id="sbs" use:scrollbar={() => box}></div>{/if}
    {#if sub.kind === 'work'}<footer>Read only</footer>{/if}
  {/if}
</section>

<style>
  .spin :global(svg) { animation: spin .8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
</style>
