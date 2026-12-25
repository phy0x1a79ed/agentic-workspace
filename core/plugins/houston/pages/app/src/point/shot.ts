/** Boxes are left, top, width, height. */
export type BoxOf = [number, number, number, number];
export interface Part { path: string; words: string; box: BoxOf }

/** The time that a JPEG says it was taken, in the clock of the phone. */
function exifTime(v: DataView): string | null {
  if (v.byteLength < 4 || v.getUint16(0) !== 0xffd8) return null;
  for (let at = 2; at + 10 < v.byteLength && v.getUint8(at) === 0xff; at += 2 + v.getUint16(at + 2)) {
    if (v.getUint8(at + 1) === 0xda) return null;
    if (v.getUint8(at + 1) !== 0xe1 || v.getUint32(at + 4) !== 0x45786966) continue;
    const base = at + 10, little = v.getUint16(base) === 0x4949;
    const find = (dir: number, tag: number) => {
      for (let i = 0, n = v.getUint16(base + dir, little); i < n; i++) if (v.getUint16(base + dir + 2 + i * 12, little) === tag) return v.getUint32(base + dir + 10 + i * 12, little);
      return 0;
    };
    const first = v.getUint32(base + 4, little), more = find(first, 0x8769);
    const text = (more && find(more, 0x9003)) || find(first, 0x0132);
    return text ? String.fromCharCode(...new Uint8Array(v.buffer, v.byteOffset + base + text, 19)) : null;
  }
  return null;
}

/** When a screenshot was taken, to the second: from the picture, or else from the name that Android gave it. */
export function takenAt(bytes: ArrayBuffer, name: string): number | null {
  let said: string | null = null;
  try { said = exifTime(new DataView(bytes)); } catch { /* a damaged header */ }
  for (const s of [said, name]) {
    const m = /(20\d\d)[-:]?(\d\d)[-:]?(\d\d)[-_ ]?(\d\d)[-:]?(\d\d)[-:]?(\d\d)/.exec(s ?? '');
    if (m) { const [, y, mo, d, h, mi, sec] = m.map(Number); return new Date(y, mo - 1, d, h, mi, sec).getTime(); }
  }
  return null;
}

/** Whether a picture is a whole screen and not a part of one. */
export function isWhole([w, h]: [number, number], [sw, sh]: [number, number]): boolean {
  return Math.abs(w / h / (sw / sh) - 1) < 0.015;
}

export function boxAround(points: [number, number][]): BoxOf | null {
  if (!points.length) return null;
  const xs = points.map((p) => p[0]), ys = points.map((p) => p[1]), left = Math.min(...xs), top = Math.min(...ys);
  return [left, top, Math.max(...xs) - left, Math.max(...ys) - top].map(Math.round) as BoxOf;
}

/** The parts that a drawing touches. The first is the smallest one that holds its middle. */
export function under(parts: Part[], [l, t, w, h]: BoxOf): Part[] {
  const x = l + w / 2, y = t + h / 2, size = (p: Part) => p.box[2] * p.box[3];
  const holds = ({ box: [a, b, c, d] }: Part) => x >= a && x <= a + c && y >= b && y <= b + d;
  return parts.filter(({ box: [a, b, c, d] }) => a <= l + w && a + c >= l && b <= t + h && b + d >= t).sort((a, b) => Number(holds(b)) - Number(holds(a)) || size(a) - size(b));
}
