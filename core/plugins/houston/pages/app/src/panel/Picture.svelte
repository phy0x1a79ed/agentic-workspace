<script lang="ts">
  import { app } from '../lib/state.svelte';
  // An image that zooms at the fingers, the wheel or a double tap, and pans while it is zoomed.
  /** `onspot` gets a single tap, or at once a click with Alt held, as shares of the image's width and height. `mark` shows such a place. */
  let { src, alt, mark = null, onspot }: { src: string; alt: string; mark?: [number, number] | null; onspot?: (at: [number, number], img: HTMLImageElement) => void } = $props();

  const DOUBLE_MS = 300;
  const TAP_PX = 12;
  let box: HTMLElement, img: HTMLImageElement;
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
    x = clamp(nx, Math.max(0, (img.offsetWidth * scale - box.clientWidth) / 2));
    y = clamp(ny, Math.max(0, (img.offsetHeight * scale - box.clientHeight) / 2));
  }

  /** Zoom by `k` and keep what is under the screen point there, moved by `dx`, `dy`. */
  function zoom(k: number, cx: number, cy: number, dx = 0, dy = 0) {
    const r = box.getBoundingClientRect();
    const px = cx - r.left - r.width / 2, py = cy - r.top - r.height / 2;
    const s = Math.max(1, Math.min(scale * k, Math.max(8, full() * 4)));
    place(s, px + dx - (px - x) * (s / scale), py + dy - (py - y) * (s / scale));
  }

  /** How light the image is behind the chat. */
  let loaded = $state(false);
  $effect(() => {
    void [scale, x, y];
    const g = app.glass;
    if (!g || !loaded) return;
    const r = img.getBoundingClientRect(), n = 12, c = Object.assign(document.createElement('canvas'), { width: n, height: n }).getContext('2d')!;
    c.fillStyle = '#222220'; c.fillRect(0, 0, n, n);
    c.drawImage(img, ((r.left - g.left) / g.width) * n, ((r.top - g.top) / g.height) * n, (r.width / g.width) * n, (r.height / g.height) * n);
    const d = c.getImageData(0, 0, n, n).data;
    let sum = 0;
    for (let i = 0; i < d.length; i += 4) sum += d[i] * 0.299 + d[i + 1] * 0.587 + d[i + 2] * 0.114;
    app.pale = sum / (n * n) > 140;
  });
  $effect(() => () => { app.pale = false; });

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
    const dx = now[0] - was[0], dy = now[1] - was[1];
    moved += Math.hypot(dx, dy);
    const other = [...fingers].find(([id]) => id !== e.pointerId)?.[1];
    fingers.set(e.pointerId, now);
    if (!other) return place(scale, x + dx, y + dy);
    const apart = (p: [number, number]) => Math.hypot(p[0] - other[0], p[1] - other[1]) || 1;
    zoom(apart(now) / apart(was), (was[0] + other[0]) / 2, (was[1] + other[1]) / 2, dx / 2, dy / 2);
  }

  function up(e: PointerEvent) {
    if (!fingers.delete(e.pointerId) || fingers.size) return;
    held = false;
    if (e.type === 'pointercancel' || moved > TAP_PX) { tap.at = 0; return; }
    const r = img.getBoundingClientRect(), at: [number, number] = [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
    const spot = onspot && at.every((v) => v >= 0 && v <= 1) ? () => onspot(at, img) : null;
    if (e.altKey) { spot?.(); return; }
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
      e.preventDefault();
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
  <div class="sheet-of" style:transform="translate({x}px, {y}px) scale({scale})">
    <img {src} {alt} draggable="false" bind:this={img} onload={() => (loaded = true)} />
    {#if mark}<i class="spot" style:left="{mark[0] * 100}%" style:top="{mark[1] * 100}%" style:scale={1 / scale}></i>{/if}
  </div>
  {#if scale > 1}
    <button onpointerdown={(e) => e.stopPropagation()} onclick={() => place(1, 0, 0)}>Fit</button>
  {/if}
</div>

<style>
  .picture { flex: 1; min-height: 0; container-type: size; position: relative; overflow: hidden; display: grid; grid-template: 100% / 100%; place-items: center; cursor: zoom-in; touch-action: pan-x; user-select: none; -webkit-user-select: none; }
  .zoomed { cursor: grab; touch-action: none; }
  .zoomed.held { cursor: grabbing; }
  .sheet-of { position: relative; display: grid; }
  /* Sized by the picture's frame, because the sheet has to be just as wide as the image: the zoom, the pan and the mark count on it. */
  img { max-width: 100cqw; max-height: 100cqh; }
  button { position: absolute; right: 14px; bottom: calc(14px + env(safe-area-inset-bottom, 0px)); min-height: 40px; padding: 0 18px; border-radius: 20px; background: var(--s3); }
</style>
