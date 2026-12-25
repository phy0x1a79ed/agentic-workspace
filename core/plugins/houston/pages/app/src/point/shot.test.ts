import assert from 'node:assert/strict';
import { test } from 'node:test';
import { boxAround, isWhole, takenAt, under, type Part } from './shot.ts';

/** A JPEG header with an EXIF block that holds the time in its second directory, as a phone writes it. */
function jpeg(time: string): ArrayBuffer {
  const v = new DataView(new ArrayBuffer(100)), base = 12;
  v.setUint16(0, 0xffd8); v.setUint16(2, 0xffe1); v.setUint16(4, 90); v.setUint32(6, 0x45786966);
  v.setUint16(base, 0x4949); v.setUint16(base + 2, 42, true); v.setUint32(base + 4, 8, true);
  const entry = (dir: number, tag: number, value: number) => { v.setUint16(base + dir, 1, true); v.setUint16(base + dir + 2, tag, true); v.setUint32(base + dir + 10, value, true); };
  entry(8, 0x8769, 26); entry(26, 0x9003, 44);
  [...time].forEach((c, i) => v.setUint8(base + 44 + i, c.charCodeAt(0)));
  return v.buffer;
}

test('the time of a screenshot is in the picture, or else in its name', () => {
  const at = new Date(2026, 6, 25, 10, 11, 12).getTime(), none = new ArrayBuffer(9);
  assert.equal(takenAt(jpeg('2026:07:25 10:11:12'), 'Screenshot_20250101_000000.jpg'), at);
  assert.equal(takenAt(none, 'Screenshot_20260725_101112_Houston.jpg'), at);
  assert.equal(takenAt(none, 'Screenshot_20260725-101112.png'), at);
  assert.equal(takenAt(none, 'photo.png'), null);
});

test('a drawing finds the smallest part under its middle, and a cropped picture is no whole screen', () => {
  const part = (path: string, ...box: Part['box']): Part => ({ path, words: '', box });
  const parts = [part('page', 0, 0, 360, 700), part('row', 0, 100, 360, 50), part('dot', 10, 110, 9, 9), part('far', 0, 600, 360, 50)];
  assert.deepEqual(under(parts, boxAround([[60, 90], [120, 140]])!).map((p) => p.path), ['row', 'page']);
  assert.deepEqual(under(parts, [12, 112, 3, 3]).map((p) => p.path), ['dot', 'row', 'page']);
  assert.equal(isWhole([1080, 2340], [360, 780]), true);
  assert.equal(isWhole([1080, 497], [360, 780]), false);
});
