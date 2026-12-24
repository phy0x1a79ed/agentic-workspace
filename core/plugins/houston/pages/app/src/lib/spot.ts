import { around, sentenceAt } from './spots.js';
import type { Pick } from './types';

/** The sentence under a point of the page's own text. */
export function textAt(x: number, y: number, inside: HTMLElement): { pick: Pick; range: Range } | null {
  const found = sentenceAt(x, y);
  if (!found || !inside.contains(found.range.commonAncestorContainer)) return null;
  const { range, ...said } = found;
  return { range, pick: { quote: said.quote, spot: { kind: 'text', ...said } } };
}

/** A place in an image, with a picture of what is around it. */
export function pictureAt([fx, fy]: [number, number], img: HTMLImageElement): Pick {
  const { naturalWidth: w, naturalHeight: h } = img;
  // The picture shows the part as large as the person sees it.
  const k = Math.max(1, w / Math.max(img.offsetWidth, 1) / 2);
  const picture = around(img, [w / k, h / k], [(fx * w) / k, (fy * h) / k]);
  return { quote: `the spot ${Math.round(fx * 100)}% across, ${Math.round(fy * 100)}% down`, spot: { kind: 'image', at: [Math.round(fx * w), Math.round(fy * h)], size: [w, h] }, picture };
}
