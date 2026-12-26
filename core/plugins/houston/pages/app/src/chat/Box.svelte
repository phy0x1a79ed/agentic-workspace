<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { isPicture, withFiles } from '../lib/attached';
  import { store } from '../lib/format';
  import { basename } from '../lib/paths';
  import type { FileEntry } from '../lib/types';
  import { Recording } from '../lib/voice';
  import Icon from '../ui/Icon.svelte';
  import NewLine from '../new/NewLine.svelte';
  import { greeting } from '../new/greeting';
  import { ChatDraft, type DraftIssue } from './draft';
  import Clear from './Clear.svelte';
  import { blocked, skills, suggestions, withCommand, type Command } from './slash';

  /** The message box, of the open chat, of a seat with no conversation yet, or of a session that its first message starts. It is rebuilt for each. */
  let { fresh = false, choosing = false, onchoose, onfocus }: { fresh?: boolean; choosing?: boolean; onchoose?: () => void; onfocus?: () => void } = $props();
  const mouse = matchMedia('(hover: hover) and (pointer: fine)').matches;
  const LINE = 24, MOST_LINES = 6;

  // svelte-ignore state_referenced_locally
  const conv = fresh ? null : app.conv;
  // svelte-ignore state_referenced_locally
  const seat = conv || fresh ? null : app.seatName;
  const node = $derived(conv?.node ?? app.seatRow?.node ?? app.choice.node);
  const platform = $derived(conv ? app.session?.platform : app.choice.platform);
  const files = $state<{ paths: string[]; sending: string }>({ paths: [], sending: '' });
  const keptFiles = store(conv ? `houston.files.${conv.node}/${conv.id}` : seat ? `houston.files.seat/${seat}` : 'houston.files.new');
  const keptText = store(seat ? `houston.seat.${seat}` : 'houston.new.text');
  try { files.paths = JSON.parse(keptFiles.get() ?? '[]'); } catch { /* a damaged value */ }

  let text = $state(conv ? '' : keptText.get() ?? '');
  let issue = $state<DraftIssue>('');
  const draft = conv && new ChatDraft(app.api, conv.node, conv.id, (t) => { text = t; void tick().then(fit); }, (i) => { issue = i; });
  let field: HTMLTextAreaElement | undefined = $state();
  let picker: HTMLInputElement | undefined = $state();
  let open = $state(false);
  let dictated = false;
  const welcome = $derived(fresh && app.openings >= 0 ? untrack(() => greeting()) : '');
  const placeholder = $derived(fresh ? welcome : app.seatName ? `Message ${app.seatLabel}` : app.reopened ? 'A message wakes it' : 'Message');

  function change(t: string) {
    text = t;
    if (!t.trim()) dictated = false;
    if (draft) draft.change(t);
    else keptText.set(t);
    void tick().then(fit);
  }

  /** One line at rest. A second line gives the text the full width, until the box is empty. */
  function fit() {
    if (!field) return;
    if (!text) open = false;
    const hold = dock();
    field.style.height = '0';
    if (!open && field.scrollHeight > LINE * 1.5 + 20) {
      open = true;
      return void tick().then(fit);
    }
    const want = field.scrollHeight, cap = LINE * MOST_LINES + 14;
    field.style.height = `${open ? Math.min(want, cap) : 44}px`;
    field.style.overflowY = open && want > cap ? 'auto' : 'hidden';
    hold();
  }
  /** Measuring collapses the field. Holding the bar's height keeps the chat above from being scrolled by it. */
  function dock() {
    const foot = field!.closest<HTMLElement>('#foot')!;
    foot.style.minHeight = `${foot.offsetHeight}px`;
    return () => { foot.style.minHeight = ''; };
  }

  // --- files: they go to the session's machine, where the agent reads them

  function keep(paths: string[]) {
    files.paths = paths;
    keptFiles.set(paths.length ? JSON.stringify(paths) : null);
  }
  async function attach(added: File[]) {
    app.sharing = false;
    for (const f of added) {
      files.sending = f.name || 'the picture';
      try {
        const got = await app.api.fileUpload(node, '~/Downloads/houston', f, f.name || `pasted-${Date.now()}.${f.type.split('/')[1] ?? 'png'}`);
        keep([...files.paths, got.path]);
      } catch (e) { app.toast(problem(e)); break; }
    }
    files.sending = '';
    if (picker) picker.value = '';
    if (mouse) field?.focus();
  }
  function pick(accept: string, camera = false) {
    if (!picker) return;
    picker.accept = accept;
    if (camera) picker.setAttribute('capture', 'environment'); else picker.removeAttribute('capture');
    picker.click();
  }
  function pasted(e: ClipboardEvent) {
    const images = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    if (!images.length) return;
    e.preventDefault();
    void attach(images);
  }
  /** Android pastes no image into a text box, so this reads the clipboard itself. */
  async function pasteImage() {
    try {
      const found: File[] = [];
      for (const item of await navigator.clipboard.read()) {
        const type = item.types.find((t) => t.startsWith('image/'));
        if (type) found.push(new File([await item.getType(type)], `pasted-${Date.now()}.${type.split('/')[1]}`, { type }));
      }
      if (found.length) await attach(found);
      else app.toast('The clipboard holds no image');
    } catch (e) {
      app.toast(e instanceof DOMException && e.name === 'NotAllowedError' ? 'The browser did not allow reading the clipboard' : 'The clipboard could not be read');
    }
  }
  let dropping = $state(false);
  /** Left alone, the browser would open a dropped file in place of the page. */
  function dragged(e: DragEvent) {
    if (!e.dataTransfer?.types.includes('Files')) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'copy';
    dropping = e.type === 'dragover';
    if (e.type !== 'drop') return;
    const items = [...e.dataTransfer.items].filter((i) => i.kind === 'file');
    const dropped = items.filter((i) => !i.webkitGetAsEntry()?.isDirectory).map((i) => i.getAsFile()).filter((f) => f !== null);
    if (files.sending) app.toast('Wait for the upload to end, then drop it again');
    else if (dropped.length) void attach(dropped);
    else app.toast('A folder cannot be attached');
  }

  // --- dictation

  const BARS = 60;
  let rec: Recording | null = null;
  let turn = 0;
  let recording = $state(false);
  const has = $derived(!!text || recording);
  let finishing = $state(false);
  let base = $state('');
  let heard = $state('');
  let levels = $state<number[]>([]);
  let live: HTMLElement | undefined = $state();
  $effect(() => { void heard; if (live) live.scrollTop = live.scrollHeight; });

  const joined = (words: string) => (base && words ? `${base.trimEnd()} ${words}` : base || words);
  function rest(t: string, spoken: boolean) {
    rec = null;
    recording = finishing = false;
    if (spoken) dictated = true;
    if (t) open = true;
    change(t);
  }
  async function mic() {
    if (finishing) return;
    if (recording) {
      if (!rec) return hush();
      finishing = true;
      rec.stop();
      return;
    }
    base = text;
    heard = '';
    levels = [];
    recording = true;
    app.sharing = false;
    const mine = ++turn;
    try {
      const started = await Recording.start({
        partial: (t) => { heard = t; },
        final: (t) => rest(joined(t), !!t),
        fail: (m) => { app.toast(m); rest(joined(heard), !!heard); },
        level: (l) => { levels = [...levels.slice(1 - BARS), l]; },
      });
      if (mine === turn) rec = started;
      else started.cancel();
    } catch (e) {
      if (mine !== turn) return;
      app.toast(e instanceof Error ? e.message : 'The microphone is not available.');
      rest(base, false);
    }
  }
  /** Ends a recording at once, with what was heard so far or without it. */
  function hush(keepWords = false) {
    if (!recording) return;
    turn += 1;
    rec?.cancel();
    rest(keepWords ? joined(heard) : base, keepWords && !!heard);
  }

  // --- slash commands

  let completing = $state(false);
  let listing = $state(false);
  $effect(() => { if (!app.sharing) listing = false; });
  let extra = $state<Command[]>();
  let list: HTMLElement | undefined = $state();
  const listId = $props.id();
  const matches = $derived(completing ? suggestions(platform, text, extra ?? []) : []);
  const reason = $derived(blocked(platform, text));
  const choices = $derived(reason ? [] : matches.filter((c) => !c.disabled));
  let active = $derived(choices[0]);
  $effect(() => {
    if (!(completing || listing) || platform !== 'cc' || extra) return;
    extra = [];
    void app.api.fileList(node, '~/.claude/skills').then((r: { entries: FileEntry[] }) => { extra = skills(r.entries); }).catch(() => {});
  });
  function choose(command: Command) {
    hush(true);
    change(withCommand(command.name, text));
    field?.focus();
    void tick().then(() => field?.setSelectionRange(text.length, text.length));
  }
  function key(e: KeyboardEvent) {
    if (e.isComposing || e.shiftKey) return;
    if (matches.length && e.key === 'Escape') {
      e.preventDefault();
      completing = false;
    } else if (active && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      const step = e.key === 'ArrowDown' ? 1 : -1;
      active = choices[(choices.indexOf(active) + step + choices.length) % choices.length];
      void tick().then(() => list?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' }));
    } else if (active && (e.key === 'Tab' || e.key === 'Enter')) {
      e.preventDefault();
      choose(active);
    } else if (mouse && e.key === 'Enter') {
      e.preventDefault();
      if (!matches.length) submit();
    }
  }

  // --- sending

  const cannot = $derived(!!files.sending || issue === 'conflict' || !!reason || !!app.starting || (!text.trim() && !recording && !files.paths.length));
  function submit() {
    hush(true);
    const t = text.trim();
    if (cannot || (!t && !files.paths.length)) return;
    const message = withFiles(t, files.paths), spoken = dictated;
    if (conv && draft) {
      app.follow?.();
      void conv.send(message, spoken, draft.delivery(message, spoken)).then(() => { if (app.seatName) void app.loadSeats(); });
    } else if (seat) void wake(seat, message, spoken);
    else void start(message, spoken);
    dictated = false;
    keep([]);
    if (mouse) field?.focus();
  }
  /** The seat engine starts the seat's agent for the line, and its conversation shows once it runs. */
  async function wake(seat: string, message: string, spoken: boolean) {
    change('');
    try {
      await app.api.seatSend(seat, message, spoken || undefined);
      app.toast(`${app.seatLabel} is starting`);
      void app.loadSeats();
    } catch (e) {
      dictated = spoken;
      change(message);
      app.toast(`Not sent: ${problem(e)}`);
    }
  }
  async function start(message: string, spoken: boolean) {
    const choice = { ...app.choice }, parent = app.parent;
    app.starting = { text: message, dictated: spoken, choice };
    text = '';
    void tick().then(fit);
    try {
      const got = await app.api.start({ ...choice, text: message, dictated: spoken || undefined, parent: parent ? { node: parent.node, id: parent.id } : undefined });
      keptText.set(null);
      store('houston.new').set(JSON.stringify(choice));
      app.starting = null;
      app.parent = null;
      app.select({ node: got.node, id: got.session_id }, { text: message, dictated: spoken });
      if (app.desk) app.show('status');
    } catch (e) {
      app.starting = null;
      dictated = spoken;
      change(message);
      app.toast(`Not started: ${problem(e)}`);
    }
  }
  function clear() {
    hush();
    change('');
    void draft?.flush();
    field?.focus();
  }

  // --- the phone's keyboard. The page shrinks when it comes up, also when the focus stays after it went.

  const kb = store('houston.keyboard');
  let tall = innerHeight, across = innerWidth;
  let focused = $state(false);
  let up = $state(false);
  function measured() {
    if (innerWidth !== across) { across = innerWidth; tall = innerHeight; }
    tall = Math.max(tall, innerHeight);
    up = focused && tall - innerHeight > 120;
    if (up) kb.set(String(tall - innerHeight));
  }
  const panelHeight = $derived.by(() => { void up; return Math.min(420, Math.max(250, Number(kb.get()) || 290)); });
  function share() {
    if (app.desk) return pick('');
    if (app.sharing) { app.sharing = false; field?.focus(); }
    else { field?.blur(); app.sharing = true; onfocus?.(); }
  }
  const still = (e: Event) => e.preventDefault();

  onMount(() => {
    fit();
    void draft?.flush();
    app.putBack = (taken) => {
      change([taken, text].filter((t) => t.trim()).join('\n\n'));
      void draft?.flush();
      if (mouse) field?.focus();
    };
    if (fresh) field?.focus();
    return () => { app.putBack = undefined; app.sharing = false; hush(); void draft?.flush(); };
  });
</script>

<svelte:document onvisibilitychange={() => void draft?.flush(!document.hidden)} />
<svelte:window onresize={measured} onpagehide={() => void draft?.flush()} ononline={() => void draft?.flush(true)}
  onpointerdown={(e) => { const t = e.target as Node; if (t !== field && !list?.contains(t)) completing = false; }}
  ondragover={dragged} ondrop={dragged} ondragleave={(e) => { if (!e.relatedTarget) dropping = false; }} />
{#if dropping}<div class="drops">Drop to attach</div>{/if}

<footer id="foot" class:low={up || app.sharing || choosing}>
  {#if matches.length}
    <div class="slash" bind:this={list} id={listId} role="listbox" aria-label="Slash commands">
      {#each matches as c (c.name)}
        <button id="{listId}-{c.name}" role="option" aria-selected={active === c} tabindex="-1" disabled={c.disabled} onmousedown={still} onclick={() => choose(c)}><code>/{c.name}</code><span>{c.hint}</span></button>
      {/each}
    </div>
  {/if}
  {#if issue === 'conflict'}
    <div class="say" role="alert">This draft changed elsewhere. <button onclick={() => draft?.resolve(false)}>Keep mine</button><button onclick={() => draft?.resolve(true)}>Load the other</button></div>
  {:else if issue === 'offline'}
    <div class="say" role="status">The draft is not saved yet. <button onclick={() => void draft?.flush(true)}>Try again</button></div>
  {/if}
  {#if files.paths.length || files.sending}
    <div class="files">
      {#each files.paths as path (path)}
        <div class="one">
          {#if isPicture(path)}<img src={app.api.rawUrl(node, path)} alt={basename(path)} />{:else}<span>{basename(path)}</span>{/if}
          <button onclick={() => keep(files.paths.filter((p) => p !== path))} aria-label="Remove {basename(path)}"><Icon name="x" /></button>
        </div>
      {/each}
      {#if files.sending}<div class="one"><span>Sending {files.sending}</span></div>{/if}
    </div>
  {/if}
  {#if fresh}<NewLine open={choosing} ontoggle={() => { field?.blur(); app.sharing = false; onchoose?.(); }} />{/if}
  <div id="box" class:open={open || recording} class:live={recording}>
    <button class="ic" id="share" aria-label={app.sharing ? 'Back to the keyboard' : 'Share'} onclick={share}><Icon name={app.sharing ? 'keys' : 'plus'} /></button>
    <textarea id="text" bind:this={field} bind:value={text} rows="1" {placeholder} aria-label="Message" aria-autocomplete="list"
      aria-controls={matches.length ? listId : undefined} aria-activedescendant={active ? `${listId}-${active.name}` : undefined} enterkeyhint={mouse ? 'send' : 'enter'}
      onfocus={() => { focused = true; app.sharing = false; completing = text.startsWith('/'); onfocus?.(); measured(); }} onblur={() => { focused = false; up = false; }}
      oninput={(e) => { completing = e.currentTarget.value.startsWith('/'); change(e.currentTarget.value); }} onkeydown={key} onpaste={pasted}></textarea>
    <div id="live" bind:this={live} aria-live="polite"><span>{base ? `${base.trimEnd()} ` : ''}</span><i>{heard}</i></div>
    <div id="wave" aria-hidden="true">{#each levels as l, i (i)}<u style:height="{4 + l * 28}px"></u>{/each}</div>
    <div id="tools">
      {#if has}<Clear onclear={clear} />{/if}
      <button class="ic" id="mic" class:rec={recording} disabled={finishing} aria-pressed={recording} aria-label={recording ? 'Stop recording' : 'Dictate'} onmousedown={still} onclick={mic}><Icon name={recording ? 'stop' : 'mic'} /></button>
      <button class="ic" id="send" aria-label="Send" title={reason} disabled={cannot} onmousedown={still} onclick={submit}><Icon name="up" /></button>
    </div>
  </div>
  <input bind:this={picker} type="file" multiple hidden onchange={(e) => attach([...(e.currentTarget.files ?? [])])} />
</footer>
{#if app.sharing && !app.desk && listing}
  <div id="panel" class="cmds" style:height="{panelHeight}px">
    {#each suggestions(platform, '/', extra ?? []) as c (c.name)}
      <button disabled={c.disabled} onclick={() => choose(c)}><code>/{c.name}</code><span>{c.hint}</span></button>
    {/each}
  </div>
{:else if app.sharing && !app.desk}
  <div id="panel" style:height="{panelHeight}px">
    <button onclick={() => pick('image/*,video/*')}><i><Icon name="image" /></i>Photos</button>
    <button onclick={() => pick('image/*', true)}><i><Icon name="camera" /></i>Camera</button>
    <button onclick={() => pick('')}><i><Icon name="file" /></i>Files</button>
    <button onclick={pasteImage}><i><Icon name="paste" /></i>Paste image</button>
    {#if platform}<button onclick={() => { listing = true; }}><i><Icon name="slash" /></i>Commands</button>{/if}
  </div>
{/if}
