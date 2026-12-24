import type { Pick } from './types';

const QUOTE = 300, AROUND = 80;
const WIDE = 480, HIGH = 360;
const tidy = (s: string) => s.replace(/\s+/g, ' ').trim();

/** The sentence under a point of the page's own text, with a little of what is before and after it. */
export function sentenceAt(x: number, y: number, inside: HTMLElement): { pick: Pick; range: Range } | null {
  const pos = document.caretPositionFromPoint?.(x, y);
  const caret = pos ? { node: pos.offsetNode, at: pos.offset } : (({ startContainer, startOffset }) => ({ node: startContainer, at: startOffset }))(document.caretRangeFromPoint?.(x, y) ?? new Range());
  if (!(caret.node instanceof Text) || !inside.contains(caret.node)) return null;
  const block = caret.node.parentElement!.closest('p,li,td,th,h1,h2,h3,h4,h5,h6,blockquote,pre,div') ?? inside;
  const walk = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
  const texts: { node: Text; from: number }[] = [];
  let all = '', at = 0;
  while (walk.nextNode()) {
    const node = walk.currentNode as Text;
    if (node === caret.node) at = all.length + caret.at;
    texts.push({ node, from: all.length });
    all += node.data;
  }
  // A sentence of code or data is its line.
  const breaks = block.closest('pre') ? /\n/g : /[.!?](?=\s)/g;
  const ends = [0, ...[...all.matchAll(breaks)].map((m) => m.index + 1), all.length];
  const i = Math.max(1, ends.findIndex((e, n) => n > 0 && at <= e));
  const to = ends[i], from = ends[i - 1] + /^\s*/.exec(all.slice(ends[i - 1], to))![0].length;
  const quote = tidy(all.slice(from, to));
  if (!quote) return null;
  const range = new Range();
  const place = (n: number) => { const t = texts.findLast((t) => t.from <= n)!; return [t.node, Math.min(n - t.from, t.node.length)] as const; };
  range.setStart(...place(from));
  range.setEnd(...place(to));
  const cut = quote.length > QUOTE ? `${quote.slice(0, QUOTE)}…` : quote;
  return { range, pick: { quote: cut, spot: { kind: 'text', quote: cut, before: tidy(all.slice(0, from)).slice(-AROUND), after: tidy(all.slice(to)).slice(0, AROUND) } } };
}

/** A place in an image, with a PNG of what is around it and a ring at the place. */
export function pictureAt([fx, fy]: [number, number], img: HTMLImageElement): Pick {
  const { naturalWidth: w, naturalHeight: h } = img;
  const x = fx * w, y = fy * h;
  // The part is as large as the person sees it, and at least the size that the agent can read.
  const k = Math.max(1, w / Math.max(img.offsetWidth, 1) / 2);
  const cw = Math.min(WIDE * k, w), ch = Math.min(HIGH * k, h);
  const left = Math.max(0, Math.min(w - cw, x - cw / 2)), top = Math.max(0, Math.min(h - ch, y - ch / 2));
  const canvas = document.createElement('canvas');
  const scale = Math.min(2, (WIDE * 2) / cw);
  canvas.width = cw * scale;
  canvas.height = ch * scale;
  const g = canvas.getContext('2d')!;
  g.fillStyle = '#fff';
  g.fillRect(0, 0, canvas.width, canvas.height);
  g.drawImage(img, left, top, cw, ch, 0, 0, canvas.width, canvas.height);
  g.strokeStyle = '#3b82f6';
  g.lineWidth = 5;
  g.beginPath();
  g.arc((x - left) * scale, (y - top) * scale, 22, 0, 7);
  g.stroke();
  return { quote: `the spot ${Math.round(fx * 100)}% across, ${Math.round(fy * 100)}% down`, spot: { kind: 'image', at: [Math.round(x), Math.round(y)], size: [w, h] }, picture: canvas.toDataURL('image/png').split(',')[1] };
}
