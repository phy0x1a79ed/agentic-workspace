import { cut, sentenceAt, tidy } from '../lib/spots.js';
import { app } from '../lib/state.svelte';

export interface Point { quote: string; spot: Record<string, unknown>; at: [number, number]; rect: DOMRect }

/** What this feature draws over the page, which nobody points at. Its button in the corner is part of the page. */
export const OWN = '.ptl:not(.corner)';
const LEVELS = 10;

/** An element as the page's source names it. Svelte's own class names are not in the source. */
function named(e: Element): string {
  if (e.id) return `#${e.id}`;
  const classes = [...e.classList].filter((c) => !c.startsWith('svelte-'));
  return [e.localName, ...classes].join('.');
}

export function pathOf(e: Element): string {
  const path: string[] = [];
  for (let at: Element | null = e; at && at.id !== 'app' && path.length < LEVELS; at = at.parentElement) path.unshift(named(at));
  return path.join(' > ');
}

const wordsOf = (e: Element) => tidy(e instanceof HTMLElement ? e.innerText : e.textContent ?? '');

/** What a person means by an element: the control it is in, or else itself. */
export function meant(under: Element): { e: Element; control: boolean } {
  const control = under.closest('button,a,input,textarea,[role=button],[role=menuitem],[role=option]');
  return { e: control ?? under.closest(':not(svg *)') ?? under, control: !!control };
}

/** What the window shows. */
export function view() {
  const s = app.selected, window: [number, number] = [innerWidth, innerHeight];
  const open = { address: location.hash, home: app.home, tab: app.tab, view: app.view, over: app.subs.map((o) => o.kind), session: s && !app.home ? `${s.node}/${s.id}` : null };
  return { open, window, pixels: devicePixelRatio };
}
/** The browser and the build of the page. */
export const running = () => ({
  installed: matchMedia('(display-mode: standalone)').matches,
  browser: navigator.userAgent,
  page: document.querySelector<HTMLScriptElement>('script[type=module][src]')?.src.split('/').pop(),
});

/** The part of Houston under a point of the window, with what an agent needs to find it in the source. */
export function pointAt(x: number, y: number): Point | null {
  const under = document.elementsFromPoint(x, y).find((e) => !e.closest(OWN));
  if (!under) return null;
  const { e, control } = meant(under);
  const region = e.closest('[aria-label]')?.getAttribute('aria-label') ?? '';
  const words = wordsOf(e);
  const said = control ? words || region : sentenceAt(x, y)?.quote ?? (words.length <= 200 ? words : '');
  const rect = e.getBoundingClientRect();
  return {
    quote: cut(said, 200) || (region ? `a spot in ${region}` : 'an empty spot'),
    at: [x, y],
    rect,
    spot: {
      path: pathOf(e),
      region,
      element: { left: Math.round(rect.left), top: Math.round(rect.top), width: Math.round(rect.width), height: Math.round(rect.height) },
      at: [Math.round(x), Math.round(y)],
      layout: app.desk ? 'wide' : 'phone',
      ...view(),
      ...running(),
    },
  };
}
