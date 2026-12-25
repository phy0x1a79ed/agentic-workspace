import type { Pick } from '../lib/types';
import { running } from './point';
import { screenAt, type Screen } from './screens';
import { boxAround, isWhole, takenAt, under } from './shot';

export type Stroke = [number, number][];
/** A picture shared to Houston, with what the person did with it so far. `screen` is what Houston showed when it was taken. */
export interface Shot { picture: Blob; taken: number; exact: boolean; screen: Screen | null; strokes: Stroke[]; words: string }

// public/sw.js keeps the picture under these names.
const KEPT = 'houston-shared', PICTURE = '/shared/picture';
const DAY = 24 * 3600_000, SPOT_MAX = 15_000, LONGEST = 2600;

export async function dropShared(): Promise<void> { await globalThis.caches?.delete(KEPT); }

/** The picture that waits, if there is one. It stays kept until the person sends or drops it. */
export async function takeShared(): Promise<Shot | null> {
  try {
    const res = await (await caches.open(KEPT)).match(PICTURE);
    if (!res) return null;
    const shared = Number(res.headers.get('x-at'));
    if (Date.now() - shared > DAY) { await dropShared(); return null; }
    return await shotOf(await res.blob(), decodeURIComponent(res.headers.get('x-name') ?? ''), shared);
  } catch (e) { console.error(e); return null; }
}

/** A picture to draw on. `since` is the time to take it for when neither its name nor its data tells one. */
export async function shotOf(picture: Blob, name: string, since: number, words = ''): Promise<Shot> {
  const said = takenAt(await picture.arrayBuffer(), name);
  const taken = said ?? since;
  return { picture, taken, exact: said !== null, screen: await screenAt(taken, said !== null).catch(() => null), strokes: [], words };
}

export const penOf = (width: number) => Math.max(4, width / 130);
export const lineOf = (s: Stroke) => `M${s.map((p) => p.join(' ')).join('L')}${s.length === 1 ? 'h.1' : ''}`;

/** The picture with the drawing on it, as a JPEG in base64. */
function drawn(img: HTMLImageElement, strokes: Stroke[]): string {
  const k = Math.min(1, LONGEST / Math.max(img.naturalWidth, img.naturalHeight)), c = document.createElement('canvas');
  c.width = Math.round(img.naturalWidth * k);
  c.height = Math.round(img.naturalHeight * k);
  const g = c.getContext('2d')!;
  g.scale(k, k);
  g.drawImage(img, 0, 0);
  g.strokeStyle = '#ff3b30';
  g.lineWidth = penOf(img.naturalWidth);
  g.lineCap = g.lineJoin = 'round';
  for (const s of strokes) g.stroke(new Path2D(lineOf(s)));
  return c.toDataURL('image/jpeg', 0.85).split(',')[1];
}

/** What the agent gets: the picture, and the part of Houston under the drawing. On a cropped picture the agent finds the part in the list of what showed. */
export function commentOn({ taken, exact, screen, strokes }: Shot, img: HTMLImageElement): Pick {
  const size: [number, number] = [img.naturalWidth, img.naturalHeight], mark = boxAround(strokes.flat());
  const whole = !!screen && isWhole(size, screen.screen);
  const spot: Record<string, unknown> = { shared: { taken: new Date(taken).toISOString(), exact, size, whole, drawing: mark }, layout: 'phone', ...running() };
  let quote = 'a shared screenshot';
  if (screen) {
    let shown = screen.parts;
    if (whole && mark) {
      const k = screen.screen[0] / size[0], top = screen.top ?? 0;
      const at = [mark[0] * k, mark[1] * k - top, mark[2] * k, mark[3] * k].map(Math.round) as typeof mark;
      shown = under(shown, at);
      spot.at = [Math.round(at[0] + at[2] / 2), Math.round(at[1] + at[3] / 2)];
      spot.path = shown[0]?.path;
      quote = shown[0]?.words || quote;
    }
    const { open, window, pixels, top } = screen;
    const lines = shown.map((p) => `${p.path} | ${p.words} | ${p.box.join(',')}`);
    Object.assign(spot, { open, window, screen: screen.screen, pixels, top, shown: lines });
    while (lines.length && new Blob([JSON.stringify(spot)]).size > SPOT_MAX) lines.pop();
  }
  return { quote, spot, picture: drawn(img, strokes) };
}
