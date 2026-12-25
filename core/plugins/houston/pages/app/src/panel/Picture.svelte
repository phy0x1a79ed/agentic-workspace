<script lang="ts">
  import type { Area } from '../lib/types';

  // An image that zooms at the fingers, the wheel or a double tap, and pans while it is zoomed.
  /** `onspot` gets a single tap, or at once a click with Alt held, as shares of the image's width and height. `mark` shows such a place. */
  /** `cut` is the only area that shows. `lit` is an area with a line around it. A tap on an area of `areas` that leads somewhere is for `onlink`, unless `picking`. */
  let { src, alt, mark = null, areas = [], cut = [0, 0, 1, 1], lit = null, picking = false, still = false, ratio = $bindable(0), onspot, onlink }: {
    src: string; alt: string; mark?: [number, number] | null; areas?: Area[]; cut?: Area['at']; lit?: Area['at'] | null; picking?: boolean; /** Leaves the wheel to the canvas until it is zoomed. */ still?: boolean; ratio?: number;
    onspot?: (at: [number, number], img: HTMLImageElement) => void; onlink?: (a: Area) => void;
  } = $props();
  const across = $derived((v: number) => `${((v - cut[0]) / cut[2]) * 100}%`), down_ = $derived((v: number) => `${((v - cut[1]) / cut[3]) * 100}%`);
  let natural = $state.raw<[number, number]>([0, 0]);
  $effect(() => { ratio = natural[1] ? (natural[0] * cut[2]) / (natural[1] * cut[3]) : 0; });
  /** Where a rectangle of the image is on the screen. */
  export function rectOf([x, y, w, h]: Area['at']): DOMRect { const r = img.getBoundingClientRect(); return new DOMRect(r.left + x * r.width, r.top + y * r.height, w * r.width, h * r.height); }

  const DOUBLE_MS = 300;
  const TAP_PX = 12;
  let box: HTMLElement, sheet: HTMLElement, img: HTMLImageElement;
  let scale = $state(1), x = $state(0), y = $state(0);
  let held = $state(false);
  const fingers = new Map<number, [number, number]>();
  let moved = 0;
  let single: ReturnType<typeof setTimeout> | undefined;
  let tap = { at: 0, x: 0, y: 0 };

  const full = () => img.naturalWidth / (img.offsetWidth || 1);
  const clamp = (v: number, most: number) => Math.max(-most, Math.min(most, v));

  function place(s: number, nx: number, ny: number) {
    scale = Math.max(1, Math.min(s, Math.max(8, full() * 4)));
    x = clamp(nx, Math.max(0, (sheet.offsetWidth * scale - box.clientWidth) / 2));
    y = clamp(ny, Math.max(0, (sheet.offsetHeight * scale - box.clientHeight) / 2));
  }

  /** How large the canvas around it draws it. */
  const k0 = () => box.getBoundingClientRect().width / box.offsetWidth || 1;
  /** Zoom by `k` and keep what is under the screen point there, moved by `dx`, `dy`. */
  function zoom(k: number, cx: number, cy: number, dx = 0, dy = 0) {
    const r = box.getBoundingClientRect();
    const px = (cx - r.left - r.width / 2) / k0(), py = (cy - r.top - r.height / 2) / k0();
    const s = Math.max(1, Math.min(scale * k, Math.max(8, full() * 4)));
    place(s, px + dx - (px - x) * (s / scale), py + dy - (py - y) * (s / scale));
  }

  function down(e: PointerEvent) {
    if (e.button) return;
    box.setPointerCapture(e.pointerId);
    if (!fingers.size) moved = 0;
    fingers.set(e.pointerId, [e.clientX, e.clientY]);
    held = true;
  }

  function move(e: PointerEvent) {
    const was = fingers.get(e.pointerId);
    if (!was) return;
    const now: [number, number] = [e.clientX, e.clientY];
    const dx = (now[0] - was[0]) / k0(), dy = (now[1] - was[1]) / k0();
    moved += Math.hypot(dx, dy);
    const other = [...fingers].find(([id]) => id !== e.pointerId)?.[1];
    fingers.set(e.pointerId, now);
    if (!other) return place(scale, x + dx, y + dy);
    const apart = (p: [number, number]) => Math.hypot(p[0] - other[0], p[1] - other[1]) || 1;
    zoom(apart(now) / apart(was), (was[0] + other[0]) / 2, (was[1] + other[1]) / 2, dx / 2, dy / 2);
  }

  const linked = (at: [number, number]) => areas.filter((a) => a.link && at.every((v, i) => v >= a.at[i] && v <= a.at[i] + a.at[i + 2])).sort((a, b) => a.at[2] * a.at[3] - b.at[2] * b.at[3])[0];

  function up(e: PointerEvent) {
    if (!fingers.delete(e.pointerId) || fingers.size) return;
    held = false;
    if (e.type === 'pointercancel' || moved > TAP_PX) { tap.at = 0; return; }
    const r = img.getBoundingClientRect(), at: [number, number] = [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
    const inside = at.every((v, i) => v >= cut[i] && v <= cut[i] + cut[i + 2]);
    const spot = onspot && inside ? () => onspot(at, img) : null;
    if (e.altKey) { spot?.(); return; }
    // The smallest area counts, because one may lie in another.
    const area = picking || !inside ? undefined : linked(at);
    if (area && onlink) { onlink(area); return; }
    const again = e.timeStamp - tap.at < DOUBLE_MS && Math.hypot(e.clientX - tap.x, e.clientY - tap.y) < 40;
    tap = { at: again ? 0 : e.timeStamp, x: e.clientX, y: e.clientY };
    clearTimeout(single);
    if (!again) {
      if (spot) single = setTimeout(spot, DOUBLE_MS);
      return;
    }
    if (scale > 1) place(1, 0, 0);
    else zoom(Math.max(2.5, full()), e.clientX, e.clientY);
  }

  /** These two must be able to stop the browser's own zoom and swipe, so they are not passive. */
  function gestures(node: HTMLElement) {
    const wheel = (e: WheelEvent) => {
      if (still && scale === 1) return;
      e.preventDefault();
      e.stopPropagation();
      const px = e.deltaMode ? e.deltaY * 16 : e.deltaY;
      zoom(Math.exp(-clamp(px, 100) * (e.ctrlKey ? 0.01 : 0.002)), e.clientX, e.clientY);
    };
    const touch = (e: TouchEvent) => { if (e.touches.length > 1 || scale > 1) e.preventDefault(); };
    node.addEventListener('wheel', wheel, { passive: false });
    node.addEventListener('touchmove', touch, { passive: false });
    const sized = new ResizeObserver(() => place(scale, x, y));
    sized.observe(node);
    return { destroy: () => sized.disconnect() };
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="picture" class:zoomed={scale > 1} class:held bind:this={box} use:gestures
  onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}>
  <div class="sheet-of" bind:this={sheet} style:--ratio={ratio || undefined} style:--most="{natural[0] * cut[2]}px" style:transform="translate({x}px, {y}px) scale({scale})">
    <img {src} {alt} draggable="false" bind:this={img} onload={() => { natural = [img.naturalWidth, img.naturalHeight]; }} style:width="{100 / cut[2]}%" style:left={across(0)} style:top={down_(0)} />
    {#each areas.filter((a) => a.link) as a (a.id)}<i class="area" style:left={across(a.at[0])} style:top={down_(a.at[1])} style:width="{(a.at[2] / cut[2]) * 100}%" style:height="{(a.at[3] / cut[3]) * 100}%"></i>{/each}
    {#if lit}<i class="lit" style:left={across(lit[0])} style:top={down_(lit[1])} style:width="{(lit[2] / cut[2]) * 100}%" style:height="{(lit[3] / cut[3]) * 100}%"></i>{/if}
    {#if mark}<i class="spot" style:left={across(mark[0])} style:top={down_(mark[1])} style:scale={1 / scale}></i>{/if}
  </div>
  {#if scale > 1}
    <button onpointerdown={(e) => e.stopPropagation()} onclick={() => place(1, 0, 0)}>Fit</button>
  {/if}
</div>

<style>
  .picture { flex: 1; min-height: 0; container-type: size; position: relative; overflow: hidden; display: grid; grid-template: 100% / 100%; place-items: center; cursor: zoom-in; touch-action: pan-x; user-select: none; -webkit-user-select: none; }
  .zoomed { cursor: grab; touch-action: none; }
  .zoomed.held { cursor: grabbing; }
  /* As wide as what shows of the image: the zoom, the pan and the mark count on it. */
  .sheet-of { position: relative; overflow: hidden; width: min(100cqw, 100cqh * var(--ratio, 1), var(--most)); aspect-ratio: var(--ratio, 1); }
  img { position: absolute; max-width: none; }
  .area { position: absolute; border-radius: 6px; cursor: pointer; }
  @media (hover: hover) { .area:hover { background: #6ea8ff1f; box-shadow: inset 0 0 0 2px #6ea8ff88; } }
  .lit { position: absolute; border-radius: 6px; box-shadow: 0 0 0 3px var(--ac); pointer-events: none; }
  button { position: absolute; right: 14px; bottom: calc(14px + env(safe-area-inset-bottom, 0px)); min-height: 40px; padding: 0 18px; border-radius: 20px; background: var(--s3); }
</style>
