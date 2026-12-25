<script lang="ts">
  import { tick } from 'svelte';
  import { ApiError, problem } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { kindOf } from '../lib/attached';
  import { basename } from '../lib/paths';
  import { pictureAt, textAt } from '../lib/spot';
  import type { Exhibit, XLink, Pick, Places, Wheel } from '../lib/types';
  import Markdown from '../chat/Markdown.svelte';
  import Comment from './Comment.svelte';
  import Picture from './Picture.svelte';
  import Sealed from './Sealed.svelte';

  /** A file in full, from the chat or as an exhibit. A tap on a spot opens a comment on it. A page takes taps itself, so there it does so only while `picking` or with Alt held. */
  /** `part` is the part to show: with a line around it, or alone when `cut`. A tap on a link to an exhibit is for `onlink`. `onmoved` hears when a link or the part may stand elsewhere. */
  let { node, path, exhibit, picking = false, part = null, cut = false, bare = false, size = $bindable([0, 0]), called = $bindable(''), onlink, onmoved, onwheel, ontouched, box = $bindable() }: {
    node: string; path: string; exhibit?: Exhibit; picking?: boolean; part?: string | null; cut?: boolean;
    /** In a window, which has its own heading. */ bare?: boolean;
    /** The width and height that suit what shows, in a window. A height of 0 is as high as the text. */ size?: [number, number];
    /** What the part is called. */ called?: string;
    onlink?: (l: XLink) => void; onmoved?: () => void; onwheel?: (w: Wheel) => void; ontouched?: () => void; box?: HTMLElement;
  } = $props();
  const kind = $derived(exhibit?.site ? 'page' : kindOf(path));
  const version = $derived(exhibit?.version ?? null);
  const title = $derived(exhibit?.title ?? basename(path));
  let text = $state<string | null>(null);
  /** Over a wide exhibit the banner names the session, so the exhibit carries its own name. A page has its own. */
  const named = $derived(app.stage && !bare && !(text ?? '').trimStart().replace(/^#+\s*/, '').startsWith(title));
  let why = $state('');
  $effect(() => {
    void version;
    if (kind === 'picture' || kind === 'page') return;
    let live = true;
    app.api.fileText(node, path).then((f) => { if (live) { text = f.text; why = ''; } }).catch((e) => {
      const code = e instanceof ApiError ? e.code : '';
      if (live) why = code === 'too_big' || code === 'not_text' ? 'This file does not show here. Download it to look at it.' : e instanceof ApiError && e.status === 404 ? 'This file is gone' : problem(e);
    });
    return () => { live = false; };
  });

  let pick = $state.raw<Pick | null>(null);
  let mark = $state.raw<[number, number] | null>(null);
  let words = $state('');
  /** Where on the screen the spot is, for the comment to open beside it. */
  let at = $state.raw<[number, number]>([0, 0]);
  let page: HTMLElement | undefined = $state(), frame: HTMLElement | undefined = $state();
  function open(p: Pick, spot: [number, number] | null, x: number, y: number) { pick = p; mark = spot; at = [x, y]; }
  /** A bare Alt would move the focus to the browser's menu, away from the words. */
  const alt = (e: KeyboardEvent) => { if (e.key === 'Alt' && app.desk) e.preventDefault(); };
  async function send(text: string, dictated: boolean) {
    const s = app.selected;
    if (!s) throw new Error('no session is open');
    const { waits } = await app.api.comment(s.node, s.id, { ...pick!, text, dictated, exhibit: exhibit?.id, title, path });
    return waits ? 'Kept. It goes to the agent once you answer the plan.' : 'Sent to the chat';
  }
  function close() { pick = mark = null; CSS.highlights?.delete('spot'); }
  $effect(() => close);
  $effect(() => { if (!picking && kind === 'page') close(); });

  /** `x:#part` is a part of the same exhibit. */
  const follow = (l: XLink) => { if (onlink) onlink(l); else void app.openExhibit(l.ref.startsWith('#') && exhibit ? exhibit.id + l.ref : l.ref); };

  // --- Parts and links. Every kind of content tells where they are on the screen.
  let picture: Picture | undefined = $state();
  let ratio = $state(0);
  const areas = $derived(exhibit?.parts ?? []);
  const area = $derived(areas.find((a) => a.id === part));
  let places = $state.raw<Places | null>(null);
  const WIDE = 1000, HIGH = 700, MOST = 2400;
  /** A page that shows one part runs in a frame of its own size, and what shows of it is cut out and shrunk to the window. */
  let high = $state(HIGH);
  const shown = $derived(cut && kind === 'page' ? places?.part?.shown ?? null : null);
  $effect(() => { if (shown && shown[3] > high) high = Math.min(MOST, shown[3]); });
  let clip = $state(0);
  const shrunk = $derived(shown ? Math.min(1, clip / shown[2] || 1) : 1);
  const links = () => [...(box?.querySelectorAll<HTMLElement>('.md [data-x]') ?? [])];
  /** From a place in the page's frame to one on the screen. */
  function onScreen([x, y, w, h]: [number, number, number, number]): DOMRect {
    const f = frame!.getBoundingClientRect(), k = f.width / frame!.offsetWidth;
    return new DOMRect(f.left + x * k, f.top + y * k, w * k, h * k);
  }
  /** Where a link is on the screen, a box for each row of its words. None when it does not show, null when it is not there any more, and undefined while the file loads. */
  export function rectsOf(l: XLink): DOMRect[] | null | undefined {
    if (kind === 'picture') { const a = areas.filter((a) => a.link === l.ref)[l.n]; return a && picture ? [picture.rectOf(a.at)] : null; }
    if (kind !== 'page') { const a = links().filter((e) => e.dataset.x === l.ref)[l.n]; return a ? [...a.getClientRects()] : drawn ? null : undefined; }
    if (!places || !frame) return undefined;
    const r = places.links.find((o) => o.ref === l.ref && o.n === l.n)?.rect ?? (l.n < 0 && l.spot ? [l.spot[0] - places.scroll[0], l.spot[1] - places.scroll[1], l.spot[2], l.spot[3]] as [number, number, number, number] : null);
    return r && [onScreen(r)];
  }
  $effect(() => { void [places, high, clip, ratio, text]; onmoved?.(); });
  $effect(() => {
    if (kind === 'picture') size = ratio ? [ratio > 1 ? 560 : 400, (ratio > 1 ? 560 : 400) / ratio] : [400, 300];
    else if (kind === 'page') { if (!cut) size = [760, 560]; else if (shown) size = [shown[2], shown[3] * shrunk]; }
    else size = [kind === 'markdown' ? 480 : 600, 0];
  });
  $effect(() => { if (kind === 'page' || kind === 'picture') called = (kind === 'page' ? places?.part?.title : area?.title) || part || ''; });
  /** Shows the part of a document: alone, or with a line around it. A row or an item shows with its table or list. */
  let drawn = $state(0);
  $effect(() => {
    const md = drawn ? box?.querySelector<HTMLElement>('.md') : null;
    if (!md) return;
    const at = part ? [...md.querySelectorAll<HTMLElement>('[data-part]')].find((e) => e.dataset.part === part) : undefined;
    let top = at;
    while (top && top.parentElement !== md) top = top.parentElement!;
    const level = (e: Element | null) => Number(/^H(\d)$/.exec(e?.tagName ?? '')?.[1] ?? 9);
    const own = top ? [top as Element] : [];
    if (top && top === at && level(top) < 9) for (let next = top.nextElementSibling; next && level(next) > level(top); next = next.nextElementSibling) own.push(next);
    lost = !!part && !at;
    called = (at && level(at) < 9 ? at.textContent : at?.dataset.kind?.replace(/^./, (c) => c.toUpperCase())) || part || '';
    md.classList.toggle('cut', cut && !!at);
    for (const e of md.children) e.classList.toggle('in', own.includes(e));
    if (at && (!cut || at !== top)) at.classList.add('lit');
    if (at && !cut && drawn === 1) at.scrollIntoView({ block: 'center' });
    onmoved?.();
    return () => at?.classList.remove('lit');
  });
  let lost = $state(false);

  function tapped(e: MouseEvent) {
    const to = e.target instanceof Element && !e.altKey ? e.target.closest<HTMLElement>('[data-x]') : null;
    if (to) {
      e.stopPropagation();
      const ref = to.dataset.x!;
      return follow({ ref, n: links().filter((l) => l.dataset.x === ref).indexOf(to) });
    }
    if (!(e.target instanceof Element) || (!e.altKey && (e.target.closest('a,button') || !getSelection()?.isCollapsed))) return;
    if (e.altKey) { e.preventDefault(); e.stopPropagation(); }
    const found = textAt(e.clientX, e.clientY, box!);
    if (!found) return;
    open(found.pick, null, e.clientX, e.clientY);
    CSS.highlights?.set('spot', new Highlight(found.range));
    if (app.desk) return;
    // The comment box takes room from below, so the words may need to come up.
    void tick().then(() => { const low = found.range.getBoundingClientRect().bottom - box!.getBoundingClientRect().bottom + 16; if (low > 0) box!.scrollTop += low; });
  }
</script>

<svelte:window onkeydown={alt} onkeyup={alt} />
{#if kind === 'picture'}
  <Picture bind:this={picture} bind:ratio src={app.api.rawUrl(node, path, false, version)} alt={title} {mark} {areas} {picking} still={bare} cut={cut ? area?.at : undefined} lit={cut ? null : area?.at} onlink={(a) => follow({ ref: a.link!, n: areas.filter((o) => o.link === a.link).indexOf(a) })} onspot={(spot, img) => { const r = img.getBoundingClientRect(); open(pictureAt(spot, img), spot, r.left + spot[0] * r.width, r.top + spot[1] * r.height); }} />
  {#if app.stage && !bare}<p class="name">{title}</p>{/if}
{:else if kind === 'page'}
  <div class="page" class:over={!!pick && !app.desk} bind:this={page} bind:clientWidth={clip} style:--part={shown ? `${shown[2]}px` : undefined} style:flex={shown ? 'none' : undefined} style:height={shown ? `${size[1]}px` : undefined}>
    <div class="frame" bind:this={frame} style:width={cut ? `${WIDE}px` : undefined} style:height={cut ? `${high}px` : undefined} style:transform={shown ? `scale(${shrunk}) translate(${-shown[0]}px, ${-shown[1]}px)` : undefined}>
      <Sealed src={exhibit?.site ?? app.api.sealedUrl(node, path, version)} {title} {picking} exhibit={exhibit?.id} watch={{ part, cut, hands: !!onwheel }} onlink={follow} onplaces={(p) => { places = p; }} onwheel={onwheel && ((w) => { const { x, y } = onScreen([w.x, w.y, 0, 0]); onwheel({ ...w, x, y }); })} {ontouched}
        onpick={(p, spot) => { const { x, y } = onScreen([...spot, 0, 0]); open(p, spot, x, y); }} />
      {#if places?.part && !(cut && places.part.rect.join() === places.part.shown.join())}{@const [x, y, w, h] = places.part.rect}<i class="lit" style:left="{x}px" style:top="{y}px" style:width="{w}px" style:height="{h}px"></i>{/if}
      {#if mark}<i class="spot" style:left="{mark[0]}px" style:top="{mark[1]}px"></i>{/if}
    </div>
  </div>
{:else}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div id={bare ? undefined : 'smsgs'} class="doc-of" bind:this={box} onclick={tapped} onscroll={onmoved}>
    {#if named && text !== null}<h2>{title}</h2>{/if}
    {#if lost}<p class="note">The part "{part}" is not in this document any more</p>{/if}
    {#if why}<p class="note">{why}</p>{:else if text === null}<p class="note">Loading</p>
    {:else if kind === 'markdown'}<div class="it"><Markdown {text} ondrawn={() => { drawn++; }} /></div>
    {:else}<pre>{text}</pre>{/if}
  </div>
{/if}
{#if pick}<Comment quote={pick.quote} {at} {send} bind:words onclose={close} />{/if}

<style>
  .name { flex: none; margin: 0; padding: 10px 24px 14px; font-weight: 600; }
  .page { flex: 1; min-height: 0; position: relative; overflow: hidden; }
  .frame { position: relative; width: 100%; height: 100%; transform-origin: 0 0; }
  .lit { position: absolute; border-radius: 6px; box-shadow: 0 0 0 3px var(--ac); pointer-events: none; }
  .doc-of :global(.md.cut > :not(.in)) { display: none; }
  .doc-of :global(.md .lit) { outline: 2px solid var(--ac); outline-offset: 5px; border-radius: 6px; }
  /* A page may scale to its frame, so the comment lies over it and the spot stays where it is. */
  .over + :global(.cm) { position: absolute; inset: auto 0 0; }
</style>
