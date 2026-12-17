/**
 * Maps the ring (angle, radius) to the screen. Zoomed out the ring is a circle.
 * Zooming in grows the curvature radius until the ring is a straight strip, and
 * narrows the sideways scale so neighbouring branches stay close on screen.
 */
import { R_IN, R_OUT, TAU } from './layout.ts';

/** Share of the sideways scale that a fully straightened view gives up. */
const NARROW = 0.55;
const ZOOM_RANGE = 8;
const MID_RADIUS = 240;

const clamp = (x: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, x));
export const wrap = (a: number) => {
  a %= TAU;
  return a > Math.PI ? a - TAU : a < -Math.PI ? a + TAU : a;
};

export class Camera {
  z = 1;
  /** Angle and radius at the focus of the view. */
  th = 0;
  rh = MID_RADIUS;
  w = 0;
  h = 0;
  zmin = 0.4;
  zmax = 3.2;
  private fx = 0;
  private fy = 0;
  private cachedZ = NaN;
  private cachedRh = NaN;
  private k = 1;
  private sq = 1;

  resize(w: number, h: number) {
    this.w = w;
    this.h = h;
    this.zmin = Math.min(w, h) / (2 * R_OUT * 1.1);
    this.zmax = this.zmin * ZOOM_RANGE;
    this.z = clamp(this.z, this.zmin, this.zmax);
    this.fx = w / 2;
    this.fy = h / 2 - this.zmin * MID_RADIUS;
  }

  /** The start view: the whole ring, turned to `th`. */
  home(th: number) {
    this.z = this.zmin;
    this.th = th;
    this.rh = MID_RADIUS;
  }

  zoomTo(z: number) { this.z = clamp(z, this.zmin, this.zmax); }

  /** 0 zoomed out, 1 zoomed in all the way. */
  level() { return Math.log(this.z / this.zmin) / Math.log(this.zmax / this.zmin); }

  private prepare() {
    if (this.cachedZ === this.z && this.cachedRh === this.rh) return;
    this.cachedZ = this.z;
    this.cachedRh = this.rh;
    const t = clamp((this.level() - 0.18) / 0.72, 0, 1);
    const bend = t * t * (3 - 2 * t);
    this.k = this.z * this.rh * (1 + 60 * bend);
    this.sq = 1 - NARROW * bend;
  }

  /** Screen position of the circle's centre. */
  centre(out: number[]) {
    this.prepare();
    out[0] = this.fx;
    out[1] = this.fy + this.k;
  }

  map(th: number, r: number, out: number[]) {
    this.prepare();
    const a = (wrap(th - this.th) * this.rh * this.z * this.sq) / this.k;
    const rr = this.k + (r - this.rh) * this.z;
    out[0] = this.fx + rr * Math.sin(a);
    out[1] = this.fy + this.k - rr * Math.cos(a);
  }

  /** The ring point under a screen point. */
  unmap(x: number, y: number) {
    this.prepare();
    const vx = x - this.fx, vy = y - (this.fy + this.k);
    const a = Math.atan2(vx, -vy), rr = Math.hypot(vx, vy);
    return { th: this.th + (a * this.k) / (this.rh * this.z * this.sq), r: this.rh + (rr - this.k) / this.z };
  }

  /** Keeps the visible radii between the inner ring and the rim, so a straightened view never shows only the empty centre. */
  private fitRadius(rh: number) {
    const below = (this.h - this.fy) / this.z, above = this.fy / this.z;
    return clamp(rh, Math.min(MID_RADIUS, R_IN - 20 + below), Math.max(MID_RADIUS, R_OUT + 20 - above));
  }

  /** Moves the view so that the ring point `at` lies under the screen point (x, y). */
  pin(x: number, y: number, at: { th: number; r: number }) {
    for (let i = 0; i < 5; i++) {
      const q = this.unmap(x, y);
      this.th += wrap(at.th - q.th);
      this.rh = this.fitRadius(this.rh + (at.r - q.r));
    }
  }
}
