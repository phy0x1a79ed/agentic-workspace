// The eyes of the New button. One solid shape is both the lids and the white. The upper lid slides down until the
// shape is a thick line along the lower lid. The iris is cut off by the lids, looks down when they close and rises with them.

/** Each edge is a curve from the corner at the nose to the outer corner, open and closed. */
const EDGES = {
  top: [[.6, 9.9, 2.8, 2, 18, -2.4, 20.6, 7.7], [.6, 9.8, 4, 11, 16.3, 10.4, 20.6, 8.4]],
  low: [[.6, 9.9, -.1, 13.5, 18.7, 18.5, 20.6, 7.7], [.6, 9.8, 1.8, 15.5, 18.6, 15.1, 20.6, 8.4]],
  itop: [[.9, 9.2, 4.4, 5.3, 16, 3.2, 20.2, 7], [.8, 9.9, 4, 11.2, 16.3, 10.6, 20.4, 8.5]],
  ilow: [[.6, 9.9, -.1, 13.5, 18.7, 18.5, 20.6, 7.7], [.8, 9.9, 4, 11.2, 16.3, 10.6, 20.4, 8.5]],
};

/** Draws the eyes into `svg`. With `closed` they open under a pointer or the focus on `button`, else they blink at a tap. */
export function eyes(button: HTMLElement, closed: boolean): () => void {
  const svg = button.querySelector('svg')!;
  const rest = closed ? 0 : 1;
  let lid = rest, ball = rest, run = 0;
  // The second eye is a mirror image, but the light falls on both from the same side.
  svg.innerHTML = ['translate(28.2 0)', 'matrix(-1 0 0 1 21.8 0)'].map((t, k) =>
    `<g transform="${t}" stroke="none"><clipPath id="eye${k}"><path/></clipPath><path class="white" fill="currentColor"/><path class="shade" fill="#000" opacity=".16"/>` +
    `<g clip-path="url(#eye${k})"><g class="ball"><circle r="5.15" fill="#393631"/><circle r="3.2" fill="#141312"/><circle cx="${k ? -2.1 : 2.1}" cy="-1.8" r=".95" fill="#fff"/></g></g></g>`).join('');

  function edge(name: keyof typeof EDGES, back = false): string {
    const [open, shut] = EDGES[name];
    const p = open.map((v, i) => shut[i] + (v - shut[i]) * lid);
    const points = [0, 2, 4, 6].map((i) => `${p[i].toFixed(2)} ${p[i + 1].toFixed(2)}`);
    if (back) points.reverse();
    return `${back ? 'L' : 'M'}${points[0]}C${points.slice(1).join(' ')}`;
  }
  const set = (query: string, key: string, value: string) => svg.querySelectorAll(query).forEach((x) => x.setAttribute(key, value));
  function draw() {
    set('.white', 'd', `${edge('top')}${edge('low', true)}Z`);
    set('.shade', 'd', `${edge('top')}${edge('itop', true)}Z`);
    set('clipPath path', 'd', `${edge('itop')}${edge('ilow', true)}Z`);
    set('.ball', 'transform', `translate(10.5 ${(12.6 - 4.3 * ball).toFixed(2)})`);
  }

  /** Each step is where the lid goes and in how many ms. The ball trails the lid a little. */
  function play(...steps: [number, number][]) {
    const mine = ++run;
    let from = lid, t0 = performance.now(), k = 0;
    const frame = (t: number) => {
      if (mine !== run) return;
      const [goal, ms] = steps[k];
      const p = Math.min(1, Math.max(0, (t - t0) / ms));
      lid = from + (goal - from) * (goal > from ? 1 - (1 - p) ** 3 : p * p * (3 - 2 * p));
      ball += (lid - ball) * .28;
      if (p === 1 && k < steps.length - 1) { k++; from = lid; t0 = t; }
      else if (p === 1 && Math.abs(ball - lid) < .004) { ball = lid; return draw(); }
      draw();
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  }
  draw();

  const stop = new AbortController();
  const on = (type: string, fn: () => void) => button.addEventListener(type, fn, { signal: stop.signal });
  if (closed) {
    on('pointerenter', () => play([1, 340]));
    on('pointerleave', () => play([rest, 420]));
    on('focus', () => { if (button.matches(':focus-visible')) play([1, 340]); });
    on('blur', () => play([rest, 420]));
  } else on('pointerdown', () => play([0, 90], [1, 260]));
  return () => { run++; stop.abort(); };
}
