/** Draws the page's own scroll bar for the box `page`, on the element this action sits on. It can be dragged. */
export function scrollbar(bar: HTMLElement, page: () => HTMLElement | null | undefined) {
  const thumb = document.createElement('i');
  bar.append(thumb);
  let box: HTMLElement | null | undefined;
  const sized = new ResizeObserver(draw);
  const changed = new MutationObserver(draw);

  function draw() {
    const on = !!box && box.scrollHeight > box.clientHeight + 1;
    bar.hidden = !on;
    if (!on || !box) return;
    const height = bar.clientHeight;
    const size = Math.max(32, (height * box.clientHeight) / box.scrollHeight);
    thumb.style.height = `${size}px`;
    thumb.style.top = `${((height - size) * box.scrollTop) / (box.scrollHeight - box.clientHeight)}px`;
  }
  function follow(next: HTMLElement | null | undefined) {
    if (next === box) return draw();
    drop();
    box = next;
    if (!box) return draw();
    box.addEventListener('scroll', draw, { passive: true });
    sized.observe(box);
    changed.observe(box, { childList: true, subtree: true, attributes: true, attributeFilter: ['hidden', 'aria-expanded'] });
    draw();
  }
  function drop() {
    box?.removeEventListener('scroll', draw);
    sized.disconnect();
    changed.disconnect();
  }
  function drag(e: PointerEvent) {
    if (!box) return;
    const r = bar.getBoundingClientRect();
    box.scrollTop = ((e.clientY - r.top) / r.height) * (box.scrollHeight - box.clientHeight);
  }
  bar.onpointerdown = (e) => { bar.setPointerCapture(e.pointerId); bar.classList.add('drag'); drag(e); };
  bar.onpointermove = (e) => { if (bar.classList.contains('drag')) drag(e); };
  bar.onpointerup = bar.onpointercancel = () => bar.classList.remove('drag');
  follow(page());
  return { update: (next: () => HTMLElement | null | undefined) => queueMicrotask(() => follow(next())), destroy: drop };
}
