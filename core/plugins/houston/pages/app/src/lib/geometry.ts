export type Point = [number, number];
export const xy = (p: Point): string => `${p[0].toFixed(1)} ${p[1].toFixed(1)}`;
/** The remainder that is never negative. */
export const mod = (v: number, n: number): number => ((v % n) + n) % n;
