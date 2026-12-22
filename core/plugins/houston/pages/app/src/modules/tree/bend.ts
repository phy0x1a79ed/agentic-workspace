/**
 * Puts rows on the screen. One zoom value drives both the height of a row and the curve: at 1 the
 * rows are straight lines with now at the right, at 0 they close into a ring around one point.
 */
const ROW_PX = 28;
const RING_MARGIN = 44;
const HEADER_PX = 18;
const LABEL_MAX = 330;
const LABEL_SHARE = 0.52;
/** How much the ring squeezes the old part towards its centre. */
const SQUEEZE = 0.45;

export const clamp = (x: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, x));
export const smooth = (x: number) => { const t = clamp(x, 0, 1); return t * t * (3 - 2 * t); };

export class Bend {
  w = 0;
  h = 0;
  zoom = 1;
  /** The row position at the middle of the view. */
  at = 0;
  total = 1;
  /** 0 straight, 1 closed. */
  bend = 0;
  /** Pixels per row, at now. */
  pitch = ROW_PX;
  /** Screen x of now, and y of the row at the middle. */
  tip = 0;
  cy = 0;
  ring = 0;
  /** Radius of the curve, 0 when straight. */
  rho = 0;
  private depth = 0;

  fit() {
    this.bend = 1 - smooth(this.zoom / 0.85);
    const { w, h, bend: b, zoom: z, total } = this;
    const mix = (p: number, q: number) => p + (q - p) * b;
    const label = Math.min(LABEL_MAX, w * LABEL_SHARE);
    this.ring = Math.max(20, Math.min(w, h) / 2 - RING_MARGIN);
    const closed = (2 * Math.PI * this.ring) / total;
    this.pitch = closed * (ROW_PX / closed) ** Math.min(1, z / 0.9) * (z > 0.9 ? 1 + (z - 0.9) * 3 : 1);
    const turn = 2 * Math.PI * b;
    this.rho = turn < 1e-3 ? 0 : (total * this.pitch) / turn;
    this.depth = mix(w - label - 14, this.ring);
    this.tip = mix(w - label, w / 2 + this.ring);
    this.cy = mix(h / 2 + HEADER_PX / 2, h / 2);
    this.at = this.loops ? ((this.at % total) + total) % total : total / 2;
  }

  /** Whether the rows go round: always in the ring, and as rows when they do not all fit. */
  get loops() { return this.bend > 0.5 || this.total * this.pitch > this.h; }

  /** The copy of the position `y` nearest to the middle of the view. */
  wrap(y: number) { return this.loops ? y + this.total * Math.round((this.at - y) / this.total) : y; }

  /** Puts the first row at the top. */
  home() { this.at = (this.h / 2 - 30) / this.pitch; }

  /** How far the old sessions have turned into counts, 0 to 1. */
  get fold() { return smooth((this.bend - 0.55) / 0.35); }

  /** The share of the depth at `u`, and back. */
  share(u: number) { return u ** (1 + SQUEEZE * this.bend); }
  unshare(d: number) { return d ** (1 / (1 + SQUEEZE * this.bend)); }

  /** Screen x, screen y and the direction outwards. */
  point(u: number, y: number): [number, number, number] {
    const d = this.depth * (1 - this.share(u)), s = (y - this.at) * this.pitch;
    if (!this.rho) return [this.tip - d, this.cy + s, 0];
    const a = s / this.rho, r = this.rho - d;
    return [this.tip - this.rho + r * Math.cos(a), this.cy + r * Math.sin(a), a];
  }

  /** Pixels between neighbours of a fully closed ring, at `u`. */
  ringPitch(u: number) { return (2 * Math.PI * this.ring * u ** (1 + SQUEEZE)) / this.total; }

  /** How many rows a drag from one screen point to another moves the view. */
  dragged(from: [number, number], to: [number, number]): number {
    if (this.bend < 0.6) return (from[1] - to[1]) / this.pitch;
    const x = this.tip - this.rho, a = Math.atan2(from[1] - this.cy, from[0] - x) - Math.atan2(to[1] - this.cy, to[0] - x);
    return (Math.atan2(Math.sin(a), Math.cos(a)) * this.rho) / this.pitch;
  }
}
