<script lang="ts">
  // A small line chart in plain SVG: the first line is filled under, and every line shares the 0..max scale.
  import { KEEP } from './data';

  export interface Line { values: (number | undefined)[]; color: string; fill?: boolean }
  let { lines, max, label }: { lines: Line[]; max: number; label: string } = $props();
  const W = 180, H = 40;

  const x = (i: number, n: number) => ((KEEP - n + i) / (KEEP - 1)) * W;
  const y = (v: number) => H - 1 - Math.max(0, Math.min(1, v / max)) * (H - 2);

  function path(values: (number | undefined)[]): string {
    let d = '', pen = false;
    values.forEach((v, i) => {
      if (v == null) { pen = false; return; }
      d += `${pen ? 'L' : 'M'}${x(i, values.length).toFixed(1)},${y(v).toFixed(1)}`;
      pen = true;
    });
    return d;
  }

  function area(values: (number | undefined)[]): string {
    const pts = values.map((v, i) => (v == null ? null : [x(i, values.length), y(v)] as const)).filter((p) => p != null);
    if (pts.length < 2) return '';
    return `M${pts[0][0].toFixed(1)},${H}${pts.map(([px, py]) => `L${px.toFixed(1)},${py.toFixed(1)}`).join('')}L${pts.at(-1)![0].toFixed(1)},${H}Z`;
  }
</script>

<svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" role="img" aria-label={label}>
  <line x1="0" y1={H - 0.5} x2={W} y2={H - 0.5} class="base" />
  {#each lines as l, i (i)}
    {#if l.fill}<path d={area(l.values)} fill={l.color} fill-opacity="0.16" />{/if}
    <path d={path(l.values)} fill="none" stroke={l.color} stroke-width="1.75" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke" />
  {/each}
</svg>

<style>
  svg { width: 100%; height: 40px; display: block; }
  .base { stroke: var(--bd2); stroke-width: 1; vector-effect: non-scaling-stroke; }
</style>
