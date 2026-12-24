// What a person tapped. Houston's page imports this file, and files.rs puts it in front of sealed.js in every sealed page,
// so a tap means the same in both. It holds plain functions and exports, and no import.

export const cut = (s, n) => (s.length > n ? s.slice(0, n) + '…' : s);
export const tidy = (s) => s.replace(/\s+/g, ' ').trim();

/** The sentence under a point, with a little of what is before and after it. */
export function sentenceAt(x, y) {
  const pos = document.caretPositionFromPoint?.(x, y), old = pos ? null : document.caretRangeFromPoint?.(x, y);
  const node = pos ? pos.offsetNode : old?.startContainer, offset = pos ? pos.offset : old?.startOffset;
  if (!(node instanceof Text)) return null;
  const block = node.parentElement.closest('p,li,td,th,h1,h2,h3,h4,h5,h6,blockquote,pre,figcaption,dd,dt,div') ?? node.parentElement;
  const walk = document.createTreeWalker(block, NodeFilter.SHOW_TEXT), texts = [];
  let all = '', at = 0;
  while (walk.nextNode()) {
    if (walk.currentNode === node) at = all.length + offset;
    texts.push({ node: walk.currentNode, from: all.length });
    all += walk.currentNode.data;
  }
  // A sentence of code or data is its line.
  const breaks = block.closest('pre') ? /\n/g : /[.!?](?=\s)/g;
  const ends = [0, ...[...all.matchAll(breaks)].map((m) => m.index + 1), all.length];
  const i = Math.max(1, ends.findIndex((e, n) => n > 0 && at <= e));
  const to = ends[i], from = ends[i - 1] + /^\s*/.exec(all.slice(ends[i - 1], to))[0].length;
  const quote = cut(tidy(all.slice(from, to)), 300);
  if (!quote) return null;
  const range = new Range();
  const place = (n) => { const t = texts.findLast((t) => t.from <= n); return [t.node, Math.min(n - t.from, t.node.length)]; };
  range.setStart(...place(from));
  range.setEnd(...place(to));
  return { quote, before: tidy(all.slice(0, from)).slice(-80), after: tidy(all.slice(to)).slice(0, 80), range };
}

/** A PNG of what is around a place in a drawing that shows at `wide` by `high`, with a ring at the place. */
export function around(src, [wide, high], [x, y]) {
  const w = Math.min(480, wide), h = Math.min(360, high);
  const left = Math.max(0, Math.min(wide - w, x - w / 2)), top = Math.max(0, Math.min(high - h, y - h / 2));
  const kx = (src.naturalWidth || src.width) / wide, ky = (src.naturalHeight || src.height) / high;
  const c = document.createElement('canvas');
  c.width = w * 2;
  c.height = h * 2;
  const g = c.getContext('2d');
  g.fillStyle = '#fff';
  g.fillRect(0, 0, c.width, c.height);
  g.drawImage(src, left * kx, top * ky, w * kx, h * ky, 0, 0, c.width, c.height);
  g.strokeStyle = '#3b82f6';
  g.lineWidth = 5;
  g.beginPath();
  g.arc((x - left) * 2, (y - top) * 2, 22, 0, 7);
  g.stroke();
  return c.toDataURL('image/png').split(',')[1];
}
