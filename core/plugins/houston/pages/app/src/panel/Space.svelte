<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { kindOf } from '../lib/attached';
  import { takesTaps } from '../lib/exhibit';
  import { boxOf, chain, HEAD, lineUp, loops, nearest, rows, tabs, type Box, type Slot, type Tab } from '../lib/space';
  import type { Exhibit, Kept, XLink, Wheel } from '../lib/types';
  import Icon from '../ui/Icon.svelte';
  import FileView from './FileView.svelte';

  import { problem } from '../lib/api';

  /** An open exhibit, the seed, and the windows that its links open. With no window open it fills the page and scrolls as any page does. The first window makes a canvas around it. On a phone each window fills the screen, and Back returns to the link. */
  let { node, path, exhibit, part = null, picking = false, box = $bindable() }: { node: string; path: string; exhibit?: Exhibit; part?: string | null; picking?: boolean; box?: HTMLElement } = $props();

  /** A window belongs to the link that opened it, so two links to one exhibit have a window each. */
  interface Win extends Slot { link: XLink; exhibit: string; part: string | null; whole: boolean; size: [number, number]; called: string; picking: boolean; /** Whether its page runs. */ near: boolean; /** Its link is not in the text any more. */ lost: boolean }
  const SEED = 0, STRIP = 816, EDGE = 24, FOOT = 70, FAR = 0.38;
  const seed: Win = { id: SEED, from: null, side: 0, x: 0, y: 0, w: 0, h: 0, z: 0, at: 0, moved: false, link: { ref: '', n: 0 }, exhibit: '', part: null, whole: true, size: [0, 0], called: '', picking: false, near: true, lost: false };
  const made = ({ id, from, link, exhibit, part, whole, side, spot }: Kept): Win => ({ ...seed, id, from, link, exhibit, part, whole, side, x: spot?.[0] ?? 0, y: spot?.[1] ?? 0, moved: !!spot, size: [440, 200], near: app.desk });
  let wins = $state<Win[]>([seed]);
  const canvas = $derived(app.desk && wins.length > 1);
  const strip = $derived(!exhibit?.site && ['markdown', 'text'].includes(kindOf(path)));
  const fileOf = (w: Win) => (w.id === SEED ? { node, path, exhibit } : ((x) => x?.path && x.node ? { node: x.node, path: x.path, exhibit: x } : null)(app.exhibit(w.exhibit)));
  $effect(() => { for (const w of wins) if (w.exhibit && app.exhibit(w.exhibit) === undefined) void app.readExhibit(w.exhibit); });
  $effect(() => { for (const w of wins) { const x = w.exhibit && app.exhibit(w.exhibit); if (x) app.seen(x); } });

  let view: HTMLElement, world: HTMLElement;
  let [vw, vh] = $state([0, 0]);
  const els: Record<number, HTMLElement> = $state({}), views: Record<number, FileView> = $state({});
  const get = (id: number | null) => wins.find((w) => w.id === id);

  // --- The memory. The server keeps the windows of each exhibit, and not what is in them.
  const home = app.selected;
  function keep() {
    if (!home || !exhibit) return;
    const now = wins.filter((w) => w.id !== SEED).map(({ id, from, link, exhibit, part, whole, side, moved, x, y }): Kept => ({ id, from: from!, link, exhibit, part, whole, side, spot: moved ? [x, y] : null }));
    app.api.setSpace(home.node, home.id, exhibit.id, now).catch((e) => app.toast(`The windows are not kept: ${problem(e)}`));
  }
  onMount(async () => {
    const got = home && exhibit ? await app.api.space(home.node, home.id, exhibit.id).catch(() => []) : [];
    if (!got.length || wins.length > 1 || !view) return;
    const top = box?.scrollTop ?? 0;
    wins.push(...got.map(made));
    ids = Math.max(...got.map((w) => w.id));
    if (app.desk) await enter(top);
  });

  // --- The camera. It writes to the page itself, so that what is measured and what shows agree at any moment.
  let cam = { x: 0, y: 0, k: 1 }, flight = 0;
  let far = $state(false);
  function paint() {
    world.style.transform = `translate(${cam.x}px,${cam.y}px) scale(${cam.k})`;
    view.style.backgroundPosition = `${cam.x}px ${cam.y}px`;
    view.style.backgroundSize = `${28 * cam.k}px ${28 * cam.k}px`;
    far = cam.k < FAR;
  }
  const still = matchMedia('(prefers-reduced-motion: reduce)');
  function glide(to: typeof cam) {
    const from = { ...cam }, t0 = performance.now(), mine = ++flight;
    (function step(t: number) {
      if (mine !== flight || !canvas) return;
      const p = still.matches ? 1 : Math.min(1, Math.max(0, (t - t0) / 260)), e = 1 - (1 - p) ** 3;
      cam = { x: from.x + (to.x - from.x) * e, y: from.y + (to.y - from.y) * e, k: from.k + (to.k - from.k) * e };
      paint();
      if (p < 1) requestAnimationFrame(step);
    })(t0);
  }
  /** The person moves the camera, so it goes nowhere by itself. */
  function steer(dx: number, dy: number) { flight++; following = null; cam.x += dx; cam.y += dy; paint(); }
  function zoom(k: number, cx: number, cy: number) {
    const v = view.getBoundingClientRect(), x = cx - v.left, y = cy - v.top, n = Math.max(0.12, Math.min(3, cam.k * k)), s = n / cam.k;
    cam = { x: x - (x - cam.x) * s, y: y - (y - cam.y) * s, k: n };
    steer(0, 0);
  }
  const start = () => ({ x: (vw - get(SEED)!.w) / 2, y: 0, k: 1 });
  function seeAll() {
    const b = wins.map(boxOf), l = Math.min(...b.map((o) => o.l)), t = Math.min(...b.map((o) => o.t)), w = Math.max(...b.map((o) => o.r)) - l, h = Math.max(...b.map((o) => o.b)) - t, k = Math.min(1, (vw - 60) / w, (vh - 110) / h);
    glide({ x: (vw - w * k) / 2 - l * k, y: EDGE - t * k, k });
  }
  /** Moves only as far as it takes to bring a box onto the screen. */
  function reveal(b: Box) {
    const W = vw / cam.k, H = vh / cam.k, l = -cam.x / cam.k, t = -cam.y / cam.k;
    const x = b.r + EDGE > l + W ? Math.min(b.l - EDGE, b.r + EDGE - W) : b.l < l ? b.l - EDGE : l, y = b.t < t ? b.t - EDGE : b.b + FOOT > t + H ? Math.min(b.t - EDGE, b.b + FOOT - H) : t;
    if (x !== l || y !== t) glide({ x: -x * cam.k, y: -y * cam.k, k: cam.k });
  }
  /** Makes the canvas, with the seed where it was. */
  async function enter(top: number) { await tick(); measure(); cam = { ...start(), y: strip ? -top : 0 }; paint(); layout(); }
  /** The window just opened. The camera keeps it in view while its content comes in. */
  let following: number | null = null;

  // --- The windows.
  let ids = SEED, highest = 10;
  let picked = $state<number | null>(null), over = $state<number | null>(null);
  const lit = $derived(chain(wins, over ?? picked).filter((w) => w.id !== SEED).map((w) => w.id));
  $effect(() => { void lit; untrack(settle); });
  const front = (w: Win) => { if (w.z < highest) w.z = ++highest; };
  function pick(w: Win) { picked = w.id === SEED ? null : w.id; if (w.id !== SEED) front(w); settle(); }
  async function open(from: Win, link: XLink) {
    const same = (w: Win) => w.from === from.id && w.link.ref === link.ref && w.link.n === link.n && (link.n >= 0 || w.link.spot?.join() === link.spot?.join());
    let w = wins.find(same);
    if (!w) {
      const own = from.id === SEED ? exhibit?.id : from.exhibit, x = await app.lookUp(link.ref.startsWith('#') && own ? own + link.ref : link.ref);
      if (!x || wins.some(same) || !wins.includes(from)) return;
      const top = box?.scrollTop ?? 0, first = app.desk && !canvas;
      wins.push(made({ id: ++ids, from: from.id, link: $state.snapshot(link), exhibit: x.id, part: x.part ?? null, whole: !x.part, side: 0, spot: null }));
      w = wins.at(-1)!;
      if (first) await enter(top); else await tick();
      // It opens on the side its link is nearest to. A chain goes on outward.
      const p = boxOf(from), at = rowsOf(w);
      w.side = from.side || (at?.length && (at[0].l + at[0].r) / 2 < (p.l + p.r) / 2 ? -1 : 1);
      keep();
    }
    w.near = true;
    // A phone draws it beside the screen first, so that it can slide in.
    if (!app.desk) { await tick(); void els[w.id]?.offsetWidth; }
    pick(w);
    over = null;
    following = w.id;
    if (app.desk) layout();
  }
  function shut(w: Win) {
    const gone = new Set(wins.filter((o) => chain(wins, o.id).includes(w)).map((o) => o.id)), top = -cam.y / cam.k;
    if (picked !== null && gone.has(picked)) picked = w.from === SEED ? null : w.from;
    over = null;
    wins = wins.filter((o) => !gone.has(o.id));
    if (wins.length === 1 && strip) void tick().then(() => { if (box) box.scrollTop = top; });
    layout();
    keep();
  }
  async function toggle(w: Win) {
    w.whole = !w.whole;
    keep();
    if (!w.whole) return;
    following = null;
    // A long document may hold the part far down.
    await tick();
    const at = els[w.id]?.querySelector('.md .lit');
    if (at && canvas) reveal(boxIn(at.getBoundingClientRect()));
  }
  function measure() { for (const w of wins) { const e = els[w.id]; if (e && (e.offsetWidth !== w.w || e.offsetHeight !== w.h)) [w.w, w.h] = [e.offsetWidth, e.offsetHeight]; } }
  function layout() {
    if (!canvas) return;
    measure();
    for (const w of wins) { const at = w.id !== SEED && rowsOf(w), p = els[w.from ?? SEED]; if (at && at.length && p) { const r = nearest(at, w.side); w.at = (r.t + r.b) / 2 - boxIn(p.getBoundingClientRect()).t; } }
    lineUp(wins);
    const w = get(following), named = part && !shown ? els[SEED]?.querySelector('.md .lit') : null;
    if (w) reveal(boxOf(w));
    else if (named) { shown = true; reveal(boxIn(named.getBoundingClientRect())); }
    settle();
  }
  /** Whether the canvas showed the part that the exhibit was opened at. */
  let shown = false;
  const sized = new ResizeObserver(() => requestAnimationFrame(layout));
  /** A page far from the screen stops, unless a line leads into it. It comes back with the values it kept. */
  let watching: IntersectionObserver | undefined;
  $effect(() => { if (canvas) { watching = new IntersectionObserver((es) => { for (const e of es) { const w = wins.find((o) => els[o.id] === e.target); if (w) w.near = e.isIntersecting; } }, { root: view, rootMargin: '150%' }); for (const w of untrack(() => wins)) if (els[w.id]) watching.observe(els[w.id]); return () => { watching?.disconnect(); watching = undefined; }; } });
  function known(el: HTMLElement) { sized.observe(el); watching?.observe(el); return { destroy: () => { sized.unobserve(el); watching?.unobserve(el); } }; }
  const awake = (w: Win) => w.id === SEED || w.near || (app.desk && (wins.some((o) => o.from === w.id) || !(kindOf(fileOf(w)?.path ?? '') === 'page' || fileOf(w)?.exhibit?.site)));

  // --- The lines.
  const boxIn = (r: DOMRect): Box => { const o = world.getBoundingClientRect(), k = cam.k; return { l: (r.left - o.left) / k, t: (r.top - o.top) / k, r: (r.right - o.left) / k, b: (r.bottom - o.top) / k }; };
  /** Where the link of a window is on the canvas. What its page has scrolled away does not count. */
  function rowsOf(w: Win): Box[] | null | undefined {
    const at = views[w.from ?? SEED]?.rectsOf(w.link), p = els[w.from ?? SEED];
    if (!at || !p) return at === null ? null : undefined;
    const b = boxIn(p.getBoundingClientRect());
    return rows(at.map(boxIn).map((r) => ({ l: Math.max(r.l, b.l), t: Math.max(r.t, b.t), r: Math.min(r.r, b.r), b: Math.min(r.b, b.b) })).filter((r) => r.r > r.l && r.b > r.t));
  }
  let lines = $state.raw<{ id: number; under: string; line: string; loops: string[] }[]>([]);
  let handles = $state.raw<Tab[]>([]);
  const pen = document.createElement('canvas').getContext('2d')!;
  const nameOf = (w: Win) => [fileOf(w)?.exhibit?.title ?? 'Exhibit', w.part && w.called].filter(Boolean).join(' · ');
  function wide(id: number) { pen.font = '13px system-ui, sans-serif'; return Math.min(240, Math.ceil(pen.measureText(nameOf(get(id)!)).width) + 26); }
  function draw() {
    if (!canvas) return;
    let late = false;
    lines = wins.flatMap((w) => {
      const from = els[w.from ?? SEED], el = els[w.id];
      if (w.id === SEED || !from || !el) return [];
      const at = rowsOf(w);
      if (w.lost !== (at === null)) w.lost = at === null;
      if (!at) return [];
      // Its page told only now where the link is.
      if (at.length && !w.at) late = true;
      const p = boxIn(from.getBoundingClientRect()), r = boxIn(el.getBoundingClientRect()), right = r.l + r.r > p.l + p.r;
      const edge = right ? p.r : p.l, x2 = right ? r.l : r.r, y2 = r.t + HEAD, row = at.length ? nearest(at, right ? 1 : -1) : null;
      const x1 = row ? (right ? row.r : row.l) : edge, y1 = row ? (row.t + row.b) / 2 : Math.max(p.t, Math.min(p.b, p.t + w.at)), m = (edge + x2) / 2;
      return [{ id: w.id, under: `M${edge} ${y1} C${m} ${y1} ${m} ${y2} ${x2} ${y2}`, line: `M${x2} ${y2} C${m} ${y2} ${m} ${y1} ${edge} ${y1} H${x1}`, loops: loops(at) }];
    });
    handles = tabs(wins, wide);
    if (late) layout();
  }
  /** The lines follow the windows while these slide. */
  let until = 0;
  function settle() {
    const idle = until < performance.now();
    until = performance.now() + 300;
    if (idle) requestAnimationFrame(function step() { draw(); if (performance.now() < until) requestAnimationFrame(step); });
  }

  // --- A phone.
  /** A ring around the link that the person comes back to. */
  let ring = $state.raw<string[]>([]);
  function back() {
    const w = get(picked), at = w && views[w.from!]?.rectsOf(w.link);
    if (!w) return;
    picked = w.from === SEED ? null : w.from;
    ring = at ? loops(rows(at.map((r) => ({ l: r.left, t: r.top, r: r.right, b: r.bottom })))) : [];
  }
  // The browser's Back closes windows until the count is right, so the count must follow at once.
  onMount(() => { const mine = { get depth() { return app.desk ? 0 : lit.length; }, back }; app.inner = mine; return () => { if (app.inner === mine) app.inner = null; }; });
  let from: Touch | null = null;
  /** A swipe to the right goes back, unless something under the finger moves that way itself. */
  function swiped(e: TouchEvent) {
    const to = e.changedTouches[0], dx = from ? to.clientX - from.clientX : 0;
    if (from && dx > 70 && Math.abs(to.clientY - from.clientY) < dx / 2) app.pop();
    from = null;
  }
  function touched(e: TouchEvent) {
    const roll = e.target instanceof Element ? e.target.closest('.scroll,pre,.zoomed') : null;
    from = app.desk || picked === null || e.touches.length > 1 || (roll && (roll.matches('.zoomed') || roll.scrollLeft > 0)) ? null : e.touches[0];
  }

  // --- The hands. A browser also calls it a move when a window slides under a mouse that rests.
  let mouse = [0, 0];
  function hover(w: Win, e: PointerEvent) {
    if (e.pointerType !== 'mouse' || e.buttons || (e.clientX === mouse[0] && e.clientY === mouse[1])) return;
    over = w.id === SEED ? null : w.id;
  }
  function wheel(node: HTMLElement) {
    const roll = (e: WheelEvent) => {
      if (!canvas || !(e.target instanceof Element) || e.target.closest('.cm')) return;
      const u = e.deltaMode ? 16 : 1, across = e.target.closest('.scroll,pre');
      if (!e.ctrlKey && across && across.scrollWidth > across.clientWidth && Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      e.preventDefault();
      rolled({ dx: e.deltaX * u, dy: e.deltaY * u, zoom: e.ctrlKey || e.metaKey, x: e.clientX, y: e.clientY }, e.shiftKey);
    };
    node.addEventListener('wheel', roll, { passive: false });
  }
  function rolled(w: Wheel, shift = false) {
    if (w.zoom) zoom(Math.exp(-Math.max(-100, Math.min(100, w.dy)) * 0.005), w.x, w.y);
    else steer(shift && !w.dx ? -w.dy : -w.dx, shift && !w.dx ? 0 : -w.dy);
  }
  const held = new Map<number, [number, number]>();
  let moving = $state<number | null>(null), dragging = $state(false);
  function down(e: PointerEvent) {
    if (!canvas || e.button || !(e.target instanceof Element) || e.target.closest('.cm,button,.zoomed')) return;
    const bar = e.target.closest('.bar'), win = e.target.closest<HTMLElement>('.win');
    if (!win) picked = null;
    if (win && !bar && e.pointerType === 'mouse') return;
    // Only so does the view hear of a mouse that crosses a page. A finger is its own from the start.
    if (e.pointerType === 'mouse') view.setPointerCapture(e.pointerId);
    held.set(e.pointerId, [e.clientX, e.clientY]);
    moving = bar && held.size === 1 ? Number(win!.dataset.id) : null;
  }
  function move(e: PointerEvent) {
    mouse = [e.clientX, e.clientY];
    const was = held.get(e.pointerId);
    if (!was) return;
    const dx = e.clientX - was[0], dy = e.clientY - was[1], w = get(moving), other = [...held].find(([id]) => id !== e.pointerId)?.[1];
    held.set(e.pointerId, [e.clientX, e.clientY]);
    dragging = true;
    if (other) {
      const d = (p: [number, number]) => Math.hypot(p[0] - other[0], p[1] - other[1]) || 1;
      zoom(d([e.clientX, e.clientY]) / d(was), (e.clientX + other[0]) / 2, (e.clientY + other[1]) / 2);
      steer(dx / 2, dy / 2);
    } else if (w) { following = null; w.moved = true; w.x += dx / cam.k; w.y += dy / cam.k; layout(); } else steer(dx, dy);
  }
  function up(e: PointerEvent) { if (held.delete(e.pointerId) && !held.size) { if (moving !== null && dragging) keep(); moving = null; dragging = false; } }
</script>

{#snippet buttons(w: Win, f: ReturnType<typeof fileOf>)}
  {#if f && takesTaps(f.path, f.exhibit)}<button class:lit={w.picking} aria-pressed={w.picking} aria-label="Comment on a spot" title="Comment on a spot. Alt and a click does it too" onclick={() => { w.picking = !w.picking; }}><Icon name="spot" /></button>{/if}
  {#if w.part}<button onclick={() => void toggle(w)}>{w.whole ? (app.desk ? 'Only this part' : 'Part') : app.desk ? 'Whole exhibit' : 'Whole'}</button>{/if}
  <button aria-label="Close" onclick={() => shut(w)}><Icon name="x" /></button>
{/snippet}
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="space" class:canvas class:phone={!app.desk} class:far class:dragging bind:this={view} bind:clientWidth={vw} bind:clientHeight={vh} use:wheel
  onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} ontouchstart={touched} ontouchend={swiped}>
  <div class="world" bind:this={world}>
    {#if canvas}<svg class="under">{#each lines as l (l.id)}{#if !lit.includes(l.id)}<path d={l.under} />{/if}{/each}</svg>{/if}
    {#each wins as w (w.id)}
      {@const f = fileOf(w)}
      <section class="win" class:seed={w.id === SEED} class:strip={w.id === SEED && strip} class:up={lit.includes(w.id)} inert={!app.desk && w.id !== (picked ?? SEED)} class:held={moving === w.id} class:on={lit.includes(w.id)} data-id={w.id} aria-label={w.id === SEED ? undefined : nameOf(w)} bind:this={els[w.id]} use:known
        style:left={canvas ? `${w.x}px` : undefined} style:top={canvas ? `${w.y}px` : undefined} style:z-index={canvas ? w.z : undefined}
        style:width={!canvas ? undefined : w.id !== SEED ? `${Math.min(w.size[0], 760)}px` : `${strip ? Math.min(STRIP, vw) : vw}px`} style:height={canvas && w.id === SEED && !strip ? `${vh}px` : undefined}
        onpointerdown={() => { if (canvas) pick(w); }} onpointerenter={(e) => hover(w, e)} onpointermove={(e) => hover(w, e)} onpointerleave={() => { over = null; }}>
        {#if w.id !== SEED}
          {#if app.desk}<div class="bar"><span><b>{f?.exhibit?.title ?? ''}</b>{#if w.part && w.called}<i>&nbsp;· {w.called}</i>{/if}</span>{@render buttons(w, f)}</div>
          {:else}<div class="bar"><button class="rd" aria-label="Back" onclick={() => app.pop()}><Icon name="back" /></button><span><b>{f?.exhibit?.title ?? ''}</b><small>{w.part ? w.called : ''}</small></span>{@render buttons(w, f)}</div>{/if}
          {#if w.lost}<p class="lost">Its link is gone from the text</p>{/if}
        {/if}
        <div class="body" style:height={app.desk && w.id !== SEED && w.size[1] ? `${w.size[1]}px` : undefined}>
          {#if f && awake(w)}
            {#key f.path}
              {#if w.id === SEED}<FileView bind:this={views[w.id]} {node} {path} {exhibit} {part} {picking} onlink={(l) => void open(w, l)} onmoved={strip ? layout : settle} onwheel={canvas ? rolled : undefined} ontouched={() => pick(w)} bind:box />
              {:else}<FileView bind:this={views[w.id]} node={f.node} path={f.path} exhibit={f.exhibit} part={w.part} cut={!w.whole} bare picking={w.picking} bind:size={w.size} bind:called={w.called} onlink={(l) => void open(w, l)} onmoved={() => (w.whole ? settle() : layout())} onwheel={app.desk ? rolled : undefined} ontouched={() => pick(w)} />{/if}
            {/key}
          {:else if !f}<p class="none">{app.exhibit(w.exhibit) === undefined ? 'Loading' : 'This exhibit is gone'}</p>{/if}
        </div>
      </section>
    {/each}
    {#if canvas}
      {#each handles as t (t.id)}
        <button class="tab {t.side}" title="Bring this window to the front" style:left="{t.box.l}px" style:top="{t.box.t}px" style:width="{t.box.r - t.box.l}px" style:height="{t.box.b - t.box.t}px" style:z-index={t.z}
          onpointerenter={() => { over = t.id; }} onpointerleave={() => { over = null; }} onclick={() => { over = null; pick(get(t.id)!); }}><span>{nameOf(get(t.id)!)}</span></button>
      {/each}
      <svg class="over">{#each lines as l (l.id)}{#if lit.includes(l.id)}<path pathLength="1" d={l.line} />{#each l.loops as d, i (i)}<path class="loop" pathLength="1" {d} />{/each}{/if}{/each}</svg>
    {/if}
  </div>
  {#if ring.length}<svg class="ring" onanimationend={() => { ring = []; }}>{#each ring as d (d)}<path {d} />{/each}</svg>{/if}
  {#if canvas}<div class="tools"><button onclick={() => { following = null; glide(start()); }}>Back to the {strip ? 'text' : 'start'}</button><button onclick={() => { following = null; seeAll(); }}>See all</button><button onclick={() => { for (const w of wins) w.moved = false; layout(); keep(); }}>Tidy</button></div>{/if}
</div>

<style>
  .space, .world, .seed, .seed > .body { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .canvas { position: relative; display: block; overflow: clip; touch-action: none; cursor: grab; background: #191918 radial-gradient(#ffffff12 1px, transparent 1.5px); }
  .canvas.dragging { cursor: grabbing; user-select: none; -webkit-user-select: none; }
  .canvas .world { position: absolute; left: 0; top: 0; width: 0; height: 0; display: block; transform-origin: 0 0; }
  .canvas .win { position: absolute; background: var(--s1); border-radius: 16px; box-shadow: 0 8px 30px #0008, inset 0 0 0 1px #ffffff14; cursor: auto; transition: left .22s ease-out, top .22s ease-out; }
  .canvas .win.held { transition: none; }
  .canvas .win.on { box-shadow: 0 8px 30px #0008, 0 0 0 1.5px var(--ac); }
  .canvas .seed { background: var(--bg); overflow: hidden; }
  .bar { display: flex; align-items: center; gap: 4px; height: 40px; padding: 0 6px 0 16px; cursor: grab; touch-action: none; user-select: none; -webkit-user-select: none; font-size: 13px; color: var(--tx2); }
  .bar span { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bar b { color: var(--tx); font-weight: 600; }
  .bar i { font-style: normal; }
  .bar button { flex: none; height: 30px; padding: 0 9px; border-radius: 15px; color: var(--tx2); }
  .bar button :global(svg) { width: 16px; height: 16px; }
  .bar button.lit { background: var(--ac); color: #fff; }
  .win:not(.seed) > .body { display: flex; flex-direction: column; overflow: hidden; border-radius: 0 0 16px 16px; }
  .win:not(.seed) :global(.doc-of) { padding: 2px 18px 16px; }
  .under, .over { position: absolute; left: 0; top: 0; width: 1px; height: 1px; overflow: visible; pointer-events: none; stroke: var(--ac); }
  .under { stroke-width: 1.6; opacity: .45; }
  .over { z-index: 100000; stroke-width: 2.6; }
  .over path { stroke-dasharray: 1; animation: ink .45s ease-out both; }
  .over .loop { fill: #6ea8ff14; animation-delay: .3s; }
  @keyframes ink { from { stroke-dashoffset: 1; } to { stroke-dashoffset: 0; } }
  @media (prefers-reduced-motion: reduce) { .over path { animation: none; } .canvas .win { transition: none; } }
  .tab { position: absolute; display: flex; padding: 0 12px; background: var(--s1); box-shadow: inset 0 0 0 1px #ffffff2e; font-size: 13px; line-height: 30px; white-space: nowrap; }
  .tab span { overflow: hidden; text-overflow: ellipsis; }
  .top { border-radius: 10px 10px 0 0; }
  .low { border-radius: 0 0 10px 10px; align-items: end; }
  .left { border-radius: 10px 0 0 10px; }
  .right { border-radius: 0 10px 10px 0; justify-content: end; }
  .lost { margin: 0; padding: 0 16px 8px; font-size: 13px; color: var(--warn); }
  /* On a phone the windows lie on the page and its bar. */
  .phone .win:not(.seed) { position: absolute; inset: 0; z-index: 2; display: flex; flex-direction: column; background: var(--bg); transform: translateX(101%); visibility: hidden; transition: transform .24s, visibility 0s .24s; }
  .phone .win.up { transform: none; visibility: visible; transition: transform .24s; }
  .phone .bar { flex: none; height: 66px; padding: 10px; gap: 6px; cursor: auto; touch-action: auto; }
  .phone .bar b, .phone .bar small { display: block; overflow: hidden; text-overflow: ellipsis; }
  .phone .bar b { font-size: 16px; }
  .phone .bar button { height: 44px; min-width: 44px; border-radius: 22px; }
  .phone .bar .rd { width: 46px; height: 46px; padding: 0; }
  .phone .bar button :global(svg) { width: 20px; height: 20px; margin: auto; }
  .phone .win:not(.seed) > .body { flex: 1; min-height: 0; border-radius: 0; overflow-y: auto; }
  .phone .win:not(.seed) :global(.doc-of) { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 8px 16px 24px; }
  .ring { position: fixed; inset: 0; z-index: 3; width: 100%; height: 100%; pointer-events: none; stroke: var(--ac); stroke-width: 2.6; animation: gone 1.6s ease-in both; }
  @keyframes gone { 40% { opacity: 1; } to { opacity: 0; } }
  /* From afar a window is its name. */
  .far .win:not(.seed) > .body { visibility: hidden; }
  .far .bar { position: absolute; inset: 0; z-index: 2; height: auto; justify-content: center; padding: 20px; font-size: 36px; line-height: 1.2; text-align: center; }
  .far .bar span { white-space: normal; }
  .far .bar button { display: none; }
  .tools { position: absolute; left: 14px; bottom: 14px; display: flex; gap: 4px; padding: 5px; border-radius: 22px; background: #30302ef2; box-shadow: 0 4px 18px #0008; cursor: auto; }
  .tools button { height: 34px; padding: 0 14px; border-radius: 17px; font-size: 14px; }
  @media (hover: hover) { .bar button:hover, .tools button:hover { background: var(--s4); color: #fff; } .tab:hover { color: #fff; box-shadow: inset 0 0 0 1.5px var(--ac); } }
</style>
